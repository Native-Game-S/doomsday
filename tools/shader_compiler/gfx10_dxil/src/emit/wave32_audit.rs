//! Offline wave32 safety auditor for translated compute shaders.
//!
//! Inspects BOTH the console IR (`ir::Program` + `structure::Structured`) and the
//! final optimised DXIL `bitcode::Module` produced by `emit::translate` under
//! `--host-max-wave 32`, checking every shader for:
//!   - Risk A1: `GroupMemoryBarrierWithGroupSync` (`dx.op.barrier(80, mode)` with
//!     `mode & 1 != 0`) inside a control-dependence region whose branch condition
//!     is not provably group-uniform (includes multi-wave `exchange` / `widen`
//!     scalar loops and divergent lane branches).
//!   - Risk A2: Stripped-skip (`without_early_outs` / `without_skips`) or widened
//!     (`structure_wide`) lowering that exposes a loop with a non-group-uniform /
//!     active-lane-dependent exit (empty-EXEC loop non-convergence) or runs
//!     multi-wave `exchange` (`console_group > 64`).
//!   - Risk A3: Guarded `ds_read` emitted unconditionally under stripped-skip /
//!     widened control flow (idle lanes may read out-of-range LDS addresses).
//!   - Risk B: Inter-wave spin-wait loops whose exit depends on a loop-invariant
//!     LDS / UAV / global memory read or a lock-acquisition compare-exchange
//!     (D3D12 does not guarantee forward progress between waves).
//!   - Risk C: Loop exit conditions depending on a wave-width-sensitive value
//!     (`v_mbcnt`, `s_bcnt1`, `s_ff1`, `v_readlane`, `v_readfirstlane`, ballot,
//!     wave reduction/prefix) when lowered to wave32 without exact 64-lane
//!     semantics (`LOCAL_WAVES`, half-wave, or partial-wave `own_bits`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

use crate::gfx10::{Fields, Operand};
use crate::ir::{Inst as IrInst, Program, Reg, Value};
use crate::native::{HwStage, NativeProgram, StageIo};
use crate::structure::{Atom, LaneExit, Structured};
use crate::ShaderError;

use super::bitcode::{Bin, Op, Term, V};
use super::shader::Shader;

/// Uniformity lattice for DXIL SSA values across a thread group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Uniformity {
    /// Identical across every thread in the entire thread group.
    GroupUniform = 0,
    /// Identical across lanes of one host wave, but may differ across host waves.
    WaveUniform = 1,
    /// May differ between lanes within a single host wave.
    LaneVarying = 2,
}

impl Uniformity {
    #[inline]
    fn join(self, other: Self) -> Self {
        if self >= other { self } else { other }
    }

    pub fn label(self) -> &'static str {
        match self {
            Uniformity::GroupUniform => "group",
            Uniformity::WaveUniform => "wave",
            Uniformity::LaneVarying => "lane",
        }
    }
}

/// Metadata captured directly from the winning `Lower` execution.
#[derive(Debug, Clone, Default)]
pub(crate) struct LoweringCapture {
    pub attempt: &'static str,
    pub console_wave64: bool,
    pub console_threads: [u32; 3],
    pub console_lds_dwords: u32,
    pub console_lanes: bool,
    pub crosses_halves: bool,
    pub used_exchange: bool,
    pub exchange_small: bool,
    pub used_local_waves: bool,
    pub used_split_lds: bool,
    pub used_lds_meet: bool,
    pub used_lane_pairs: bool,
    pub widened_branches: usize,
    pub console_has_s_barrier: bool,
    pub console_has_lds_rw: bool,
    pub console_has_rayquery: bool,
    pub own_bits_count: usize,
    pub guarded_ds_reads_in_stripped: usize,
    pub console_spin_loops: Vec<String>,
    pub console_width_loops: Vec<String>,
    pub stripped_non_uniform_loops: Vec<String>,
}

/// Final audit result for one shader container.
#[derive(Debug, Clone, Default)]
pub struct Wave32Audit {
    pub stage: &'static str,
    pub console_wave64: bool,
    pub console_threads: [u32; 3],
    pub console_group: u32,
    pub console_lds_dwords: u32,
    pub lowered_threads: [u32; 3],
    pub lowered_group: u32,
    pub lowered_wave_size: Option<u32>,
    pub lowered_lds_dwords: u32,
    pub path: String,
    pub console_lanes: bool,
    pub crosses_halves: bool,
    pub used_exchange: bool,
    pub used_local_waves: bool,
    pub used_split_lds: bool,
    pub used_lds_meet: bool,
    pub used_lane_pairs: bool,
    pub widened_branches: usize,
    pub console_has_s_barrier: bool,
    pub console_has_lds_rw: bool,
    pub console_has_rayquery: bool,
    pub sync_barriers: usize,
    pub fence_barriers: usize,
    /// Risk A1: non-group-uniform GroupSync barriers in lowered DXIL.
    pub risk_a1_barriers: Vec<String>,
    /// Risk A2: stripped-skip / widened non-convergent loops or multi-wave exchange.
    pub risk_a2_loops: Vec<String>,
    /// Risk A3: guarded `ds_read` in stripped/widened path (idle-lane LDS read).
    pub risk_a3_idle_lds_reads: usize,
    /// Risk B: inter-wave spin-wait loops (invariant LDS/mem load or lock CAS).
    pub risk_b_spins: Vec<String>,
    /// Risk C: loop exit depending on wave-width-changed value.
    pub risk_c_width_loops: Vec<String>,
    /// Informational: lock-free CAS retry loops (not a spin-wait risk).
    pub info_cas_retries: usize,
}

impl Wave32Audit {
    pub fn has_any_risk(&self) -> bool {
        !self.risk_a1_barriers.is_empty()
            || !self.risk_a2_loops.is_empty()
            || self.risk_a3_idle_lds_reads > 0
            || !self.risk_b_spins.is_empty()
            || !self.risk_c_width_loops.is_empty()
    }

    pub fn risk_tags(&self) -> String {
        let mut tags = Vec::new();
        if !self.risk_a1_barriers.is_empty() {
            tags.push(format!("A1_BARRIER({})", self.risk_a1_barriers.len()));
        }
        if !self.risk_a2_loops.is_empty() {
            tags.push(format!("A2_LOOP({})", self.risk_a2_loops.len()));
        }
        if self.risk_a3_idle_lds_reads > 0 {
            tags.push(format!("A3_IDLE_LDS({})", self.risk_a3_idle_lds_reads));
        }
        if !self.risk_b_spins.is_empty() {
            tags.push(format!("B_SPIN({})", self.risk_b_spins.len()));
        }
        if !self.risk_c_width_loops.is_empty() {
            tags.push(format!("C_WIDTH({})", self.risk_c_width_loops.len()));
        }
        if tags.is_empty() {
            "OK".to_string()
        } else {
            tags.join("|")
        }
    }

    pub fn risk_details(&self) -> String {
        let mut parts = Vec::new();
        if !self.risk_a1_barriers.is_empty() {
            parts.push(format!("A1:[{}]", self.risk_a1_barriers.join(";")));
        }
        if !self.risk_a2_loops.is_empty() {
            parts.push(format!("A2:[{}]", self.risk_a2_loops.join(";")));
        }
        if self.risk_a3_idle_lds_reads > 0 {
            parts.push(format!("A3:guarded_ds_reads={}", self.risk_a3_idle_lds_reads));
        }
        if !self.risk_b_spins.is_empty() {
            parts.push(format!("B:[{}]", self.risk_b_spins.join(";")));
        }
        if !self.risk_c_width_loops.is_empty() {
            parts.push(format!("C:[{}]", self.risk_c_width_loops.join(";")));
        }
        parts.join(" ")
    }
}

struct AuditState {
    active: bool,
    attempt: &'static str,
    last_capture: Option<LoweringCapture>,
    last_audit: Option<Wave32Audit>,
}

thread_local! {
    static STATE: RefCell<AuditState> = const {
        RefCell::new(AuditState {
            active: false,
            attempt: "orig",
            last_capture: None,
            last_audit: None,
        })
    };
}

pub(crate) struct AttemptGuard {
    prev: &'static str,
}

impl AttemptGuard {
    #[inline]
    pub(crate) fn new(label: &'static str) -> Self {
        let prev = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let p = st.attempt;
            st.attempt = label;
            p
        });
        Self { prev }
    }
}

impl Drop for AttemptGuard {
    #[inline]
    fn drop(&mut self) {
        STATE.with(|s| {
            s.borrow_mut().attempt = self.prev;
        });
    }
}

#[inline]
pub(crate) fn is_active() -> bool {
    STATE.with(|s| s.borrow().active)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_lowering(
    native: &NativeProgram,
    p: &Program,
    st: &Structured,
    console_lanes: bool,
    crosses_halves: bool,
    used_exchange: bool,
    exchange_small: bool,
    used_local_waves: bool,
    used_split_lds: bool,
    used_lds_meet: bool,
    used_lane_pairs: bool,
    has_rayquery: bool,
    own_bits_count: usize,
    res: &crate::resource::Resources,
) {
    if !is_active() {
        return;
    }
    let (console_threads, console_lds_dwords) = match native.io {
        StageIo::Cs(cs) => (cs.threads, cs.lds_bytes() / 4),
        _ => ([0, 0, 0], 0),
    };
    let attempt = STATE.with(|s| s.borrow().attempt);
    let console_has_s_barrier = p
        .blocks
        .iter()
        .any(|b| b.insts.iter().any(|i| i.name() == "s_barrier"));
    let console_has_lds_rw = p.blocks.iter().any(|b| {
        b.insts.iter().any(|i| {
            matches!(i.fields, Fields::Ds { .. })
                && !(i.name().starts_with("ds_swizzle") || i.name().contains("permute"))
        })
    });

    let console_group = console_threads.iter().product::<u32>();
    let single_native_w32 = !native.wave64 && console_group <= 32;
    let stripped = matches!(
        attempt,
        "no_early"
            | "no_early_bar"
            | "no_skips"
            | "deep_skips"
            | "widen_orig"
            | "widen_early"
            | "widen_skips"
            | "widen_deep"
            | "widen"
    ) || (!st.wide.is_empty() && !single_native_w32);

    // On host_max_wave() == 32, `Lower::ds` wraps every guarded `ds_read` in
    // `begin_guarded(guard)` so inactive lanes never touch LDS. We also verify
    // unguarded LDS loads directly in the final DXIL inside `analyze_final_shader`.
    let guarded_ds_reads_in_stripped = if stripped
        && !used_lane_pairs
        && super::lower::host_max_wave() != 32
    {
        let mut cnt = 0usize;
        for (b, blk) in p.blocks.iter().enumerate() {
            for (ii, inst) in blk.insts.iter().enumerate() {
                if inst.name().starts_with("ds_read") && st.guards[b][ii].is_some() {
                    cnt += 1;
                }
            }
        }
        cnt
    } else {
        0
    };

    // Width changes whenever a console wave64 CS (>32 threads) runs in wave32 without
    // full 64-lane emulation (exchange or lane_pairs), OR uses LOCAL_WAVES / own_bits.
    let width_changed = native.stage == HwStage::Cs
        && native.wave64
        && super::lower::host_max_wave() == 32
        && !used_lane_pairs
        && (used_local_waves
            || own_bits_count > 0
            || (console_group > 32 && !used_exchange));

    let multi_host_wave = if used_lane_pairs {
        console_group > 64
    } else {
        console_group > 32
    };
    let console_spin_loops = if native.stage == HwStage::Cs {
        find_console_spin_loops(p, st, multi_host_wave)
    } else {
        Vec::new()
    };

    let console_width_loops = if width_changed {
        find_console_width_dependent_loops(p, st, res)
    } else {
        Vec::new()
    };

    let stripped_non_uniform_loops = if stripped
        && !used_lane_pairs
        && attempt != "no_early_bar"
        && native.stage == HwStage::Cs
    {
        find_stripped_unsafe_loops(p, st, attempt)
    } else {
        Vec::new()
    };

    let cap = LoweringCapture {
        attempt,
        console_wave64: native.wave64,
        console_threads,
        console_lds_dwords,
        console_lanes,
        crosses_halves,
        used_exchange,
        exchange_small,
        used_local_waves,
        used_split_lds,
        used_lds_meet,
        used_lane_pairs,
        widened_branches: st.wide.len(),
        console_has_s_barrier,
        console_has_lds_rw,
        console_has_rayquery: has_rayquery,
        own_bits_count,
        guarded_ds_reads_in_stripped,
        console_spin_loops,
        console_width_loops,
        stripped_non_uniform_loops,
    };
    STATE.with(|s| {
        s.borrow_mut().last_capture = Some(cap);
    });
}

pub(crate) fn observe_final_shader(shader: &Shader) {
    if !is_active() {
        return;
    }
    let cap = STATE.with(|s| s.borrow().last_capture.clone()).unwrap_or_default();
    let audit = analyze_final_shader(shader, &cap);
    STATE.with(|s| {
        s.borrow_mut().last_audit = Some(audit);
    });
}

/// Runs `emit::translate` on `container` while capturing full static wave32
/// safety audit diagnostics from the winning lowered IR and final DXIL module.
pub fn audit_container(container: &[u8]) -> Result<Wave32Audit, ShaderError> {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.active = true;
        st.attempt = "orig";
        st.last_capture = None;
        st.last_audit = None;
    });
    let res = super::translate(container);
    let audit = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.active = false;
        st.attempt = "orig";
        st.last_audit.take()
    });
    res?;
    Ok(audit.unwrap_or_default())
}

fn classify_path(cap: &LoweringCapture, shader: &Shader) -> String {
    if shader.threads.is_none() {
        return "non_cs".to_string();
    }
    if !cap.console_wave64 {
        return "native_w32".to_string();
    }
    if cap.used_lane_pairs {
        return format!("lane_pairs({})", cap.attempt);
    }
    if cap.used_local_waves {
        return format!("local_waves({})", cap.attempt);
    }
    if !cap.console_lanes && !cap.used_exchange && !cap.used_split_lds {
        return "no_console_lanes".to_string();
    }
    if !cap.used_exchange && !cap.used_split_lds {
        return "half_contained".to_string();
    }
    let mut s = if cap.widened_branches > 0 {
        format!("widen({}:b={})", cap.attempt, cap.widened_branches)
    } else if cap.used_exchange {
        format!("exchange({})", cap.attempt)
    } else {
        format!("split_lds({})", cap.attempt)
    };
    if cap.used_split_lds {
        s.push_str("+split_lds");
    }
    if cap.used_lds_meet {
        s.push_str("+lds_meet");
    }
    if cap.own_bits_count > 0 {
        s.push_str(&format!("+own_bits({})", cap.own_bits_count));
    }
    s
}

fn analyze_final_shader(shader: &Shader, cap: &LoweringCapture) -> Wave32Audit {
    let stage = if shader.pixel {
        "PS"
    } else if shader.mesh.is_some() {
        "MS"
    } else if shader.geometry.is_some() {
        "GS"
    } else if shader.threads.is_some() {
        "CS"
    } else {
        "VS"
    };
    let console_group = cap.console_threads.iter().product::<u32>();
    let lowered_threads = shader.threads.unwrap_or([0, 0, 0]);
    let lowered_group = lowered_threads.iter().product::<u32>();

    let mut audit = Wave32Audit {
        stage,
        console_wave64: cap.console_wave64,
        console_threads: cap.console_threads,
        console_group,
        console_lds_dwords: cap.console_lds_dwords,
        lowered_threads,
        lowered_group,
        lowered_wave_size: shader.wave_size,
        lowered_lds_dwords: shader.lds_dwords,
        path: classify_path(cap, shader),
        console_lanes: cap.console_lanes,
        crosses_halves: cap.crosses_halves,
        used_exchange: cap.used_exchange,
        used_local_waves: cap.used_local_waves,
        used_split_lds: cap.used_split_lds,
        used_lds_meet: cap.used_lds_meet,
        used_lane_pairs: cap.used_lane_pairs,
        widened_branches: cap.widened_branches,
        console_has_s_barrier: cap.console_has_s_barrier,
        console_has_lds_rw: cap.console_has_lds_rw,
        console_has_rayquery: cap.console_has_rayquery,
        risk_a3_idle_lds_reads: cap.guarded_ds_reads_in_stripped,
        risk_b_spins: cap.console_spin_loops.clone(),
        risk_c_width_loops: cap.console_width_loops.clone(),
        ..Default::default()
    };

    if stage != "CS" {
        return audit;
    }

    let m = &shader.m;
    let host_wave = shader.wave_size.unwrap_or(32);

    // Count barriers and locate sync barriers per block.
    let blocks = m.blocks_slice();
    let insts = m.insts_slice();
    let funcs = m.funcs_slice();
    let globals = m.globals_slice();
    let nblocks = blocks.len();

    let mut block_has_sync_barrier = vec![false; nblocks];
    for (b, blk) in blocks.iter().enumerate() {
        for &id in &blk.body {
            if let Op::Call(fid, ref args) = insts[id as usize].op {
                if funcs[fid as usize].name == "dx.op.barrier" {
                    let mode = args.get(1).and_then(|&v| m.int_value(v)).unwrap_or(0) as u32;
                    if mode & 1 != 0 {
                        audit.sync_barriers += 1;
                        block_has_sync_barrier[b] = true;
                    } else {
                        audit.fence_barriers += 1;
                    }
                }
            }
        }
    }

    // Build DXIL CFG successors, post-dominators, and control-dependence regions.
    let mut succ: Vec<Vec<usize>> = vec![Vec::new(); nblocks];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); nblocks];
    for (b, blk) in blocks.iter().enumerate() {
        match blk.term {
            Some(Term::Br(t)) => {
                succ[b].push(t);
                preds[t].push(b);
            }
            Some(Term::CondBr(_, t, f)) => {
                succ[b].push(t);
                preds[t].push(b);
                if f != t {
                    succ[b].push(f);
                    preds[f].push(b);
                }
            }
            Some(Term::Ret) | None => {}
        }
    }

    let pdom = compute_postdom(&succ);
    let mut ctrl_region: Vec<Vec<bool>> = vec![Vec::new(); nblocks];
    for b in 0..nblocks {
        if matches!(blocks[b].term, Some(Term::CondBr(_, _, _))) {
            let mut seen = vec![false; nblocks];
            let mut stack = succ[b].clone();
            while let Some(u) = stack.pop() {
                if seen[u] || bit_is_set(&pdom[b], u) {
                    continue;
                }
                seen[u] = true;
                stack.extend(succ[u].iter().copied());
            }
            ctrl_region[b] = seen;
        }
    }

    // For each block `p` with Phis, collect which branch blocks `b` can steer execution
    // differently into `p`'s predecessors (i.e. `b` has some pred of `p` in its region or
    // `b` itself is a pred of `p` while not all preds come from one side).
    let mut phi_ctrl_branches: Vec<Vec<usize>> = vec![Vec::new(); nblocks];
    for p in 0..nblocks {
        if blocks[p].phis.is_empty() || preds[p].len() < 2 {
            continue;
        }
        for b in 0..nblocks {
            if ctrl_region[b].is_empty() {
                continue;
            }
            // If any predecessor of `p` is `b` itself or inside `ctrl_region[b]`,
            // then `b`'s branch condition can decide which incoming edge reaches `p`.
            let affects = preds[p]
                .iter()
                .any(|&pr| pr == b || ctrl_region[b].get(pr).copied().unwrap_or(false));
            if affects {
                phi_ctrl_branches[p].push(b);
            }
        }
    }

    // Compute exact Uniformity across all DXIL instructions (fixpoint).
    let single_host_wave = lowered_group <= host_wave;
    let lds_global: Option<u32> = globals
        .iter()
        .enumerate()
        .find(|(_, g)| g.space == 3)
        .map(|(i, _)| i as u32);

    // Identify instruction ids that hold a thread-in-group index in 0..lowered_group
    // (so `x >> 6` when `lowered_group <= 64` is provably constant 0 -> GroupUniform),
    // plus lane-bitmask `1 << WaveGetLaneIndex()` (always nonzero, single-bit).
    let mut is_thread_idx = vec![false; insts.len()];
    let mut is_wave_base = vec![false; insts.len()];
    let mut is_lane_idx = vec![false; insts.len()];
    let mut is_lane_bitmask = vec![false; insts.len()];
    for blk in blocks {
        for &id_u32 in &blk.body {
            let id = id_u32 as usize;
            let inst = &insts[id];
            match &inst.op {
                Op::Call(fid, args) => {
                    let Some(func) = funcs.get(*fid as usize) else {
                        continue;
                    };
                    let name = func.name.as_str();
                    if name == "dx.op.waveGetLaneIndex" {
                        is_thread_idx[id] = true;
                        is_lane_idx[id] = true;
                    } else if name == "dx.op.flattenedThreadIdInGroup.i32" {
                        is_thread_idx[id] = true;
                    } else if name == "dx.op.waveReadLaneFirst.i32" {
                        if let Some(&V::Inst(src)) = args.get(1) {
                            if matches!(insts[src as usize].op, Op::AtomicRmw(_, _, _)) {
                                is_wave_base[id] = true;
                            }
                        }
                    }
                }
                Op::Bin(Bin::Shl, lhs, V::Inst(rhs)) => {
                    if m.int_value(*lhs) == Some(1) && is_lane_idx[*rhs as usize] {
                        is_lane_bitmask[id] = true;
                    }
                }
                Op::Bin(Bin::Add, V::Inst(a), V::Inst(b)) => {
                    if (is_wave_base[*a as usize] && is_thread_idx[*b as usize])
                        || (is_wave_base[*b as usize] && is_thread_idx[*a as usize])
                    {
                        is_thread_idx[id] = true;
                    }
                }
                Op::Bin(Bin::And, V::Inst(a), k) | Op::Bin(Bin::And, k, V::Inst(a)) => {
                    if is_thread_idx[*a as usize] && m.int_value(*k).is_some() {
                        is_thread_idx[id] = true;
                    }
                }
                _ => {}
            }
        }
    }

    let mut unif = vec![Uniformity::GroupUniform; insts.len()];
    // True for SSA `i32` values provably equal to either `0` or `-1` across the whole group
    // (e.g. `WaveActiveBallot(GroupUniform).x` on full-wave groups, `Select(GroupUniform, -1, 0)`).
    // Testing `(all_or_none_mask & (1 << lane)) != 0` is provably GroupUniform!
    let mut is_group_all_or_none = vec![false; insts.len()];
    let mut is_group_masked_lane = vec![false; insts.len()];
    let val_u = |u: &[Uniformity], v: V| -> Uniformity {
        match v {
            V::Inst(i) => u[i as usize],
            V::Const(_) | V::Global(_) | V::Func(_) => Uniformity::GroupUniform,
        }
    };
    let val_all_or_none = |aon: &[bool], v: V| -> bool {
        match v {
            V::Inst(i) => aon[i as usize],
            V::Const(_) => matches!(m.int_value(v), Some(0) | Some(-1)),
            _ => false,
        }
    };

    for _iter in 0..32 {
        let mut changed = false;
        for (b, blk) in blocks.iter().enumerate() {
            // Phis
            let mut ctrl_u = Uniformity::GroupUniform;
            for &br_b in &phi_ctrl_branches[b] {
                if let Some(Term::CondBr(cond, _, _)) = blocks[br_b].term {
                    ctrl_u = ctrl_u.join(val_u(&unif, cond));
                }
            }
            for &id in &blk.phis {
                let mut nu = ctrl_u;
                if let Op::Phi(ref inc) = insts[id as usize].op {
                    for &(v, _) in inc {
                        nu = nu.join(val_u(&unif, v));
                    }
                }
                if nu > unif[id as usize] {
                    unif[id as usize] = nu;
                    changed = true;
                }
            }
            // Body
            for &id in &blk.body {
                let inst = &insts[id as usize];
                // Track all-or-none GroupUniform 32-bit masks (`0` or `-1`).
                let aon = match &inst.op {
                    Op::Select(c, a, b) => {
                        val_u(&unif, *c) == Uniformity::GroupUniform
                            && val_all_or_none(&is_group_all_or_none, *a)
                            && val_all_or_none(&is_group_all_or_none, *b)
                    }
                    Op::Extract(V::Inst(src), 0) => {
                        if let Op::Call(fid, ref args) = insts[*src as usize].op {
                            funcs.get(fid as usize).is_some_and(|f| f.name == "dx.op.waveActiveBallot")
                                && (single_host_wave
                                    || (lowered_group % host_wave == 0
                                        && args.get(1).is_some_and(|&a| {
                                            val_u(&unif, a) == Uniformity::GroupUniform
                                        })))
                        } else {
                            false
                        }
                    }
                    Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => {
                        val_all_or_none(&is_group_all_or_none, *a)
                            && val_all_or_none(&is_group_all_or_none, *b)
                    }
                    _ => false,
                };
                if aon != is_group_all_or_none[id as usize] {
                    is_group_all_or_none[id as usize] = aon;
                    changed = true;
                }
                let gml = match &inst.op {
                    Op::Bin(Bin::And, a, V::Inst(b)) if is_lane_bitmask[*b as usize] => {
                        val_all_or_none(&is_group_all_or_none, *a)
                    }
                    Op::Bin(Bin::And, V::Inst(a), b) if is_lane_bitmask[*a as usize] => {
                        val_all_or_none(&is_group_all_or_none, *b)
                    }
                    _ => false,
                };
                if gml != is_group_masked_lane[id as usize] {
                    is_group_masked_lane[id as usize] = gml;
                    changed = true;
                }

                let nu = match &inst.op {
                    Op::Bin(Bin::LShr, V::Inst(lhs), rhs)
                        if lowered_group <= 64
                            && is_thread_idx[*lhs as usize]
                            && m.int_value(*rhs).is_some_and(|s| s >= 6) =>
                    {
                        // For group <= 64, thread_id_in_group >> 6 is identically 0.
                        Uniformity::GroupUniform
                    }
                    Op::Cmp(p, V::Inst(a), b)
                        if matches!(*p, 32 | 33)
                            && m.int_value(*b) == Some(0)
                            && (is_group_masked_lane[*a as usize]
                                || is_lane_bitmask[*a as usize]) =>
                    {
                        // `(all_or_none_group_mask & (1 << lane)) != 0` (or `(1 << lane) != 0`)
                        // has identical boolean result across every thread in the group!
                        Uniformity::GroupUniform
                    }
                    Op::Cmp(p, a, V::Inst(b))
                        if matches!(*p, 32 | 33)
                            && m.int_value(*a) == Some(0)
                            && (is_group_masked_lane[*b as usize]
                                || is_lane_bitmask[*b as usize]) =>
                    {
                        Uniformity::GroupUniform
                    }
                    Op::Bin(_, a, b) | Op::BinStrict(_, a, b) | Op::FDivArcp(a, b) | Op::Cmp(_, a, b) => {
                        val_u(&unif, *a).join(val_u(&unif, *b))
                    }
                    Op::Cast(_, a) | Op::Extract(a, _) => val_u(&unif, *a),
                    Op::Select(c, a, b) => {
                        val_u(&unif, *c).join(val_u(&unif, *a)).join(val_u(&unif, *b))
                    }
                    Op::Gep(_, ptr, idxs) => {
                        let mut acc = val_u(&unif, *ptr);
                        for &ix in idxs {
                            acc = acc.join(val_u(&unif, ix));
                        }
                        acc
                    }
                    Op::Load(ptr) => {
                        // LDS load at a GroupUniform index is GroupUniform;
                        // LDS load at a WaveUniform index (e.g. per-console-wave exchange
                        // slot when group > 64) is WaveUniform!
                        let pu = val_u(&unif, *ptr);
                        let is_lds = match *ptr {
                            V::Inst(pi) => match &insts[pi as usize].op {
                                Op::Gep(_, V::Global(g), _) => lds_global == Some(*g),
                                _ => false,
                            },
                            V::Global(g) => lds_global == Some(g),
                            _ => false,
                        };
                        if is_lds { pu } else { pu }
                    }
                    Op::Store(_, _) => Uniformity::GroupUniform,
                    Op::AtomicRmw(_, _, _) | Op::CmpXchg(_, _, _) => Uniformity::LaneVarying,
                    Op::Phi(_) => unif[id as usize],
                    Op::Call(fid, args) => {
                        let name = funcs[*fid as usize].name.as_str();
                        if name == "dx.op.waveGetLaneIndex"
                            || name.starts_with("dx.op.threadId")
                            || name.starts_with("dx.op.flattenedThreadIdInGroup")
                            || name.starts_with("dx.op.atomic")
                        {
                            Uniformity::LaneVarying
                        } else if name.starts_with("dx.op.waveReadLaneFirst") {
                            let src_u = args
                                .get(1)
                                .map_or(Uniformity::WaveUniform, |&a| val_u(&unif, a));
                            if single_host_wave || src_u == Uniformity::GroupUniform {
                                Uniformity::GroupUniform
                            } else {
                                Uniformity::WaveUniform
                            }
                        } else if name.starts_with("dx.op.waveReadLaneAt") {
                            let src_u = args
                                .get(1)
                                .map_or(Uniformity::WaveUniform, |&a| val_u(&unif, a));
                            let lane_u = args
                                .get(2)
                                .map_or(Uniformity::WaveUniform, |&a| val_u(&unif, a));
                            if single_host_wave
                                || (src_u == Uniformity::GroupUniform
                                    && lane_u == Uniformity::GroupUniform)
                            {
                                Uniformity::GroupUniform
                            } else {
                                Uniformity::WaveUniform
                            }
                        } else if name == "dx.op.waveActiveBallot" {
                            let cond_u = args
                                .get(1)
                                .map_or(Uniformity::WaveUniform, |&a| val_u(&unif, a));
                            // On a full-wave thread group (lowered_group % host_wave == 0),
                            // WaveActiveBallot(GroupUniform) returns 0xFFFFFFFF in every wave
                            // when true and 0 in every wave when false -> GroupUniform!
                            if single_host_wave
                                || (lowered_group % host_wave == 0
                                    && cond_u == Uniformity::GroupUniform)
                            {
                                Uniformity::GroupUniform
                            } else {
                                Uniformity::WaveUniform
                            }
                        } else if name.starts_with("dx.op.wave")
                            || name.starts_with("dx.op.quad")
                        {
                            if single_host_wave {
                                Uniformity::GroupUniform
                            } else {
                                Uniformity::WaveUniform
                            }
                        } else if name.starts_with("dx.op.groupId")
                            || name == "dx.op.waveGetLaneCount"
                            || name == "dx.op.barrier"
                        {
                            Uniformity::GroupUniform
                        } else {
                            // Loads, math, handles, etc.: join of all args.
                            let mut acc = Uniformity::GroupUniform;
                            for &a in args {
                                acc = acc.join(val_u(&unif, a));
                            }
                            acc
                        }
                    }
                };
                if nu > unif[id as usize] {
                    unif[id as usize] = nu;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Risk A1: Any CondBr with non-GroupUniform condition whose control-dependence
    // region contains a GroupSync barrier (mode & 1 != 0).
    for b in 0..nblocks {
        let Some(Term::CondBr(cond, _, _)) = blocks[b].term else {
            continue;
        };
        let cu = val_u(&unif, cond);
        if cu == Uniformity::GroupUniform {
            continue;
        }
        let mut hit_barriers = Vec::new();
        for (u, &in_reg) in ctrl_region[b].iter().enumerate() {
            if in_reg && block_has_sync_barrier[u] {
                hit_barriers.push(u);
            }
        }
        if !hit_barriers.is_empty() {
            let sample: Vec<String> = hit_barriers.iter().take(3).map(|u| format!("bb{u}")).collect();
            audit.risk_a1_barriers.push(format!(
                "br=bb{b}({})->sync@{}({}{})",
                cu.label(),
                sample.join(","),
                hit_barriers.len(),
                if ctrl_region[b][b] { ",loop" } else { "" }
            ));
        }
    }

    // Risk A2: Stripped-skip / widened unsafe loops + multi-wave exchange (>64 threads).
    audit.risk_a2_loops.extend(cap.stripped_non_uniform_loops.iter().cloned());
    if cap.used_exchange && !cap.used_local_waves && !cap.exchange_small && console_group > 64 {
        audit.risk_a2_loops.push(format!(
            "multi_wave_exchange(group={},widen={})",
            console_group, cap.widened_branches
        ));
    }

    // Also count lock-free CAS retries in DXIL for transparency.
    for blk in blocks {
        for &id in &blk.body {
            if matches!(insts[id as usize].op, Op::CmpXchg(_, _, _)) {
                audit.info_cas_retries += 1;
            }
            if let Op::Call(fid, _) = insts[id as usize].op {
                if funcs[fid as usize].name.contains("CompareExchange") {
                    audit.info_cas_retries += 1;
                }
            }
        }
    }

    audit
}

fn compute_postdom(succ: &[Vec<usize>]) -> Vec<Vec<u64>> {
    let n = succ.len();
    let words = n.div_ceil(64).max(1);
    let full = vec![u64::MAX; words];
    let mut pdom: Vec<Vec<u64>> = (0..n)
        .map(|b| {
            if succ[b].is_empty() {
                let mut v = vec![0u64; words];
                v[b / 64] |= 1u64 << (b % 64);
                v
            } else {
                full.clone()
            }
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            if succ[b].is_empty() {
                continue;
            }
            let mut v = full.clone();
            for &t in &succ[b] {
                for w in 0..words {
                    v[w] &= pdom[t][w];
                }
            }
            v[b / 64] |= 1u64 << (b % 64);
            if v != pdom[b] {
                pdom[b] = v;
                changed = true;
            }
        }
    }
    pdom
}

#[inline]
fn bit_is_set(bits: &[u64], idx: usize) -> bool {
    (bits[idx / 64] >> (idx % 64)) & 1 != 0
}

/// Natural loops of console IR `p` using `st.exits`: returns `(header, body_blocks)` pairs.
fn console_natural_loops(p: &Program, st: &Structured) -> Vec<(usize, HashSet<usize>)> {
    let n = p.blocks.len();
    let order = crate::ir::reverse_postorder(&p.blocks);
    let mut rpo = vec![usize::MAX; n];
    for (idx, &b) in order.iter().enumerate() {
        rpo[b] = idx;
    }
    let idom = crate::ir::idoms(&p.blocks, &order, &rpo);
    let dominates = |a: usize, mut b: usize| -> bool {
        while b != usize::MAX {
            if b == a {
                return true;
            }
            let next = idom[b];
            if next == b {
                break;
            }
            b = next;
        }
        false
    };
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut back_edges: Vec<(usize, usize)> = Vec::new();
    for (b, e) in st.exits.iter().enumerate() {
        let mut add = |t: usize| {
            preds[t].push(b);
            if rpo[b] != usize::MAX && dominates(t, b) {
                back_edges.push((b, t));
            }
        };
        match *e {
            LaneExit::Jump(t) => add(t),
            LaneExit::Branch { taken, not_taken, .. } => {
                add(taken);
                if not_taken != taken {
                    add(not_taken);
                }
            }
            LaneExit::End | LaneExit::Indirect => {}
        }
    }
    let mut by_header: HashMap<usize, HashSet<usize>> = HashMap::new();
    for (latch, header) in back_edges {
        let body = by_header.entry(header).or_default();
        body.insert(header);
        if body.insert(latch) {
            let mut q = VecDeque::new();
            q.push_back(latch);
            while let Some(u) = q.pop_front() {
                for &pr in &preds[u] {
                    if body.insert(pr) {
                        q.push_back(pr);
                    }
                }
            }
        }
    }
    let mut out: Vec<_> = by_header.into_iter().collect();
    out.sort_by_key(|(h, _)| *h);
    out
}

/// Build a def-map from console IR `Value -> (block, Option<inst_idx>)` (`None` = Phi).
fn build_def_map(p: &Program) -> HashMap<Value, (usize, Option<usize>)> {
    let mut map = HashMap::new();
    for (b, blk) in p.blocks.iter().enumerate() {
        for phi in &blk.phis {
            map.insert(phi.value, (b, None));
        }
        for (ii, inst) in blk.insts.iter().enumerate() {
            for &(_, w) in &inst.writes {
                map.insert(w, (b, Some(ii)));
            }
        }
    }
    map
}

fn exit_seed_values(st: &Structured, b: usize) -> Vec<Value> {
    let mut out = Vec::new();
    if let LaneExit::Branch { when, .. } = st.exits[b] {
        let mut work = vec![when];
        let mut seen = HashSet::new();
        while let Some(bl) = work.pop() {
            if !seen.insert(bl) {
                continue;
            }
            for a in st.bools.support(bl) {
                match a {
                    Atom::Lane(v) | Atom::Uniform(v) | Atom::Opaque(v) | Atom::Quad(v) => {
                        out.push(v);
                    }
                    Atom::Phi(id) => {
                        out.push(id);
                        if let Some(edges) = st.phi_masks.get(&id) {
                            work.extend(edges.iter().copied());
                        }
                    }
                    Atom::Constant(_) => {}
                }
            }
        }
    }
    out
}

fn is_value_loop_invariant(
    root: Value,
    body: &HashSet<usize>,
    p: &Program,
    defs: &HashMap<Value, (usize, Option<usize>)>,
) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        if !seen.insert(v) {
            continue;
        }
        let Some(&(b, ii)) = defs.get(&v) else {
            continue;
        };
        if !body.contains(&b) {
            continue;
        }
        match ii {
            None => {
                // Phi inside loop body: not invariant (unless all args equal, conservative false).
                return false;
            }
            Some(idx) => {
                let inst = &p.blocks[b].insts[idx];
                // Memory loads/atomics inside the loop are not invariant.
                let n = inst.name();
                if matches!(
                    inst.fields,
                    Fields::Ds { .. }
                        | Fields::Buffer { .. }
                        | Fields::Image { .. }
                        | Fields::Flat { .. }
                        | Fields::Smem { .. }
                ) && !(n.starts_with("ds_swizzle") || n.contains("permute"))
                {
                    return false;
                }
                for &(r, rv) in &inst.reads {
                    if matches!(r, Reg::S(c) if c == crate::ir::EXEC || c == crate::ir::EXEC + 1) {
                        continue;
                    }
                    stack.push(rv);
                }
            }
        }
    }
    true
}

fn mem_addr_values(inst: &IrInst) -> Vec<Value> {
    let mut out = Vec::new();
    let mut push_op = |op: &Operand| match *op {
        Operand::Vector { reg, .. } => {
            if let Some(v) = inst.read(Reg::V(reg)) {
                out.push(v);
            }
        }
        Operand::Scalar { code, .. } if code != crate::gfx10::NULL => {
            if let Some(v) = inst.read(Reg::S(code)) {
                out.push(v);
            }
        }
        _ => {}
    };
    match &inst.fields {
        Fields::Ds { addr, .. } => {
            if let Some(a) = addr {
                push_op(a);
            }
        }
        Fields::Buffer { addr, soffset, .. } => {
            push_op(addr);
            push_op(soffset);
        }
        Fields::Flat { addr, saddr, .. } => {
            if let Some(a) = addr {
                push_op(a);
            }
            if let Some(s) = saddr {
                push_op(s);
            }
        }
        Fields::Smem { soffset, .. } => {
            push_op(soffset);
        }
        _ => {}
    }
    out
}

/// Risk B: Find loops whose exit depends on a loop-invariant LDS/global/buffer load
/// (spinning waiting for another wave to write a flag) or a lock-acquire CAS spin
/// (spinning waiting for another wave to release a lock).
fn find_console_spin_loops(p: &Program, st: &Structured, multi_host_wave: bool) -> Vec<String> {
    let loops = console_natural_loops(p, st);
    if loops.is_empty() {
        return Vec::new();
    }
    let defs = build_def_map(p);
    let mut out = Vec::new();

    for (header, body) in &loops {
        // Collect all exit branches of this loop (branches inside `body` with an edge leaving `body`).
        let mut exit_seeds = Vec::new();
        for &b in body {
            if let LaneExit::Branch { taken, not_taken, .. } = st.exits[b] {
                if !body.contains(&taken) || !body.contains(&not_taken) {
                    exit_seeds.extend(exit_seed_values(st, b));
                }
            }
        }
        if exit_seeds.is_empty() {
            continue;
        }
        // Check whether an exit condition directly depends on a loop-carried induction
        // variable (non-memory counter phi incremented inside the loop), which means the
        // invariant load is only a loop bound (not a spin-wait polling a flag).
        let has_induction_counter = {
            let mut seen_iv = HashSet::new();
            let mut st_iv = exit_seeds.clone();
            let mut found_iv = false;
            while let Some(v) = st_iv.pop() {
                if !seen_iv.insert(v) {
                    continue;
                }
                let Some(&(b, ii)) = defs.get(&v) else {
                    continue;
                };
                if !body.contains(&b) {
                    continue;
                }
                match ii {
                    None if b == *header => {
                        if let Some(phi) = p.blocks[b].phis.iter().find(|ph| ph.value == v) {
                            // If a back-edge arg is produced by a pure integer add/sub inside `body`
                            // from this phi itself, it's an induction counter.
                            for &a in &phi.args {
                                if let Some(&(ab, Some(ai))) = defs.get(&a) {
                                    if body.contains(&ab) {
                                        let an = p.blocks[ab].insts[ai].name();
                                        if (an.contains("add") || an.contains("sub"))
                                            && p.blocks[ab].insts[ai]
                                                .reads
                                                .iter()
                                                .any(|r| r.1 == v)
                                        {
                                            found_iv = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None => {}
                    Some(idx) => {
                        let inst = &p.blocks[b].insts[idx];
                        if !matches!(
                            inst.fields,
                            Fields::Ds { .. }
                                | Fields::Buffer { .. }
                                | Fields::Image { .. }
                                | Fields::Flat { .. }
                                | Fields::Smem { .. }
                        ) {
                            for &(r, rv) in &inst.reads {
                                if !matches!(r, Reg::S(c) if c == crate::ir::EXEC || c == crate::ir::EXEC + 1)
                                {
                                    st_iv.push(rv);
                                }
                            }
                        }
                    }
                }
            }
            found_iv
        };

        // Trace backward inside `body` from `exit_seeds`.
        let mut seen = HashSet::new();
        let mut stack = exit_seeds;
        let mut found_spin_kind: Option<String> = None;

        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            let Some(&(b, ii)) = defs.get(&v) else {
                continue;
            };
            if !body.contains(&b) {
                continue;
            }
            match ii {
                None => {
                    if let Some(phi) = p.blocks[b].phis.iter().find(|ph| ph.value == v) {
                        for &a in &phi.args {
                            stack.push(a);
                        }
                    }
                }
                Some(idx) => {
                    let inst = &p.blocks[b].insts[idx];
                    let n = inst.name();
                    let is_lds_read = n.starts_with("ds_read");
                    let is_mem_load = n.starts_with("buffer_load")
                        || n.starts_with("global_load")
                        || n.starts_with("s_load")
                        || n.starts_with("s_buffer_load");
                    let is_cas = n.contains("cmpswap") || n.contains("cmpst");

                    if (is_lds_read && multi_host_wave && !has_induction_counter)
                        || (is_mem_load && !has_induction_counter)
                    {
                        let addrs = mem_addr_values(inst);
                        let inv_addr = addrs
                            .iter()
                            .all(|&av| is_value_loop_invariant(av, body, p, &defs));
                        // If a loop's exit reads a loop-invariant address, check if the loop
                        // writes to that address itself (self-update) or only reads it (wait for
                        // another wave!).
                        if inv_addr {
                            let kind = if is_lds_read { "spin_lds" } else { "spin_mem" };
                            // Exclude if this loop also has a loop-carried non-load write that
                            // advances; still report if invariant load feeds exit directly.
                            // Double check whether `v` is NOT just a constant bound loaded inside
                            // the loop (e.g. `s_buffer_load` of a CBV constant or read-only SRV
                            // inside loop body!).
                            let is_cbv_or_ro = n.starts_with("s_buffer_load")
                                || n.starts_with("s_load")
                                || (is_lds_read
                                    && !p.blocks.iter().any(|blk| {
                                        blk.insts.iter().any(|ins| {
                                            matches!(ins.fields, Fields::Ds { .. })
                                                && !ins.name().starts_with("ds_read")
                                                && !ins.name().starts_with("ds_swizzle")
                                                && !ins.name().contains("permute")
                                        })
                                    }));
                            if !is_cbv_or_ro {
                                // Check whether the same loop body writes/atomics LDS (if LDS read)
                                // or whether another part of the shader writes LDS/mem concurrently.
                                // A true spin-wait reads a location written WITHOUT a barrier
                                // between the writer and the reader (or written by another wave).
                                // Note: if there is an `s_barrier` inside the loop, waves synchronize
                                // each round (not a spin-wait).
                                let has_barrier_in_loop = body.iter().any(|&lb| {
                                    p.blocks[lb].insts.iter().any(|i| i.name() == "s_barrier")
                                });
                                // Also check whether the loop has a non-memory monotonic exit or
                                // a CAS in the same loop (CAS retry reads old value from same
                                // invariant address, then tries cmpswap!).
                                let has_cas_in_loop = body.iter().any(|&lb| {
                                    p.blocks[lb]
                                        .insts
                                        .iter()
                                        .any(|i| i.name().contains("cmpswap") || i.name().contains("cmpst"))
                                });
                                if !has_barrier_in_loop && !has_cas_in_loop {
                                    // Check if the load is an LDS read whose LDS slot is written
                                    // ONLY before the loop (read-only inside loop = constant bound
                                    // like `LDS[12]` capacity in CS_DefragHeap!).
                                    let written_in_or_concurrent = if is_lds_read {
                                        // Flag if LDS is written inside this loop, OR if any LDS
                                        // write in the shader is NOT strictly before an `s_barrier`
                                        // that precedes the loop (catches inter-wave producer/consumer
                                        // LDS spin-waits across sibling branches too!).
                                        let written_in_loop = body.iter().any(|&lb| {
                                            p.blocks[lb].insts.iter().any(|i| {
                                                matches!(i.fields, Fields::Ds { .. })
                                                    && !i.name().starts_with("ds_read")
                                                    && !i.name().starts_with("ds_swizzle")
                                                    && !i.name().contains("permute")
                                            })
                                        });
                                        // Also check if any LDS write exists in a block that does not
                                        // reach `header` ONLY through an `s_barrier` (e.g. a sibling
                                        // wave's branch executing concurrently with this loop).
                                        let has_barrier_before = p.blocks.iter().any(|blk| {
                                            blk.insts.iter().any(|i| i.name() == "s_barrier")
                                        });
                                        written_in_loop || !has_barrier_before
                                    } else {
                                        // For buffer/global loads, flag if shader writes global/buffer
                                        // AND the load has `glc` or `slc` (coherent spin-wait load).
                                        let has_global_write = p.blocks.iter().any(|blk| {
                                            blk.insts.iter().any(|i| {
                                                i.name().contains("store") || i.name().contains("atomic")
                                            })
                                        });
                                        let glc = match &inst.fields {
                                            Fields::Buffer { cache, .. } | Fields::Flat { cache, .. } => {
                                                cache.glc || cache.slc
                                            }
                                            _ => false,
                                        };
                                        has_global_write && glc
                                    };
                                    if written_in_or_concurrent {
                                        found_spin_kind = Some(format!(
                                            "{kind}@0x{:x}(hdr=bb{header})",
                                            inst.machine.offset
                                        ));
                                    }
                                }
                            }
                        }
                    } else if is_cas {
                        // Lock-acquire CAS spin vs lock-free RMW CAS retry:
                        // In lock-acquire (`while (cas(lock, 0, 1) != 0) {}`), BOTH the
                        // expected value and the desired value are loop-invariant constants!
                        // In lock-free RMW (`do { old = cas(addr, expected, f(expected)); }`),
                        // the desired (or expected) value is loop-varying!
                        let data_vals: Vec<Value> = match &inst.fields {
                            Fields::Ds { data, .. } => data
                                .iter()
                                .filter_map(|op| match *op {
                                    Operand::Vector { reg, .. } => inst.read(Reg::V(reg)),
                                    _ => None,
                                })
                                .collect(),
                            Fields::Buffer { data: Some(Operand::Vector { reg, .. }), .. } => {
                                [inst.read(Reg::V(*reg)), inst.read(Reg::V(reg.wrapping_add(1)))]
                                    .into_iter()
                                    .flatten()
                                    .collect()
                            }
                            _ => Vec::new(),
                        };
                        let all_data_inv = !data_vals.is_empty()
                            && data_vals
                                .iter()
                                .all(|&dv| is_value_loop_invariant(dv, body, p, &defs));
                        if all_data_inv {
                            found_spin_kind = Some(format!(
                                "spin_lock_cas@0x{:x}(hdr=bb{header})",
                                inst.machine.offset
                            ));
                        }
                    }

                    for &(r, rv) in &inst.reads {
                        if matches!(r, Reg::S(c) if c == crate::ir::EXEC || c == crate::ir::EXEC + 1)
                        {
                            continue;
                        }
                        stack.push(rv);
                    }
                }
            }
        }

        if let Some(kind) = found_spin_kind {
            out.push(kind);
        }
    }
    out
}

/// Risk C: When wave width changed (64 -> 32 without exact 64-lane emulation),
/// find any loop whose exit condition depends on a wave-width-sensitive op.
fn find_console_width_dependent_loops(
    p: &Program,
    st: &Structured,
    res: &crate::resource::Resources,
) -> Vec<String> {
    let loops = console_natural_loops(p, st);
    if loops.is_empty() {
        return Vec::new();
    }
    let defs = build_def_map(p);
    let uniform = super::lower::lane_pairs::wave_uniform_vgprs(p, st);
    let mut out = Vec::new();

    for (header, body) in &loops {
        let mut exit_seeds = Vec::new();
        for &b in body {
            if let LaneExit::Branch { taken, not_taken, .. } = st.exits[b] {
                if !body.contains(&taken) || !body.contains(&not_taken) {
                    exit_seeds.extend(exit_seed_values(st, b));
                }
            }
        }
        let mut seen = HashSet::new();
        let mut stack = exit_seeds;
        let mut hit: Option<String> = None;

        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            let Some(&(b, ii)) = defs.get(&v) else {
                continue;
            };
            match ii {
                None => {
                    if let Some(phi) = p.blocks[b].phis.iter().find(|ph| ph.value == v) {
                        for &a in &phi.args {
                            stack.push(a);
                        }
                    }
                }
                Some(idx) => {
                    let inst = &p.blocks[b].insts[idx];
                    let n = inst.name();
                    let non_uniform_firstlane = n == "v_readfirstlane_b32"
                        && !inst
                            .writes
                            .first()
                            .is_some_and(|w| res.waterfall.reads.contains(&w.1))
                        && match &inst.fields {
                            Fields::Valu(vf) => match vf.src.first() {
                                Some(&Operand::Vector { reg, .. }) => {
                                    inst.read(Reg::V(reg)).is_none_or(|x| !uniform.contains(&x))
                                }
                                _ => false,
                            },
                            _ => false,
                        };
                    let width_sensitive = n.starts_with("v_mbcnt")
                        || n == "s_bcnt1_i32_b64"
                        || n == "s_ff1_i32_b64"
                        || n == "s_flbit_i32_b64"
                        || n == "v_readlane_b32"
                        || n == "v_writelane_b32"
                        || non_uniform_firstlane
                        || n.starts_with("ds_permute")
                        || n.starts_with("ds_bpermute");
                    if width_sensitive {
                        hit = Some(format!("{n}@0x{:x}(hdr=bb{header})", inst.machine.offset));
                        break;
                    }
                    for &(r, rv) in &inst.reads {
                        if matches!(r, Reg::S(c) if c == crate::ir::EXEC || c == crate::ir::EXEC + 1)
                        {
                            continue;
                        }
                        stack.push(rv);
                    }
                }
            }
        }

        if let Some(h) = hit {
            out.push(h);
        }
    }
    out
}

/// Risk A2 helper: in stripped-skip or widened forms, detect loops whose exit
/// depends on a lane compare (`Atom::Lane`) or `wave_any` where an inactive
/// console wave entering the loop can fail to terminate.
fn find_stripped_unsafe_loops(p: &Program, st: &Structured, attempt: &str) -> Vec<String> {
    let loops = console_natural_loops(p, st);
    let mut out = Vec::new();
    for (header, body) in &loops {
        // Check if the loop header is guarded (some lanes inactive when entering).
        let guarded_loop = body.iter().any(|&b| {
            st.guards[b].iter().any(|g| g.is_some())
        });
        if !guarded_loop {
            continue;
        }
        // Check if any loop exit branch tests a lane-varying condition or widened wave_any
        // OR tests a scalar derived from v_readlane / v_readfirstlane inside the loop.
        let defs = build_def_map(p);
        for &b in body {
            let LaneExit::Branch { taken, not_taken, when } = st.exits[b] else {
                continue;
            };
            if body.contains(&taken) && body.contains(&not_taken) {
                continue;
            }
            let atoms = st.bools.support(when);
            let lane_exit = atoms.iter().any(|a| !matches!(a, Atom::Uniform(_)));
            // Also check if a uniform exit depends on v_readlane / v_readfirstlane inside `body`.
            let mut scalar_from_lane = false;
            if !lane_exit {
                let mut stack = exit_seed_values(st, b);
                let mut seen = HashSet::new();
                while let Some(v) = stack.pop() {
                    if !seen.insert(v) {
                        continue;
                    }
                    if let Some(&(db, Some(idx))) = defs.get(&v) {
                        if body.contains(&db) {
                            let n = p.blocks[db].insts[idx].name();
                            if matches!(n, "v_readlane_b32" | "v_readfirstlane_b32") {
                                scalar_from_lane = true;
                                break;
                            }
                            for &(r, rv) in &p.blocks[db].insts[idx].reads {
                                if !matches!(r, Reg::S(c) if c == crate::ir::EXEC || c == crate::ir::EXEC + 1) {
                                    stack.push(rv);
                                }
                            }
                        }
                    } else if let Some(&(db, None)) = defs.get(&v) {
                        if body.contains(&db) {
                            if let Some(phi) = p.blocks[db].phis.iter().find(|ph| ph.value == v) {
                                stack.extend(phi.args.iter().copied());
                            }
                        }
                    }
                }
            }
            if lane_exit || scalar_from_lane {
                out.push(format!(
                    "stripped_loop({attempt},hdr=bb{header},exit=bb{b},{})",
                    if scalar_from_lane { "scalar_from_lane" } else { "lane_exit" }
                ));
                break;
            }
        }
    }
    out
}
