//! Offline CPU equivalence & safety verification for Wave32 compute shader lowering.
//!
//! Two completely independent CPU interpreters execute the SAME compute workload on identical
//! shared memory (`SimMemory`):
//! 1. `ConsoleSim`: executes console GFX10 Wave64 SSA IR (`crate::ir::Program`) with exact
//!    64-lane `EXEC`/`VCC`/`SCC`, SGPRs/VGPRs, LDS, buffer/texture ops, and RDNA2 `s_barrier`
//!    semantics (where retired waves do not stall surviving waves).
//! 2. `DxilSim`: executes the lowered, optimized PC SM 6.6 DXIL `bitcode::Module` on 32-lane
//!    host waves with:
//!    - Strict all-group `dx.op.barrier(GroupSync)` arrival check (both inter-wave and
//!      intra-wave SIMT divergence immediately trigger `SimError::BarrierDeadlock`);
//!    - Adversarial inter-wave scheduling (`Wave0First`, `WaveLastFirst`, `PseudoRandom(seed)`)
//!      with zero forward-progress assumption and bounded step count (`SimError::SpinHang`);
//!    - Strict LDS bounds checking (`idx >= lds_dwords` -> `SimError::LdsOutOfBounds`).
//!
//! Covers:
//! - Synthetic cross-lane & edge-case unit tests (always run without `shaders.rpf`).
//! - Pre-fix deadlock reproduction on `CS_DefragHeap_ComputeRelocations` (`50cf2832...`),
//!   `CS_QuantizeU8Operation` (`e102a35d...`), and `CS_SSSPrefilterFull` (`b62a0e49...`).
//! - Post-fix bit-for-bit LDS/UAV/texture equivalence on `CS_DefragHeap_ComputeRelocations`
//!   (realistic + 20 randomized seeds across all 3 adversarial schedules) and representative
//!   real GTA VI shaders from EVERY audited Wave32 risk class.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use rustc_hash::{FxHashMap, FxHashSet};

use super::bitcode::{Bin, Cast, Const, Module, Op, Rmw, Term, TypeDef, V, pred};
use super::shader::Shader;
use super::{HostShader, TEST_DISABLE_WAVE32_FIX, lower, set_loop_limit, set_view_heap_limit, translate};
use crate::dxbc::{Container, FourCC};
use crate::gfx10::{Fields, Operand};
use crate::ir::{EXEC, Exit, Inst, Program, Reg, VCC};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};

fn resolve_shaders_rpf_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("GTA6_SHADERS_RPF") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    let fallback = PathBuf::from("build/shaders.rpf");
    if fallback.is_file() {
        return Some(fallback);
    }
    None
}
const SGD5_MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
const MAX_WAVE_STEPS: usize = 250_000;
const DESC_MAGIC_TAG: u32 = 0xD500_0000;
const TABLE_SLOT_STRIDE_SLOTS: u32 = 1024;
const MAX_AUTO_BUF_DWORDS: usize = 16384;

#[derive(Clone)]
pub(super) struct CapturedShader {
    pub m: Module,
    pub threads: [u32; 3],
    pub wave_size: Option<u32>,
    pub lds_dwords: u32,
}

thread_local! {
    static CAPTURED: RefCell<Option<CapturedShader>> = const { RefCell::new(None) };
    static CAPTURE_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn capture_finished_shader(s: &Shader) {
    if CAPTURE_ENABLED.get() {
        CAPTURED.with(|c| {
            *c.borrow_mut() = Some(CapturedShader {
                m: s.m.clone(),
                threads: s.threads.unwrap_or([1, 1, 1]),
                wave_size: s.wave_size,
                lds_dwords: s.lds_dwords,
            });
        });
    }
}

// ============================================================================
// Deterministic PRNG & Shared Memory Model
// ============================================================================

#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 16) as u32
    }
    fn range(&mut self, n: usize) -> usize {
        if n <= 1 { 0 } else { (self.next_u64() as usize) % n }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Schedule {
    Wave0First,
    WaveLastFirst,
    PseudoRandom(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SimError {
    BarrierDeadlock {
        waiting_waves: Vec<usize>,
        retired_waves: Vec<usize>,
        barrier_sites: Vec<(usize, usize)>,
        detail: String,
    },
    LdsOutOfBounds {
        wave: usize,
        lane: usize,
        idx: u32,
        limit: usize,
        block: usize,
        inst: usize,
    },
    SpinHang {
        wave: usize,
        block: usize,
        steps: usize,
    },
    UnsupportedOp(String),
}

#[derive(Debug, Clone)]
struct EquivCounterexample {
    shader_key: String,
    shader_name: String,
    schedule: Schedule,
    seed: u64,
    group_id: [u32; 3],
    diff_kind: String,
    slot: u32,
    offset_dwords: usize,
    console_val: u32,
    dxil_val: u32,
    detail: String,
}

impl fmt::Display for EquivCounterexample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "EQUIV COUNTEREXAMPLE [{} / {}]\n  schedule={:?} seed={} group_id={:?}\n  kind={} slot={} offset_dw={} console=0x{:08x} dxil=0x{:08x}\n  detail: {}",
            self.shader_key,
            self.shader_name,
            self.schedule,
            self.seed,
            self.group_id,
            self.diff_kind,
            self.slot,
            self.offset_dwords,
            self.console_val,
            self.dxil_val,
            self.detail,
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
struct SimTex2D {
    width: u32,
    height: u32,
    /// `width * height * 4` raw `u32` (bitcast f32) texels.
    data: Vec<u32>,
}

impl SimTex2D {
    fn new_deterministic(width: u32, height: u32, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let mut data = vec![0u32; (width * height * 4) as usize];
        for px in 0..(width * height) as usize {
            for c in 0..4 {
                // Keep finite normal floats in [0.05, 1.5] so texture filtering/math stays exact.
                let v = 0.0625f32 * ((rng.next_u32() % 24) as f32 + 1.0);
                data[px * 4 + c] = v.to_bits();
            }
        }
        Self { width, height, data }
    }
    fn load(&self, x: i32, y: i32) -> [u32; 4] {
        if x < 0 || y < 0 || (x as u32) >= self.width || (y as u32) >= self.height {
            return [0; 4];
        }
        let base = ((y as u32) * self.width + (x as u32)) as usize * 4;
        [self.data[base], self.data[base + 1], self.data[base + 2], self.data[base + 3]]
    }
    fn store(&mut self, x: i32, y: i32, vals: [u32; 4], mask: u8) {
        if x < 0 || y < 0 || (x as u32) >= self.width || (y as u32) >= self.height {
            return;
        }
        let base = ((y as u32) * self.width + (x as u32)) as usize * 4;
        for c in 0..4 {
            if (mask >> c) & 1 != 0 {
                self.data[base + c] = vals[c];
            }
        }
    }
    fn sample_nearest(&self, u: f32, v: f32) -> [u32; 4] {
        let uc = if u.is_finite() { u.clamp(0.0, 0.999999) } else { 0.0 };
        let vc = if v.is_finite() { v.clamp(0.0, 0.999999) } else { 0.0 };
        let x = (uc * self.width as f32).floor() as i32;
        let y = (vc * self.height as f32).floor() as i32;
        self.load(x, y)
    }
}

#[derive(Clone)]
struct SimMemory {
    group_id: [u32; 3],
    /// Root constants keyed by `(root_slot, dword)`.
    root_constants: BTreeMap<(u8, u32), u32>,
    /// Per-descriptor-slot raw/structured/typed buffers (dwords).
    buffers: BTreeMap<u32, Vec<u32>>,
    /// Per-descriptor-slot 2D textures.
    textures: BTreeMap<u32, SimTex2D>,
    /// Structured buffer stride (bytes) by heap slot index (0 = raw/typed).
    slot_strides: HashMap<u32, u32>,
    /// Thread-group shared memory (dwords).
    lds: Vec<u32>,
    /// Optional fallback default buffer size for lazily-touched slots.
    default_buf_dwords: usize,
    /// Seed used for deterministic default fill of untouched SRV slots.
    default_seed: u64,
}

impl SimMemory {
    fn new(lds_dwords: usize, group_id: [u32; 3], seed: u64) -> Self {
        Self {
            group_id,
            root_constants: BTreeMap::new(),
            buffers: BTreeMap::new(),
            textures: BTreeMap::new(),
            slot_strides: HashMap::new(),
            lds: vec![0u32; lds_dwords],
            default_buf_dwords: 4096,
            default_seed: seed,
        }
    }

    fn slot_base_bytes(root_slot: u8) -> u32 {
        (root_slot as u32) * TABLE_SLOT_STRIDE_SLOTS * 32
    }

    fn slot_index(root_slot: u8, table_offset_dwords: u32) -> u32 {
        (root_slot as u32) * TABLE_SLOT_STRIDE_SLOTS + (table_offset_dwords / 8)
    }

    fn populate_strides_from_native(&mut self, native: &NativeProgram) {
        for u in &native.used {
            if u.root == RootType::Table && u.stride > 0 {
                let s = Self::slot_index(u.slot, u.table_offset_dwords);
                self.slot_strides.insert(s, u.stride);
            }
        }
    }

    fn buf_read_dw(&self, slot: u32, dw: usize) -> u32 {
        if slot >= 997_920 {
            return 0;
        }
        self.buffers
            .get(&slot)
            .and_then(|b| b.get(dw))
            .copied()
            .unwrap_or(0)
    }

    fn buf_write_dw(&mut self, slot: u32, dw: usize, val: u32) {
        if slot >= 997_920 || dw >= MAX_AUTO_BUF_DWORDS {
            return;
        }
        let b = self
            .buffers
            .entry(slot)
            .or_insert_with(|| vec![0u32; self.default_buf_dwords.min(MAX_AUTO_BUF_DWORDS)]);
        if dw >= b.len() {
            b.resize((dw + 1).min(MAX_AUTO_BUF_DWORDS), 0);
        }
        if dw < b.len() {
            b[dw] = val;
        }
    }

    fn buf_atomic(&mut self, slot: u32, dw: usize, op: &str, operand: u32) -> u32 {
        if slot >= 997_920 || dw >= MAX_AUTO_BUF_DWORDS {
            return 0;
        }
        let old = self.buf_read_dw(slot, dw);
        let new = match op {
            "add" => old.wrapping_add(operand),
            "sub" => old.wrapping_sub(operand),
            "and" => old & operand,
            "or" => old | operand,
            "xor" => old ^ operand,
            "xchg" => operand,
            "umin" => old.min(operand),
            "umax" => old.max(operand),
            "smin" => (old as i32).min(operand as i32) as u32,
            "smax" => (old as i32).max(operand as i32) as u32,
            _ => old,
        };
        self.buf_write_dw(slot, dw, new);
        old
    }

    fn buf_cmpxchg(&mut self, slot: u32, dw: usize, cmp: u32, new_val: u32) -> u32 {
        if slot >= 997_920 || dw >= MAX_AUTO_BUF_DWORDS {
            return 0;
        }
        let old = self.buf_read_dw(slot, dw);
        if old == cmp {
            self.buf_write_dw(slot, dw, new_val);
        }
        old
    }

    fn tex_read(&mut self, slot: u32, x: i32, y: i32) -> [u32; 4] {
        if slot >= 997_920 {
            return [0; 4];
        }
        let seed = self.default_seed ^ (slot as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
        let tex = self
            .textures
            .entry(slot)
            .or_insert_with(|| SimTex2D::new_deterministic(32, 32, seed));
        tex.load(x, y)
    }

    fn tex_sample(&mut self, slot: u32, u: f32, v: f32) -> [u32; 4] {
        if slot >= 997_920 {
            return [0; 4];
        }
        let seed = self.default_seed ^ (slot as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
        let tex = self
            .textures
            .entry(slot)
            .or_insert_with(|| SimTex2D::new_deterministic(32, 32, seed));
        tex.sample_nearest(u, v)
    }

    fn tex_write(&mut self, slot: u32, x: i32, y: i32, vals: [u32; 4], mask: u8) {
        if slot >= 997_920 {
            return;
        }
        let seed = self.default_seed ^ (slot as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
        let tex = self
            .textures
            .entry(slot)
            .or_insert_with(|| SimTex2D::new_deterministic(32, 32, seed));
        tex.store(x, y, vals, mask);
    }

    fn build_dxil_user_data(&self, hs: &HostShader) -> Vec<u32> {
        let len = hs.user_data_dwords().max(4) as usize;
        let mut out = vec![0u32; len];
        for ud in &hs.user_data {
            let v = match ud.root {
                RootType::Constants => self
                    .root_constants
                    .get(&(ud.slot, ud.dword))
                    .copied()
                    .unwrap_or(0),
                RootType::Table => Self::slot_base_bytes(ud.slot),
                _ => 0,
            };
            if (ud.index as usize) < out.len() {
                out[ud.index as usize] = v;
            }
        }
        out
    }
}

// ============================================================================
// Float16 helpers (IEEE-754 half <-> float, round-to-nearest-even)
// ============================================================================

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1F) as u32;
    let frac = (h & 0x3FF) as u32;
    let bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut m = frac;
            let mut e = 127 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3FF) << 13)
        }
    } else if exp == 31 {
        sign | (0xFF << 23) | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(bits)
}

fn f32_to_f16(f: f32) -> u16 {
    let b = f.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xFF) as i32;
    let frac = b & 0x7F_FFFF;
    if exp == 255 {
        if frac != 0 {
            return sign | 0x7E00 | ((frac >> 13) as u16).max(1);
        }
        return sign | 0x7C00;
    }
    let e = exp - 112;
    if e >= 31 {
        return sign | 0x7C00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (frac | 0x80_0000) >> (1 - e);
        let half = (m >> 13) as u16;
        let rem = m & 0x1FFF;
        let round = u16::from(rem > 0x1000 || (rem == 0x1000 && (half & 1) == 1));
        return sign | (half + round);
    }
    let half = ((e as u16) << 10) | ((frac >> 13) as u16);
    let rem = frac & 0x1FFF;
    let round = u16::from(rem > 0x1000 || (rem == 0x1000 && (half & 1) == 1));
    sign | (half + round)
}

fn inline_const_bits(code: u8) -> u32 {
    match code {
        128..=192 => (code - 128) as u32,
        193..=208 => (-(code as i32 - 192)) as u32,
        240 => 0.5f32.to_bits(),
        241 => (-0.5f32).to_bits(),
        242 => 1.0f32.to_bits(),
        243 => (-1.0f32).to_bits(),
        244 => 2.0f32.to_bits(),
        245 => (-2.0f32).to_bits(),
        246 => 4.0f32.to_bits(),
        247 => (-4.0f32).to_bits(),
        248 => 0x3E22_F983, // 1 / (2 * pi)
        _ => 0,
    }
}

fn apply_f32_mods(bits: u32, neg: bool, abs: bool) -> f32 {
    let mut b = bits;
    if abs {
        b &= 0x7FFF_FFFF;
    }
    if neg {
        b ^= 0x8000_0000;
    }
    f32::from_bits(b)
}

fn apply_f32_omod_clamp(mut v: f32, omod: u8, clamp: bool) -> f32 {
    v = match omod {
        1 => v * 2.0,
        2 => v * 4.0,
        3 => v * 0.5,
        _ => v,
    };
    if clamp {
        if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
    } else {
        v
    }
}

fn mul_legacy_f32(a: f32, b: f32) -> f32 {
    if a == 0.0 || b == 0.0 { 0.0 } else { a * b }
}

fn rcp_f32(x: f32) -> f32 {
    1.0f32 / x
}

// ============================================================================
// Independent Interpreter 1: ConsoleSim (GFX10 Wave64 IR)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum CWaveState {
    Running,
    AtBarrier(usize, usize),
    Retired,
}

struct CWave {
    wave_idx: usize,
    blk: usize,
    pc: usize,
    prev_blk: Option<usize>,
    state: CWaveState,
    steps: usize,
    svals: Vec<u32>,
    vvals: Vec<[u32; 64]>,
    is_vec: Vec<bool>,
}

struct ConsoleSim;

impl ConsoleSim {
    fn run(
        native: &NativeProgram,
        p: &Program,
        mem: &mut SimMemory,
        schedule: Schedule,
    ) -> Result<(), SimError> {
        let StageIo::Cs(cs) = native.io else {
            return Err(SimError::UnsupportedOp("ConsoleSim only supports CS".into()));
        };
        let [tx_dim, ty_dim, tz_dim] = cs.threads;
        let group = (tx_dim * ty_dim * tz_dim) as usize;
        let wave_w: usize = if p.wave64 { 64 } else { 32 };
        let num_waves = group.div_ceil(wave_w).max(1);

        let max_val = p
            .inputs
            .iter()
            .map(|x| x.1.0 as usize)
            .chain(p.blocks.iter().flat_map(|b| {
                b.phis
                    .iter()
                    .map(|ph| ph.value.0 as usize)
                    .chain(b.insts.iter().flat_map(|i| i.writes.iter().map(|w| w.1.0 as usize)))
            }))
            .max()
            .unwrap_or(0)
            + 1;

        let mut is_vec = vec![false; max_val];
        for &(r, v) in &p.inputs {
            if matches!(r, Reg::V(_)) {
                is_vec[v.0 as usize] = true;
            }
        }
        for b in &p.blocks {
            for ph in &b.phis {
                if matches!(ph.reg, Reg::V(_)) {
                    is_vec[ph.value.0 as usize] = true;
                }
            }
            for inst in &b.insts {
                for &(r, v) in &inst.writes {
                    if matches!(r, Reg::V(_)) {
                        is_vec[v.0 as usize] = true;
                    }
                }
            }
        }

        // Precompute user SGPR values from native.layout + mem.root_constants.
        let mut init_sgprs = [0u32; 256];
        for rp in &native.layout {
            match rp.root {
                RootType::Table => {
                    init_sgprs[rp.user_data as usize] = SimMemory::slot_base_bytes(rp.slot);
                }
                RootType::Constants => {
                    for k in 0..rp.sgprs {
                        init_sgprs[rp.user_data as usize + k as usize] = mem
                            .root_constants
                            .get(&(rp.slot, k as u32))
                            .copied()
                            .unwrap_or(0);
                    }
                }
                _ => {}
            }
        }
        let (gid_sgprs, info_sgpr) = cs.system_sgprs();
        for c in 0..3 {
            if let Some(s) = gid_sgprs[c] {
                init_sgprs[s as usize] = mem.group_id[c];
            }
        }
        if let Some(s) = info_sgpr {
            init_sgprs[s as usize] = (num_waves as u32) | ((group as u32) << 16);
        }

        let tid_vgprs = cs.thread_id_vgprs();
        let mut waves = Vec::with_capacity(num_waves);
        for w in 0..num_waves {
            let mut svals = vec![0u32; max_val];
            let mut vvals = vec![[0u32; 64]; max_val];
            let active_in_wave = (group - w * wave_w).min(wave_w);
            let exec_mask: u64 = if active_in_wave >= 64 {
                u64::MAX
            } else {
                (1u64 << active_in_wave) - 1
            };
            let mut v_init = [[0u32; 64]; 3];
            for lane in 0..active_in_wave {
                let flat = (w * wave_w + lane) as u32;
                let tx = flat % tx_dim;
                let ty = (flat / tx_dim) % ty_dim;
                let tz = flat / (tx_dim * ty_dim);
                if tid_vgprs == 1 {
                    v_init[0][lane] = flat;
                } else {
                    v_init[0][lane] = tx;
                    v_init[1][lane] = ty;
                    v_init[2][lane] = tz;
                }
            }
            for &(reg, val) in &p.inputs {
                match reg {
                    Reg::S(c) if c == EXEC => svals[val.0 as usize] = exec_mask as u32,
                    Reg::S(c) if c == EXEC + 1 => svals[val.0 as usize] = (exec_mask >> 32) as u32,
                    Reg::S(c) => svals[val.0 as usize] = init_sgprs[c as usize],
                    Reg::Scc => svals[val.0 as usize] = 0,
                    Reg::V(r) if (r as usize) < 3 => vvals[val.0 as usize] = v_init[r as usize],
                    Reg::V(_) => {}
                }
            }
            waves.push(CWave {
                wave_idx: w,
                blk: 0,
                pc: 0,
                prev_blk: None,
                state: CWaveState::Running,
                steps: 0,
                svals,
                vvals,
                is_vec: is_vec.clone(),
            });
        }

        let mut rng = match schedule {
            Schedule::PseudoRandom(s) => Rng::new(s),
            _ => Rng::new(1),
        };

        loop {
            let runnable: Vec<usize> = waves
                .iter()
                .enumerate()
                .filter_map(|(i, w)| (w.state == CWaveState::Running).then_some(i))
                .collect();
            if runnable.is_empty() {
                // On console RDNA2, retired waves do NOT block `s_barrier`!
                let waiting: Vec<usize> = waves
                    .iter()
                    .enumerate()
                    .filter_map(|(i, w)| matches!(w.state, CWaveState::AtBarrier(_, _)).then_some(i))
                    .collect();
                if waiting.is_empty() {
                    return Ok(());
                }
                for wi in waiting {
                    waves[wi].state = CWaveState::Running;
                    waves[wi].pc += 1;
                }
                continue;
            }
            let wi = match schedule {
                Schedule::Wave0First => runnable[0],
                Schedule::WaveLastFirst => *runnable.last().unwrap(),
                Schedule::PseudoRandom(_) => runnable[rng.range(runnable.len())],
            };
            Self::step_wave(p, &mut waves[wi], mem, wave_w)?;
        }
    }

    fn read_exec(w: &CWave, inst: &Inst, wave64: bool) -> u64 {
        let lo = inst.read(Reg::S(EXEC)).map_or(u32::MAX, |v| w.svals[v.0 as usize]);
        let hi = if wave64 {
            inst.read(Reg::S(EXEC + 1)).map_or(u32::MAX, |v| w.svals[v.0 as usize])
        } else {
            0
        };
        (lo as u64) | ((hi as u64) << 32)
    }

    fn read_scalar_op(w: &CWave, inst: &Inst, op: &Operand, dw_off: u8) -> u32 {
        match *op {
            Operand::Scalar { code, .. } => {
                if code == crate::gfx10::NULL {
                    0
                } else {
                    inst.read(Reg::S(code + dw_off))
                        .map_or(0, |v| w.svals[v.0 as usize])
                }
            }
            Operand::Const(251) => {
                let lo = inst.read(Reg::S(VCC)).map_or(0, |v| w.svals[v.0 as usize]);
                let hi = inst.read(Reg::S(VCC + 1)).map_or(0, |v| w.svals[v.0 as usize]);
                u32::from((lo | hi) == 0)
            }
            Operand::Const(252) => {
                let lo = inst.read(Reg::S(EXEC)).map_or(0, |v| w.svals[v.0 as usize]);
                let hi = inst.read(Reg::S(EXEC + 1)).map_or(0, |v| w.svals[v.0 as usize]);
                u32::from((lo | hi) == 0)
            }
            Operand::Const(253) => inst.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1),
            Operand::Const(c) => inline_const_bits(c),
            Operand::Literal(l) => l,
            Operand::Vector { reg, .. } => inst
                .read(Reg::V(reg + dw_off))
                .map_or(0, |v| w.vvals[v.0 as usize][0]),
            Operand::Attr { .. } => 0,
        }
    }

    fn read_scalar64(w: &CWave, inst: &Inst, op: &Operand) -> u64 {
        match *op {
            Operand::Scalar { code, .. } => {
                if code == crate::gfx10::NULL {
                    0
                } else {
                    let lo = inst.read(Reg::S(code)).map_or(0, |v| w.svals[v.0 as usize]);
                    let hi = inst.read(Reg::S(code + 1)).map_or(0, |v| w.svals[v.0 as usize]);
                    (lo as u64) | ((hi as u64) << 32)
                }
            }
            Operand::Const(c) => {
                match c {
                    128..=192 => (c - 128) as u64,
                    193..=208 => (-(c as i64 - 192)) as u64,
                    _ => inline_const_bits(c) as u64,
                }
            }
            Operand::Literal(l) => l as i32 as i64 as u64,
            _ => Self::read_scalar_op(w, inst, op, 0) as u64,
        }
    }

    fn read_valu_lane(w: &CWave, inst: &Inst, op: &Operand, lane: usize, dw_off: u8) -> u32 {
        match *op {
            Operand::Vector { reg, .. } => inst
                .read(Reg::V(reg + dw_off))
                .map_or(0, |v| w.vvals[v.0 as usize][lane]),
            _ => Self::read_scalar_op(w, inst, op, dw_off),
        }
    }

    fn write_scalar(w: &mut CWave, inst: &Inst, reg: Reg, val: u32) {
        if let Some(v) = inst.write(reg) {
            w.svals[v.0 as usize] = val;
        }
    }

    fn write_scalar64(w: &mut CWave, inst: &Inst, code: u8, val: u64) {
        Self::write_scalar(w, inst, Reg::S(code), val as u32);
        Self::write_scalar(w, inst, Reg::S(code + 1), (val >> 32) as u32);
    }

    fn write_vgpr_masked(w: &mut CWave, inst: &Inst, reg: u8, exec: u64, vals: [u32; 64]) {
        if let Some(wv) = inst.write(Reg::V(reg)) {
            let mut out = inst
                .read(Reg::V(reg))
                .map_or([0u32; 64], |ov| w.vvals[ov.0 as usize]);
            for lane in 0..64 {
                if (exec >> lane) & 1 != 0 {
                    out[lane] = vals[lane];
                }
            }
            w.vvals[wv.0 as usize] = out;
        }
    }

    fn enter_block(p: &Program, w: &mut CWave, target: usize) {
        let from = w.blk;
        let blk = &p.blocks[target];
        if let Some(pidx) = blk.preds.iter().position(|&pr| pr == from) {
            let mut new_s = Vec::new();
            let mut new_v = Vec::new();
            for phi in &blk.phis {
                let src = phi.args[pidx];
                if w.is_vec[phi.value.0 as usize] {
                    new_v.push((phi.value.0 as usize, w.vvals[src.0 as usize]));
                } else {
                    new_s.push((phi.value.0 as usize, w.svals[src.0 as usize]));
                }
            }
            for (dst, val) in new_s {
                w.svals[dst] = val;
            }
            for (dst, val) in new_v {
                w.vvals[dst] = val;
            }
        }
        w.prev_blk = Some(from);
        w.blk = target;
        w.pc = 0;
    }

    fn step_wave(
        p: &Program,
        w: &mut CWave,
        mem: &mut SimMemory,
        wave_w: usize,
    ) -> Result<(), SimError> {
        w.steps += 1;
        if w.steps > MAX_WAVE_STEPS {
            return Err(SimError::SpinHang {
                wave: w.wave_idx,
                block: w.blk,
                steps: w.steps,
            });
        }
        let blk = &p.blocks[w.blk];
        if w.pc >= blk.insts.len() {
            match blk.exit {
                Exit::End => {
                    w.state = CWaveState::Retired;
                }
                Exit::Jump(t) => Self::enter_block(p, w, t),
                Exit::Branch { taken, not_taken } => {
                    let last = blk.insts.last().unwrap();
                    let take = match last.name() {
                        "s_cbranch_scc0" => last.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1) == 0,
                        "s_cbranch_scc1" => last.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1) != 0,
                        "s_cbranch_execz" => Self::read_exec(w, last, p.wave64) == 0,
                        "s_cbranch_execnz" => Self::read_exec(w, last, p.wave64) != 0,
                        "s_cbranch_vccz" => {
                            let lo = last.read(Reg::S(VCC)).map_or(0, |v| w.svals[v.0 as usize]);
                            let hi = if p.wave64 { last.read(Reg::S(VCC + 1)).map_or(0, |v| w.svals[v.0 as usize]) } else { 0 };
                            (lo | hi) == 0
                        }
                        "s_cbranch_vccnz" => {
                            let lo = last.read(Reg::S(VCC)).map_or(0, |v| w.svals[v.0 as usize]);
                            let hi = if p.wave64 { last.read(Reg::S(VCC + 1)).map_or(0, |v| w.svals[v.0 as usize]) } else { 0 };
                            (lo | hi) != 0
                        }
                        other => return Err(SimError::UnsupportedOp(format!("Console branch {other}"))),
                    };
                    Self::enter_block(p, w, if take { taken } else { not_taken });
                }
                Exit::Indirect => return Err(SimError::UnsupportedOp("Console Indirect exit".into())),
            }
            return Ok(());
        }

        let inst = &blk.insts[w.pc];
        let name = inst.name();
        let wmask: u64 = if wave_w == 64 { u64::MAX } else { 0xFFFF_FFFF };

        match &inst.fields {
            Fields::Sopp { .. } => {
                if name == "s_barrier" {
                    w.state = CWaveState::AtBarrier(w.blk, w.pc);
                    return Ok(());
                }
                // `s_branch`, `s_cbranch_*`, `s_endpgm`, `s_nop`, `s_waitcnt*` handled at block end
                w.pc += 1;
                return Ok(());
            }
            Fields::Sop { dst, src, imm } => {
                let dcode = match *dst {
                    Some(Operand::Scalar { code, .. }) => Some(code),
                    _ => None,
                };
                match name {
                    "s_mov_b32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), a); }
                    }
                    "s_movk_i32" => {
                        let a = imm.unwrap_or(0) as i16 as i32 as u32;
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), a); }
                    }
                    "s_mov_b64" => {
                        let a = Self::read_scalar64(w, inst, &src[0]) & wmask;
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, a); }
                    }
                    "s_not_b32" => {
                        let r = !Self::read_scalar_op(w, inst, &src[0], 0);
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_not_b64" => {
                        let r = (!Self::read_scalar64(w, inst, &src[0])) & wmask;
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_wqm_b64" => {
                        let a = Self::read_scalar64(w, inst, &src[0]) & wmask;
                        let mut r = 0u64;
                        for q in 0..16 {
                            let qm = 0xFu64 << (q * 4);
                            if (a & qm) != 0 { r |= qm; }
                        }
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_brev_b32" => {
                        let r = Self::read_scalar_op(w, inst, &src[0], 0).reverse_bits();
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_brev_b64" => {
                        let r = Self::read_scalar64(w, inst, &src[0]).reverse_bits();
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, r); }
                    }
                    "s_bcnt1_i32_b32" => {
                        let r = Self::read_scalar_op(w, inst, &src[0], 0).count_ones();
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_bcnt1_i32_b64" => {
                        let r = (Self::read_scalar64(w, inst, &src[0]) & wmask).count_ones();
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_bcnt0_i32_b64" => {
                        let r = (Self::read_scalar64(w, inst, &src[0]) & wmask).count_zeros();
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_ff1_i32_b32" => {
                        let x = Self::read_scalar_op(w, inst, &src[0], 0);
                        let r = if x == 0 { u32::MAX } else { x.trailing_zeros() };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_ff1_i32_b64" => {
                        let x = Self::read_scalar64(w, inst, &src[0]) & wmask;
                        let r = if x == 0 { u32::MAX } else { x.trailing_zeros() };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_ff0_i32_b64" => {
                        let x = !(Self::read_scalar64(w, inst, &src[0]) & wmask);
                        let r = if x == 0 { u32::MAX } else { x.trailing_zeros() };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_flbit_i32_b32" => {
                        let x = Self::read_scalar_op(w, inst, &src[0], 0);
                        let r = if x == 0 { u32::MAX } else { x.leading_zeros() };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_flbit_i32_b64" => {
                        let x = Self::read_scalar64(w, inst, &src[0]);
                        let r = if x == 0 { u32::MAX } else { x.leading_zeros() };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                    }
                    "s_and_b32" | "s_or_b32" | "s_xor_b32" | "s_andn2_b32" | "s_orn2_b32" | "s_nand_b32" | "s_nor_b32" | "s_xnor_b32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0);
                        let r = match name {
                            "s_and_b32" => a & b,
                            "s_or_b32" => a | b,
                            "s_xor_b32" => a ^ b,
                            "s_andn2_b32" => a & !b,
                            "s_orn2_b32" => a | !b,
                            "s_nand_b32" => !(a & b),
                            "s_nor_b32" => !(a | b),
                            "s_xnor_b32" => !(a ^ b),
                            _ => unreachable!(),
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_and_b64" | "s_or_b64" | "s_xor_b64" | "s_andn2_b64" | "s_orn2_b64" | "s_andn1_b64" | "s_orn1_b64" | "s_nand_b64" | "s_nor_b64" | "s_xnor_b64" => {
                        let a = Self::read_scalar64(w, inst, &src[0]);
                        let b = Self::read_scalar64(w, inst, &src[1]);
                        let r = match name {
                            "s_and_b64" => a & b,
                            "s_or_b64" => a | b,
                            "s_xor_b64" => a ^ b,
                            "s_andn2_b64" => a & !b,
                            "s_orn2_b64" => a | !b,
                            "s_andn1_b64" => !a & b,
                            "s_orn1_b64" => !a | b,
                            "s_nand_b64" => !(a & b),
                            "s_nor_b64" => !(a | b),
                            "s_xnor_b64" => !(a ^ b),
                            _ => unreachable!(),
                        } & wmask;
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_and_saveexec_b64" | "s_or_saveexec_b64" | "s_xor_saveexec_b64" | "s_andn2_saveexec_b64" | "s_andn1_saveexec_b64" | "s_orn2_saveexec_b64" | "s_orn1_saveexec_b64" => {
                        let old_exec = Self::read_exec(w, inst, p.wave64);
                        let a = Self::read_scalar64(w, inst, &src[0]);
                        let new_exec = match name {
                            "s_and_saveexec_b64" => a & old_exec,
                            "s_or_saveexec_b64" => a | old_exec,
                            "s_xor_saveexec_b64" => a ^ old_exec,
                            "s_andn2_saveexec_b64" => a & !old_exec,
                            "s_andn1_saveexec_b64" => !a & old_exec,
                            "s_orn2_saveexec_b64" => a | !old_exec,
                            "s_orn1_saveexec_b64" => !a | old_exec,
                            _ => unreachable!(),
                        } & wmask;
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, old_exec); }
                        Self::write_scalar64(w, inst, EXEC, new_exec);
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(new_exec != 0));
                    }
                    "s_add_u32" | "s_add_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0);
                        let (r, ov) = if name == "s_add_u32" {
                            a.overflowing_add(b)
                        } else {
                            let (si, o) = (a as i32).overflowing_add(b as i32);
                            (si as u32, o)
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(ov));
                    }
                    "s_addc_u32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0) as u64;
                        let b = Self::read_scalar_op(w, inst, &src[1], 0) as u64;
                        let c = inst.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1) as u64;
                        let sum = a + b + c;
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), sum as u32); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(sum > u32::MAX as u64));
                    }
                    "s_sub_u32" | "s_sub_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0);
                        let (r, ov) = if name == "s_sub_u32" {
                            a.overflowing_sub(b)
                        } else {
                            let (si, o) = (a as i32).overflowing_sub(b as i32);
                            (si as u32, o)
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(ov));
                    }
                    "s_addk_i32" => {
                        let d = dcode.unwrap();
                        let a = inst.read(Reg::S(d)).map_or(0, |v| w.svals[v.0 as usize]) as i32;
                        let k = imm.unwrap_or(0) as i16 as i32;
                        let (r, ov) = a.overflowing_add(k);
                        Self::write_scalar(w, inst, Reg::S(d), r as u32);
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(ov));
                    }
                    "s_mulk_i32" => {
                        let d = dcode.unwrap();
                        let a = inst.read(Reg::S(d)).map_or(0, |v| w.svals[v.0 as usize]) as i32;
                        let k = imm.unwrap_or(0) as i16 as i32;
                        Self::write_scalar(w, inst, Reg::S(d), a.wrapping_mul(k) as u32);
                    }
                    "s_mul_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0) as i32;
                        let b = Self::read_scalar_op(w, inst, &src[1], 0) as i32;
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), a.wrapping_mul(b) as u32); }
                    }
                    "s_mul_hi_u32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0) as u64;
                        let b = Self::read_scalar_op(w, inst, &src[1], 0) as u64;
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), ((a * b) >> 32) as u32); }
                    }
                    "s_lshl_b32" | "s_lshr_b32" | "s_ashr_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let s = Self::read_scalar_op(w, inst, &src[1], 0) & 31;
                        let r = match name {
                            "s_lshl_b32" => a << s,
                            "s_lshr_b32" => a >> s,
                            "s_ashr_i32" => ((a as i32) >> s) as u32,
                            _ => unreachable!(),
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_bfe_u32" | "s_bfe_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0);
                        let off = b & 31;
                        let width = (b >> 16) & 0x7F;
                        let r = if width == 0 {
                            0
                        } else if width >= 32 {
                            if name == "s_bfe_i32" { ((a as i32) >> off) as u32 } else { a >> off }
                        } else if name == "s_bfe_i32" {
                            (((a << (32 - (off + width).min(32))) as i32) >> (32 - width)) as u32
                        } else {
                            (a >> off) & ((1u32 << width) - 1)
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), r); }
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(r != 0));
                    }
                    "s_bfm_b64" => {
                        let cnt = Self::read_scalar_op(w, inst, &src[0], 0) & 63;
                        let off = Self::read_scalar_op(w, inst, &src[1], 0) & 63;
                        let r = ((1u64 << cnt).wrapping_sub(1)).wrapping_shl(off);
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, r); }
                    }
                    "s_cselect_b32" | "s_cmov_b32" => {
                        let scc = inst.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1) != 0;
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = if name == "s_cselect_b32" {
                            Self::read_scalar_op(w, inst, &src[1], 0)
                        } else {
                            dcode.and_then(|d| inst.read(Reg::S(d))).map_or(0, |v| w.svals[v.0 as usize])
                        };
                        if let Some(d) = dcode { Self::write_scalar(w, inst, Reg::S(d), if scc { a } else { b }); }
                    }
                    "s_cselect_b64" | "s_cmov_b64" => {
                        let scc = inst.read(Reg::Scc).map_or(0, |v| w.svals[v.0 as usize] & 1) != 0;
                        let a = Self::read_scalar64(w, inst, &src[0]);
                        let b = if name == "s_cselect_b64" {
                            Self::read_scalar64(w, inst, &src[1])
                        } else {
                            dcode.map_or(0, |d| {
                                let lo = inst.read(Reg::S(d)).map_or(0, |v| w.svals[v.0 as usize]);
                                let hi = inst.read(Reg::S(d + 1)).map_or(0, |v| w.svals[v.0 as usize]);
                                (lo as u64) | ((hi as u64) << 32)
                            })
                        };
                        if let Some(d) = dcode { Self::write_scalar64(w, inst, d, if scc { a } else { b }); }
                    }
                    "s_cmp_eq_u32" | "s_cmp_eq_i32" | "s_cmp_lg_u32" | "s_cmp_lg_i32"
                    | "s_cmp_gt_u32" | "s_cmp_ge_u32" | "s_cmp_lt_u32" | "s_cmp_le_u32"
                    | "s_cmp_gt_i32" | "s_cmp_ge_i32" | "s_cmp_lt_i32" | "s_cmp_le_i32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0);
                        let c = match name {
                            "s_cmp_eq_u32" | "s_cmp_eq_i32" => a == b,
                            "s_cmp_lg_u32" | "s_cmp_lg_i32" => a != b,
                            "s_cmp_gt_u32" => a > b,
                            "s_cmp_ge_u32" => a >= b,
                            "s_cmp_lt_u32" => a < b,
                            "s_cmp_le_u32" => a <= b,
                            "s_cmp_gt_i32" => (a as i32) > (b as i32),
                            "s_cmp_ge_i32" => (a as i32) >= (b as i32),
                            "s_cmp_lt_i32" => (a as i32) < (b as i32),
                            "s_cmp_le_i32" => (a as i32) <= (b as i32),
                            _ => unreachable!(),
                        };
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(c));
                    }
                    "s_cmp_eq_u64" | "s_cmp_lg_u64" => {
                        let a = Self::read_scalar64(w, inst, &src[0]);
                        let b = Self::read_scalar64(w, inst, &src[1]);
                        let c = if name == "s_cmp_eq_u64" { a == b } else { a != b };
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(c));
                    }
                    "s_bitcmp0_b32" | "s_bitcmp1_b32" => {
                        let a = Self::read_scalar_op(w, inst, &src[0], 0);
                        let b = Self::read_scalar_op(w, inst, &src[1], 0) & 31;
                        let bit = (a >> b) & 1 != 0;
                        Self::write_scalar(w, inst, Reg::Scc, u32::from(if name == "s_bitcmp1_b32" { bit } else { !bit }));
                    }
                    "s_setreg_imm32_b32" => {
                        // Hardware mode register write (rounding/denorm hint): no-op in CPU sim
                    }
                    other => return Err(SimError::UnsupportedOp(format!("Console SOP {other}"))),
                }
            }
            Fields::Smem { data, base, offset, soffset, .. } => {
                let dwords = match *data {
                    Some(Operand::Scalar { dwords, .. }) => dwords,
                    _ => 0,
                };
                let dcode = match *data {
                    Some(Operand::Scalar { code, .. }) => code,
                    _ => 0,
                };
                let soff = Self::read_scalar_op(w, inst, soffset, 0);
                if name.starts_with("s_load_dword") {
                    // Descriptor table load: base is table byte offset (`slot_base_bytes`).
                    let base_lo = Self::read_scalar_op(w, inst, base, 0);
                    let byte_off = base_lo.wrapping_add(*offset as u32).wrapping_add(soff);
                    let slot = byte_off / 32;
                    let stride = mem.slot_strides.get(&slot).copied().unwrap_or(0);
                    for k in 0..dwords {
                        let word = match k {
                            0 => DESC_MAGIC_TAG | (slot & 0x00FF_FFFF),
                            1 => stride,
                            _ => 0,
                        };
                        Self::write_scalar(w, inst, Reg::S(dcode + k), word);
                    }
                } else if name.starts_with("s_buffer_load_dword") {
                    let desc0 = Self::read_scalar_op(w, inst, base, 0);
                    let slot = desc0 & 0x00FF_FFFF;
                    let byte_off = (*offset as u32).wrapping_add(soff);
                    let dw0 = (byte_off / 4) as usize;
                    for k in 0..dwords {
                        let val = mem.buf_read_dw(slot, dw0 + k as usize);
                        Self::write_scalar(w, inst, Reg::S(dcode + k), val);
                    }
                } else {
                    return Err(SimError::UnsupportedOp(format!("Console SMEM {name}")));
                }
            }
            Fields::Ds { dst, addr, data, offset0, offset1, .. } => {
                let exec = Self::read_exec(w, inst, p.wave64);
                let lds_len = mem.lds.len();
                let addr_op = addr.as_ref().unwrap();
                match name {
                    "ds_bpermute_b32" => {
                        let mut out = [0u32; 64];
                        for lane in 0..wave_w {
                            if (exec >> lane) & 1 == 0 { continue; }
                            let target_lane = ((Self::read_valu_lane(w, inst, addr_op, lane, 0) >> 2) as usize) & (wave_w - 1);
                            out[lane] = Self::read_valu_lane(w, inst, &data[0], target_lane, 0);
                        }
                        if let Some(Operand::Vector { reg, .. }) = *dst {
                            Self::write_vgpr_masked(w, inst, reg, exec, out);
                        }
                    }
                    "ds_read_b32" | "ds_read2_b32" | "ds_read2st64_b32" => {
                        let stride = if name == "ds_read2st64_b32" { 64 * 4 } else { 4 };
                        let mut out0 = [0u32; 64];
                        let mut out1 = [0u32; 64];
                        let two = name != "ds_read_b32";
                        for lane in 0..wave_w {
                            if (exec >> lane) & 1 == 0 { continue; }
                            let a = Self::read_valu_lane(w, inst, addr_op, lane, 0);
                            let idx0 = a.wrapping_add(if two { (*offset0 as u32) * stride } else { *offset0 as u32 }) / 4;
                            if (idx0 as usize) >= lds_len {
                                return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx: idx0, limit: lds_len, block: w.blk, inst: w.pc });
                            }
                            out0[lane] = mem.lds[idx0 as usize];
                            if two {
                                let idx1 = a.wrapping_add((*offset1 as u32) * stride) / 4;
                                if (idx1 as usize) >= lds_len {
                                    return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx: idx1, limit: lds_len, block: w.blk, inst: w.pc });
                                }
                                out1[lane] = mem.lds[idx1 as usize];
                            }
                        }
                        if let Some(Operand::Vector { reg, .. }) = *dst {
                            Self::write_vgpr_masked(w, inst, reg, exec, out0);
                            if two {
                                Self::write_vgpr_masked(w, inst, reg + 1, exec, out1);
                            }
                        }
                    }
                    "ds_write_b32" | "ds_write2_b32" | "ds_write2st64_b32" => {
                        let stride = if name == "ds_write2st64_b32" { 64 * 4 } else { 4 };
                        let two = name != "ds_write_b32";
                        for lane in 0..wave_w {
                            if (exec >> lane) & 1 == 0 { continue; }
                            let a = Self::read_valu_lane(w, inst, addr_op, lane, 0);
                            let idx0 = a.wrapping_add(if two { (*offset0 as u32) * stride } else { *offset0 as u32 }) / 4;
                            if (idx0 as usize) >= lds_len {
                                return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx: idx0, limit: lds_len, block: w.blk, inst: w.pc });
                            }
                            mem.lds[idx0 as usize] = Self::read_valu_lane(w, inst, &data[0], lane, 0);
                            if two {
                                let idx1 = a.wrapping_add((*offset1 as u32) * stride) / 4;
                                if (idx1 as usize) >= lds_len {
                                    return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx: idx1, limit: lds_len, block: w.blk, inst: w.pc });
                                }
                                mem.lds[idx1 as usize] = Self::read_valu_lane(w, inst, &data[1], lane, 0);
                            }
                        }
                    }
                    "ds_add_u32" | "ds_add_rtn_u32" | "ds_or_b32" | "ds_or_rtn_b32"
                    | "ds_max_i32" | "ds_max_rtn_i32" | "ds_min_u32" | "ds_min_rtn_u32" => {
                        let mut out = [0u32; 64];
                        for lane in 0..wave_w {
                            if (exec >> lane) & 1 == 0 { continue; }
                            let a = Self::read_valu_lane(w, inst, addr_op, lane, 0);
                            let idx = a.wrapping_add(*offset0 as u32) / 4;
                            if (idx as usize) >= lds_len {
                                return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx, limit: lds_len, block: w.blk, inst: w.pc });
                            }
                            let old = mem.lds[idx as usize];
                            let d = Self::read_valu_lane(w, inst, &data[0], lane, 0);
                            mem.lds[idx as usize] = match name {
                                "ds_add_u32" | "ds_add_rtn_u32" => old.wrapping_add(d),
                                "ds_or_b32" | "ds_or_rtn_b32" => old | d,
                                "ds_max_i32" | "ds_max_rtn_i32" => (old as i32).max(d as i32) as u32,
                                "ds_min_u32" | "ds_min_rtn_u32" => old.min(d),
                                _ => unreachable!(),
                            };
                            out[lane] = old;
                        }
                        if let Some(Operand::Vector { reg, .. }) = *dst {
                            Self::write_vgpr_masked(w, inst, reg, exec, out);
                        }
                    }
                    "ds_cmpst_rtn_b32" | "ds_cmpst_b32" => {
                        let mut out = [0u32; 64];
                        for lane in 0..wave_w {
                            if (exec >> lane) & 1 == 0 { continue; }
                            let a = Self::read_valu_lane(w, inst, addr_op, lane, 0);
                            let idx = a.wrapping_add(*offset0 as u32) / 4;
                            if (idx as usize) >= lds_len {
                                return Err(SimError::LdsOutOfBounds { wave: w.wave_idx, lane, idx, limit: lds_len, block: w.blk, inst: w.pc });
                            }
                            let old = mem.lds[idx as usize];
                            let cmp = Self::read_valu_lane(w, inst, &data[0], lane, 0);
                            let val = Self::read_valu_lane(w, inst, &data[1], lane, 0);
                            if old == cmp {
                                mem.lds[idx as usize] = val;
                            }
                            out[lane] = old;
                        }
                        if let Some(Operand::Vector { reg, .. }) = *dst {
                            Self::write_vgpr_masked(w, inst, reg, exec, out);
                        }
                    }
                    other => return Err(SimError::UnsupportedOp(format!("Console DS {other}"))),
                }
            }
            Fields::Buffer { data, addr, rsrc, soffset, offset, offen, idxen, cache, .. } => {
                let exec = Self::read_exec(w, inst, p.wave64);
                let desc0 = Self::read_scalar_op(w, inst, rsrc, 0);
                let stride = Self::read_scalar_op(w, inst, rsrc, 1);
                let slot = desc0 & 0x00FF_FFFF;
                let soff = Self::read_scalar_op(w, inst, soffset, 0);
                let byte_addr = |lane: usize| -> u32 {
                    let (vidx, voff) = match (*idxen, *offen) {
                        (true, true) => (
                            Self::read_valu_lane(w, inst, addr, lane, 0),
                            Self::read_valu_lane(w, inst, addr, lane, 1),
                        ),
                        (true, false) => (Self::read_valu_lane(w, inst, addr, lane, 0), 0),
                        (false, true) => (0, Self::read_valu_lane(w, inst, addr, lane, 0)),
                        (false, false) => (0, 0),
                    };
                    let idx_bytes = if *idxen {
                        let s = if stride > 0 { stride } else { 16 };
                        vidx.wrapping_mul(s)
                    } else {
                        0
                    };
                    idx_bytes.wrapping_add(voff).wrapping_add(soff).wrapping_add(*offset as u32)
                };

                if name.starts_with("buffer_load_format_") {
                    let Some(Operand::Vector { reg, dwords }) = *data else { unreachable!() };
                    let d16 = name.contains("_d16_");
                    let channels = if name.ends_with("_xyzw") {
                        4
                    } else if name.ends_with("_xyz") {
                        3
                    } else if name.ends_with("_xy") {
                        2
                    } else {
                        1
                    };
                    let mut outs = vec![[0u32; 64]; dwords as usize];
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let vidx = if *idxen { Self::read_valu_lane(w, inst, addr, lane, 0) } else { byte_addr(lane) / 16 };
                        let base_dw = (vidx as usize) * 4;
                        if d16 {
                            // All 65 `buffer_*_format_d16_*` shaders in GTA VI are
                            // `compute_graph_ops:*` operating on `R16G16B16A16_UINT` /
                            // `R16_UINT` typed views (raw 16-bit lane transfer).
                            let c0 = mem.buf_read_dw(slot, base_dw) & 0xFFFF;
                            let c1 = if channels > 1 { mem.buf_read_dw(slot, base_dw + 1) & 0xFFFF } else { 0 };
                            let c2 = if channels > 2 { mem.buf_read_dw(slot, base_dw + 2) & 0xFFFF } else { 0 };
                            let c3 = if channels > 3 { mem.buf_read_dw(slot, base_dw + 3) & 0xFFFF } else { 0 };
                            outs[0][lane] = c0 | (c1 << 16);
                            if dwords > 1 {
                                outs[1][lane] = c2 | (c3 << 16);
                            }
                        } else {
                            for k in 0..dwords as usize {
                                outs[k][lane] = mem.buf_read_dw(slot, base_dw + k);
                            }
                        }
                    }
                    for k in 0..dwords {
                        Self::write_vgpr_masked(w, inst, reg + k, exec, outs[k as usize]);
                    }
                } else if name.starts_with("buffer_store_format_") {
                    let Some(Operand::Vector { reg, .. }) = *data else { unreachable!() };
                    let d16 = name.contains("_d16_");
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let vidx = if *idxen { Self::read_valu_lane(w, inst, addr, lane, 0) } else { byte_addr(lane) / 16 };
                        let base_dw = (vidx as usize) * 4;
                        if d16 {
                            let w0 = Self::read_valu_lane(w, inst, &Operand::Vector { reg, dwords: 1 }, lane, 0);
                            let w1 = Self::read_valu_lane(w, inst, &Operand::Vector { reg: reg + 1, dwords: 1 }, lane, 0);
                            mem.buf_write_dw(slot, base_dw, w0 & 0xFFFF);
                            mem.buf_write_dw(slot, base_dw + 1, w0 >> 16);
                            mem.buf_write_dw(slot, base_dw + 2, w1 & 0xFFFF);
                            mem.buf_write_dw(slot, base_dw + 3, w1 >> 16);
                        } else {
                            let n = if name.ends_with("_xyzw") { 4 } else if name.ends_with("_xyz") { 3 } else if name.ends_with("_xy") { 2 } else { 1 };
                            for k in 0..n {
                                let v = Self::read_valu_lane(w, inst, &Operand::Vector { reg: reg + k, dwords: 1 }, lane, 0);
                                mem.buf_write_dw(slot, base_dw + k as usize, v);
                            }
                        }
                    }
                } else if name.starts_with("buffer_load_dword") {
                    let Some(Operand::Vector { reg, dwords }) = *data else { unreachable!() };
                    let mut outs = vec![[0u32; 64]; dwords as usize];
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let dw0 = (byte_addr(lane) / 4) as usize;
                        for k in 0..dwords as usize {
                            outs[k][lane] = mem.buf_read_dw(slot, dw0 + k);
                        }
                    }
                    for k in 0..dwords {
                        Self::write_vgpr_masked(w, inst, reg + k, exec, outs[k as usize]);
                    }
                } else if name.starts_with("buffer_store_dword") {
                    let Some(Operand::Vector { reg, dwords }) = *data else { unreachable!() };
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let dw0 = (byte_addr(lane) / 4) as usize;
                        for k in 0..dwords {
                            let v = Self::read_valu_lane(w, inst, &Operand::Vector { reg: reg + k, dwords: 1 }, lane, 0);
                            mem.buf_write_dw(slot, dw0 + k as usize, v);
                        }
                    }
                } else if name == "buffer_atomic_cmpswap" {
                    let Some(Operand::Vector { reg, .. }) = *data else { unreachable!() };
                    let mut out = [0u32; 64];
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let dw = (byte_addr(lane) / 4) as usize;
                        let new_v = Self::read_valu_lane(w, inst, &Operand::Vector { reg, dwords: 1 }, lane, 0);
                        let cmp_v = Self::read_valu_lane(w, inst, &Operand::Vector { reg: reg + 1, dwords: 1 }, lane, 0);
                        out[lane] = mem.buf_cmpxchg(slot, dw, cmp_v, new_v);
                    }
                    if cache.glc {
                        Self::write_vgpr_masked(w, inst, reg, exec, out);
                    }
                } else if name.starts_with("buffer_atomic_") {
                    let Some(Operand::Vector { reg, .. }) = *data else { unreachable!() };
                    let op = name.strip_prefix("buffer_atomic_").unwrap();
                    let mut out = [0u32; 64];
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let dw = (byte_addr(lane) / 4) as usize;
                        let v = Self::read_valu_lane(w, inst, &Operand::Vector { reg, dwords: 1 }, lane, 0);
                        out[lane] = mem.buf_atomic(slot, dw, op, v);
                    }
                    if cache.glc {
                        Self::write_vgpr_masked(w, inst, reg, exec, out);
                    }
                } else {
                    return Err(SimError::UnsupportedOp(format!("Console BUFFER {name}")));
                }
            }
            Fields::Image { data, addr, rsrc, dmask, a16, d16, .. } => {
                let exec = Self::read_exec(w, inst, p.wave64);
                let desc0 = Self::read_scalar_op(w, inst, rsrc, 0);
                let slot = desc0 & 0x00FF_FFFF;
                let Operand::Vector { reg, .. } = *data else { unreachable!() };
                let read_addr_pair = |lane: usize| -> (u32, u32) {
                    if *a16 {
                        let packed = Self::read_valu_lane(w, inst, &addr[0], lane, 0);
                        (packed & 0xFFFF, packed >> 16)
                    } else if addr.len() >= 2 {
                        (
                            Self::read_valu_lane(w, inst, &addr[0], lane, 0),
                            Self::read_valu_lane(w, inst, &addr[1], lane, 0),
                        )
                    } else {
                        (
                            Self::read_valu_lane(w, inst, &addr[0], lane, 0),
                            Self::read_valu_lane(w, inst, &addr[0], lane, 1),
                        )
                    }
                };
                if name == "image_load" || name.starts_with("image_sample") {
                    let mut ch_out = [[0u32; 64]; 4];
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let (a0, a1) = read_addr_pair(lane);
                        let px = if name == "image_load" {
                            mem.tex_read(slot, a0 as i32, a1 as i32)
                        } else {
                            mem.tex_sample(slot, f32::from_bits(a0), f32::from_bits(a1))
                        };
                        for c in 0..4 { ch_out[c][lane] = px[c]; }
                    }
                    let mut dst_k = 0u8;
                    if *d16 {
                        let mut packed = [[0u32; 64]; 2];
                        let mut pi = 0usize;
                        for c in 0..4 {
                            if (dmask >> c) & 1 != 0 {
                                for lane in 0..wave_w {
                                    let h = f32_to_f16(f32::from_bits(ch_out[c][lane])) as u32;
                                    if pi % 2 == 0 { packed[pi / 2][lane] |= h; } else { packed[pi / 2][lane] |= h << 16; }
                                }
                                pi += 1;
                            }
                        }
                        for k in 0..(pi.div_ceil(2) as u8) {
                            Self::write_vgpr_masked(w, inst, reg + k, exec, packed[k as usize]);
                        }
                    } else {
                        for c in 0..4 {
                            if (dmask >> c) & 1 != 0 {
                                Self::write_vgpr_masked(w, inst, reg + dst_k, exec, ch_out[c]);
                                dst_k += 1;
                            }
                        }
                    }
                } else if name == "image_store" {
                    for lane in 0..wave_w {
                        if (exec >> lane) & 1 == 0 { continue; }
                        let (a0, a1) = read_addr_pair(lane);
                        let mut vals = [0u32; 4];
                        let mut src_k = 0u8;
                        for c in 0..4 {
                            if (dmask >> c) & 1 != 0 {
                                vals[c] = Self::read_valu_lane(w, inst, &Operand::Vector { reg: reg + src_k, dwords: 1 }, lane, 0);
                                src_k += 1;
                            }
                        }
                        mem.tex_write(slot, a0 as i32, a1 as i32, vals, *dmask);
                    }
                } else {
                    return Err(SimError::UnsupportedOp(format!("Console IMAGE {name}")));
                }
            }
            Fields::Valu(v) => {
                Self::exec_valu(p, w, inst, name, v, wave_w, wmask)?;
            }
            other => return Err(SimError::UnsupportedOp(format!("Console field {:?} ({name})", other))),
        }

        w.pc += 1;
        Ok(())
    }

    fn exec_valu(
        p: &Program,
        w: &mut CWave,
        inst: &Inst,
        name: &str,
        v: &crate::gfx10::Valu,
        wave_w: usize,
        wmask: u64,
    ) -> Result<(), SimError> {
        let exec = Self::read_exec(w, inst, p.wave64);
        let src_u = |w: &CWave, idx: usize, lane: usize| -> u32 {
            Self::read_valu_lane(w, inst, &v.src[idx], lane, 0)
        };
        let src_f = |w: &CWave, idx: usize, lane: usize| -> f32 {
            let bits = Self::read_valu_lane(w, inst, &v.src[idx], lane, 0);
            apply_f32_mods(bits, (v.neg >> idx) & 1 != 0, (v.abs >> idx) & 1 != 0)
        };
        let src_f16 = |w: &CWave, idx: usize, lane: usize| -> f32 {
            let raw = Self::read_valu_lane(w, inst, &v.src[idx], lane, 0);
            let h = if (v.opsel >> idx) & 1 != 0 { (raw >> 16) as u16 } else { raw as u16 };
            let mut f = f16_to_f32(h).to_bits();
            if (v.abs >> idx) & 1 != 0 { f &= 0x7FFF_FFFF; }
            if (v.neg >> idx) & 1 != 0 { f ^= 0x8000_0000; }
            f32::from_bits(f)
        };

        // Cross-lane VALU ops
        match name {
            "v_readfirstlane_b32" => {
                let first = if exec != 0 { exec.trailing_zeros() as usize } else { 0 };
                let val = src_u(w, 0, first);
                if let Some(Operand::Scalar { code, .. }) = v.dst {
                    Self::write_scalar(w, inst, Reg::S(code), val);
                }
                return Ok(());
            }
            "v_readlane_b32" => {
                let sel = (Self::read_scalar_op(w, inst, &v.src[1], 0) as usize) & (wave_w - 1);
                let val = src_u(w, 0, sel);
                if let Some(Operand::Scalar { code, .. }) = v.dst {
                    Self::write_scalar(w, inst, Reg::S(code), val);
                }
                return Ok(());
            }
            "v_writelane_b32" => {
                let val = Self::read_scalar_op(w, inst, &v.src[0], 0);
                let sel = (Self::read_scalar_op(w, inst, &v.src[1], 0) as usize) & (wave_w - 1);
                if let Some(Operand::Vector { reg, .. }) = v.dst {
                    let mut out = inst.read(Reg::V(reg)).map_or([0u32; 64], |ov| w.vvals[ov.0 as usize]);
                    out[sel] = val;
                    if let Some(wv) = inst.write(Reg::V(reg)) {
                        w.vvals[wv.0 as usize] = out;
                    }
                }
                return Ok(());
            }
            "v_permlanex16_b32" => {
                let s1 = Self::read_scalar_op(w, inst, &v.src[1], 0);
                let s2 = Self::read_scalar_op(w, inst, &v.src[2], 0);
                let sel64 = (s1 as u64) | ((s2 as u64) << 32);
                let mut out = [0u32; 64];
                for lane in 0..wave_w {
                    let row_other = (lane & !31) | ((lane & 16) ^ 16);
                    let in_row = ((sel64 >> ((lane & 15) * 4)) & 0xF) as usize;
                    out[lane] = src_u(w, 0, row_other + in_row);
                }
                if let Some(Operand::Vector { reg, .. }) = v.dst {
                    Self::write_vgpr_masked(w, inst, reg, exec, out);
                }
                return Ok(());
            }
            _ => {}
        }

        // Comparisons (`v_cmp_*` / `v_cmpx_*`)
        if name.starts_with("v_cmp_") || name.starts_with("v_cmpx_") {
            let is_x = name.starts_with("v_cmpx_");
            let rest = if is_x { &name[7..] } else { &name[6..] };
            let mut mask = 0u64;
            for lane in 0..wave_w {
                if (exec >> lane) & 1 == 0 { continue; }
                let cond = match rest {
                    "eq_u32" | "eq_i32" => src_u(w, 0, lane) == src_u(w, 1, lane),
                    "ne_u32" | "lg_u32" | "ne_i32" | "lg_i32" => src_u(w, 0, lane) != src_u(w, 1, lane),
                    "lt_u32" => src_u(w, 0, lane) < src_u(w, 1, lane),
                    "le_u32" => src_u(w, 0, lane) <= src_u(w, 1, lane),
                    "gt_u32" => src_u(w, 0, lane) > src_u(w, 1, lane),
                    "ge_u32" => src_u(w, 0, lane) >= src_u(w, 1, lane),
                    "lt_i32" => (src_u(w, 0, lane) as i32) < (src_u(w, 1, lane) as i32),
                    "le_i32" => (src_u(w, 0, lane) as i32) <= (src_u(w, 1, lane) as i32),
                    "gt_i32" => (src_u(w, 0, lane) as i32) > (src_u(w, 1, lane) as i32),
                    "ge_i32" => (src_u(w, 0, lane) as i32) >= (src_u(w, 1, lane) as i32),
                    "eq_f32" => src_f(w, 0, lane) == src_f(w, 1, lane),
                    "lt_f32" => src_f(w, 0, lane) < src_f(w, 1, lane),
                    "le_f32" => src_f(w, 0, lane) <= src_f(w, 1, lane),
                    "gt_f32" => src_f(w, 0, lane) > src_f(w, 1, lane),
                    "ge_f32" => src_f(w, 0, lane) >= src_f(w, 1, lane),
                    "lg_f32" => { let (a, b) = (src_f(w, 0, lane), src_f(w, 1, lane)); a < b || a > b }
                    "neq_f32" => !(src_f(w, 0, lane) == src_f(w, 1, lane)),
                    "nlt_f32" => !(src_f(w, 0, lane) < src_f(w, 1, lane)),
                    "nle_f32" => !(src_f(w, 0, lane) <= src_f(w, 1, lane)),
                    "ngt_f32" => !(src_f(w, 0, lane) > src_f(w, 1, lane)),
                    "nge_f32" => !(src_f(w, 0, lane) >= src_f(w, 1, lane)),
                    "o_f32" => !src_f(w, 0, lane).is_nan() && !src_f(w, 1, lane).is_nan(),
                    "u_f32" => src_f(w, 0, lane).is_nan() || src_f(w, 1, lane).is_nan(),
                    _ => return Err(SimError::UnsupportedOp(format!("Console CMP {name}"))),
                };
                if cond { mask |= 1u64 << lane; }
            }
            mask &= wmask;
            if is_x {
                Self::write_scalar64(w, inst, EXEC, mask);
            } else {
                let dcode = match v.dst {
                    Some(Operand::Scalar { code, .. }) => code,
                    _ => VCC,
                };
                Self::write_scalar64(w, inst, dcode, mask);
            }
            return Ok(());
        }

        // 64-bit float (`v_add_f64`, `v_mul_f64`)
        if name == "v_add_f64" || name == "v_mul_f64" {
            let Some(Operand::Vector { reg, .. }) = v.dst else { unreachable!() };
            let mut out_lo = [0u32; 64];
            let mut out_hi = [0u32; 64];
            for lane in 0..wave_w {
                if (exec >> lane) & 1 == 0 { continue; }
                let read_f64 = |idx: usize| -> f64 {
                    let lo = Self::read_valu_lane(w, inst, &v.src[idx], lane, 0) as u64;
                    let hi = Self::read_valu_lane(w, inst, &v.src[idx], lane, 1) as u64;
                    let mut b = lo | (hi << 32);
                    if (v.abs >> idx) & 1 != 0 { b &= 0x7FFF_FFFF_FFFF_FFFF; }
                    if (v.neg >> idx) & 1 != 0 { b ^= 0x8000_0000_0000_0000; }
                    f64::from_bits(b)
                };
                let (a, b) = (read_f64(0), read_f64(1));
                let r = if name == "v_add_f64" { a + b } else { a * b };
                let rb = r.to_bits();
                out_lo[lane] = rb as u32;
                out_hi[lane] = (rb >> 32) as u32;
            }
            Self::write_vgpr_masked(w, inst, reg, exec, out_lo);
            Self::write_vgpr_masked(w, inst, reg + 1, exec, out_hi);
            return Ok(());
        }

        // Regular per-lane 32-bit VALU ops
        let Some(Operand::Vector { reg: dreg, .. }) = v.dst else {
            return Err(SimError::UnsupportedOp(format!("Console VALU without vector dst: {name}")));
        };
        let mut out = [0u32; 64];
        for lane in 0..wave_w {
            if (exec >> lane) & 1 == 0 { continue; }
            out[lane] = match name {
                "v_mov_b32" => src_u(w, 0, lane),
                "v_not_b32" => !src_u(w, 0, lane),
                "v_and_b32" => src_u(w, 0, lane) & src_u(w, 1, lane),
                "v_or_b32" => src_u(w, 0, lane) | src_u(w, 1, lane),
                "v_xor_b32" => src_u(w, 0, lane) ^ src_u(w, 1, lane),
                "v_and_or_b32" => (src_u(w, 0, lane) & src_u(w, 1, lane)) | src_u(w, 2, lane),
                "v_or3_b32" => src_u(w, 0, lane) | src_u(w, 1, lane) | src_u(w, 2, lane),
                "v_add_nc_u32" => src_u(w, 0, lane).wrapping_add(src_u(w, 1, lane)),
                "v_add3_u32" => src_u(w, 0, lane).wrapping_add(src_u(w, 1, lane)).wrapping_add(src_u(w, 2, lane)),
                "v_sub_nc_u32" => src_u(w, 0, lane).wrapping_sub(src_u(w, 1, lane)),
                "v_subrev_nc_u32" => src_u(w, 1, lane).wrapping_sub(src_u(w, 0, lane)),
                "v_lshlrev_b32" => src_u(w, 1, lane) << (src_u(w, 0, lane) & 31),
                "v_lshrrev_b32" => src_u(w, 1, lane) >> (src_u(w, 0, lane) & 31),
                "v_ashrrev_i32" => ((src_u(w, 1, lane) as i32) >> (src_u(w, 0, lane) & 31)) as u32,
                "v_lshl_add_u32" => (src_u(w, 0, lane) << (src_u(w, 1, lane) & 31)).wrapping_add(src_u(w, 2, lane)),
                "v_add_lshl_u32" => src_u(w, 0, lane).wrapping_add(src_u(w, 1, lane)) << (src_u(w, 2, lane) & 31),
                "v_lshl_or_b32" => (src_u(w, 0, lane) << (src_u(w, 1, lane) & 31)) | src_u(w, 2, lane),
                "v_mul_lo_u32" => src_u(w, 0, lane).wrapping_mul(src_u(w, 1, lane)),
                "v_mul_hi_u32" => (((src_u(w, 0, lane) as u64) * (src_u(w, 1, lane) as u64)) >> 32) as u32,
                "v_min_u32" => src_u(w, 0, lane).min(src_u(w, 1, lane)),
                "v_max_u32" => src_u(w, 0, lane).max(src_u(w, 1, lane)),
                "v_min_i32" => (src_u(w, 0, lane) as i32).min(src_u(w, 1, lane) as i32) as u32,
                "v_max_i32" => (src_u(w, 0, lane) as i32).max(src_u(w, 1, lane) as i32) as u32,
                "v_bcnt_u32_b32" => src_u(w, 0, lane).count_ones().wrapping_add(src_u(w, 1, lane)),
                "v_bfe_u32" => {
                    let a = src_u(w, 0, lane);
                    let off = src_u(w, 1, lane) & 31;
                    let width = src_u(w, 2, lane) & 31;
                    if width == 0 { 0 } else { (a >> off) & ((1u32 << width) - 1) }
                }
                "v_mbcnt_lo_u32_b32" => {
                    let mask = src_u(w, 0, lane);
                    let acc = src_u(w, 1, lane);
                    let below = if lane >= 32 { u32::MAX } else { (1u32 << lane) - 1 };
                    (mask & below).count_ones().wrapping_add(acc)
                }
                "v_mbcnt_hi_u32_b32" => {
                    let mask = src_u(w, 0, lane);
                    let acc = src_u(w, 1, lane);
                    let below = if lane < 32 { 0 } else { (1u32 << (lane - 32)) - 1 };
                    (mask & below).count_ones().wrapping_add(acc)
                }
                "v_cndmask_b32" => {
                    let m = if v.src.len() >= 3 {
                        Self::read_scalar64(w, inst, &v.src[2])
                    } else {
                        Self::read_scalar64(w, inst, &Operand::Scalar { code: VCC, dwords: 2 })
                    };
                    if (m >> lane) & 1 != 0 { src_u(w, 1, lane) } else { src_u(w, 0, lane) }
                }
                "v_perm_b32" => {
                    let hi = src_u(w, 0, lane) as u64;
                    let lo = src_u(w, 1, lane) as u64;
                    let sel = src_u(w, 2, lane);
                    let bytes = (hi << 32) | lo;
                    let mut res = 0u32;
                    for b in 0..4 {
                        let s = (sel >> (b * 8)) & 0xFF;
                        let bv = match s {
                            0..=7 => ((bytes >> (s * 8)) & 0xFF) as u32,
                            8 => if (lo >> 31) & 1 != 0 { 0xFF } else { 0 },
                            9 => if (lo >> 15) & 1 != 0 { 0xFF } else { 0 },
                            10 => if (hi >> 15) & 1 != 0 { 0xFF } else { 0 },
                            11 => if (hi >> 31) & 1 != 0 { 0xFF } else { 0 },
                            12 => 0,
                            _ => 0xFF,
                        };
                        res |= bv << (b * 8);
                    }
                    res
                }
                "v_add_f32" => apply_f32_omod_clamp(src_f(w, 0, lane) + src_f(w, 1, lane), v.omod, v.clamp).to_bits(),
                "v_sub_f32" => apply_f32_omod_clamp(src_f(w, 0, lane) - src_f(w, 1, lane), v.omod, v.clamp).to_bits(),
                "v_subrev_f32" => apply_f32_omod_clamp(src_f(w, 1, lane) - src_f(w, 0, lane), v.omod, v.clamp).to_bits(),
                "v_mul_f32" => apply_f32_omod_clamp(src_f(w, 0, lane) * src_f(w, 1, lane), v.omod, v.clamp).to_bits(),
                "v_mul_legacy_f32" => apply_f32_omod_clamp(mul_legacy_f32(src_f(w, 0, lane), src_f(w, 1, lane)), v.omod, v.clamp).to_bits(),
                "v_fma_f32" | "v_fmaak_f32" => apply_f32_omod_clamp(src_f(w, 0, lane).mul_add(src_f(w, 1, lane), src_f(w, 2, lane)), v.omod, v.clamp).to_bits(),
                "v_fmac_f32" => {
                    let old = f32::from_bits(inst.read(Reg::V(dreg)).map_or(0, |ov| w.vvals[ov.0 as usize][lane]));
                    apply_f32_omod_clamp(src_f(w, 0, lane).mul_add(src_f(w, 1, lane), old), v.omod, v.clamp).to_bits()
                }
                "v_min_f32" => apply_f32_omod_clamp(src_f(w, 0, lane).min(src_f(w, 1, lane)), v.omod, v.clamp).to_bits(),
                "v_max_f32" => apply_f32_omod_clamp(src_f(w, 0, lane).max(src_f(w, 1, lane)), v.omod, v.clamp).to_bits(),
                "v_max3_f32" => apply_f32_omod_clamp(src_f(w, 0, lane).max(src_f(w, 1, lane)).max(src_f(w, 2, lane)), v.omod, v.clamp).to_bits(),
                "v_rcp_f32" | "v_rcp_iflag_f32" => apply_f32_omod_clamp(rcp_f32(src_f(w, 0, lane)), v.omod, v.clamp).to_bits(),
                "v_sqrt_f32" => apply_f32_omod_clamp(src_f(w, 0, lane).sqrt(), v.omod, v.clamp).to_bits(),
                "v_rsq_f32" => apply_f32_omod_clamp(1.0f32 / src_f(w, 0, lane).sqrt(), v.omod, v.clamp).to_bits(),
                "v_cvt_f32_u32" => apply_f32_omod_clamp(src_u(w, 0, lane) as f32, v.omod, v.clamp).to_bits(),
                "v_cvt_f32_i32" => apply_f32_omod_clamp(src_u(w, 0, lane) as i32 as f32, v.omod, v.clamp).to_bits(),
                "v_cvt_u32_f32" => {
                    let f = src_f(w, 0, lane);
                    if f.is_nan() || f <= 0.0 { 0 } else if f >= u32::MAX as f32 { u32::MAX } else { f as u32 }
                }
                "v_cvt_i32_f32" => {
                    let f = src_f(w, 0, lane);
                    if f.is_nan() { 0 } else if f <= i32::MIN as f32 { i32::MIN as u32 } else if f >= i32::MAX as f32 { i32::MAX as u32 } else { (f as i32) as u32 }
                }
                "v_cvt_f32_f16" => apply_f32_omod_clamp(src_f16(w, 0, lane), v.omod, v.clamp).to_bits(),
                "v_cvt_f32_ubyte3" => apply_f32_omod_clamp(((src_u(w, 0, lane) >> 24) & 0xFF) as f32, v.omod, v.clamp).to_bits(),
                "v_add_f16" | "v_sub_f16" | "v_rcp_f16" => {
                    let r = match name {
                        "v_add_f16" => f32_to_f16(apply_f32_omod_clamp(src_f16(w, 0, lane) + src_f16(w, 1, lane), v.omod, v.clamp)),
                        "v_sub_f16" => f32_to_f16(apply_f32_omod_clamp(src_f16(w, 0, lane) - src_f16(w, 1, lane), v.omod, v.clamp)),
                        "v_rcp_f16" => f32_to_f16(apply_f32_omod_clamp(1.0 / src_f16(w, 0, lane), v.omod, v.clamp)),
                        _ => unreachable!(),
                    };
                    let old = inst.read(Reg::V(dreg)).map_or(0, |ov| w.vvals[ov.0 as usize][lane]);
                    if (v.opsel >> 3) & 1 != 0 {
                        (old & 0xFFFF) | ((r as u32) << 16)
                    } else {
                        (old & 0xFFFF_0000) | (r as u32)
                    }
                }
                "v_pk_add_f16" | "v_pk_mul_f16" | "v_pk_fma_f16" | "v_pk_lshlrev_b16" => {
                    let s0 = src_u(w, 0, lane);
                    let s1 = src_u(w, 1, lane);
                    let half = |raw: u32, sel: bool| -> u16 { if sel { (raw >> 16) as u16 } else { raw as u16 } };
                    let a_lo = half(s0, (v.opsel & 1) != 0);
                    let a_hi = half(s0, (v.opsel_hi & 1) != 0);
                    let b_lo = half(s1, (v.opsel & 2) != 0);
                    let b_hi = half(s1, (v.opsel_hi & 2) != 0);
                    let (r_lo, r_hi) = if name == "v_pk_lshlrev_b16" {
                        (b_lo << (a_lo & 15), b_hi << (a_hi & 15))
                    } else {
                        let fa_lo = apply_f32_mods(f16_to_f32(a_lo).to_bits(), (v.neg & 1) != 0, (v.abs & 1) != 0);
                        let fa_hi = apply_f32_mods(f16_to_f32(a_hi).to_bits(), (v.neg_hi & 1) != 0, (v.abs & 1) != 0);
                        let fb_lo = apply_f32_mods(f16_to_f32(b_lo).to_bits(), (v.neg & 2) != 0, (v.abs & 2) != 0);
                        let fb_hi = apply_f32_mods(f16_to_f32(b_hi).to_bits(), (v.neg_hi & 2) != 0, (v.abs & 2) != 0);
                        let (fl, fh) = match name {
                            "v_pk_add_f16" => (fa_lo + fb_lo, fa_hi + fb_hi),
                            "v_pk_mul_f16" => (fa_lo * fb_lo, fa_hi * fb_hi),
                            "v_pk_fma_f16" => {
                                let s2 = src_u(w, 2, lane);
                                let c_lo = half(s2, (v.opsel & 4) != 0);
                                let c_hi = half(s2, (v.opsel_hi & 4) != 0);
                                let fc_lo = apply_f32_mods(f16_to_f32(c_lo).to_bits(), (v.neg & 4) != 0, (v.abs & 4) != 0);
                                let fc_hi = apply_f32_mods(f16_to_f32(c_hi).to_bits(), (v.neg_hi & 4) != 0, (v.abs & 4) != 0);
                                (fa_lo.mul_add(fb_lo, fc_lo), fa_hi.mul_add(fb_hi, fc_hi))
                            }
                            _ => unreachable!(),
                        };
                        (f32_to_f16(apply_f32_omod_clamp(fl, 0, v.clamp)), f32_to_f16(apply_f32_omod_clamp(fh, 0, v.clamp)))
                    };
                    (r_lo as u32) | ((r_hi as u32) << 16)
                }
                other => return Err(SimError::UnsupportedOp(format!("Console VALU {other}"))),
            };
        }
        Self::write_vgpr_masked(w, inst, dreg, exec, out);
        Ok(())
    }
}

// ============================================================================
// Independent Interpreter 2: DxilSim (SM 6.6 DXIL Module on Wave32)
// ============================================================================

#[derive(Clone, Copy, Debug)]
enum DVal {
    U32(u32),
    I1(bool),
    F64(f64),
    /// Heap or binding handle: `(is_cbuf, slot_or_reg, kind, stride)`.
    Handle(bool, u32, u32, u32),
    /// LDS dword pointer.
    LdsPtr(u32),
    /// Four-element aggregate (`CBufRet`, `ResRet`, `fouri32`, `SplitDouble`, `CmpXchg`).
    Agg4([u32; 4]),
}

impl DVal {
    fn as_u32(self) -> u32 {
        match self {
            DVal::U32(x) => x,
            DVal::I1(b) => u32::from(b),
            DVal::LdsPtr(p) => p,
            _ => 0,
        }
    }
    fn as_f32(self) -> f32 {
        f32::from_bits(self.as_u32())
    }
    fn as_bool(self) -> bool {
        match self {
            DVal::I1(b) => b,
            DVal::U32(x) => x != 0,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DWaveState {
    Running,
    AtBarrier(usize, usize),
    Retired,
}

#[derive(Clone, Copy)]
struct SimtFrame {
    reconv_blk: usize,
    reconv_mask: u32,
    pending_blk: Option<(usize, usize, u32)>, // (target_blk, prev_blk, mask)
}

struct DWave {
    wave_idx: usize,
    full_mask: u32,
    active_mask: u32,
    blk: usize,
    pc: usize,
    state: DWaveState,
    steps: usize,
    lane_tid: [[u32; 3]; 32],
    lane_flat: [u32; 32],
    vals: Vec<[DVal; 32]>,
    simt_stack: Vec<SimtFrame>,
}

struct DxilSim;

impl DxilSim {
    fn compute_ipdom(m: &Module) -> Vec<Option<usize>> {
        let blks = m.blocks_slice();
        let n = blks.len();
        let exit_node = n;
        let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (b, blk) in blks.iter().enumerate() {
            match blk.term {
                Some(Term::Br(t)) => succs[b].push(t),
                Some(Term::CondBr(_, t, f)) => {
                    succs[b].push(t);
                    if f != t { succs[b].push(f); }
                }
                Some(Term::Ret) | None => succs[b].push(exit_node),
            }
        }
        // Standard iterative post-dominator computation from `exit_node`.
        let mut pdom: Vec<Option<usize>> = vec![None; n + 1];
        pdom[exit_node] = Some(exit_node);
        // Reverse BFS from exit_node for reachable-to-exit nodes
        let mut preds_rev: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (u, ss) in succs.iter().enumerate() {
            for &v in ss {
                preds_rev[v].push(u);
            }
        }
        let mut order = Vec::new();
        let mut vis = vec![false; n + 1];
        fn dfs(u: usize, g: &[Vec<usize>], vis: &mut [bool], post: &mut Vec<usize>) {
            vis[u] = true;
            for &v in &g[u] {
                if !vis[v] { dfs(v, g, vis, post); }
            }
            post.push(u);
        }
        dfs(exit_node, &preds_rev, &mut vis, &mut order);
        order.reverse();
        let mut rpo_idx = vec![usize::MAX; n + 1];
        for (i, &u) in order.iter().enumerate() {
            rpo_idx[u] = i;
        }
        let intersect = |mut a: usize, mut b: usize, pdom: &[Option<usize>]| -> usize {
            while a != b {
                while rpo_idx[a] > rpo_idx[b] {
                    a = pdom[a].unwrap();
                }
                while rpo_idx[b] > rpo_idx[a] {
                    b = pdom[b].unwrap();
                }
            }
            a
        };
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order {
                if b == exit_node { continue; }
                let mut new_pd: Option<usize> = None;
                for &s in &succs[b] {
                    if pdom[s].is_some() {
                        new_pd = Some(match new_pd {
                            None => s,
                            Some(cur) => intersect(cur, s, &pdom),
                        });
                    }
                }
                if new_pd != pdom[b] {
                    pdom[b] = new_pd;
                    changed = true;
                }
            }
        }
        (0..n).map(|b| pdom[b].filter(|&x| x < n)).collect()
    }

    fn eval_const(m: &Module, c_idx: u32) -> DVal {
        let (ty, ref c) = m.consts_slice()[c_idx as usize];
        match c {
            Const::Int(x) => {
                if matches!(m.type_def(ty), TypeDef::Int(1)) {
                    DVal::I1(*x != 0)
                } else {
                    DVal::U32(*x as u32)
                }
            }
            Const::Float(bits) => DVal::U32(*bits),
            Const::Undef => DVal::U32(0),
            Const::Aggregate(ids) => {
                let mut a = [0u32; 4];
                for (k, &cid) in ids.iter().take(4).enumerate() {
                    a[k] = Self::eval_const(m, cid).as_u32();
                }
                DVal::Agg4(a)
            }
        }
    }

    fn eval_val(m: &Module, w: &DWave, v: V, lane: usize) -> DVal {
        match v {
            V::Inst(id) => w.vals[id as usize][lane],
            V::Const(c) => Self::eval_const(m, c),
            V::Global(_) => DVal::LdsPtr(0),
            V::Func(f) => DVal::U32(f),
        }
    }

    fn run(
        cap: &CapturedShader,
        user_data: &[u32],
        mem: &mut SimMemory,
        schedule: Schedule,
    ) -> Result<(), SimError> {
        let m = &cap.m;
        let [nx, ny, nz] = cap.threads;
        let group = (nx * ny * nz) as usize;
        let wave_w = 32usize;
        let num_waves = group.div_ceil(wave_w).max(1);
        let ipdom = Self::compute_ipdom(m);

        let n_insts = m.insts_slice().len();
        let mut waves = Vec::with_capacity(num_waves);
        for wi in 0..num_waves {
            let active_in_wave = (group - wi * wave_w).min(wave_w);
            let full_mask: u32 = if active_in_wave >= 32 {
                u32::MAX
            } else {
                (1u32 << active_in_wave) - 1
            };
            let mut lane_tid = [[0u32; 3]; 32];
            let mut lane_flat = [0u32; 32];
            for lane in 0..active_in_wave {
                let flat = (wi * wave_w + lane) as u32;
                let tx = flat % nx;
                let ty = (flat / nx) % ny;
                let tz = flat / (nx * ny);
                lane_tid[lane] = [tx, ty, tz];
                lane_flat[lane] = flat;
            }
            waves.push(DWave {
                wave_idx: wi,
                full_mask,
                active_mask: full_mask,
                blk: 0,
                pc: 0,
                state: DWaveState::Running,
                steps: 0,
                lane_tid,
                lane_flat,
                vals: vec![[DVal::U32(0); 32]; n_insts],
                simt_stack: Vec::new(),
            });
        }

        let mut rng = match schedule {
            Schedule::PseudoRandom(s) => Rng::new(s),
            _ => Rng::new(1),
        };

        loop {
            let runnable: Vec<usize> = waves
                .iter()
                .enumerate()
                .filter_map(|(i, w)| (w.state == DWaveState::Running).then_some(i))
                .collect();
            if runnable.is_empty() {
                let waiting: Vec<(usize, usize, usize)> = waves
                    .iter()
                    .enumerate()
                    .filter_map(|(i, w)| match w.state {
                        DWaveState::AtBarrier(b, pc) => Some((i, b, pc)),
                        _ => None,
                    })
                    .collect();
                if waiting.is_empty() {
                    return Ok(());
                }
                let retired: Vec<usize> = waves
                    .iter()
                    .enumerate()
                    .filter_map(|(i, w)| (w.state == DWaveState::Retired).then_some(i))
                    .collect();
                let first_site = (waiting[0].1, waiting[0].2);
                let all_arrived = waiting.len() == num_waves
                    && waiting.iter().all(|&(_, b, pc)| (b, pc) == first_site);
                if !all_arrived {
                    return Err(SimError::BarrierDeadlock {
                        waiting_waves: waiting.iter().map(|x| x.0).collect(),
                        retired_waves: retired,
                        barrier_sites: waiting.iter().map(|x| (x.1, x.2)).collect(),
                        detail: format!(
                            "GroupSync barrier deadlock: {}/{} waves arrived (retired={:?}, sites={:?})",
                            waiting.len(),
                            num_waves,
                            waves.iter().enumerate().filter_map(|(i, w)| (w.state == DWaveState::Retired).then_some(i)).collect::<Vec<_>>(),
                            waiting.iter().map(|x| (x.1, x.2)).collect::<Vec<_>>()
                        ),
                    });
                }
                for (wi, _, _) in waiting {
                    waves[wi].state = DWaveState::Running;
                    waves[wi].pc += 1;
                }
                continue;
            }
            let wi = match schedule {
                Schedule::Wave0First => runnable[0],
                Schedule::WaveLastFirst => *runnable.last().unwrap(),
                Schedule::PseudoRandom(_) => runnable[rng.range(runnable.len())],
            };
            Self::step_wave(m, &ipdom, &mut waves[wi], user_data, mem)?;
        }
    }

    fn apply_phis(m: &Module, w: &mut DWave, target: usize, from_blk: usize, mask: u32) {
        let blk = &m.blocks_slice()[target];
        let mut updates: Vec<(usize, [DVal; 32])> = Vec::with_capacity(blk.phis.len());
        for &pid in &blk.phis {
            let Op::Phi(ref inc) = m.insts_slice()[pid as usize].op else {
                continue;
            };
            if let Some(&(v, _)) = inc.iter().find(|&&(_, pb)| pb == from_blk) {
                let mut cur = w.vals[pid as usize];
                for lane in 0..32 {
                    if (mask >> lane) & 1 != 0 {
                        cur[lane] = Self::eval_val(m, w, v, lane);
                    }
                }
                updates.push((pid as usize, cur));
            }
        }
        for (pid, arr) in updates {
            w.vals[pid] = arr;
        }
    }

    fn transition(m: &Module, w: &mut DWave, target: usize, from_blk: usize) {
        // Apply phis for currently active lanes arriving at `target` from `from_blk`.
        Self::apply_phis(m, w, target, from_blk, w.active_mask);
        // Check if we reached the top SIMT reconvergence target!
        while let Some(top) = w.simt_stack.last().copied() {
            if target != top.reconv_blk {
                break;
            }
            if let Some((pend_blk, pend_from, pend_mask)) = top.pending_blk {
                // Switch to the other side of the divergent branch first!
                w.simt_stack.last_mut().unwrap().pending_blk = None;
                w.active_mask = pend_mask;
                Self::apply_phis(m, w, pend_blk, pend_from, pend_mask);
                w.blk = pend_blk;
                w.pc = 0;
                return;
            } else {
                // Both sides arrived at `reconv_blk`: pop and restore full mask!
                w.simt_stack.pop();
                w.active_mask = top.reconv_mask;
            }
        }
        w.blk = target;
        w.pc = 0;
    }

    fn step_wave(
        m: &Module,
        ipdom: &[Option<usize>],
        w: &mut DWave,
        user_data: &[u32],
        mem: &mut SimMemory,
    ) -> Result<(), SimError> {
        w.steps += 1;
        if w.steps > MAX_WAVE_STEPS {
            return Err(SimError::SpinHang {
                wave: w.wave_idx,
                block: w.blk,
                steps: w.steps,
            });
        }
        let blk = &m.blocks_slice()[w.blk];
        if w.pc >= blk.body.len() {
            let from = w.blk;
            match blk.term {
                Some(Term::Br(t)) => Self::transition(m, w, t, from),
                Some(Term::CondBr(cond, t, f)) => {
                    let mut t_mask = 0u32;
                    let mut f_mask = 0u32;
                    for lane in 0..32 {
                        if (w.active_mask >> lane) & 1 == 0 { continue; }
                        if Self::eval_val(m, w, cond, lane).as_bool() {
                            t_mask |= 1u32 << lane;
                        } else {
                            f_mask |= 1u32 << lane;
                        }
                    }
                    if f_mask == 0 {
                        Self::transition(m, w, t, from);
                    } else if t_mask == 0 {
                        Self::transition(m, w, f, from);
                    } else {
                        // Divergent intra-wave branch: push reconvergence frame!
                        let reconv = ipdom[from].unwrap_or(usize::MAX);
                        if reconv == usize::MAX {
                            // Divergent branch where one side returns and the other doesn't:
                            // Execute `t` to completion (or Ret), then `f`!
                            w.simt_stack.push(SimtFrame {
                                reconv_blk: usize::MAX,
                                reconv_mask: w.active_mask,
                                pending_blk: Some((f, from, f_mask)),
                            });
                            w.active_mask = t_mask;
                            Self::apply_phis(m, w, t, from, t_mask);
                            w.blk = t;
                            w.pc = 0;
                        } else if t == reconv {
                            Self::apply_phis(m, w, reconv, from, t_mask);
                            w.simt_stack.push(SimtFrame {
                                reconv_blk: reconv,
                                reconv_mask: w.active_mask,
                                pending_blk: None,
                            });
                            w.active_mask = f_mask;
                            Self::apply_phis(m, w, f, from, f_mask);
                            w.blk = f;
                            w.pc = 0;
                        } else if f == reconv {
                            Self::apply_phis(m, w, reconv, from, f_mask);
                            w.simt_stack.push(SimtFrame {
                                reconv_blk: reconv,
                                reconv_mask: w.active_mask,
                                pending_blk: None,
                            });
                            w.active_mask = t_mask;
                            Self::apply_phis(m, w, t, from, t_mask);
                            w.blk = t;
                            w.pc = 0;
                        } else {
                            w.simt_stack.push(SimtFrame {
                                reconv_blk: reconv,
                                reconv_mask: w.active_mask,
                                pending_blk: Some((f, from, f_mask)),
                            });
                            w.active_mask = t_mask;
                            Self::apply_phis(m, w, t, from, t_mask);
                            w.blk = t;
                            w.pc = 0;
                        }
                    }
                }
                Some(Term::Ret) | None => {
                    // If another divergent half is still pending on SIMT stack, run it before retiring.
                    while let Some(top) = w.simt_stack.pop() {
                        if let Some((pend_blk, pend_from, pend_mask)) = top.pending_blk {
                            w.active_mask = pend_mask;
                            Self::apply_phis(m, w, pend_blk, pend_from, pend_mask);
                            w.blk = pend_blk;
                            w.pc = 0;
                            return Ok(());
                        }
                    }
                    w.state = DWaveState::Retired;
                }
            }
            return Ok(());
        }

        let iid = blk.body[w.pc] as usize;
        let inst = &m.insts_slice()[iid];
        let ty = m.type_def(inst.ty);
        let is_float_ty = matches!(ty, TypeDef::Float);
        let is_double_ty = matches!(ty, TypeDef::Double);
        let is_i1_ty = matches!(ty, TypeDef::Int(1));
        let mask = w.active_mask;
        let mut res = w.vals[iid];

        match &inst.op {
            Op::Bin(op, a, b) | Op::BinStrict(op, a, b) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let va = Self::eval_val(m, w, *a, lane);
                    let vb = Self::eval_val(m, w, *b, lane);
                    res[lane] = if is_double_ty {
                        let (DVal::F64(fa), DVal::F64(fb)) = (va, vb) else { unreachable!() };
                        DVal::F64(match op {
                            Bin::Add => fa + fb,
                            Bin::Sub => fa - fb,
                            Bin::Mul => fa * fb,
                            Bin::SDiv => fa / fb,
                            _ => fa,
                        })
                    } else if is_float_ty {
                        let (fa, fb) = (va.as_f32(), vb.as_f32());
                        DVal::U32(match op {
                            Bin::Add => fa + fb,
                            Bin::Sub => fa - fb,
                            Bin::Mul => fa * fb,
                            Bin::SDiv => fa / fb,
                            _ => fa,
                        }.to_bits())
                    } else if is_i1_ty {
                        let (ba, bb) = (va.as_bool(), vb.as_bool());
                        DVal::I1(match op {
                            Bin::And => ba & bb,
                            Bin::Or => ba | bb,
                            Bin::Xor => ba ^ bb,
                            _ => ba,
                        })
                    } else {
                        let (ua, ub) = (va.as_u32(), vb.as_u32());
                        DVal::U32(match op {
                            Bin::Add => ua.wrapping_add(ub),
                            Bin::Sub => ua.wrapping_sub(ub),
                            Bin::Mul => ua.wrapping_mul(ub),
                            Bin::UDiv => if ub == 0 { u32::MAX } else { ua / ub },
                            Bin::SDiv => if ub == 0 { u32::MAX } else { (ua as i32).wrapping_div(ub as i32) as u32 },
                            Bin::URem => if ub == 0 { ua } else { ua % ub },
                            Bin::Shl => ua << (ub & 31),
                            Bin::LShr => ua >> (ub & 31),
                            Bin::AShr => ((ua as i32) >> (ub & 31)) as u32,
                            Bin::And => ua & ub,
                            Bin::Or => ua | ub,
                            Bin::Xor => ua ^ ub,
                        })
                    };
                }
            }
            Op::FDivArcp(a, b) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let fa = Self::eval_val(m, w, *a, lane).as_f32();
                    let fb = Self::eval_val(m, w, *b, lane).as_f32();
                    res[lane] = DVal::U32((fa / fb).to_bits());
                }
            }
            Op::Cast(op, a) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let va = Self::eval_val(m, w, *a, lane);
                    res[lane] = match op {
                        Cast::Bitcast => DVal::U32(va.as_u32()),
                        Cast::ZExt => DVal::U32(va.as_u32()),
                        Cast::SExt => match va {
                            DVal::I1(b) => DVal::U32(if b { u32::MAX } else { 0 }),
                            DVal::U32(x) => DVal::U32(x),
                            _ => DVal::U32(0),
                        },
                        Cast::Trunc => if is_i1_ty { DVal::I1((va.as_u32() & 1) != 0) } else { DVal::U32(va.as_u32()) },
                        Cast::UiToFp => DVal::U32((va.as_u32() as f32).to_bits()),
                        Cast::SiToFp => DVal::U32((va.as_u32() as i32 as f32).to_bits()),
                        Cast::FpToUi => {
                            let f = va.as_f32();
                            DVal::U32(if f.is_nan() || f <= 0.0 { 0 } else if f >= u32::MAX as f32 { u32::MAX } else { f as u32 })
                        }
                        Cast::FpToSi => {
                            let f = va.as_f32();
                            DVal::U32(if f.is_nan() { 0 } else if f <= i32::MIN as f32 { i32::MIN as u32 } else if f >= i32::MAX as f32 { i32::MAX as u32 } else { (f as i32) as u32 })
                        }
                    };
                }
            }
            Op::Cmp(p, a, b) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let va = Self::eval_val(m, w, *a, lane);
                    let vb = Self::eval_val(m, w, *b, lane);
                    let c = if *p < 32 {
                        let (fa, fb) = (va.as_f32(), vb.as_f32());
                        match *p {
                            pred::FALSE => false,
                            pred::OEQ => fa == fb,
                            pred::OGT => fa > fb,
                            pred::OGE => fa >= fb,
                            pred::OLT => fa < fb,
                            pred::OLE => fa <= fb,
                            pred::ONE => fa < fb || fa > fb,
                            pred::ORD => !fa.is_nan() && !fb.is_nan(),
                            pred::UNO => fa.is_nan() || fb.is_nan(),
                            pred::UEQ => fa.is_nan() || fb.is_nan() || fa == fb,
                            pred::UGT => !(fa <= fb),
                            pred::UGE => !(fa < fb),
                            pred::ULT => !(fa >= fb),
                            pred::ULE => !(fa > fb),
                            pred::UNE => !(fa == fb),
                            pred::TRUE => true,
                            _ => false,
                        }
                    } else {
                        let (ua, ub) = (va.as_u32(), vb.as_u32());
                        match *p {
                            pred::EQ => ua == ub,
                            pred::NE => ua != ub,
                            pred::IUGT => ua > ub,
                            pred::IUGE => ua >= ub,
                            pred::IULT => ua < ub,
                            pred::IULE => ua <= ub,
                            pred::SGT => (ua as i32) > (ub as i32),
                            pred::SGE => (ua as i32) >= (ub as i32),
                            pred::SLT => (ua as i32) < (ub as i32),
                            pred::SLE => (ua as i32) <= (ub as i32),
                            _ => false,
                        }
                    };
                    res[lane] = DVal::I1(c);
                }
            }
            Op::Select(c, t, f) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let cond = Self::eval_val(m, w, *c, lane).as_bool();
                    res[lane] = Self::eval_val(m, w, if cond { *t } else { *f }, lane);
                }
            }
            Op::Extract(a, idx) => {
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let va = Self::eval_val(m, w, *a, lane);
                    res[lane] = match va {
                        DVal::Agg4(arr) => {
                            let val = arr[*idx as usize];
                            if is_i1_ty { DVal::I1(val != 0) } else { DVal::U32(val) }
                        }
                        _ => DVal::U32(0),
                    };
                }
            }
            Op::Gep(_, _, idxs) => {
                let last_idx = *idxs.last().unwrap();
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    res[lane] = DVal::LdsPtr(Self::eval_val(m, w, last_idx, lane).as_u32());
                }
            }
            Op::Load(ptr) => {
                let lim = mem.lds.len();
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let idx = Self::eval_val(m, w, *ptr, lane).as_u32();
                    if (idx as usize) >= lim {
                        return Err(SimError::LdsOutOfBounds {
                            wave: w.wave_idx,
                            lane,
                            idx,
                            limit: lim,
                            block: w.blk,
                            inst: w.pc,
                        });
                    }
                    res[lane] = DVal::U32(mem.lds[idx as usize]);
                }
            }
            Op::Store(ptr, val) => {
                let lim = mem.lds.len();
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let idx = Self::eval_val(m, w, *ptr, lane).as_u32();
                    if (idx as usize) >= lim {
                        return Err(SimError::LdsOutOfBounds {
                            wave: w.wave_idx,
                            lane,
                            idx,
                            limit: lim,
                            block: w.blk,
                            inst: w.pc,
                        });
                    }
                    mem.lds[idx as usize] = Self::eval_val(m, w, *val, lane).as_u32();
                }
            }
            Op::AtomicRmw(rmw, ptr, val) => {
                let lim = mem.lds.len();
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let idx = Self::eval_val(m, w, *ptr, lane).as_u32();
                    if (idx as usize) >= lim {
                        return Err(SimError::LdsOutOfBounds {
                            wave: w.wave_idx,
                            lane,
                            idx,
                            limit: lim,
                            block: w.blk,
                            inst: w.pc,
                        });
                    }
                    let old = mem.lds[idx as usize];
                    let v = Self::eval_val(m, w, *val, lane).as_u32();
                    mem.lds[idx as usize] = match rmw {
                        Rmw::Xchg => v,
                        Rmw::Add => old.wrapping_add(v),
                        Rmw::Sub => old.wrapping_sub(v),
                        Rmw::And => old & v,
                        Rmw::Or => old | v,
                        Rmw::Xor => old ^ v,
                        Rmw::Max => (old as i32).max(v as i32) as u32,
                        Rmw::Min => (old as i32).min(v as i32) as u32,
                        Rmw::UMax => old.max(v),
                        Rmw::UMin => old.min(v),
                    };
                    res[lane] = DVal::U32(old);
                }
            }
            Op::CmpXchg(ptr, expected, new_v) => {
                let lim = mem.lds.len();
                for lane in 0..32 {
                    if (mask >> lane) & 1 == 0 { continue; }
                    let idx = Self::eval_val(m, w, *ptr, lane).as_u32();
                    if (idx as usize) >= lim {
                        return Err(SimError::LdsOutOfBounds {
                            wave: w.wave_idx,
                            lane,
                            idx,
                            limit: lim,
                            block: w.blk,
                            inst: w.pc,
                        });
                    }
                    let old = mem.lds[idx as usize];
                    let exp = Self::eval_val(m, w, *expected, lane).as_u32();
                    let nv = Self::eval_val(m, w, *new_v, lane).as_u32();
                    let ok = old == exp;
                    if ok {
                        mem.lds[idx as usize] = nv;
                    }
                    res[lane] = DVal::Agg4([old, u32::from(ok), 0, 0]);
                }
            }
            Op::Call(fid, args) => {
                let fname = m.funcs_slice()[*fid as usize].name.as_str();
                match fname {
                    "dx.op.barrier" => {
                        let mode = Self::eval_val(m, w, args[1], 0).as_u32();
                        if (mode & 1) != 0 {
                            // GroupSync barrier! Must be reached with full wave active!
                            if w.active_mask != w.full_mask {
                                return Err(SimError::BarrierDeadlock {
                                    waiting_waves: vec![w.wave_idx],
                                    retired_waves: vec![],
                                    barrier_sites: vec![(w.blk, w.pc)],
                                    detail: format!(
                                        "Intra-wave divergent GroupSync barrier at bb{}:pc{} (active=0x{:08x} != full=0x{:08x})",
                                        w.blk, w.pc, w.active_mask, w.full_mask
                                    ),
                                });
                            }
                            w.state = DWaveState::AtBarrier(w.blk, w.pc);
                            return Ok(());
                        }
                        // Memory-fence-only barrier (mode == 8): no sync stall!
                    }
                    "dx.op.waveGetLaneIndex" => {
                        for lane in 0..32 { res[lane] = DVal::U32(lane as u32); }
                    }
                    "dx.op.waveGetLaneCount" => {
                        for lane in 0..32 { res[lane] = DVal::U32(32); }
                    }
                    "dx.op.flattenedThreadIdInGroup.i32" => {
                        for lane in 0..32 { res[lane] = DVal::U32(w.lane_flat[lane]); }
                    }
                    "dx.op.threadIdInGroup.i32" => {
                        let comp = Self::eval_val(m, w, args[1], 0).as_u32() as usize;
                        for lane in 0..32 { res[lane] = DVal::U32(w.lane_tid[lane][comp.min(2)]); }
                    }
                    "dx.op.groupId.i32" => {
                        let comp = Self::eval_val(m, w, args[1], 0).as_u32() as usize;
                        for lane in 0..32 { res[lane] = DVal::U32(mem.group_id[comp.min(2)]); }
                    }
                    "dx.op.waveActiveBallot" => {
                        let mut bits = 0u32;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 != 0 && Self::eval_val(m, w, args[1], lane).as_bool() {
                                bits |= 1u32 << lane;
                            }
                        }
                        for lane in 0..32 { res[lane] = DVal::Agg4([bits, 0, 0, 0]); }
                    }
                    "dx.op.waveReadLaneFirst.i32" | "dx.op.waveReadLaneFirst.f32" => {
                        let first = if mask != 0 { mask.trailing_zeros() as usize } else { 0 };
                        let val = Self::eval_val(m, w, args[1], first);
                        for lane in 0..32 { res[lane] = val; }
                    }
                    "dx.op.waveReadLaneAt.i32" | "dx.op.waveReadLaneAt.f32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let idx = (Self::eval_val(m, w, args[2], lane).as_u32() as usize) & 31;
                            res[lane] = Self::eval_val(m, w, args[1], idx);
                        }
                    }
                    "dx.op.waveActiveBit.i32" => {
                        let op = Self::eval_val(m, w, args[2], 0).as_u32();
                        let mut acc = match op { 0 => u32::MAX, _ => 0 };
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let v = Self::eval_val(m, w, args[1], lane).as_u32();
                            acc = match op { 0 => acc & v, 1 => acc | v, 2 => acc ^ v, _ => acc };
                        }
                        for lane in 0..32 { res[lane] = DVal::U32(acc); }
                    }
                    "dx.op.waveActiveOp.i32" => {
                        let op = Self::eval_val(m, w, args[2], 0).as_u32();
                        let sop = Self::eval_val(m, w, args[3], 0).as_u32();
                        let mut acc = 0u32;
                        let mut first = true;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let v = Self::eval_val(m, w, args[1], lane).as_u32();
                            if first { acc = v; first = false; }
                            else {
                                acc = match (op, sop) {
                                    (0, _) => acc.wrapping_add(v),
                                    (1, _) => acc.wrapping_mul(v),
                                    (2, 0) => (acc as i32).min(v as i32) as u32,
                                    (2, _) => acc.min(v),
                                    (3, 0) => (acc as i32).max(v as i32) as u32,
                                    (3, _) => acc.max(v),
                                    _ => acc,
                                };
                            }
                        }
                        for lane in 0..32 { res[lane] = DVal::U32(acc); }
                    }
                    "dx.op.waveActiveOp.f32" => {
                        let op = Self::eval_val(m, w, args[2], 0).as_u32();
                        let mut acc = 0.0f32;
                        let mut first = true;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let v = Self::eval_val(m, w, args[1], lane).as_f32();
                            if first { acc = v; first = false; }
                            else {
                                acc = match op {
                                    0 => acc + v,
                                    1 => acc * v,
                                    2 => acc.min(v),
                                    3 => acc.max(v),
                                    _ => acc,
                                };
                            }
                        }
                        for lane in 0..32 { res[lane] = DVal::U32(acc.to_bits()); }
                    }
                    "dx.op.wavePrefixOp.i32" => {
                        let op = Self::eval_val(m, w, args[2], 0).as_u32();
                        let mut acc = if op == 1 { 1u32 } else { 0u32 };
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            res[lane] = DVal::U32(acc);
                            let v = Self::eval_val(m, w, args[1], lane).as_u32();
                            acc = if op == 1 { acc.wrapping_mul(v) } else { acc.wrapping_add(v) };
                        }
                    }
                    "dx.op.wavePrefixOp.f32" => {
                        let op = Self::eval_val(m, w, args[2], 0).as_u32();
                        let mut acc = if op == 1 { 1.0f32 } else { 0.0f32 };
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            res[lane] = DVal::U32(acc.to_bits());
                            let v = Self::eval_val(m, w, args[1], lane).as_f32();
                            acc = if op == 1 { acc * v } else { acc + v };
                        }
                    }
                    "dx.op.waveAllTrue" | "dx.op.waveActiveAllTrue" | "dx.op.waveAnyTrue" | "dx.op.waveActiveAnyTrue" => {
                        let all = fname.contains("AllTrue");
                        let mut acc = all;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let b = Self::eval_val(m, w, args[1], lane).as_bool();
                            acc = if all { acc && b } else { acc || b };
                        }
                        for lane in 0..32 { res[lane] = DVal::I1(acc); }
                    }
                    "dx.op.createHandleFromBinding" => {
                        // `args[1]` is ResBind `{lower, upper, space, kind}`
                        let bind = Self::eval_val(m, w, args[1], 0);
                        let reg = Self::eval_val(m, w, args[2], 0).as_u32();
                        let is_cbuf = matches!(bind, DVal::Agg4(a) if a[3] == 2);
                        for lane in 0..32 { res[lane] = DVal::Handle(is_cbuf, reg, 0, 0); }
                    }
                    "dx.op.createHandleFromHeap" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let idx = Self::eval_val(m, w, args[1], lane).as_u32();
                            res[lane] = DVal::Handle(false, idx, 0, 0);
                        }
                    }
                    "dx.op.annotateHandle" => {
                        let props = match Self::eval_val(m, w, args[2], 0) {
                            DVal::Agg4(a) => (a[0] & 0xFF, a[1]),
                            _ => (0, 0),
                        };
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            if let DVal::Handle(is_cb, slot, _, _) = Self::eval_val(m, w, args[1], lane) {
                                let stride = if props.0 == 12 { props.1 } else { 0 };
                                res[lane] = DVal::Handle(is_cb, slot, props.0, stride);
                            }
                        }
                    }
                    "dx.op.cbufferLoadLegacy.i32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let reg_idx = Self::eval_val(m, w, args[2], lane).as_u32() as usize;
                            let mut a = [0u32; 4];
                            for c in 0..4 {
                                a[c] = user_data.get(reg_idx * 4 + c).copied().unwrap_or(0);
                            }
                            res[lane] = DVal::Agg4(a);
                        }
                    }
                    "dx.op.rawBufferLoad.f32" | "dx.op.rawBufferLoad.i32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, kind, stride) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let idx_or_off = Self::eval_val(m, w, args[2], lane).as_u32();
                            let elem_off = Self::eval_val(m, w, args[3], lane).as_u32();
                            let byte_off = if kind == 12 && stride > 0 {
                                idx_or_off.wrapping_mul(stride).wrapping_add(elem_off)
                            } else {
                                idx_or_off
                            };
                            let dw0 = (byte_off / 4) as usize;
                            res[lane] = DVal::Agg4([
                                mem.buf_read_dw(slot, dw0),
                                mem.buf_read_dw(slot, dw0 + 1),
                                mem.buf_read_dw(slot, dw0 + 2),
                                mem.buf_read_dw(slot, dw0 + 3),
                            ]);
                        }
                    }
                    "dx.op.rawBufferStore.i32" | "dx.op.rawBufferStore.f32" => {
                        let wmask_c = Self::eval_val(m, w, args[8], 0).as_u32() as u8;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, kind, stride) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let idx_or_off = Self::eval_val(m, w, args[2], lane).as_u32();
                            let elem_off = Self::eval_val(m, w, args[3], lane).as_u32();
                            let byte_off = if kind == 12 && stride > 0 {
                                idx_or_off.wrapping_mul(stride).wrapping_add(elem_off)
                            } else {
                                idx_or_off
                            };
                            let dw0 = (byte_off / 4) as usize;
                            for c in 0..4 {
                                if (wmask_c >> c) & 1 != 0 {
                                    let val = Self::eval_val(m, w, args[4 + c], lane).as_u32();
                                    mem.buf_write_dw(slot, dw0 + c, val);
                                }
                            }
                        }
                    }
                    "dx.op.bufferLoad.f32" | "dx.op.bufferLoad.i32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, _, _) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let coord = Self::eval_val(m, w, args[2], lane).as_u32() as usize;
                            let base_dw = coord * 4;
                            res[lane] = DVal::Agg4([
                                mem.buf_read_dw(slot, base_dw),
                                mem.buf_read_dw(slot, base_dw + 1),
                                mem.buf_read_dw(slot, base_dw + 2),
                                mem.buf_read_dw(slot, base_dw + 3),
                            ]);
                        }
                    }
                    "dx.op.bufferStore.f32" | "dx.op.bufferStore.i32" => {
                        let wmask_c = Self::eval_val(m, w, args[8], 0).as_u32() as u8;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, _, _) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let coord = Self::eval_val(m, w, args[2], lane).as_u32() as usize;
                            let base_dw = coord * 4;
                            for c in 0..4 {
                                if (wmask_c >> c) & 1 != 0 {
                                    mem.buf_write_dw(slot, base_dw + c, Self::eval_val(m, w, args[4 + c], lane).as_u32());
                                }
                            }
                        }
                    }
                    "dx.op.atomicBinOp.i32" => {
                        let aop = Self::eval_val(m, w, args[2], 0).as_u32();
                        let op_name = match aop {
                            0 => "add",
                            1 => "and",
                            2 => "or",
                            3 => "xor",
                            4 => "smin",
                            5 => "smax",
                            6 => "umin",
                            7 => "umax",
                            8 => "xchg",
                            _ => "add",
                        };
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, kind, stride) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let c0 = Self::eval_val(m, w, args[3], lane).as_u32();
                            let c1 = Self::eval_val(m, w, args[4], lane).as_u32();
                            let byte_off = if kind == 12 && stride > 0 {
                                c0.wrapping_mul(stride).wrapping_add(c1)
                            } else {
                                c0
                            };
                            let val = Self::eval_val(m, w, args[6], lane).as_u32();
                            res[lane] = DVal::U32(mem.buf_atomic(slot, (byte_off / 4) as usize, op_name, val));
                        }
                    }
                    "dx.op.atomicCompareExchange.i32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, kind, stride) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let c0 = Self::eval_val(m, w, args[2], lane).as_u32();
                            let c1 = Self::eval_val(m, w, args[3], lane).as_u32();
                            let byte_off = if kind == 12 && stride > 0 {
                                c0.wrapping_mul(stride).wrapping_add(c1)
                            } else {
                                c0
                            };
                            let cmp_v = Self::eval_val(m, w, args[5], lane).as_u32();
                            let new_v = Self::eval_val(m, w, args[6], lane).as_u32();
                            res[lane] = DVal::U32(mem.buf_cmpxchg(slot, (byte_off / 4) as usize, cmp_v, new_v));
                        }
                    }
                    "dx.op.textureLoad.f32" | "dx.op.textureLoad.i32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, _, _) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let x = Self::eval_val(m, w, args[3], lane).as_u32() as i32;
                            let y = Self::eval_val(m, w, args[4], lane).as_u32() as i32;
                            res[lane] = DVal::Agg4(mem.tex_read(slot, x, y));
                        }
                    }
                    "dx.op.textureStore.f32" | "dx.op.textureStore.i32" => {
                        let wmask_c = Self::eval_val(m, w, args[9], 0).as_u32() as u8;
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, _, _) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let x = Self::eval_val(m, w, args[2], lane).as_u32() as i32;
                            let y = Self::eval_val(m, w, args[3], lane).as_u32() as i32;
                            let vals = [
                                Self::eval_val(m, w, args[5], lane).as_u32(),
                                Self::eval_val(m, w, args[6], lane).as_u32(),
                                Self::eval_val(m, w, args[7], lane).as_u32(),
                                Self::eval_val(m, w, args[8], lane).as_u32(),
                            ];
                            mem.tex_write(slot, x, y, vals, wmask_c);
                        }
                    }
                    "dx.op.sampleLevel.f32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::Handle(_, slot, _, _) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let u = Self::eval_val(m, w, args[3], lane).as_f32();
                            let v = Self::eval_val(m, w, args[4], lane).as_f32();
                            res[lane] = DVal::Agg4(mem.tex_sample(slot, u, v));
                        }
                    }
                    "dx.op.unaryBits.i32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let x = Self::eval_val(m, w, args[1], lane).as_u32();
                            let r = match opc {
                                31 => x.count_ones(),
                                32 => if x == 0 { u32::MAX } else { x.trailing_zeros() },
                                33 => if x == 0 { u32::MAX } else { 31 - x.leading_zeros() },
                                34 => {
                                    let s = x as i32;
                                    let t = if s < 0 { !x } else { x };
                                    if t == 0 { u32::MAX } else { 31 - t.leading_zeros() }
                                }
                                _ => x,
                            };
                            res[lane] = DVal::U32(r);
                        }
                    }
                    "dx.op.unary.i32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let x = Self::eval_val(m, w, args[1], lane).as_u32();
                            res[lane] = DVal::U32(match opc {
                                30 => x.reverse_bits(),
                                _ => x,
                            });
                        }
                    }
                    "dx.op.unary.f32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let x = Self::eval_val(m, w, args[1], lane).as_f32();
                            let r = match opc {
                                6 => x.abs(),
                                7 => if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) },
                                12 => x.cos(),
                                13 => x.sin(),
                                21 => x.exp2(),
                                22 => x.fract(),
                                23 => x.log2(),
                                24 => x.sqrt(),
                                25 => 1.0 / x.sqrt(),
                                26 => x.round_ties_even(),
                                27 => x.floor(),
                                28 => x.ceil(),
                                29 => x.trunc(),
                                _ => x,
                            };
                            res[lane] = DVal::U32(r.to_bits());
                        }
                    }
                    "dx.op.binary.f32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let a = Self::eval_val(m, w, args[1], lane).as_f32();
                            let b = Self::eval_val(m, w, args[2], lane).as_f32();
                            let r = match opc {
                                35 => a.max(b),
                                36 => a.min(b),
                                _ => a,
                            };
                            res[lane] = DVal::U32(r.to_bits());
                        }
                    }
                    "dx.op.binary.i32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let a = Self::eval_val(m, w, args[1], lane).as_u32();
                            let b = Self::eval_val(m, w, args[2], lane).as_u32();
                            let r = match opc {
                                37 => (a as i32).max(b as i32) as u32,
                                38 => (a as i32).min(b as i32) as u32,
                                39 => a.max(b),
                                40 => a.min(b),
                                _ => a,
                            };
                            res[lane] = DVal::U32(r);
                        }
                    }
                    "dx.op.tertiary.f32" => {
                        let opc = Self::eval_val(m, w, args[0], 0).as_u32();
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let a = Self::eval_val(m, w, args[1], lane).as_f32();
                            let b = Self::eval_val(m, w, args[2], lane).as_f32();
                            let c = Self::eval_val(m, w, args[3], lane).as_f32();
                            let r = match opc {
                                46 => a.mul_add(b, c),
                                _ => a,
                            };
                            res[lane] = DVal::U32(r.to_bits());
                        }
                    }
                    "dx.op.legacyF16ToF32" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let h = Self::eval_val(m, w, args[1], lane).as_u32() as u16;
                            res[lane] = DVal::U32(f16_to_f32(h).to_bits());
                        }
                    }
                    "dx.op.legacyF32ToF16" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let f = Self::eval_val(m, w, args[1], lane).as_f32();
                            res[lane] = DVal::U32(f32_to_f16(f) as u32);
                        }
                    }
                    "dx.op.makeDouble.f64" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let lo = Self::eval_val(m, w, args[1], lane).as_u32() as u64;
                            let hi = Self::eval_val(m, w, args[2], lane).as_u32() as u64;
                            res[lane] = DVal::F64(f64::from_bits(lo | (hi << 32)));
                        }
                    }
                    "dx.op.splitDouble.f64" => {
                        for lane in 0..32 {
                            if (mask >> lane) & 1 == 0 { continue; }
                            let DVal::F64(d) = Self::eval_val(m, w, args[1], lane) else { continue };
                            let b = d.to_bits();
                            res[lane] = DVal::Agg4([b as u32, (b >> 32) as u32, 0, 0]);
                        }
                    }
                    other => return Err(SimError::UnsupportedOp(format!("DXIL call {other}"))),
                }
            }
            Op::Phi(_) => {}
        }

        w.vals[iid] = res;
        w.pc += 1;
        Ok(())
    }
}

// ============================================================================
// Comparison Driver & Counterexample Reporter
// ============================================================================

fn compare_memories(
    shader_key: &str,
    shader_name: &str,
    schedule: Schedule,
    seed: u64,
    c_mem: &SimMemory,
    d_mem: &SimMemory,
    compare_lds: bool,
) -> Result<(), EquivCounterexample> {
    if compare_lds {
        let n = c_mem.lds.len().min(d_mem.lds.len());
        for i in 0..n {
            if c_mem.lds[i] != d_mem.lds[i] {
                return Err(EquivCounterexample {
                    shader_key: shader_key.into(),
                    shader_name: shader_name.into(),
                    schedule,
                    seed,
                    group_id: c_mem.group_id,
                    diff_kind: "LdsMismatch".into(),
                    slot: 0,
                    offset_dwords: i,
                    console_val: c_mem.lds[i],
                    dxil_val: d_mem.lds[i],
                    detail: format!("LDS dword[{i}] differs"),
                });
            }
        }
    }
    let all_bufs: std::collections::BTreeSet<u32> = c_mem
        .buffers
        .keys()
        .chain(d_mem.buffers.keys())
        .copied()
        .collect();
    for slot in all_bufs {
        let cb = c_mem.buffers.get(&slot);
        let db = d_mem.buffers.get(&slot);
        let len = cb.map_or(0, Vec::len).max(db.map_or(0, Vec::len));
        for i in 0..len {
            let cv = cb.and_then(|v| v.get(i)).copied().unwrap_or(0);
            let dv = db.and_then(|v| v.get(i)).copied().unwrap_or(0);
            if cv != dv {
                return Err(EquivCounterexample {
                    shader_key: shader_key.into(),
                    shader_name: shader_name.into(),
                    schedule,
                    seed,
                    group_id: c_mem.group_id,
                    diff_kind: "BufferMismatch".into(),
                    slot,
                    offset_dwords: i,
                    console_val: cv,
                    dxil_val: dv,
                    detail: format!("Buffer slot={slot} dword[{i}] differs"),
                });
            }
        }
    }
    let all_tex: std::collections::BTreeSet<u32> = c_mem
        .textures
        .keys()
        .chain(d_mem.textures.keys())
        .copied()
        .collect();
    for slot in all_tex {
        let ct = c_mem.textures.get(&slot);
        let dt = d_mem.textures.get(&slot);
        if let (Some(ct), Some(dt)) = (ct, dt) {
            for i in 0..ct.data.len().min(dt.data.len()) {
                if ct.data[i] != dt.data[i] {
                    return Err(EquivCounterexample {
                        shader_key: shader_key.into(),
                        shader_name: shader_name.into(),
                        schedule,
                        seed,
                        group_id: c_mem.group_id,
                        diff_kind: "TextureMismatch".into(),
                        slot,
                        offset_dwords: i,
                        console_val: ct.data[i],
                        dxil_val: dt.data[i],
                        detail: format!("Texture slot={slot} element[{i}] differs"),
                    });
                }
            }
        }
    }
    Ok(())
}

fn lower_dxbc_wave32(dxbc: &[u8], disable_fix: bool) -> (NativeProgram, Program, HostShader, CapturedShader) {
    let c = Container::parse(dxbc).expect("parse container");
    let dxil = c.part(FourCC::DXIL).expect("DXIL part");
    let native = crate::native_programs(dxil.data)
        .expect("native_programs")
        .into_iter()
        .find(|p| p.stage == HwStage::Cs)
        .expect("CS program");
    let p = crate::spill::build(&native).expect("spill::build");

    let prev_wave = lower::TEST_HOST_WAVE.replace(Some(32));
    let prev_dis = TEST_DISABLE_WAVE32_FIX.replace(disable_fix);
    set_view_heap_limit(997_920);
    set_loop_limit(0);
    CAPTURE_ENABLED.set(true);
    let hs = translate(dxbc).expect("translate wave32");
    let cap = CAPTURED.with(|c| c.borrow_mut().take()).expect("captured shader");
    CAPTURE_ENABLED.set(false);
    TEST_DISABLE_WAVE32_FIX.set(prev_dis);
    lower::TEST_HOST_WAVE.set(prev_wave);

    (native, p, hs, cap)
}

fn lower_native_wave32(native: &NativeProgram, disable_fix: bool) -> (Program, HostShader, CapturedShader) {
    let p = crate::spill::build(native).expect("spill::build");
    let st = crate::structure::structure(&p).expect("structure");
    let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = crate::io::raise(&p, native).expect("io");
    let empty_c = Container { digest: [0; 16], version: (1, 0), parts: Vec::new() };

    let prev_wave = lower::TEST_HOST_WAVE.replace(Some(32));
    let prev_dis = TEST_DISABLE_WAVE32_FIX.replace(disable_fix);
    set_view_heap_limit(997_920);
    set_loop_limit(0);
    CAPTURE_ENABLED.set(true);
    let hs = super::emit(&empty_c, native, &p, &st, &io, &res).expect("emit wave32");
    let cap = CAPTURED.with(|c| c.borrow_mut().take()).expect("captured shader");
    CAPTURE_ENABLED.set(false);
    TEST_DISABLE_WAVE32_FIX.set(prev_dis);
    lower::TEST_HOST_WAVE.set(prev_wave);

    (p, hs, cap)
}

fn verify_equiv_all_schedules(
    key: &str,
    name: &str,
    native: &NativeProgram,
    p: &Program,
    hs: &HostShader,
    cap: &CapturedShader,
    init_mem: &SimMemory,
    seed: u64,
    compare_lds: bool,
) -> Result<(), EquivCounterexample> {
    let ud = init_mem.build_dxil_user_data(hs);
    for sched in [
        Schedule::Wave0First,
        Schedule::WaveLastFirst,
        Schedule::PseudoRandom(seed ^ 0xA5A5_5A5A),
    ] {
        let mut c_mem = init_mem.clone();
        let mut d_mem = init_mem.clone();
        if let Err(e) = ConsoleSim::run(native, p, &mut c_mem, sched) {
            return Err(EquivCounterexample {
                shader_key: key.into(),
                shader_name: name.into(),
                schedule: sched,
                seed,
                group_id: init_mem.group_id,
                diff_kind: "ConsoleFailure".into(),
                slot: 0,
                offset_dwords: 0,
                console_val: 0,
                dxil_val: 0,
                detail: format!("{e:?}"),
            });
        }
        if let Err(e) = DxilSim::run(cap, &ud, &mut d_mem, sched) {
            return Err(EquivCounterexample {
                shader_key: key.into(),
                shader_name: name.into(),
                schedule: sched,
                seed,
                group_id: init_mem.group_id,
                diff_kind: "DxilFailure".into(),
                slot: 0,
                offset_dwords: 0,
                console_val: 0,
                dxil_val: 0,
                detail: format!("{e:?}"),
            });
        }
        compare_memories(key, name, sched, seed, &c_mem, &d_mem, compare_lds)?;
    }
    Ok(())
}

// ============================================================================
// RPF Loader (Read-Only)
// ============================================================================

fn hex16(s: &str) -> [u8; 16] {
    let mut k = [0u8; 16];
    for b in 0..16 {
        k[b] = u8::from_str_radix(&s[b * 2..b * 2 + 2], 16).unwrap();
    }
    k
}

fn inflate_raw_deflate(packed: &[u8], unpacked_size: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; unpacked_size];
    let config = zlib_rs::InflateConfig { window_bits: -15 };
    let (slice, rc) = zlib_rs::decompress_slice(&mut out, packed, config);
    (rc == zlib_rs::ReturnCode::Ok && slice.len() == unpacked_size).then_some(out)
}

fn extract_sgd5(data: &[u8], want: &FxHashSet<[u8; 16]>, out: &mut FxHashMap<[u8; 16], Vec<u8>>) {
    for at in memchr::memmem::find_iter(data, &SGD5_MARKER) {
        if at < 6 || at + 12 > data.len() {
            continue;
        }
        let n1 = u32::from_le_bytes(data[at - 4..at].try_into().unwrap()) as usize;
        let n2 = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
        let unpacked_size = u32::from_le_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
        if n1 != n2 || n1 < 12 || unpacked_size > (64 << 20) || at + n1 > data.len() {
            continue;
        }
        let Some(dxbc) = inflate_raw_deflate(&data[at + 12..at + n1], unpacked_size) else {
            continue;
        };
        if dxbc.len() >= 32 && &dxbc[0..4] == b"DXBC" {
            let key: [u8; 16] = dxbc[4..20].try_into().unwrap();
            if want.contains(&key) {
                out.insert(key, dxbc);
            }
        }
    }
}

fn load_rpf_shaders(keys: &[&str]) -> Option<FxHashMap<[u8; 16], Vec<u8>>> {
    let shaders_rpf_path = resolve_shaders_rpf_path()?;
    let want: FxHashSet<[u8; 16]> = keys.iter().map(|s| hex16(s)).collect();
    let mut raw = FxHashMap::default();
    let mut f = File::open(&shaders_rpf_path).ok()?;
    let mut sgd0 = vec![0u8; 0x1027_df13];
    f.seek(SeekFrom::Start(0x9000)).ok()?;
    f.read_exact(&mut sgd0).ok()?;
    extract_sgd5(&sgd0, &want, &mut raw);
    let mut sgd2 = vec![0u8; 0x2f_1a2b];
    f.seek(SeekFrom::Start(0x1028_7000)).ok()?;
    f.read_exact(&mut sgd2).ok()?;
    extract_sgd5(&sgd2, &want, &mut raw);
    Some(raw)
}

// ============================================================================
// Synthetic Shader Builders (Always Run Without shaders.rpf)
// ============================================================================

const S_ENDPGM: u32 = 0xBF81_0000;
const S_BARRIER: u32 = 0xBF8A_0000;

fn synth_native(body: &[u32], threads: u32, lds_dwords: u32) -> NativeProgram {
    let mut words = vec![
        0xBE85_0380, // s_mov_b32 s5, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6 | 2,
        125 << 25, // s_load_dwordx4 s[8:11], s[4:5], 0  (UAV at slot 1, table_off=0)
    ];
    words.extend_from_slice(body);
    words.push(S_ENDPGM);
    let lds_blocks = (lds_dwords * 4).div_ceil(512);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 1,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 0,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: (5 << 1) | (lds_blocks << 15),
            threads: [threads, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// Encodes `buffer_store_dword v<data>, v<addr>, s[8:11], 0 offen` (raw byte offset in v<addr>).
fn enc_buf_store_offen(vdata: u32, vaddr: u32) -> [u32; 2] {
    let w0 = (0x38u32 << 26) | (0x1Cu32 << 18) | (1u32 << 12); // offen=1, opcode=buffer_store_dword
    let w1 = (128u32 << 24) | (2u32 << 16) | (vdata << 8) | vaddr; // soffset=0 (Const 128), srsrc=s[8:11] (2)
    [w0, w1]
}

// ============================================================================
// TEST 1: Synthetic Cross-Lane Unit Tests (readlane, writelane, readfirstlane,
//         mbcnt_lo/hi, ds_bpermute, saveexec, non-64-multiple group 36)
// ============================================================================

#[test]
fn wave32_equiv_synth_cross_lane_and_non64_group() {
    // Part A: 64-lane shader testing v_readlane (cross-half: lane 45), v_writelane (lane 50),
    //         v_readfirstlane under upper-half-only EXEC (s0 = 40 -> only lanes 40..63 active),
    //         v_mbcnt_lo/hi across 64 lanes, and ds_bpermute reversing all 64 lanes!
    let mut body = vec![
        // v1 = v0 * 3 + 7 (unique value per lane 0..63)
        0x3402_0081, // v_lshlrev_b32 v1, 1, v0
        0x4A02_0100, // v_add_nc_u32 v1, v0, v1
        0x4A02_0387, // v_add_nc_u32 v1, 7, v1
        // s12 = v_readlane_b32 v1, 45  (cross-half read: lane 45 = 45*3+7 = 142)
        0xD760_000C, 0x0002_5B01, // v_readlane_b32 s12, v1, 45 (inline const 128+45=173=0xAD -> wait: use s1!)
    ];
    // Replace with s1-indexed v_readlane_b32 s12, v1, s1 (src1 = s1 = 1)
    body.truncate(3);
    body.extend_from_slice(&[
        // v_readlane_b32 s12, v1, s1 (VOP3P/VOP3 op=0x360)
        0xD760_000C, (1u32 << 9) | 257, // src0=v1 (257), src1=s1 (1)
        // v_writelane_b32 v1, s12, s2 (op=0x361: writes s12 into lane s2 of v1)
        0xD761_0001, (2u32 << 9) | 12, // src0=s12 (12), src1=s2 (2)
        // ds_bpermute_b32 v2, v_rev_addr, v1: reverse lane = (63 - v0) << 2
        0x4E06_00BF, // v_subrev_nc_u32 v3, 63 (const 191=0xBF), v0 -> wait: v_sub_nc_u32 v3, 63, v0
        0x3406_0682, // v_lshlrev_b32 v3, 2, v3
        // ds_bpermute_b32 v2, v3, v1 (DS opcode 0xB3)
        (0x36u32 << 26) | (0xB3u32 << 18),
        (2u32 << 24) | (1u32 << 8) | 3,
        // v_cmp_ge_u32 vcc, v0, s0 (VOP3 opcode 0x0C6)
        0xD4C6_006A, (0u32 << 9) | 256,
        // v_mbcnt_lo_u32_b32 v4, vcc_lo, 0 (0x365); v_mbcnt_hi_u32_b32 v4, vcc_hi, v4 (0x366)
        0xD765_0004, (128u32 << 9) | 106,
        0xD766_0004, (260u32 << 9) | 107,
        // s_and_saveexec_b64 s[14:15], vcc -> only lanes >= s0 active!
        0xBE8E_246A,
        // v_readfirstlane_b32 s13, v2 (reads first active lane in upper half!)
        0x7E1A_0502, // VOP1: dst=s13(13), op=2(v_readfirstlane), src0=v2(258 -> 0x102) -> encode cleanly:
    ]);
    // Fix exact VOP1 v_readfirstlane_b32 s13, v2: (0x3F << 25) | (13 << 17) | (2 << 9) | 258
    *body.last_mut().unwrap() = (0x3Fu32 << 25) | (13u32 << 17) | (2u32 << 9) | 258;
    // Also fix v_sub_nc_u32 v3, 63, v0: VOP2 op=0x26 (v_sub_nc_u32) -> (0x26 << 25) | (3 << 17) | (0 << 9) | 191
    body[7] = (0x26u32 << 25) | (3u32 << 17) | (0u32 << 9) | 191;
    body.extend_from_slice(&[
        // Restore EXEC: s_mov_b64 exec, s[14:15]
        0xBEFE_040E,
        // Combine results per lane: v5 = (v2 ^ (v4 << 16)) + s13 + s12
        0x340A_0890, // v_lshlrev_b32 v5, 16, v4
        0x3A0A_0505, // v_xor_b32 v5, v5, v2 -> VOP2 op=0x1D (v_xor_b32)
        0x4A0A_0A0D, // v_add_nc_u32 v5, s13, v5
        0x4A0A_0A0C, // v_add_nc_u32 v5, s12, v5
        // Store v5 at byte offset v0*4
        0x340C_0082, // v_lshlrev_b32 v6, 2, v0
    ]);
    body.extend_from_slice(&enc_buf_store_offen(5, 6));

    // Test BOTH full wave64 (64 threads) AND non-64-multiple (36 threads = 6x6)!
    for (threads, s0_thresh, s1_read, s2_write) in [
        (64u32, 40u32, 45u32, 50u32),
        (64u32, 0u32, 63u32, 0u32),
        (64u32, 32u32, 12u32, 33u32),
        (36u32, 33u32, 35u32, 34u32), // upper-half partial EXEC on 36-thread group!
        (36u32, 10u32, 5u32, 35u32),
    ] {
        let native = synth_native(&body, threads, 0);
        let (p, hs, cap) = lower_native_wave32(&native, false);
        assert_eq!(cap.threads, [32, 1, 1], "lane_pairs 2-to-1 must emit [32,1,1] for threads={threads}");
        assert_eq!(cap.wave_size, Some(32));

        let mut mem = SimMemory::new(0, [0, 0, 0], threads as u64);
        mem.root_constants.insert((1, 0), s0_thresh);
        mem.root_constants.insert((1, 1), s1_read);
        mem.root_constants.insert((1, 2), s2_write);
        mem.buffers.insert(SimMemory::slot_index(0, 0), vec![0xDEAD_BEEF; 64]);

        verify_equiv_all_schedules(
            "synth_cross_lane",
            &format!("cross_lane_t{threads}_th{s0_thresh}"),
            &native,
            &p,
            &hs,
            &cap,
            &mem,
            (threads as u64) * 100 + s0_thresh as u64,
            false,
        )
        .unwrap_or_else(|ce| panic!("{ce}"));
    }
}

// ============================================================================
// TEST 2: Synthetic Early-Out Before s_barrier (Pre-Fix Deadlock Repro + Fix)
// ============================================================================

#[test]
fn wave32_equiv_synth_early_out_before_barrier_repro_and_fix() {
    // 128x1x1 (2 console waves, 64+64).
    // `if (tid >= s0) return;` BEFORE `s_barrier`!
    // When s0 = 40: wave 0 has 40 active lanes, wave 1 has 0 active lanes -> wave 1 exits early!
    // On console RDNA2, retired wave 1 does NOT stall wave 0's `s_barrier`.
    // On NVIDIA Wave32 (pre-fix), wave 1 returns early -> GroupSync barrier DEADLOCKS!
    // Post-fix (`without_early_outs_before_barrier` + `lane_pairs`): wave 1 falls through
    // with EXEC=0, arrives at `GroupSync`, and matches ConsoleSim bit-for-bit!
    let mut body = vec![
        // v_cmpx_gt_u32 exec, s0, v0  (VOP3 op=0x0D4, keep lanes where s0 > v0)
        0xD4D4_007E, (256u32 << 9) | 0, // src0=s0(0), src1=v0(256)
        // s_cbranch_execz +10 (jump to s_endpgm!)
        0xBF88_000A,
        // lds[v0] = v0 + 100  (ds_write_b32 v1, v2; v1=v0<<2, v2=v0+100)
        0x3402_0082, // v_lshlrev_b32 v1, 2, v0
        0x4A04_00FF, 100, // v_add_nc_u32 v2, 100, v0
        (0x36u32 << 26) | (0x0Du32 << 18), (2u32 << 8) | 1, // ds_write_b32 v1, v2
        S_BARRIER,
        // v3 = lds[(v0 ^ 1) & 127]
        0x3A06_0081, // v_xor_b32 v3, 1, v0
        0x3406_0682, // v_lshlrev_b32 v3, 2, v3
        (0x36u32 << 26) | (0x36u32 << 18), (4u32 << 24) | 3, // ds_read_b32 v4, v3
    ];
    body.extend_from_slice(&enc_buf_store_offen(4, 1));
    // Recompute exact branch distance to S_ENDPGM:
    // After `s_cbranch_execz` (idx 3), remaining body words before S_ENDPGM = body.len() - 4!
    let skip_dwords = (body.len() - 3) as u16;
    body[2] = 0xBF88_0000 | (skip_dwords as u32);

    let native = synth_native(&body, 128, 128);

    // 1. Pre-fix lowering MUST deadlock in DxilSim when s0 = 40 (wave 1 exits early)!
    let (_p_pre, hs_pre, cap_pre) = lower_native_wave32(&native, true);
    let mut mem_pre = SimMemory::new(128, [0, 0, 0], 1);
    mem_pre.root_constants.insert((1, 0), 40);
    mem_pre.buffers.insert(SimMemory::slot_index(0, 0), vec![0; 128]);
    let ud_pre = mem_pre.build_dxil_user_data(&hs_pre);
    let pre_err = DxilSim::run(&cap_pre, &ud_pre, &mut mem_pre, Schedule::Wave0First)
        .expect_err("Pre-fix early-out-before-barrier MUST deadlock in DxilSim!");
    assert!(
        matches!(pre_err, SimError::BarrierDeadlock { .. }),
        "Expected BarrierDeadlock on pre-fix early-out shader, got {pre_err:?}"
    );

    // 2. Post-fix lowering MUST terminate and match ConsoleSim bit-for-bit across all thresholds!
    let (p_post, hs_post, cap_post) = lower_native_wave32(&native, false);
    for s0 in [0u32, 1, 32, 40, 64, 96, 128] {
        let mut mem = SimMemory::new(128, [0, 0, 0], s0 as u64);
        mem.root_constants.insert((1, 0), s0);
        mem.buffers.insert(SimMemory::slot_index(0, 0), vec![0x1111_2222; 128]);
        verify_equiv_all_schedules(
            "synth_early_bar",
            &format!("early_out_before_barrier_s0={s0}"),
            &native,
            &p_post,
            &hs_post,
            &cap_post,
            &mem,
            s0 as u64,
            true,
        )
        .unwrap_or_else(|ce| panic!("{ce}"));
    }
}

// ============================================================================
// TEST 3: Synthetic v_add_f16 Tree + v_add_f64 / v_mul_f64
// ============================================================================

#[test]
fn wave32_equiv_synth_f16_tree_and_f64() {
    // 64-thread shader computing v_add_f64(d0, d1) and v_mul_f64(d0, d1) across 64 lanes,
    // plus cross-lane v_readlane_b32 of lane 63's double result to force lane_pairs!
    let mut body = vec![
        // v1 = v_cvt_f32_u32 v0  -> build double via simple bit pattern in v[2:3], v[4:5]:
        // v2 = v0 << 20, v3 = 0x3FF00000 (1.0 + v0*2^-32), v4 = 0, v5 = 0x40000000 (2.0)
        0x3404_0094, // v_lshlrev_b32 v2, 20, v0
        0x7E06_02FF, 0x3FF0_0000, // v_mov_b32 v3, 0x3FF00000
        0x7E08_0280, // v_mov_b32 v4, 0
        0x7E0A_02FF, 0x4000_0000, // v_mov_b32 v5, 0x40000000
        // v_add_f64 v[6:7], v[2:3], v[4:5] (VOP3 op=0x164)
        0xD564_0006, (260u32 << 9) | 258,
        // v_mul_f64 v[6:7], v[6:7], v[4:5] (VOP3 op=0x165)
        0xD565_0006, (260u32 << 9) | 262,
        // v_readlane_b32 s12, v6, 63 (const 191) -> forces cross-half lane_pairs!
        0xD760_000C, (191u32 << 9) | 262,
        // v6 = v6 ^ s12; store v6 at v0*4
        0x3A0C_0C0C, // v_xor_b32 v6, s12, v6
        0x3402_0082, // v_lshlrev_b32 v1, 2, v0
    ];
    body.extend_from_slice(&enc_buf_store_offen(6, 1));

    let native = synth_native(&body, 64, 0);
    let (p, hs, cap) = lower_native_wave32(&native, false);
    let mut mem = SimMemory::new(0, [0, 0, 0], 42);
    mem.buffers.insert(SimMemory::slot_index(0, 0), vec![0; 64]);
    verify_equiv_all_schedules("synth_f64", "f64_add_mul_readlane63", &native, &p, &hs, &cap, &mem, 42, false)
        .unwrap_or_else(|ce| panic!("{ce}"));
}

// ============================================================================
// TEST 4: Real GTA VI Hanging Shader — CS_DefragHeap_ComputeRelocations
//         (key 50cf28328b58053da89a8da01aa123c6, 128x1x1, lds=4224)
//         1. Reproduces pre-fix Wave32 failure in DxilSim.
//         2. Proves post-fix bit-for-bit equivalence across realistic + 20 random seeds
//            under ALL 3 adversarial schedules!
// ============================================================================

fn build_realistic_mem_for_shader(native: &NativeProgram, seed: u64, group_id: [u32; 3], mode: u32) -> SimMemory {
    let StageIo::Cs(cs) = native.io else { unreachable!() };
    let mut mem = SimMemory::new((cs.lds_bytes() / 4) as usize, group_id, seed);
    mem.populate_strides_from_native(native);
    let mut rng = Rng::new(seed);
    for u in &native.used {
        if u.root != RootType::Table {
            continue;
        }
        let slot = SimMemory::slot_index(u.slot, u.table_offset_dwords);
        match u.kind {
            ResourceType::Cbv => {
                // Keep CBV counts small & valid so loops execute real iterations without
                // running millions of steps on random 32-bit garbage counts!
                let mut buf = vec![0u32; 256];
                for w in &mut buf {
                    *w = match mode {
                        0 => 0, // empty / zero-active path
                        1 => rng.next_u32() % 64, // single-wave active / partial
                        2 => 80 + (rng.next_u32() % 48), // multi-wave active (80..127)
                        _ => rng.next_u32() % 192, // randomized realistic counts
                    };
                }
                mem.buffers.insert(slot, buf);
            }
            ResourceType::Srv | ResourceType::Uav => {
                let mut buf = vec![0u32; 2048];
                for w in &mut buf {
                    *w = match mode {
                        0 => 0,
                        1 => if (rng.next_u32() & 3) == 0 { rng.next_u32() % 32 } else { 0 },
                        _ => rng.next_u32() % 128,
                    };
                }
                mem.buffers.insert(slot, buf);
            }
            _ => {}
        }
    }
    mem
}

#[test]
fn wave32_equiv_real_defrag_compute_relocations_repro_and_proof() {
    let key = "50cf28328b58053da89a8da01aa123c6";
    let Some(raw) = load_rpf_shaders(&[key]) else {
        eprintln!("skipping real shader test: shaders.rpf not present");
        return;
    };
    let dxbc = &raw[&hex16(key)];

    // 1. PRE-FIX REPRO: legacy Wave32 lowering (widen(b=32) + split_lds) MUST fail in DxilSim
    //    even when given its full widened LDS size (`cap_pre.lds_dwords`)!
    let (native_pre, _p_pre, hs_pre, cap_pre) = lower_dxbc_wave32(dxbc, true);
    assert_eq!(cap_pre.threads, [128, 1, 1], "pre-fix must split into 128 threads (4 Wave32)");
    assert!(cap_pre.lds_dwords > 4224, "pre-fix must inflate LDS for split_lds/exchange");
    let mut pre_failed = None;
    for mode in [1u32, 2, 3, 0] {
        for seed in 1..=12u64 {
            let mut mem = build_realistic_mem_for_shader(&native_pre, seed * 17 + mode as u64, [0, 0, 0], mode);
            mem.lds.resize(cap_pre.lds_dwords as usize, 0);
            let ud = mem.build_dxil_user_data(&hs_pre);
            if let Err(e) = DxilSim::run(&cap_pre, &ud, &mut mem, Schedule::Wave0First) {
                pre_failed = Some((mode, seed, e));
                break;
            }
        }
        if pre_failed.is_some() { break; }
    }
    let (pm, ps, pe) = pre_failed.expect("Pre-fix CS_DefragHeap_ComputeRelocations MUST fail (BarrierDeadlock/LdsOutOfBounds/SpinHang) in DxilSim!");
    eprintln!("[REPRO OK] Pre-fix CS_DefragHeap_ComputeRelocations failed cleanly on mode={pm} seed={ps}: {pe:?}");
    assert!(
        matches!(pe, SimError::BarrierDeadlock { .. } | SimError::LdsOutOfBounds { .. } | SimError::SpinHang { .. }),
        "unexpected pre-fix error kind: {pe:?}"
    );

    // 2. POST-FIX PROOF: lane_pairs lowering must match ConsoleSim bit-for-bit across
    //    realistic modes (empty, single-wave, multi-wave, full) + 20 randomized seeds
    //    under ALL 3 adversarial schedules!
    let (native, p, hs, cap) = lower_dxbc_wave32(dxbc, false);
    assert_eq!(cap.threads, [64, 1, 1], "post-fix lane_pairs must emit [64,1,1] (2 Wave32)");
    assert_eq!(cap.wave_size, Some(32));
    assert_eq!(cap.lds_dwords, 4224, "post-fix lane_pairs must add 0 extra LDS dwords");

    // Realistic structured defrag scenarios + 20 randomized seeds
    for mode in 0..=2u32 {
        let mem = build_realistic_mem_for_shader(&native, 1000 + mode as u64, [0, 0, 0], mode);
        verify_equiv_all_schedules(
            key,
            &format!("CS_DefragHeap_ComputeRelocations(mode={mode})"),
            &native,
            &p,
            &hs,
            &cap,
            &mem,
            1000 + mode as u64,
            true,
        )
        .unwrap_or_else(|ce| panic!("{ce}"));
    }
    for seed in 1..=20u64 {
        let mem = build_realistic_mem_for_shader(&native, seed * 0x9E37_79B9, [0, 0, 0], 3);
        verify_equiv_all_schedules(
            key,
            "CS_DefragHeap_ComputeRelocations",
            &native,
            &p,
            &hs,
            &cap,
            &mem,
            seed,
            true,
        )
        .unwrap_or_else(|ce| panic!("{ce}"));
    }
    eprintln!("[PROOF OK] Post-fix CS_DefragHeap_ComputeRelocations matched ConsoleSim bit-for-bit across 23 workloads x 3 adversarial schedules (69 runs)!");
}

// ============================================================================
// TEST 5: Real GTA VI Representative Shaders Covering EVERY Audited Risk Class
// ============================================================================

#[test]
fn wave32_equiv_real_all_risk_classes() {
    let cases: &[(&str, &str, [u32; 3], bool)] = &[
        // (name, key, group_id, also_check_prefix_deadlock)
        ("CS_DefragHeap_Defrag[split_lds+no_skips+C]", "29a01bff31bdb8d11387f11b984d291b", [0, 0, 0], false),
        ("CS_CompactScalarizedClassification[exchange+A1+A2]", "3ac2384965c924947cbcf3b3428eabbe", [0, 0, 0], false),
        ("CS_QuantizeU8Operation[A1_early_bar]", "e102a35d69ef04246ba4074e616f597e", [0, 0, 0], true),
        ("CS_SSSPrefilterFull[A1_1080p_early_bar]", "b62a0e495ddf62d8e8e8270b708cce4f", [0, 67, 0], true),
        ("CS_ComputeTerrainVisibility[6x6x1_non64]", "680101339da40905d52abcf25b67070a", [0, 0, 0], false),
        ("CS_CollectTriangles[local_waves+C]", "f4b4b3fb31f33455b3391c377410848b", [0, 0, 0], false),
        ("CS_UpdateProjDecalTrailAttachment_Nodes[B_SPIN+A1+A2+A3]", "6a1fea4a58b7dfb9b0864d6c91471c0d", [0, 0, 0], false),
        ("CS_Prop_BatchCull[wave_sections_dead_scratch]", "9b0f7621f98dab7711c02eacd7bc2de1", [0, 0, 0], false),
    ];
    let keys: Vec<&str> = cases.iter().map(|c| c.1).collect();
    let Some(raw) = load_rpf_shaders(&keys) else {
        eprintln!("skipping real risk-class suite: shaders.rpf not present");
        return;
    };

    for &(name, key, gid, check_prefix_deadlock) in cases {
        let dxbc = &raw[&hex16(key)];

        if check_prefix_deadlock {
            // Confirm pre-fix hits BarrierDeadlock when upper waves exit early!
            let (native_pre, _, hs_pre, cap_pre) = lower_dxbc_wave32(dxbc, true);
            let mut mem_pre = build_realistic_mem_for_shader(&native_pre, 777, gid, 1);
            // For 1080p CS_SSSPrefilterFull (group_y = 67 -> y = 1072..1087), slot 1024 (b0[1]>>5)
            // dwords 17..18 hold (width, height) as f32, and slot 1026 holds the tile-mask texture!
            if key.starts_with("b62a0e49") {
                let cb_slot = SimMemory::slot_index(1, 0);
                let b = mem_pre.buffers.entry(cb_slot).or_insert_with(|| vec![0u32; 256]);
                if b.len() < 32 { b.resize(32, 0); }
                b[17] = 1920.0f32.to_bits();
                b[18] = 1080.0f32.to_bits();
                mem_pre.textures.insert(
                    SimMemory::slot_index(1, 16),
                    SimTex2D { width: 32, height: 32, data: vec![0xFFFF_FFFF; 32 * 32 * 4] },
                );
            }
            // For CS_QuantizeU8Operation (1024 threads), set count = 200 (< 1024 so upper waves exit!)
            if key.starts_with("e102a35d") {
                for u in &native_pre.used {
                    if u.root == RootType::Table && u.kind == ResourceType::Cbv {
                        let slot = SimMemory::slot_index(u.slot, u.table_offset_dwords);
                        if let Some(b) = mem_pre.buffers.get_mut(&slot) {
                            for w in b.iter_mut() { *w = 200; }
                        }
                    }
                }
            }
            let ud_pre = mem_pre.build_dxil_user_data(&hs_pre);
            let err = DxilSim::run(&cap_pre, &ud_pre, &mut mem_pre, Schedule::Wave0First)
                .expect_err(&format!("Pre-fix {name} MUST hit BarrierDeadlock on partial wave tile!"));
            assert!(
                matches!(err, SimError::BarrierDeadlock { .. }),
                "Expected BarrierDeadlock on pre-fix {name}, got {err:?}"
            );
            eprintln!("[REPRO OK] Pre-fix {name} hit expected BarrierDeadlock!");
        }

        let (native, p, hs, cap) = lower_dxbc_wave32(dxbc, false);
        for seed in [11u64, 29, 73] {
            let mut mem = build_realistic_mem_for_shader(&native, seed, gid, 1);
            if key.starts_with("b62a0e49") {
                let cb_slot = SimMemory::slot_index(1, 0);
                let b = mem.buffers.entry(cb_slot).or_insert_with(|| vec![0u32; 256]);
                if b.len() < 32 { b.resize(32, 0); }
                b[17] = 1920.0f32.to_bits();
                b[18] = 1080.0f32.to_bits();
                mem.textures.insert(
                    SimMemory::slot_index(1, 16),
                    SimTex2D { width: 32, height: 32, data: vec![0xFFFF_FFFF; 32 * 32 * 4] },
                );
            }
            if key.starts_with("e102a35d") {
                for u in &native.used {
                    if u.root == RootType::Table && u.kind == ResourceType::Cbv {
                        let slot = SimMemory::slot_index(u.slot, u.table_offset_dwords);
                        if let Some(b) = mem.buffers.get_mut(&slot) {
                            for w in b.iter_mut() { *w = 200; }
                        }
                    }
                }
            }
            // For decal trail geometry shader (6a1fea4a), populate vertex/node SRVs with
            // realistic non-zero finite floats so 3D normal normalization (`rsqrt`) stays finite
            // (avoiding degenerate `0.0 * inf` from zero-length normal vectors).
            if key.starts_with("6a1fea4a") {
                let mut frng = Rng::new(seed ^ 0xDECA_1000);
                for u in &native.used {
                    if u.root == RootType::Table && matches!(u.kind, ResourceType::Srv | ResourceType::Uav) {
                        let slot = SimMemory::slot_index(u.slot, u.table_offset_dwords);
                        if let Some(b) = mem.buffers.get_mut(&slot) {
                            for w in b.iter_mut() {
                                let v = 0.25f32 + 0.125f32 * ((frng.next_u32() % 16) as f32);
                                *w = v.to_bits();
                            }
                        }
                    }
                }
            }
            verify_equiv_all_schedules(key, name, &native, &p, &hs, &cap, &mem, seed, true)
                .unwrap_or_else(|ce| panic!("{ce}"));
        }
        eprintln!("[PROOF OK] Post-fix {name} matched ConsoleSim bit-for-bit across 3 seeds x 3 schedules!");
    }
}
