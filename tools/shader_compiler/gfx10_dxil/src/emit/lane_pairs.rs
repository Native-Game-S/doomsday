//! Dual-lane-pair lowering for console wave64 compute shaders on 32-lane hosts.
//!
//! Each host Wave32 thread executes TWO console lanes of the same console Wave64:
//! - Half 0: console lane `l = WaveGetLaneIndex()` (`0..31`)
//! - Half 1: console lane `l + 32` (`32..63`)
//!
//! Therefore, one host Wave32 IS one entire console Wave64 (`numthreads(ceil(G/64)*32, 1, 1)`):
//! - Console `EXEC` (64-bit) is kept as an exact `(exec_lo, exec_hi)` uniform `i32` pair.
//! - Every console control-flow branch (`s_cbranch_scc0/1`, `execz/nz`, `vccz/nz`) is
//!   100% wave-uniform across all 32 host lanes: zero `structure.rs` widening, zero
//!   stripped-skip empty-EXEC loops, zero extra group barriers, zero extra LDS dwords.
//! - Every cross-half operation (`v_cmp*`, `v_cmpx*`, `v_readlane`, `v_writelane`,
//!   `v_readfirstlane`, `v_mbcnt_lo/hi`, `ds_bpermute`, `s_bcnt1`, `s_ff1`, `s_flbit`,
//!   whole-wave reductions including `v_add_f16` / `v_add_f64`) executes bit-exactly
//!   within the single host Wave32 using native SM 6.6 wave intrinsics.
//! - Intra-wave LDS accesses execute sequentially in the same Wave32 with a TGSM memory
//!   fence (`dx.op.barrier(80, 8)`, NO group sync bit) after writes/atomics, and guarded
//!   `ds_read` prevents inactive lanes from touching out-of-bounds LDS addresses.

use std::collections::{HashMap, HashSet, VecDeque};

use super::super::bitcode::{Attr, Bin, Cast, Term, V, pred};
use super::super::shader::flags;
use super::{Lower, Lowered, LoweredIr, Parts, Stop, Val, Why, rayquery, unsupported};
use crate::ShaderError;
use crate::gfx10::{Fields, NULL, Operand};
use crate::io::Input;
use crate::ir::{EXEC, Exit, Inst, M0, PARKED, Program, Reg, VCC, Value};
use crate::native::{HwStage, NativeProgram, StageIo};
use crate::resource::Resources;
use crate::structure::Structured;

/// Per-half execution guard status for a console instruction in lane-pair mode.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HalfGuard {
    /// All 32 console lanes in this half are statically active (`EXEC` word == `-1`).
    Full,
    /// Dynamic per-lane active predicate (`(EXEC_word & lane_mask) != 0`).
    Cond(V),
    /// All 32 console lanes in this half are statically inactive (`EXEC` word == `0`).
    Dead,
}

/// Per-lowering state for 2-to-1 console Wave64 -> host Wave32 lowering.
pub(super) struct LanePairState {
    pub(super) vals_hi: HashMap<Value, Val>,
    pub(super) floats_hi: HashMap<Value, V>,
    pub(super) rq_comm_cur_hi: Vec<[V; rayquery::RQ_COMM_MAX_SLOTS]>,
    pub(super) rq_comm_out_hi: Vec<Option<Vec<[V; rayquery::RQ_COMM_MAX_SLOTS]>>>,
    pub(super) rq_comm_phis_hi: Vec<(usize, usize, usize, V)>,
    pub(super) walk_exit_overrides_hi: HashMap<(usize, usize, Reg), V>,
    pub(super) data_phis_hi: Vec<(V, usize, usize)>,
    pub(super) cur_half: u8,
    pub(super) cur_guard: Option<V>,
    pub(super) host_lane: V,
    pub(super) lane_mask: V,
    pub(super) lane_below_mask: V,
    pub(super) waterfall_tainted: HashSet<Value>,
    /// For each console IR SSA `Value(id)`, the maximum instruction index in its
    /// defining block where it is read, or `u32::MAX` if read in another block
    /// or by any phi. Used for O(1) batch escape queries in half-region batching.
    pub(super) val_max_use_in_def_blk: Vec<u32>,
}

/// Computes the set of VGPR SSA values provably uniform across all 64 lanes of a
/// console wave (identical in every active lane). Used both to decide whether
/// `v_readfirstlane_b32` requires 64-lane emulation and by the Wave32 auditor.
pub(crate) fn wave_uniform_vgprs(p: &Program, st: &Structured) -> HashSet<Value> {
    let is_mask = |v: Value| st.masks.contains_key(&v) || st.highs.contains_key(&v);
    let mut same: HashSet<Value> = HashSet::new();
    let order = crate::ir::reverse_postorder(&p.blocks);
    let all = super::all_lane_blocks(st).unwrap_or_else(|| vec![false; p.blocks.len()]);

    for _iter in 0..8 {
        let before = same.len();
        for &b in &order {
            let block = &p.blocks[b];
            let whole = block.preds.iter().all(|&q| all.get(q).copied().unwrap_or(false));
            for phi in &block.phis {
                if matches!(phi.reg, Reg::V(_))
                    && whole
                    && !phi.args.is_empty()
                    && phi.args.iter().all(|a| same.contains(a))
                {
                    same.insert(phi.value);
                }
            }
            for (i, inst) in block.insts.iter().enumerate() {
                if st.guards[b][i].is_some() {
                    continue;
                }
                let name = inst.name();
                let alike = match &inst.fields {
                    Fields::Valu(v)
                        if v.dpp.is_none()
                            && v.sdwa.is_none()
                            && !name.starts_with("v_mbcnt")
                            && !name.starts_with("v_cmpx")
                            && !name.contains("lane") =>
                    {
                        v.src.iter().all(|op| match *op {
                            Operand::Vector { reg, .. } => {
                                let read: Vec<Value> = inst
                                    .reads
                                    .iter()
                                    .filter(|r| matches!(r.0, Reg::V(x) if x >= reg))
                                    .map(|r| r.1)
                                    .collect();
                                !read.is_empty() && read.iter().all(|x| same.contains(x))
                            }
                            Operand::Scalar { code, .. } if code != NULL => inst
                                .read(Reg::S(code))
                                .is_none_or(|x| !is_mask(x) || same.contains(&x)),
                            _ => true,
                        })
                    }
                    Fields::Buffer {
                        addr,
                        offen,
                        idxen,
                        lds: false,
                        ..
                    } if name.contains("_load_") => {
                        if !*offen && !*idxen {
                            true
                        } else {
                            match *addr {
                                Operand::Vector { reg, dwords } => (0..dwords)
                                    .filter_map(|k| inst.read(Reg::V(reg + k)))
                                    .all(|x| same.contains(&x)),
                                _ => true,
                            }
                        }
                    }
                    Fields::Flat { addr, .. } if name.starts_with("global_load_") => match *addr {
                        Some(Operand::Vector { reg, dwords }) => (0..dwords)
                            .filter_map(|k| inst.read(Reg::V(reg + k)))
                            .all(|x| same.contains(&x)),
                        _ => true,
                    },
                    Fields::Ds { addr, .. } if name.starts_with("ds_read") => match *addr {
                        Some(Operand::Vector { reg, .. }) => {
                            inst.read(Reg::V(reg)).is_some_and(|x| same.contains(&x))
                        }
                        _ => true,
                    },
                    _ => false,
                };
                if alike {
                    same.extend(inst.writes.iter().filter(|w| w.0 != Reg::Scc).map(|w| w.1));
                }
            }
        }
        if same.len() == before {
            break;
        }
    }
    same
}

/// Returns `true` when a console Wave64 compute shader targeting a 32-lane host
/// (`host_max_wave() == 32`) requires 2-to-1 lane-pair lowering for exact
/// 64-lane wave / cross-lane / intra-wave LDS semantics.
pub(crate) fn needs_lane_pairs(
    native: &NativeProgram,
    p: &Program,
    st: &Structured,
    res: &Resources,
) -> bool {
    if native.stage != HwStage::Cs || !native.wave64 || super::host_max_wave() != 32 {
        return false;
    }
    let StageIo::Cs(cs) = native.io else {
        return false;
    };
    let group = cs.threads.iter().product::<u32>();
    // Groups of <= 32 threads fit completely inside a single native host Wave32.
    if group <= 32 {
        return false;
    }
    let lds_dwords = cs.lds_bytes() / 4;
    let uniform = wave_uniform_vgprs(p, st);

    let mut console_lanes = super::lane_constant_masks(st) || !st.wide.is_empty();
    let mut crosses_halves = console_lanes;

    for block in &p.blocks {
        for inst in &block.insts {
            let n = inst.name();
            if n.starts_with("v_mbcnt")
                || matches!(n, "v_readlane_b32" | "v_writelane_b32")
                || n.starts_with("ds_permute")
                || n.starts_with("ds_bpermute")
                || super::reads_mask_as_data(st, inst)
            {
                console_lanes = true;
                crosses_halves = true;
            } else if n == "v_readfirstlane_b32" {
                let is_waterfall = inst
                    .writes
                    .first()
                    .is_some_and(|w| res.waterfall.reads.contains(&w.1));
                let is_uniform_src = match &inst.fields {
                    Fields::Valu(v) => match v.src.first() {
                        Some(&Operand::Vector { reg, .. }) => {
                            inst.read(Reg::V(reg)).is_some_and(|x| uniform.contains(&x))
                        }
                        _ => true,
                    },
                    _ => true,
                };
                if !is_waterfall && !is_uniform_src {
                    console_lanes = true;
                    crosses_halves = true;
                }
            } else if n.starts_with("ds_swizzle")
                || n.contains("permute")
                || matches!(&inst.fields, Fields::Valu(v) if v.dpp.is_some())
            {
                console_lanes = true;
            }
        }
    }

    crosses_halves || (lds_dwords > 0 && (console_lanes || group <= 64))
}

/// Computes the set of scalar SSA values transitively tainted by waterfall
/// per-lane descriptor reads (`res.waterfall.reads`), which must carry distinct
/// DXIL values for half 0 and half 1.
fn compute_waterfall_tainted(p: &Program, res: &Resources) -> HashSet<Value> {
    let mut tainted: HashSet<Value> = res.waterfall.reads.iter().copied().collect();
    if tainted.is_empty() {
        return tainted;
    }
    let mut changed = true;
    while changed {
        changed = false;
        for blk in &p.blocks {
            for phi in &blk.phis {
                if matches!(phi.reg, Reg::S(c) if c != EXEC && c != EXEC + 1 && c != VCC && c != VCC + 1)
                    && phi.args.iter().any(|a| tainted.contains(a))
                    && tainted.insert(phi.value)
                {
                    changed = true;
                }
            }
            for inst in &blk.insts {
                if matches!(inst.fields, Fields::Sop { .. } | Fields::Smem { .. })
                    && inst.reads.iter().any(|r| tainted.contains(&r.1))
                {
                    for &(r, w) in &inst.writes {
                        if matches!(r, Reg::S(c) if c != EXEC && c != EXEC + 1 && c != VCC && c != VCC + 1)
                            && tainted.insert(w)
                        {
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    tainted
}

/// Lowers a console Wave64 compute shader via 2-to-1 lane-pair emulation on a 32-lane host.
pub(crate) fn lower_lane_pairs_ir(parts: &Parts) -> Result<LoweredIr, ShaderError> {
    let mut bad = HashMap::new();
    loop {
        match Lower::new_with_mode(parts, &bad, true).run_lane_pairs() {
            Ok(l) => return Ok(l),
            Err(Stop::Retry(v, why)) => {
                if bad.insert(v, why).is_some() {
                    return Err(ShaderError::Unsupported {
                        offset: 0,
                        what: "a phi that does not settle",
                    });
                }
            }
            Err(Stop::Fail(e)) => return Err(e),
        }
    }
}

pub(crate) fn lower_lane_pairs(parts: &Parts) -> Result<Lowered, ShaderError> {
    let mut ir = lower_lane_pairs_ir(parts)?;
    let rule = super::super::ei_fold::current_ei_fold_rule();
    if rule != super::super::ei_fold::EiFoldRule::None {
        super::super::ei_fold::apply_ei_fold(&mut ir.shader, &mut ir.root_srvs, rule, true)?;
    }
    #[cfg(test)]
    let nonuniform_handles = ir.shader.nonuniform_handles;
    #[cfg(test)]
    let wave_ops = ir.shader.flags & flags::WAVE_OPS != 0;
    Ok(Lowered {
        dxil: ir.shader.finish(),
        cmp_samplers: ir.cmp_samplers,
        root_cbvs: ir.root_cbvs,
        root_srvs: ir.root_srvs,
        root_uavs: ir.root_uavs,
        user_data: ir.user_data,
        samplers: ir.samplers,
        wave_size: ir.wave_size,
        #[cfg(test)]
        nonuniform_handles,
        #[cfg(test)]
        wave_ops,
    })
}

impl<'a> Lower<'a> {
    /// Swaps half-0 (`self.vals` / `self.floats` / RayQuery per-half state) with
    /// half-1 inside `self.lane_pair` in O(1) time.
    pub(super) fn lp_swap_half(&mut self) {
        let lp = self.lane_pair.as_mut().expect("lane_pair");
        std::mem::swap(&mut self.vals, &mut lp.vals_hi);
        std::mem::swap(&mut self.floats, &mut lp.floats_hi);
        std::mem::swap(&mut self.rq_comm_cur, &mut lp.rq_comm_cur_hi);
        std::mem::swap(&mut self.walk_exit_overrides, &mut lp.walk_exit_overrides_hi);
        lp.cur_half ^= 1;
    }

    /// Reads the current half's lane bit of 64-bit mask register `s[code:code+1]`.
    pub(super) fn lp_mask_bit(&mut self, inst: &Inst, code: u8) -> Result<V, Why> {
        if code == NULL {
            return Ok(self.s.m.bool(false));
        }
        let (cur_half, lane_mask) = {
            let lp = self.lane_pair.as_ref().expect("lane_pair");
            (lp.cur_half, lp.lane_mask)
        };
        let v = inst
            .read(Reg::S(code + cur_half))
            .ok_or("a lane-pair mask operand")?;
        let word = self.i32_of(v)?;
        Ok(self.lp_word_bit(word, lane_mask))
    }

    /// Reads the current half's lane bit from the low-dword `Value` of a 64-bit mask.
    pub(super) fn lp_value_bit(&mut self, lo_val: Value) -> Result<V, Why> {
        let (cur_half, lane_mask) = {
            let lp = self.lane_pair.as_ref().expect("lane_pair");
            (lp.cur_half, lp.lane_mask)
        };
        let target_val = if cur_half == 0 {
            lo_val
        } else {
            self.pair_high(lo_val).ok_or("a lane-pair high mask dword")?
        };
        let word = self.i32_of(target_val)?;
        Ok(self.lp_word_bit(word, lane_mask))
    }

    /// Tests `(word & lane_mask) != 0` in `self.cur`, folding `-1` -> `true`, `0` -> `false`,
    /// and `select(cond, -1, 0)` -> `cond` (preserving group uniformity for scalar masks).
    fn lp_word_bit(&mut self, word: V, lane_mask: V) -> V {
        if let Some(k) = self.s.m.int_value(word) {
            if k == -1 {
                return self.s.m.bool(true);
            }
            if k == 0 {
                return self.s.m.bool(false);
            }
        }
        if let V::Inst(id) = word
            && let super::super::bitcode::Op::Select(cond, a, b) =
                self.s.m.insts_slice()[id as usize].op
        {
            let (ka, kb) = (self.s.m.int_value(a), self.s.m.int_value(b));
            if ka == Some(-1) && kb == Some(0) {
                return cond;
            }
            if ka == Some(0) && kb == Some(-1) {
                let t = self.s.m.bool(true);
                return self.s.m.bin(self.cur, Bin::Xor, cond, t);
            }
        }
        let c = self.cur;
        let masked = self.s.m.bin(c, Bin::And, word, lane_mask);
        let zero = self.s.m.i32(0);
        self.s.m.cmp(c, pred::NE, masked, zero)
    }

    /// Computes the per-half execution guard status (`Full`, `Cond(g)`, or `Dead`)
    /// from an explicit `EXEC` half SSA value.
    fn lp_half_guard_of(&mut self, ev: Option<Value>) -> Result<HalfGuard, Why> {
        let Some(ev) = ev else {
            return Ok(HalfGuard::Full);
        };
        let word = self.i32_of(ev)?;
        match self.s.m.int_value(word) {
            Some(-1) => Ok(HalfGuard::Full),
            Some(0) => Ok(HalfGuard::Dead),
            _ => {
                let lane_mask = self.lane_pair.as_ref().expect("lane_pair").lane_mask;
                let bit = self.lp_word_bit(word, lane_mask);
                match self.s.m.int_value(bit) {
                    Some(0) => Ok(HalfGuard::Dead),
                    Some(_) => Ok(HalfGuard::Full),
                    None => Ok(HalfGuard::Cond(bit)),
                }
            }
        }
    }

    /// Computes the per-lane `Option<V>` guard for `inst` in half `half` (`0` or `1`)
    /// from `inst`'s explicit `EXEC` read. Returns `None` when `EXEC` half is statically `-1`.
    fn lp_exec_guard(&mut self, inst: &Inst, half: u8) -> Result<Option<V>, Why> {
        match self.lp_half_guard_of(inst.read(Reg::S(EXEC + half)))? {
            HalfGuard::Full => Ok(None),
            HalfGuard::Cond(g) => Ok(Some(g)),
            HalfGuard::Dead => Ok(Some(self.s.m.bool(false))),
        }
    }

    /// Resolves dead-half guarded VGPR writes for `inst` without emitting any ALU/memory op:
    /// each VGPR written by `inst` retains its previous SSA value (or `0` if none).
    fn lp_keep_old_vgpr_writes(&mut self, inst: &Inst) {
        for &(reg, w) in &inst.writes {
            if !matches!(reg, Reg::V(_)) {
                continue;
            }
            if let Some(old_v) = inst.read(reg) {
                if let Some(&val) = self.vals.get(&old_v) {
                    self.vals.insert(w, val);
                    if let Some(&f) = self.floats.get(&old_v) {
                        self.floats.insert(w, f);
                    }
                    continue;
                }
                if let Ok(ov) = self.i32_of(old_v) {
                    self.vals.insert(w, Val::I32(ov));
                    continue;
                }
            }
            let z = self.s.m.i32(0);
            self.vals.insert(w, Val::I32(z));
        }
    }

    /// Mirrors every value (and tracked float) written by `inst` from `self` into `lp.*_hi`.
    fn lp_mirror_writes_with_floats(&mut self, inst: &Inst) {
        let lp = self.lane_pair.as_mut().expect("lane_pair");
        for &(_, w) in &inst.writes {
            if let Some(&val) = self.vals.get(&w) {
                lp.vals_hi.insert(w, val);
            }
            if let Some(&f) = self.floats.get(&w) {
                lp.floats_hi.insert(w, f);
            } else {
                lp.floats_hi.remove(&w);
            }
        }
    }

    /// True if `v` currently maps to the exact same resolved `Val` in both half 0 and half 1.
    fn lp_val_same_both(&self, v: Value) -> bool {
        let lp = self.lane_pair.as_ref().expect("lane_pair");
        if lp.waterfall_tainted.contains(&v) {
            return false;
        }
        match (self.vals.get(&v), lp.vals_hi.get(&v)) {
            (Some(Val::I32(a)), Some(Val::I32(b))) => a == b,
            (Some(Val::Bit(a)), Some(Val::Bit(b))) => a == b,
            (None, None) if self.params.contains_key(&v) => true,
            _ => false,
        }
    }

    /// True if `inst` depends on `cur_half` via 64-bit mask bit extraction or lane index,
    /// so it cannot be single-evaluated across halves even if scalar/VGPR inputs match.
    fn lp_reads_half_mask(inst: &Inst) -> bool {
        let name = inst.name();
        matches!(
            name,
            "v_cndmask_b32"
                | "v_add_co_ci_u32"
                | "v_sub_co_ci_u32"
                | "v_subrev_co_ci_u32"
                | "v_div_fmas_f32"
                | "v_div_scale_f32"
                | "v_div_scale_f64"
        ) || name.contains("mbcnt")
            || name.contains("lane")
    }

    /// True if `inst` is a pure per-lane VGPR-writing instruction (regular VALU or
    /// read-only explicit-LOD memory/texture load) safe for half-region batching.
    fn lp_is_batchable_pure(inst: &Inst) -> Option<bool> {
        // Must have explicit EXEC reads and write at least one VGPR, and ONLY VGPRs.
        if inst.read(Reg::S(EXEC)).is_none() || inst.read(Reg::S(EXEC + 1)).is_none() {
            return None;
        }
        if inst.writes.is_empty() || inst.writes.iter().any(|&(r, _)| !matches!(r, Reg::V(_))) {
            return None;
        }
        let name = inst.name();
        match &inst.fields {
            Fields::Valu(v) => {
                if v.dpp.is_some()
                    || matches!(v.carry, Some(Operand::Scalar { code, .. }) if code != NULL)
                    || name.starts_with("v_cmp_")
                    || name.starts_with("v_cmpx_")
                    || matches!(
                        name,
                        "v_readlane_b32"
                            | "v_writelane_b32"
                            | "v_readfirstlane_b32"
                            | "v_mbcnt_lo_u32_b32"
                            | "v_mbcnt_hi_u32_b32"
                            | "v_permlane16_b32"
                            | "v_permlanex16_b32"
                            | "v_add_f64"
                            | "v_mul_f64"
                    )
                {
                    return None;
                }
                Some(false)
            }
            Fields::Buffer {
                lds: false,
                tfe: false,
                ..
            } if name.starts_with("buffer_load_") || name.starts_with("tbuffer_load_") => Some(true),
            Fields::Flat { .. } if name.starts_with("global_load_") => Some(true),
            Fields::Image { .. }
                if name.starts_with("image_load")
                    || name.starts_with("image_get_resinfo")
                    || name.starts_with("image_gather4")
                    || name.starts_with("image_sample_lz")
                    || name.starts_with("image_sample_l")
                    || name.starts_with("image_sample_c_lz")
                    || name.starts_with("image_sample_c_l")
                    || name.starts_with("image_sample_d")
                    || name.starts_with("image_sample_c_d") =>
            {
                Some(true)
            }
            _ => None,
        }
    }

    /// Emits one batch-eligible pure instruction for the active half (with `cur_guard = None`).
    fn lp_emit_batch_one(&mut self, b: usize, j: usize) {
        let inst: &'a Inst = &self.x.p.blocks[b].insts[j];
        let r: Result<(), Why> = match &inst.fields {
            Fields::Valu(_) => self.valu(inst, b, j),
            Fields::Buffer { .. } => self.buffer(inst, b, j),
            Fields::Image { .. } => self.image(inst, b, j),
            Fields::Flat { .. } => self.flat(inst, b, j),
            _ => unreachable!(),
        };
        if let Err(why) = r {
            for &(_, w) in &inst.writes {
                self.vals.insert(w, Val::Missing(why));
                self.floats.remove(&w);
            }
        }
    }

    /// Executes batched run `start..end` for the currently active half under `guard`,
    /// creating merge phis ONLY for escaping writes.
    fn lp_run_batch_half(
        &mut self,
        b: usize,
        start: usize,
        end: usize,
        guard: HalfGuard,
        written_all: &[Value],
        escapes: &[(Value, Option<Value>)],
    ) {
        match guard {
            HalfGuard::Dead => {
                for &(w, pre) in escapes {
                    if let Some(pv) = pre {
                        if let Some(&val) = self.vals.get(&pv) {
                            self.vals.insert(w, val);
                            if let Some(&f) = self.floats.get(&pv) {
                                self.floats.insert(w, f);
                            } else {
                                self.floats.remove(&w);
                            }
                            continue;
                        }
                        if let Ok(ov) = self.i32_of(pv) {
                            self.vals.insert(w, Val::I32(ov));
                            self.floats.remove(&w);
                            continue;
                        }
                    }
                    let z = self.s.m.i32(0);
                    self.vals.insert(w, Val::I32(z));
                    self.floats.remove(&w);
                }
            }
            HalfGuard::Full => {
                self.lane_pair.as_mut().unwrap().cur_guard = None;
                for j in start..end {
                    self.lp_emit_batch_one(b, j);
                }
            }
            HalfGuard::Cond(g) => {
                // Resolve pre-batch `outside` values in `head` BEFORE splitting the block so
                // every incoming value strictly dominates the merge block.
                let outs: Vec<V> = escapes
                    .iter()
                    .map(|&(_, pre)| {
                        pre.and_then(|pv| self.i32_of(pv).ok())
                            .unwrap_or_else(|| self.s.m.i32(0))
                    })
                    .collect();

                let at = self.begin_guarded(Some(g));
                self.lane_pair.as_mut().unwrap().cur_guard = None;
                for j in start..end {
                    self.lp_emit_batch_one(b, j);
                }

                let mut phi_targets: Vec<Value> = Vec::with_capacity(escapes.len());
                let mut phi_pairs: Vec<(V, V)> = Vec::with_capacity(escapes.len());
                for (idx, &(w, _)) in escapes.iter().enumerate() {
                    if let Some(Val::I32(inside)) = self.vals.get(&w).copied() {
                        phi_targets.push(w);
                        phi_pairs.push((inside, outs[idx]));
                    }
                }
                let merged = self.end_guarded(at, &phi_pairs);
                for (w, phi_v) in phi_targets.into_iter().zip(merged) {
                    self.vals.insert(w, Val::I32(phi_v));
                }
                // Clear floats written inside the `then` block so nothing outside can
                // reference a `then`-block float across the merge without dominating.
                for &w in written_all {
                    self.floats.remove(&w);
                }
            }
        }
    }

    /// Attempts to batch a maximal contiguous run of pure-local VGPR instructions
    /// sharing the same `EXEC` pair at `b.insts[start..]`, running all of half 0
    /// under a single guard (or unguarded) followed by all of half 1. Returns
    /// `Ok(Some(end))` when a batch was emitted.
    fn lp_try_batch_run(&mut self, b: usize, start: usize) -> Result<Option<usize>, Stop> {
        let insts = &self.x.p.blocks[b].insts;
        let first = &insts[start];
        let Some(first_mem) = Self::lp_is_batchable_pure(first) else {
            return Ok(None);
        };
        let exec_lo_v = first.read(Reg::S(EXEC));
        let exec_hi_v = first.read(Reg::S(EXEC + 1));

        let mut end = start + 1;
        let mut mem_count = usize::from(first_mem);
        while end < insts.len() {
            let inst = &insts[end];
            let Some(is_mem) = Self::lp_is_batchable_pure(inst) else {
                break;
            };
            if inst.read(Reg::S(EXEC)) != exec_lo_v || inst.read(Reg::S(EXEC + 1)) != exec_hi_v {
                break;
            }
            mem_count += usize::from(is_mem);
            end += 1;
        }
        let len = end - start;
        let offset = first.machine.offset;
        let guard_lo = self
            .lp_half_guard_of(exec_lo_v)
            .map_err(|w| unsupported(offset, w))?;
        let guard_hi = self
            .lp_half_guard_of(exec_hi_v)
            .map_err(|w| unsupported(offset, w))?;

        // Only batch when a half is statically `Dead` (100% dead-half elision) or
        // when BOTH halves are statically `Full` (halves peak temporary VGPR live
        // range with zero extra blocks or merge phis). Never split `Cond` runs into
        // `CondBr` diamonds, which inflate blocks/phis/bitcasts and defeat
        // `sink_guarded_selects`.
        let should_batch = match (guard_lo, guard_hi) {
            (HalfGuard::Dead, _) | (_, HalfGuard::Dead) => true,
            (HalfGuard::Full, HalfGuard::Full) => len >= 4,
            _ => false,
        };
        if !should_batch {
            return Ok(None);
        }

        // Compute pre-batch old values and escaping writes for `start..end`.
        let mut written_pre: HashMap<Value, Option<Value>> = HashMap::with_capacity(len * 2);
        let mut written_all: Vec<Value> = Vec::with_capacity(len * 2);
        let mut escapes: Vec<(Value, Option<Value>)> = Vec::new();
        {
            let max_use = &self.lane_pair.as_ref().unwrap().val_max_use_in_def_blk;
            for inst in &insts[start..end] {
                for &(reg, w) in &inst.writes {
                    let pre = match inst.read(reg) {
                        Some(prev) => *written_pre.get(&prev).unwrap_or(&Some(prev)),
                        None => None,
                    };
                    written_pre.insert(w, pre);
                    written_all.push(w);
                    if max_use.get(w.0 as usize).copied().unwrap_or(u32::MAX) >= end as u32 {
                        escapes.push((w, pre));
                    }
                }
            }
        }

        // If both halves have the exact same guard and every external input is identical
        // across halves (with no memory/descriptor or half-mask ops), run once and mirror!
        let batch_uniform = guard_lo == guard_hi
            && guard_lo != HalfGuard::Dead
            && mem_count == 0
            && insts[start..end].iter().all(|inst| {
                !Self::lp_reads_half_mask(inst)
                    && inst.reads.iter().all(|&(r, rv)| {
                        matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1)
                            || written_pre.contains_key(&rv)
                            || self.lp_val_same_both(rv)
                    })
            });

        if batch_uniform {
            self.lp_run_batch_half(b, start, end, guard_lo, &written_all, &escapes);
            let lp = self.lane_pair.as_mut().unwrap();
            for &(w, _) in &escapes {
                if let Some(&val) = self.vals.get(&w) {
                    lp.vals_hi.insert(w, val);
                }
                if let Some(&f) = self.floats.get(&w) {
                    lp.floats_hi.insert(w, f);
                } else {
                    lp.floats_hi.remove(&w);
                }
            }
            return Ok(Some(end));
        }

        self.lp_run_batch_half(b, start, end, guard_lo, &written_all, &escapes);
        self.lp_swap_half();
        self.lp_run_batch_half(b, start, end, guard_hi, &written_all, &escapes);
        self.lp_swap_half();
        Ok(Some(end))
    }

    /// Reads 32-bit `WaveActiveBallot(bit).x & exec_word` in `self.cur`.
    fn lp_ballot_masked(&mut self, bit: V, exec_word: V) -> V {
        if self.s.m.int_value(exec_word) == Some(0) {
            return self.s.m.i32(0);
        }
        if let Some(k) = self.s.m.int_value(bit) {
            return if k != 0 { exec_word } else { self.s.m.i32(0) };
        }
        let c = self.cur;
        let i32t = self.s.t.i32;
        let four = self.s.m.named_struct("dx.types.fouri32", vec![i32t; 4]);
        let r = self
            .s
            .op(c, "waveActiveBallot", Attr::NoUnwind, four, 116, &[bit]);
        self.s.flags |= flags::WAVE_OPS;
        let raw = self.s.m.extract(c, r, 0);
        if self.s.m.int_value(exec_word) == Some(-1) {
            raw
        } else {
            self.s.m.bin(c, Bin::And, raw, exec_word)
        }
    }

    /// Sets `v` in both half 0 (`self.vals`) and half 1 (`lp.vals_hi`).
    fn lp_set_both(&mut self, v: Option<Value>, val: Val) {
        if let Some(v) = v {
            self.vals.insert(v, val);
            self.lane_pair.as_mut().expect("lane_pair").vals_hi.insert(v, val);
        }
    }

    /// Mirrors every value written by `inst` from `self.vals` into `lp.vals_hi`.
    fn lp_mirror_writes(&mut self, inst: &Inst) {
        let lp = self.lane_pair.as_mut().expect("lane_pair");
        for &(_, w) in &inst.writes {
            if let Some(&val) = self.vals.get(&w) {
                lp.vals_hi.insert(w, val);
            }
        }
    }

    /// Returns `true` if `inst` reads any value whose half-0 and half-1 `Val`s differ.
    fn lp_reads_divergent(&self, inst: &Inst) -> bool {
        let lp = self.lane_pair.as_ref().expect("lane_pair");
        inst.reads.iter().any(|&(r, v)| {
            if !matches!(r, Reg::S(_)) {
                return false;
            }
            match (self.vals.get(&v), lp.vals_hi.get(&v)) {
                (Some(Val::I32(a)), Some(Val::I32(b))) => a != b,
                (Some(Val::Bit(a)), Some(Val::Bit(b))) => a != b,
                _ => lp.waterfall_tainted.contains(&v),
            }
        })
    }

    /// Main lowering driver for 2-to-1 lane-pair compute shaders.
    pub(super) fn run_lane_pairs(mut self) -> Result<LoweredIr, Stop> {
        if let Some(why) = self.rq_err {
            return Err(unsupported(0, why));
        }
        let StageIo::Cs(cs) = self.x.native.io else {
            return Err(unsupported(0, "lane_pairs outside compute"));
        };
        let console_threads = cs.threads;
        let console_group = console_threads.iter().product::<u32>();
        let num_console_waves = console_group.div_ceil(64).max(1);
        let host_threads = [num_console_waves * 32, 1, 1];

        self.s.threads = Some(host_threads);
        self.s.lds_dwords = cs.lds_bytes() / 4;
        self.s.wave_size = Some(32);
        self.s.flags |= flags::WAVE_OPS;
        self.console_lanes = true;

        // Record lowering metadata for Wave32 audit.
        super::super::wave32_audit::record_lowering(
            self.x.native,
            self.x.p,
            self.x.st,
            true,
            true,
            false,
            false,
            false,
            false,
            false,
            true,
            self.rq_plan.is_some(),
            0,
            self.x.res,
        );

        let p = self.x.p;
        let order = crate::ir::reverse_postorder(&p.blocks);
        for (n, &b) in order.iter().enumerate() {
            self.rpo[b] = n;
        }
        for (n, &b) in order.iter().enumerate() {
            if self
                .rq_plan
                .as_ref()
                .is_some_and(|pl| pl.skipped_blocks.contains(&b))
            {
                continue;
            }
            self.block[b] = Some(if n == 0 {
                self.s.entry
            } else {
                self.s.m.new_block()
            });
        }
        if let Some(ref pl) = self.rq_plan {
            for w in &pl.walks {
                if w.latch_exit_pred != w.head {
                    self.block[w.latch_exit_pred] = self.block[w.head];
                }
            }
        }

        // Loop counters ONLY when explicitly enabled (`--safe-diag`) OR on
        // structurally breakless CFG loops (required by DXIL validator).
        let need_breakless = super::super::loop_limit() == 0;
        let can_reach_end: Vec<bool> = if need_breakless {
            let mut reach = vec![false; p.blocks.len()];
            let mut rev: Vec<Vec<usize>> = vec![Vec::new(); p.blocks.len()];
            let mut q = VecDeque::new();
            for &b in &order {
                if self
                    .rq_plan
                    .as_ref()
                    .is_some_and(|pl| pl.all_sese_blocks.contains(&b))
                {
                    if let Some(pl) = self.rq_plan.as_ref()
                        && let Some(&wi) = pl.head_to_walk.get(&b)
                    {
                        let w = &pl.walks[wi];
                        if self.block[w.exit].is_some() {
                            rev[w.exit].push(b);
                        }
                    }
                    continue;
                }
                match p.blocks[b].exit {
                    Exit::End => {
                        reach[b] = true;
                        q.push_back(b);
                    }
                    Exit::Jump(t) => rev[t].push(b),
                    Exit::Branch { taken, not_taken } => {
                        rev[taken].push(b);
                        rev[not_taken].push(b);
                    }
                    Exit::Indirect => {}
                }
            }
            while let Some(u) = q.pop_front() {
                for &pr in &rev[u] {
                    if !reach[pr] {
                        reach[pr] = true;
                        q.push_back(pr);
                    }
                }
            }
            reach
        } else {
            Vec::new()
        };
        for &b in &order {
            if self
                .rq_plan
                .as_ref()
                .is_some_and(|pl| pl.all_sese_blocks.contains(&b))
            {
                continue;
            }
            if super::super::loop_limit() == 0 && can_reach_end[b] {
                continue;
            }
            let header = p.blocks[b]
                .preds
                .iter()
                .any(|&q| self.block[q].is_some() && self.rpo[b] <= self.rpo[q]);
            if header {
                let blk = self.block[b].expect("reachable");
                let phi = self.s.m.phi(blk, self.s.t.i32);
                self.counters.insert(b, (phi, Vec::new()));
            }
        }

        // Initialize entry-block lane-pair state & inputs.
        self.cur = self.s.entry;
        let waterfall_tainted = compute_waterfall_tainted(p, self.x.res);
        self.lp_init_inputs(console_threads, console_group, num_console_waves, waterfall_tainted)?;

        let num_walks = self.rq_plan.as_ref().map_or(0, |pl| pl.walks.len());
        let comm_slots = self.rq_plan.as_ref().map_or(5, |pl| pl.comm_slots());
        if num_walks > 0 {
            self.init_rayquery_handles();
            let zero_comm = self.s.m.i32(0);
            self.rq_comm_cur = vec![[zero_comm; rayquery::RQ_COMM_MAX_SLOTS]; num_walks];
            let lp = self.lane_pair.as_mut().expect("lane_pair");
            lp.rq_comm_cur_hi = vec![[zero_comm; rayquery::RQ_COMM_MAX_SLOTS]; num_walks];
            lp.rq_comm_out_hi = vec![None; p.blocks.len()];
        }

        // Lower every reachable console basic block in RPO.
        for &b in &order {
            if self.rq_plan.as_ref().is_some_and(|pl| {
                pl.skipped_blocks.contains(&b) || pl.multi_body_blocks.contains(&b)
            }) {
                continue;
            }
            self.cur = self.block[b].expect("reachable");
            self.cur_ir = b;

            if let Some(&wi) = self
                .rq_plan
                .as_ref()
                .and_then(|pl| pl.head_to_walk.get(&b))
            {
                let ext_pred = self.rq_plan.as_ref().unwrap().walks[wi].ext_pred;
                if let Some(ref prev_comm) = self.rq_comm_out[ext_pred] {
                    self.rq_comm_cur = prev_comm.clone();
                }
                if let Some(ref prev_comm_hi) =
                    self.lane_pair.as_ref().unwrap().rq_comm_out_hi[ext_pred]
                {
                    self.lane_pair.as_mut().unwrap().rq_comm_cur_hi = prev_comm_hi.clone();
                }
                self.lp_lower_rayquery_walk(wi)?;
                continue;
            }

            let preds: Vec<usize> = p.blocks[b]
                .preds
                .iter()
                .copied()
                .filter(|&q| self.block[q].is_some() && !self.is_removed_rq_backedge(q, b))
                .collect();

            if num_walks > 0 {
                if preds.len() == 1 {
                    if let Some(ref pc) = self.rq_comm_out[preds[0]] {
                        self.rq_comm_cur = pc.clone();
                    }
                    if let Some(ref pc_hi) =
                        self.lane_pair.as_ref().unwrap().rq_comm_out_hi[preds[0]]
                    {
                        self.lane_pair.as_mut().unwrap().rq_comm_cur_hi = pc_hi.clone();
                    }
                } else if preds.len() >= 2 {
                    let i32t = self.s.t.i32;
                    for wi in 0..num_walks {
                        for slot in 0..comm_slots {
                            let pv = self.s.m.phi(self.cur, i32t);
                            self.rq_comm_cur[wi][slot] = pv;
                            self.rq_comm_phis.push((b, wi, slot, pv));
                            let pv_hi = self.s.m.phi(self.cur, i32t);
                            let lp = self.lane_pair.as_mut().unwrap();
                            lp.rq_comm_cur_hi[wi][slot] = pv_hi;
                            lp.rq_comm_phis_hi.push((b, wi, slot, pv_hi));
                        }
                    }
                }
            }

            // Create DXIL phis for every console IR phi:
            // - VGPRs and waterfall-tainted SGPRs get two phis (half 0 & half 1).
            // - Regular SGPRs (including EXEC & VCC!) and SCC get one shared phi.
            for (i, phi) in p.blocks[b].phis.iter().enumerate() {
                if let Some(&why) = self.bad.get(&phi.value) {
                    self.lp_set_both(Some(phi.value), Val::Missing(why));
                    continue;
                }
                let split_half = matches!(phi.reg, Reg::V(_))
                    || self
                        .lane_pair
                        .as_ref()
                        .unwrap()
                        .waterfall_tainted
                        .contains(&phi.value);
                if split_half {
                    let v_lo = self.s.m.phi(self.cur, self.s.t.i32);
                    let v_hi = self.s.m.phi(self.cur, self.s.t.i32);
                    self.data_phis.push((v_lo, b, i));
                    self.vals.insert(phi.value, Val::I32(v_lo));
                    let lp = self.lane_pair.as_mut().unwrap();
                    lp.data_phis_hi.push((v_hi, b, i));
                    lp.vals_hi.insert(phi.value, Val::I32(v_hi));
                } else if phi.reg == Reg::Scc {
                    let v = self.s.m.phi(self.cur, self.s.t.i1);
                    self.data_phis.push((v, b, i));
                    self.lp_set_both(Some(phi.value), Val::Bit(v));
                } else {
                    let v = self.s.m.phi(self.cur, self.s.t.i32);
                    self.data_phis.push((v, b, i));
                    self.lp_set_both(Some(phi.value), Val::I32(v));
                }
            }

            let mut i = 0;
            while i < p.blocks[b].insts.len() {
                if let Some(next_i) = self.lp_try_batch_run(b, i)? {
                    i = next_i;
                    continue;
                }
                self.lp_inst(b, i)?;
                i += 1;
            }

            if num_walks > 0 {
                self.rq_comm_out[b] = Some(self.rq_comm_cur.clone());
                let lp = self.lane_pair.as_mut().unwrap();
                lp.rq_comm_out_hi[b] = Some(lp.rq_comm_cur_hi.clone());
            }
            self.tail[b] = Some(self.cur);
            self.lp_exit(b)?;
        }

        self.lp_fill_phis()?;

        let user_data = self.user_reads.values().copied().collect();
        self.s.samplers = self.samplers.len() as u32;
        let root_cbvs = self.s.root_cbvs.iter().map(|r| r.0).collect();
        let root_srvs = self.s.root_srvs.iter().map(|r| r.0).collect();
        let root_uavs = self.s.root_uavs.iter().map(|r| r.0).collect();
        let cmp_samplers = self.s.cmp_samplers;
        let wave_size = self.s.wave_size;
        Ok(LoweredIr {
            shader: self.s,
            wave_size,
            cmp_samplers,
            root_cbvs,
            root_srvs,
            root_uavs,
            user_data,
            samplers: self.samplers,
        })
    }

    /// Initializes entry-block thread IDs for both halves, initial 64-bit `EXEC`,
    /// `GroupId`, and all console input registers.
    fn lp_init_inputs(
        &mut self,
        console_threads: [u32; 3],
        console_group: u32,
        num_console_waves: u32,
        waterfall_tainted: HashSet<Value>,
    ) -> Result<(), Stop> {
        let e = self.s.entry;
        let i32t = self.s.t.i32;

        let host_lane = self.s.op(e, "waveGetLaneIndex", Attr::ReadOnly, i32t, 111, &[]);
        let one = self.s.m.i32(1);
        let lane_mask = self.s.m.bin(e, Bin::Shl, one, host_lane);
        let lane_below_mask = self.s.m.bin(e, Bin::Sub, lane_mask, one);

        let flat_lo = if num_console_waves == 1 {
            host_lane
        } else {
            let flat_host =
                self.s
                    .op(e, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
            let first_flat =
                self.s
                    .op(e, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[flat_host]);
            let k5 = self.s.m.i32(5);
            let wave_idx = self.s.m.bin(e, Bin::LShr, first_flat, k5);
            let k6 = self.s.m.i32(6);
            let base = self.s.m.bin(e, Bin::Shl, wave_idx, k6);
            self.s.m.bin(e, Bin::Or, base, host_lane)
        };
        let k32 = self.s.m.i32(32);
        let flat_hi = self.s.m.bin(e, Bin::Or, flat_lo, k32);

        let (init_exec_lo, init_exec_hi) = if console_group % 64 == 0 {
            (self.s.m.i32(u32::MAX), self.s.m.i32(u32::MAX))
        } else {
            let k_grp = self.s.m.i32(console_group);
            let four = self.s.m.named_struct("dx.types.fouri32", vec![i32t; 4]);
            let act_lo = self.s.m.cmp(e, pred::IULT, flat_lo, k_grp);
            let b_lo = self
                .s
                .op(e, "waveActiveBallot", Attr::NoUnwind, four, 116, &[act_lo]);
            let e_lo = self.s.m.extract(e, b_lo, 0);
            let act_hi = self.s.m.cmp(e, pred::IULT, flat_hi, k_grp);
            let b_hi = self
                .s
                .op(e, "waveActiveBallot", Attr::NoUnwind, four, 116, &[act_hi]);
            let e_hi = self.s.m.extract(e, b_hi, 0);
            (e_lo, e_hi)
        };

        // Precompute O(1) per-Value escape table across console IR blocks.
        let mut max_val_id = 0usize;
        for &(_, v) in &self.x.p.inputs {
            max_val_id = max_val_id.max(v.0 as usize + 1);
        }
        for blk in &self.x.p.blocks {
            for phi in &blk.phis {
                max_val_id = max_val_id.max(phi.value.0 as usize + 1);
                for &a in &phi.args {
                    max_val_id = max_val_id.max(a.0 as usize + 1);
                }
            }
            for inst in &blk.insts {
                for &(_, v) in inst.reads.iter().chain(&inst.writes) {
                    max_val_id = max_val_id.max(v.0 as usize + 1);
                }
            }
        }
        let mut def_blk = vec![u32::MAX; max_val_id];
        for (bi, blk) in self.x.p.blocks.iter().enumerate() {
            for phi in &blk.phis {
                def_blk[phi.value.0 as usize] = bi as u32;
            }
            for inst in &blk.insts {
                for &(_, w) in &inst.writes {
                    def_blk[w.0 as usize] = bi as u32;
                }
            }
        }
        let mut val_max_use_in_def_blk = vec![0u32; max_val_id];
        for (bi, blk) in self.x.p.blocks.iter().enumerate() {
            for phi in &blk.phis {
                for &a in &phi.args {
                    val_max_use_in_def_blk[a.0 as usize] = u32::MAX;
                }
            }
            for (ii, inst) in blk.insts.iter().enumerate() {
                for &(_, rv) in &inst.reads {
                    let slot = &mut val_max_use_in_def_blk[rv.0 as usize];
                    if def_blk[rv.0 as usize] != bi as u32 {
                        *slot = u32::MAX;
                    } else if *slot != u32::MAX {
                        *slot = (*slot).max(ii as u32);
                    }
                }
            }
        }

        self.lane_pair = Some(LanePairState {
            vals_hi: HashMap::new(),
            floats_hi: HashMap::new(),
            rq_comm_cur_hi: Vec::new(),
            rq_comm_out_hi: Vec::new(),
            rq_comm_phis_hi: Vec::new(),
            walk_exit_overrides_hi: HashMap::new(),
            data_phis_hi: Vec::new(),
            cur_half: 0,
            cur_guard: None,
            host_lane,
            lane_mask,
            lane_below_mask,
            waterfall_tainted,
            val_max_use_in_def_blk,
        });

        let [cx, cy, cz] = console_threads;
        let decode_tid = |l: &mut Self, flat: V, comp: u8| -> V {
            match comp {
                0 => {
                    if cy == 1 && cz == 1 {
                        flat
                    } else {
                        let kx = l.s.m.i32(cx);
                        l.s.m.bin(e, Bin::URem, flat, kx)
                    }
                }
                1 => {
                    if cy == 1 {
                        l.s.m.i32(0)
                    } else {
                        let kx = l.s.m.i32(cx);
                        let t = l.s.m.bin(e, Bin::UDiv, flat, kx);
                        if cz == 1 {
                            t
                        } else {
                            let ky = l.s.m.i32(cy);
                            l.s.m.bin(e, Bin::URem, t, ky)
                        }
                    }
                }
                _ => {
                    if cz == 1 {
                        l.s.m.i32(0)
                    } else {
                        let kxy = l.s.m.i32(cx * cy);
                        l.s.m.bin(e, Bin::UDiv, flat, kxy)
                    }
                }
            }
        };

        let io_inputs: HashMap<Value, Input> = self.x.io.inputs.iter().copied().collect();
        for &(reg, v) in &self.x.p.inputs {
            match reg {
                Reg::S(_) if self.params.contains_key(&v) => continue,
                Reg::S(c) if c == EXEC => {
                    self.lp_set_both(Some(v), Val::I32(init_exec_lo));
                }
                Reg::S(c) if c == EXEC + 1 => {
                    self.lp_set_both(Some(v), Val::I32(init_exec_hi));
                }
                Reg::S(c) if c == VCC || c == VCC + 1 || c == M0 => {
                    let z = self.s.m.i32(0);
                    self.lp_set_both(Some(v), Val::I32(z));
                }
                Reg::S(n) => {
                    let val = match io_inputs.get(&v) {
                        Some(&input) => self.input(input),
                        None if n <= 105 && self.x.io.initialized_sgprs.is_some_and(|k| n >= k) => {
                            Val::I32(self.s.m.i32(0))
                        }
                        None if n >= PARKED => Val::I32(self.s.m.i32(0)),
                        None => Val::Missing("a hardware SGPR input"),
                    };
                    self.lp_set_both(Some(v), val);
                }
                Reg::Scc => {
                    self.lp_set_both(Some(v), Val::Missing("SCC on entry"));
                }
                Reg::V(_) => match io_inputs.get(&v) {
                    Some(&Input::ThreadIdInGroup(c)) => {
                        let t_lo = decode_tid(self, flat_lo, c);
                        let t_hi = decode_tid(self, flat_hi, c);
                        self.vals.insert(v, Val::I32(t_lo));
                        self.lane_pair
                            .as_mut()
                            .unwrap()
                            .vals_hi
                            .insert(v, Val::I32(t_hi));
                    }
                    Some(&input) => {
                        let val = self.input(input);
                        self.lp_set_both(Some(v), val);
                    }
                    None => {
                        let z = self.s.m.i32(0);
                        self.lp_set_both(Some(v), Val::I32(z));
                    }
                },
            }
        }
        Ok(())
    }

    /// Lowers one console IR instruction under exact 64-lane dual-half semantics.
    fn lp_inst(&mut self, b: usize, i: usize) -> Result<(), Stop> {
        let inst: &'a Inst = &self.x.p.blocks[b].insts[i];
        let offset = inst.machine.offset;
        let name = inst.name();

        let effect = matches!(inst.fields, Fields::Exp { .. })
            || matches!(inst.fields, Fields::Flat { .. }) && !name.starts_with("global_load_")
            || name.contains("store")
            || name.contains("atomic")
            || name == "s_barrier"
            || matches!(inst.fields, Fields::Ds { .. })
                && !(name.starts_with("ds_read")
                    || name.starts_with("ds_swizzle")
                    || name.contains("permute"));

        let r: Result<(), Why> = match &inst.fields {
            Fields::Sopp { .. } if name == "s_barrier" => {
                let mut mode = if self.writes_uavs { 1 | 2 | 8 } else { 1 | 8 };
                if super::super::group_sync() == 0 {
                    mode &= !1;
                }
                let mode = self.s.m.i32(mode);
                let void = self.s.t.void;
                self.s
                    .op(self.cur, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
                Ok(())
            }
            Fields::Sopp { .. } => Ok(()),
            Fields::Sop { .. } => self.lp_sop(inst),
            Fields::Smem { .. } => self.lp_smem(inst, (b, i)),
            Fields::Valu(_) => self.lp_valu(inst, b, i),
            Fields::Ds { .. } => self.lp_ds(inst, b, i),
            Fields::Image { .. } if name.starts_with("image_bvh") => {
                return Err(unsupported(offset, "unlowered image_bvh instruction"));
            }
            Fields::Buffer { .. } | Fields::Image { .. } | Fields::Flat { .. } => {
                self.lp_mem_dual(inst, b, i)
            }
            Fields::Exp { .. } | Fields::Vintrp { .. } => Err("graphics op in compute lane_pairs"),
        };

        match r {
            Ok(()) => Ok(()),
            Err(why) if effect => Err(unsupported(offset, why)),
            Err(why) => {
                for &(_, v) in &inst.writes {
                    self.lp_set_both(Some(v), Val::Missing(why));
                }
                Ok(())
            }
        }
    }

    /// Reads half `h` (`0` or `1`) of 64-bit SOP source operand `k`.
    fn lp_sop_half(&mut self, inst: &Inst, k: usize, h: u8) -> Result<V, Why> {
        let Fields::Sop { src, .. } = &inst.fields else {
            unreachable!()
        };
        match src.get(k) {
            Some(&Operand::Scalar { code, .. }) if code != NULL => {
                let v = inst.read(Reg::S(code + h)).ok_or("an unread operand")?;
                self.i32_of(v)
            }
            Some(op) if h == 0 => self.operand(inst, op),
            Some(Operand::Const(c)) => {
                let x = crate::resource::inline(*c).ok_or("a special operand")?;
                Ok(self.s.m.i32(if (x as i32) < 0 { u32::MAX } else { 0 }))
            }
            _ => Ok(self.s.m.i32(0)),
        }
    }

    /// Lowers a scalar (`Fields::Sop`) instruction in lane-pair mode.
    fn lp_sop(&mut self, inst: &Inst) -> Result<(), Why> {
        let Fields::Sop { dst, src, .. } = &inst.fields else {
            unreachable!()
        };
        let name = inst.name();
        let c = self.cur;
        let scc_w = inst.write(Reg::Scc);
        let dst_code = match dst {
            Some(Operand::Scalar { code, .. }) if *code != NULL => Some(*code),
            _ => None,
        };

        // 1. `s_*_saveexec_b64` / `s_*_wrexec_b64` (exact 64-bit EXEC manipulation).
        if let Some(op_stem) = name
            .strip_prefix("s_")
            .and_then(|s| s.strip_suffix("_b64"))
            .and_then(|s| {
                s.strip_suffix("_saveexec")
                    .map(|f| (true, f))
                    .or_else(|| s.strip_suffix("_wrexec").map(|f| (false, f)))
            })
        {
            let (is_saveexec, f) = op_stem;
            let e_lo = self.i32_of(inst.read(Reg::S(EXEC)).ok_or("saveexec EXEC_LO")?)?;
            let e_hi = self.i32_of(inst.read(Reg::S(EXEC + 1)).ok_or("saveexec EXEC_HI")?)?;
            let s_lo = self.lp_sop_half(inst, 0, 0)?;
            let s_hi = self.lp_sop_half(inst, 0, 1)?;
            let ones = self.s.m.i32(u32::MAX);

            let combine = |l: &mut Self, a: V, b: V| -> Result<V, Why> {
                Ok(match f {
                    "and" => l.s.m.bin(c, Bin::And, a, b),
                    "or" => l.s.m.bin(c, Bin::Or, a, b),
                    "xor" => l.s.m.bin(c, Bin::Xor, a, b),
                    "andn1" => {
                        let na = l.s.m.bin(c, Bin::Xor, a, ones);
                        l.s.m.bin(c, Bin::And, na, b)
                    }
                    "andn2" => {
                        let nb = l.s.m.bin(c, Bin::Xor, b, ones);
                        l.s.m.bin(c, Bin::And, a, nb)
                    }
                    "orn1" => {
                        let na = l.s.m.bin(c, Bin::Xor, a, ones);
                        l.s.m.bin(c, Bin::Or, na, b)
                    }
                    "orn2" => {
                        let nb = l.s.m.bin(c, Bin::Xor, b, ones);
                        l.s.m.bin(c, Bin::Or, a, nb)
                    }
                    "nand" => {
                        let t = l.s.m.bin(c, Bin::And, a, b);
                        l.s.m.bin(c, Bin::Xor, t, ones)
                    }
                    "nor" => {
                        let t = l.s.m.bin(c, Bin::Or, a, b);
                        l.s.m.bin(c, Bin::Xor, t, ones)
                    }
                    "xnor" => {
                        let t = l.s.m.bin(c, Bin::Xor, a, b);
                        l.s.m.bin(c, Bin::Xor, t, ones)
                    }
                    _ => return Err(name),
                })
            };
            let new_lo = combine(self, s_lo, e_lo)?;
            let new_hi = combine(self, s_hi, e_hi)?;
            let (saved_lo, saved_hi) = if is_saveexec {
                (e_lo, e_hi)
            } else {
                (new_lo, new_hi)
            };
            if let Some(dc) = dst_code
                && dc != EXEC
            {
                self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(saved_lo));
                self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(saved_hi));
            }
            self.lp_set_both(inst.write(Reg::S(EXEC)), Val::I32(new_lo));
            self.lp_set_both(inst.write(Reg::S(EXEC + 1)), Val::I32(new_hi));
            let any = self.s.m.bin(c, Bin::Or, new_lo, new_hi);
            let z = self.s.m.i32(0);
            let scc = self.s.m.cmp(c, pred::NE, any, z);
            self.lp_set_both(scc_w, Val::Bit(scc));
            return Ok(());
        }

        // 2. Extra 64-bit / conditional scalar instructions used on wave64 lane masks.
        match name {
            "s_andn1_b64" | "s_orn1_b64" => {
                let ones = self.s.m.i32(u32::MAX);
                let op = if name == "s_andn1_b64" {
                    Bin::And
                } else {
                    Bin::Or
                };
                let a0 = self.lp_sop_half(inst, 0, 0)?;
                let a1 = self.lp_sop_half(inst, 0, 1)?;
                let b0 = self.lp_sop_half(inst, 1, 0)?;
                let b1 = self.lp_sop_half(inst, 1, 1)?;
                let na0 = self.s.m.bin(c, Bin::Xor, a0, ones);
                let na1 = self.s.m.bin(c, Bin::Xor, a1, ones);
                let r0 = self.s.m.bin(c, op, na0, b0);
                let r1 = self.s.m.bin(c, op, na1, b1);
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r0));
                    self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(r1));
                }
                let any = self.s.m.bin(c, Bin::Or, r0, r1);
                let z = self.s.m.i32(0);
                let scc = self.s.m.cmp(c, pred::NE, any, z);
                self.lp_set_both(scc_w, Val::Bit(scc));
                return Ok(());
            }
            "s_flbit_i32_b64" => {
                // Count leading zeros from bit 63 down, -1 if all zero.
                let (a, b) = (self.lp_sop_half(inst, 0, 0)?, self.lp_sop_half(inst, 0, 1)?);
                let i32t = self.s.t.i32;
                let fa = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 33, &[a]);
                let fb = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 33, &[b]);
                let (z, k32) = (self.s.m.i32(0), self.s.m.i32(32));
                let fa32 = self.s.m.bin(c, Bin::Add, fa, k32);
                let a_zero = self.s.m.cmp(c, pred::EQ, a, z);
                let fa_res = self.s.m.select(c, a_zero, fa, fa32);
                let b_nz = self.s.m.cmp(c, pred::NE, b, z);
                let r = self.s.m.select(c, b_nz, fb, fa_res);
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r));
                }
                return Ok(());
            }
            "s_bcnt0_i32_b64" | "s_ff0_i32_b64" => {
                let ones = self.s.m.i32(u32::MAX);
                let a_raw = self.lp_sop_half(inst, 0, 0)?;
                let b_raw = self.lp_sop_half(inst, 0, 1)?;
                let a = self.s.m.bin(c, Bin::Xor, a_raw, ones);
                let b = self.s.m.bin(c, Bin::Xor, b_raw, ones);
                let i32t = self.s.t.i32;
                let r = if name == "s_bcnt0_i32_b64" {
                    let na = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[a]);
                    let nb = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[b]);
                    let r = self.s.m.bin(c, Bin::Add, na, nb);
                    let z = self.s.m.i32(0);
                    let scc = self.s.m.cmp(c, pred::NE, r, z);
                    self.lp_set_both(scc_w, Val::Bit(scc));
                    r
                } else {
                    let fa = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[a]);
                    let fb = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[b]);
                    let (z, k32) = (self.s.m.i32(0), self.s.m.i32(32));
                    let fb32 = self.s.m.bin(c, Bin::Add, fb, k32);
                    let b_zero = self.s.m.cmp(c, pred::EQ, b, z);
                    let fb = self.s.m.select(c, b_zero, fb, fb32);
                    let a_nz = self.s.m.cmp(c, pred::NE, a, z);
                    self.s.m.select(c, a_nz, fa, fb)
                };
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r));
                }
                return Ok(());
            }
            "s_bitset0_b64" | "s_bitset1_b64" => {
                let Some(dc) = dst_code else {
                    return Err(name);
                };
                let old_lo = self.i32_of(inst.read(Reg::S(dc)).ok_or(name)?)?;
                let old_hi = self.i32_of(inst.read(Reg::S(dc + 1)).ok_or(name)?)?;
                let bit = self.operand(inst, src.first().ok_or(name)?)?;
                let (k31, k32, one, z) = (
                    self.s.m.i32(31),
                    self.s.m.i32(32),
                    self.s.m.i32(1),
                    self.s.m.i32(0),
                );
                let sh = self.s.m.bin(c, Bin::And, bit, k31);
                let m = self.s.m.bin(c, Bin::Shl, one, sh);
                let is_hi = self.s.m.bin(c, Bin::And, bit, k32);
                let is_hi = self.s.m.cmp(c, pred::NE, is_hi, z);
                let m_lo = self.s.m.select(c, is_hi, z, m);
                let m_hi = self.s.m.select(c, is_hi, m, z);
                let (r_lo, r_hi) = if name == "s_bitset1_b64" {
                    (
                        self.s.m.bin(c, Bin::Or, old_lo, m_lo),
                        self.s.m.bin(c, Bin::Or, old_hi, m_hi),
                    )
                } else {
                    let ones = self.s.m.i32(u32::MAX);
                    let n_lo = self.s.m.bin(c, Bin::Xor, m_lo, ones);
                    let n_hi = self.s.m.bin(c, Bin::Xor, m_hi, ones);
                    (
                        self.s.m.bin(c, Bin::And, old_lo, n_lo),
                        self.s.m.bin(c, Bin::And, old_hi, n_hi),
                    )
                };
                self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r_lo));
                self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(r_hi));
                return Ok(());
            }
            "s_bfm_b64" => {
                let a = self.operand(inst, src.first().ok_or(name)?)?;
                let b = self.operand(inst, src.get(1).ok_or(name)?)?;
                let i64t = self.s.m.int(64);
                self.s.flags |= flags::INT64;
                let k63 = self.s.m.i32(63);
                let a = self.s.m.bin(c, Bin::And, a, k63);
                let b = self.s.m.bin(c, Bin::And, b, k63);
                let a64 = self.s.m.cast(c, Cast::ZExt, a, i64t);
                let b64 = self.s.m.cast(c, Cast::ZExt, b, i64t);
                let one64 = self.s.m.int_const(i64t, 1);
                let m = self.s.m.bin(c, Bin::Shl, one64, a64);
                let m = self.s.m.bin(c, Bin::Sub, m, one64);
                let r = self.s.m.bin(c, Bin::Shl, m, b64);
                let (rl, rh) = self.split64(r);
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(rl));
                    self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(rh));
                }
                return Ok(());
            }
            "s_brev_b64" => {
                let a0 = self.lp_sop_half(inst, 0, 0)?;
                let a1 = self.lp_sop_half(inst, 0, 1)?;
                let i32t = self.s.t.i32;
                let r0 = self.s.op(c, "unary.i32", Attr::ReadNone, i32t, 30, &[a1]);
                let r1 = self.s.op(c, "unary.i32", Attr::ReadNone, i32t, 30, &[a0]);
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r0));
                    self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(r1));
                }
                return Ok(());
            }
            "s_cmov_b32" | "s_cmov_b64" => {
                let Some(dc) = dst_code else {
                    return Err(name);
                };
                let cond = self.scc_in(inst)?;
                let halves = if name == "s_cmov_b64" { 2u8 } else { 1 };
                for h in 0..halves {
                    let old = self.i32_of(inst.read(Reg::S(dc + h)).ok_or(name)?)?;
                    let new = self.lp_sop_half(inst, 0, h)?;
                    let r = self.s.m.select(c, cond, new, old);
                    self.lp_set_both(inst.write(Reg::S(dc + h)), Val::I32(r));
                }
                return Ok(());
            }
            "s_wqm_b64" => {
                let expand = |l: &mut Self, x: V| {
                    let (k1, k2, k11, k15) = (
                        l.s.m.i32(1),
                        l.s.m.i32(2),
                        l.s.m.i32(0x1111_1111),
                        l.s.m.i32(15),
                    );
                    let t1 = l.s.m.bin(c, Bin::LShr, x, k1);
                    let t = l.s.m.bin(c, Bin::Or, x, t1);
                    let t2 = l.s.m.bin(c, Bin::LShr, t, k2);
                    let t = l.s.m.bin(c, Bin::Or, t, t2);
                    let q = l.s.m.bin(c, Bin::And, t, k11);
                    l.s.m.bin(c, Bin::Mul, q, k15)
                };
                let a0 = self.lp_sop_half(inst, 0, 0)?;
                let a1 = self.lp_sop_half(inst, 0, 1)?;
                let r0 = expand(self, a0);
                let r1 = expand(self, a1);
                if let Some(dc) = dst_code {
                    self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(r0));
                    self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(r1));
                }
                let any = self.s.m.bin(c, Bin::Or, r0, r1);
                let z = self.s.m.i32(0);
                let scc = self.s.m.cmp(c, pred::NE, any, z);
                self.lp_set_both(scc_w, Val::Bit(scc));
                return Ok(());
            }
            _ => {}
        }

        // 3. Regular scalar op: run once when wave-uniform, or dual-half when waterfall-tainted.
        if self.lp_reads_divergent(inst) {
            self.sop(inst)?;
            self.lp_swap_half();
            let r1 = self.sop(inst);
            self.lp_swap_half();
            r1
        } else {
            self.sop(inst)?;
            self.lp_mirror_writes(inst);
            Ok(())
        }
    }

    /// Lowers a scalar memory (`Fields::Smem`) instruction in lane-pair mode.
    fn lp_smem(&mut self, inst: &Inst, site: (usize, usize)) -> Result<(), Why> {
        let per_half =
            self.x.res.waterfall.loads.contains(&site) || self.lp_reads_divergent(inst);
        if per_half {
            self.smem(inst, site)?;
            self.lp_swap_half();
            let r1 = self.smem(inst, site);
            self.lp_swap_half();
            r1
        } else {
            self.smem(inst, site)?;
            self.lp_mirror_writes(inst);
            Ok(())
        }
    }

    /// Lowers a vector ALU (`Fields::Valu`) instruction in lane-pair mode.
    fn lp_valu(&mut self, inst: &Inst, b: usize, i: usize) -> Result<(), Why> {
        let Fields::Valu(v) = &inst.fields else {
            unreachable!()
        };
        let name = inst.name();

        // 1. Vector compares (`v_cmp_*`, `v_cmpx_*`): exact 64-bit ballot masked by EXEC.
        if let Some(rest) = name.strip_prefix("v_cmp_").or(name.strip_prefix("v_cmpx_")) {
            if v.dpp.is_some() {
                return Err("a compare with DPP");
            }
            let code = if name.starts_with("v_cmpx_") {
                Some(EXEC)
            } else {
                match v.dst {
                    Some(Operand::Scalar { code, .. }) if code != NULL => Some(code),
                    _ => None,
                }
            };
            let exec_lo = self.i32_of(inst.read(Reg::S(EXEC)).ok_or("cmp EXEC_LO")?)?;
            let exec_hi = self.i32_of(inst.read(Reg::S(EXEC + 1)).ok_or("cmp EXEC_HI")?)?;

            let (ballot_lo, ballot_hi) = if self.x.res.waterfall.compares.contains(&(b, i)) {
                (exec_lo, exec_hi)
            } else {
                let lo_w = code.and_then(|c| inst.write(Reg::S(c)));
                self.compare(inst, rest)?;
                let bit_lo = lo_w
                    .and_then(|w| self.lane_bits.remove(&w))
                    .unwrap_or_else(|| self.s.m.bool(false));
                self.lp_swap_half();
                let r1 = self.compare(inst, rest);
                let bit_hi = lo_w
                    .and_then(|w| self.lane_bits.remove(&w))
                    .unwrap_or_else(|| self.s.m.bool(false));
                self.lp_swap_half();
                r1?;
                (
                    self.lp_ballot_masked(bit_lo, exec_lo),
                    self.lp_ballot_masked(bit_hi, exec_hi),
                )
            };
            if let Some(dc) = code {
                self.lp_set_both(inst.write(Reg::S(dc)), Val::I32(ballot_lo));
                self.lp_set_both(inst.write(Reg::S(dc + 1)), Val::I32(ballot_hi));
            }
            return Ok(());
        }

        // 2. Cross-half lane intrinsics.
        match name {
            "v_readlane_b32" => {
                let lane_raw = self.src(inst, 1)?;
                let v_lo = self.src(inst, 0)?;
                self.lp_swap_half();
                let v_hi = self.src(inst, 0);
                self.lp_swap_half();
                let v_hi = v_hi?;
                let c = self.cur;
                let res = if let Some(k) = self.s.m.int_value(lane_raw) {
                    let k = (k as u32) & 63;
                    let idx = self.s.m.i32(k & 31);
                    if k < 32 {
                        self.read_lane(v_lo, idx)
                    } else {
                        self.read_lane(v_hi, idx)
                    }
                } else {
                    let (k31, k32, z) = (self.s.m.i32(31), self.s.m.i32(32), self.s.m.i32(0));
                    let idx = self.s.m.bin(c, Bin::And, lane_raw, k31);
                    let from_lo = self.read_lane(v_lo, idx);
                    let from_hi = self.read_lane(v_hi, idx);
                    let hi_bit = self.s.m.bin(c, Bin::And, lane_raw, k32);
                    let is_hi = self.s.m.cmp(c, pred::NE, hi_bit, z);
                    self.s.m.select(c, is_hi, from_hi, from_lo)
                };
                self.s.flags |= flags::WAVE_OPS;
                if let Some(Operand::Scalar { code, .. }) = v.dst {
                    self.lp_set_both(inst.write(Reg::S(code)), Val::I32(res));
                }
                return Ok(());
            }
            "v_writelane_b32" => {
                // Ignores EXEC; writes scalar `src0` to lane `src1 & 63`.
                let Some(Operand::Vector { reg, .. }) = v.dst else {
                    return Err("a lane write");
                };
                let val = self.src(inst, 0)?;
                let lane_raw = self.src(inst, 1)?;
                let c = self.cur;
                let k63 = self.s.m.i32(63);
                let lane = self.s.m.bin(c, Bin::And, lane_raw, k63);
                let host_lane = self.lane_pair.as_ref().unwrap().host_lane;

                // Half 0 (console lanes 0..31)
                let old_lo = match inst.read(Reg::V(reg)) {
                    Some(o) => self.i32_of(o)?,
                    None => self.s.m.i32(0),
                };
                let is_lo = self.s.m.cmp(c, pred::EQ, host_lane, lane);
                let r_lo = self.s.m.select(c, is_lo, val, old_lo);
                self.write(inst, Reg::V(reg), r_lo, None);

                // Half 1 (console lanes 32..63)
                self.lp_swap_half();
                let old_hi = match inst.read(Reg::V(reg)) {
                    Some(o) => self.i32_of(o),
                    None => Ok(self.s.m.i32(0)),
                };
                let r1 = old_hi.map(|old_hi| {
                    let k32 = self.s.m.i32(32);
                    let clane_hi = self.s.m.bin(c, Bin::Or, host_lane, k32);
                    let is_hi = self.s.m.cmp(c, pred::EQ, clane_hi, lane);
                    let r_hi = self.s.m.select(c, is_hi, val, old_hi);
                    self.write(inst, Reg::V(reg), r_hi, None);
                });
                self.lp_swap_half();
                return r1;
            }
            "v_readfirstlane_b32" => {
                let dst_code = match v.dst {
                    Some(Operand::Scalar { code, .. }) if code != NULL => Some(code),
                    _ => None,
                };
                let dst_w = dst_code.and_then(|c| inst.write(Reg::S(c)));
                let is_waterfall = self.rq_active_handle.is_some()
                    || dst_w.is_some_and(|w| self.x.res.waterfall.reads.contains(&w));
                let v_lo = self.src(inst, 0)?;
                self.lp_swap_half();
                let v_hi = self.src(inst, 0);
                self.lp_swap_half();
                let v_hi = v_hi?;
                if is_waterfall {
                    if let Some(w) = dst_w {
                        self.vals.insert(w, Val::I32(v_lo));
                        self.lane_pair
                            .as_mut()
                            .unwrap()
                            .vals_hi
                            .insert(w, Val::I32(v_hi));
                    }
                    return Ok(());
                }
                let exec_lo = self.i32_of(inst.read(Reg::S(EXEC)).ok_or("firstlane EXEC_LO")?)?;
                let exec_hi = self.i32_of(inst.read(Reg::S(EXEC + 1)).ok_or("firstlane EXEC_HI")?)?;
                let c = self.cur;
                let res = if self.s.m.int_value(exec_lo) == Some(-1) {
                    let z = self.s.m.i32(0);
                    self.read_lane(v_lo, z)
                } else {
                    let (z, i32t) = (self.s.m.i32(0), self.s.t.i32);
                    let has_lo = self.s.m.cmp(c, pred::NE, exec_lo, z);
                    let has_hi = self.s.m.cmp(c, pred::NE, exec_hi, z);
                    let flo = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[exec_lo]);
                    let fhi = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[exec_hi]);
                    let flo_safe = self.s.m.select(c, has_lo, flo, z);
                    let fhi_safe = self.s.m.select(c, has_hi, fhi, z);
                    let val_lo = self.read_lane(v_lo, flo_safe);
                    let val_hi = self.read_lane(v_hi, fhi_safe);
                    let t = self.s.m.bool(true);
                    let no_lo = self.s.m.bin(c, Bin::Xor, has_lo, t);
                    let pick_hi = self.s.m.bin(c, Bin::And, no_lo, has_hi);
                    self.s.m.select(c, pick_hi, val_hi, val_lo)
                };
                self.s.flags |= flags::WAVE_OPS;
                self.lp_set_both(dst_w, Val::I32(res));
                return Ok(());
            }
            "v_mbcnt_lo_u32_b32" | "v_mbcnt_hi_u32_b32" => {
                let guard_lo = self.lp_exec_guard(inst, 0)?;
                let guard_hi = self.lp_exec_guard(inst, 1)?;
                let is_lo_op = name == "v_mbcnt_lo_u32_b32";
                let (host_lane, below_mask) = {
                    let lp = self.lane_pair.as_ref().unwrap();
                    (lp.host_lane, lp.lane_below_mask)
                };
                let c = self.cur;
                let i32t = self.s.t.i32;

                // Half 0 (console lanes 0..31)
                let (a0, b0) = (self.src(inst, 0)?, self.src(inst, 1)?);
                let r0 = if is_lo_op {
                    if self.s.m.int_value(a0) == Some(-1) {
                        self.s.m.bin(c, Bin::Add, host_lane, b0)
                    } else {
                        let m = self.s.m.bin(c, Bin::And, a0, below_mask);
                        let n = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[m]);
                        self.s.m.bin(c, Bin::Add, n, b0)
                    }
                } else {
                    // Upper 32 bits have zero bits below console lanes 0..31.
                    b0
                };
                self.write_i(inst, r0, guard_lo)?;

                // Half 1 (console lanes 32..63)
                self.lp_swap_half();
                let r1 = (|| -> Result<(), Why> {
                    let (a1, b1) = (self.src(inst, 0)?, self.src(inst, 1)?);
                    let r1 = if is_lo_op {
                        if self.s.m.int_value(a1) == Some(-1) {
                            let k32 = self.s.m.i32(32);
                            self.s.m.bin(c, Bin::Add, k32, b1)
                        } else {
                            let n =
                                self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[a1]);
                            self.s.m.bin(c, Bin::Add, n, b1)
                        }
                    } else if self.s.m.int_value(a1) == Some(-1) {
                        self.s.m.bin(c, Bin::Add, host_lane, b1)
                    } else {
                        let m = self.s.m.bin(c, Bin::And, a1, below_mask);
                        let n = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[m]);
                        self.s.m.bin(c, Bin::Add, n, b1)
                    };
                    self.write_i(inst, r1, guard_hi)
                })();
                self.lp_swap_half();
                return r1;
            }
            "v_add_f64" | "v_mul_f64" => {
                if v.omod != 0 || v.clamp || v.dpp.is_some() || v.sdwa.is_some() {
                    return Err("64-bit float output modifiers");
                }
                let Some(Operand::Vector { reg, .. }) = v.dst else {
                    return Err("a 64-bit float result");
                };
                let guard_lo = self.lp_exec_guard(inst, 0)?;
                let guard_hi = self.lp_exec_guard(inst, 1)?;
                let bin = if name == "v_add_f64" {
                    Bin::Add
                } else {
                    Bin::Mul
                };
                let emit_one = |l: &mut Self, guard: Option<V>| -> Result<(), Why> {
                    let (a_lo, a_hi) = l.f64_pair(inst, 0)?;
                    let (b_lo, b_hi) = l.f64_pair(inst, 1)?;
                    l.s.flags |= flags::DOUBLES;
                    let c = l.cur;
                    let f64t = l.s.m.double();
                    let i32t = l.s.t.i32;
                    let split_ty =
                        l.s.m.named_struct("dx.types.splitdouble", vec![i32t, i32t]);
                    let da = l.s.op(c, "makeDouble.f64", Attr::ReadNone, f64t, 101, &[a_lo, a_hi]);
                    let db = l.s.op(c, "makeDouble.f64", Attr::ReadNone, f64t, 101, &[b_lo, b_hi]);
                    let res = l.s.m.bin(c, bin, da, db);
                    let split = l
                        .s
                        .op(c, "splitDouble.f64", Attr::ReadNone, split_ty, 102, &[res]);
                    let r_lo = l.s.m.extract(c, split, 0);
                    let r_hi = l.s.m.extract(c, split, 1);
                    l.write(inst, Reg::V(reg), r_lo, guard);
                    l.write(inst, Reg::V(reg + 1), r_hi, guard);
                    Ok(())
                };
                emit_one(self, guard_lo)?;
                self.lp_swap_half();
                let r1 = emit_one(self, guard_hi);
                self.lp_swap_half();
                return r1;
            }
            _ => {}
        }

        // 3. Regular & carry-producing VALU ops: single-eval when wave-uniform, skip dead
        //    halves, otherwise run half 0 then half 1 via O(1) swap.
        let hguard_lo = self.lp_half_guard_of(inst.read(Reg::S(EXEC)))?;
        let hguard_hi = self.lp_half_guard_of(inst.read(Reg::S(EXEC + 1)))?;
        let carry_code = match v.carry {
            Some(Operand::Scalar { code, .. }) if code != NULL => Some(code),
            _ => None,
        };
        let carry_lo_w = carry_code.and_then(|c| inst.write(Reg::S(c)));
        let carry_hi_w = carry_code.and_then(|c| inst.write(Reg::S(c + 1)));

        // Single-eval fast path: no carry, no DPP, no half-mask op, same guard, and every
        // non-EXEC read has the exact same value in both halves.
        if carry_code.is_none()
            && v.dpp.is_none()
            && hguard_lo == hguard_hi
            && hguard_lo != HalfGuard::Dead
            && !Self::lp_reads_half_mask(inst)
            && inst.reads.iter().all(|&(r, rv)| {
                matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1) || self.lp_val_same_both(rv)
            })
        {
            let g = match hguard_lo {
                HalfGuard::Full => None,
                HalfGuard::Cond(g) => Some(g),
                HalfGuard::Dead => unreachable!(),
            };
            self.lane_pair.as_mut().unwrap().cur_guard = g;
            self.valu(inst, b, i)?;
            self.lane_pair.as_mut().unwrap().cur_guard = None;
            self.lp_mirror_writes_with_floats(inst);
            return Ok(());
        }

        let cbit_lo = match hguard_lo {
            HalfGuard::Dead => {
                self.lp_keep_old_vgpr_writes(inst);
                carry_lo_w.map(|_| self.s.m.bool(false))
            }
            HalfGuard::Full | HalfGuard::Cond(_) => {
                let g = match hguard_lo {
                    HalfGuard::Cond(g) => Some(g),
                    _ => None,
                };
                self.lane_pair.as_mut().unwrap().cur_guard = g;
                self.valu(inst, b, i)?;
                carry_lo_w.and_then(|w| self.lane_bits.remove(&w))
            }
        };

        self.lp_swap_half();
        let (r1, cbit_hi) = match hguard_hi {
            HalfGuard::Dead => {
                self.lp_keep_old_vgpr_writes(inst);
                (Ok(()), carry_lo_w.map(|_| self.s.m.bool(false)))
            }
            HalfGuard::Full | HalfGuard::Cond(_) => {
                let g = match hguard_hi {
                    HalfGuard::Cond(g) => Some(g),
                    _ => None,
                };
                self.lane_pair.as_mut().unwrap().cur_guard = g;
                let r1 = self.valu(inst, b, i);
                let cb = carry_lo_w.and_then(|w| self.lane_bits.remove(&w));
                (r1, cb)
            }
        };
        self.lane_pair.as_mut().unwrap().cur_guard = None;
        self.lp_swap_half();
        r1?;

        if let (Some(bl), Some(bh)) = (cbit_lo, cbit_hi) {
            let exec_lo = self.i32_of(inst.read(Reg::S(EXEC)).ok_or("carry EXEC_LO")?)?;
            let exec_hi = self.i32_of(inst.read(Reg::S(EXEC + 1)).ok_or("carry EXEC_HI")?)?;
            let w_lo = self.lp_ballot_masked(bl, exec_lo);
            let w_hi = self.lp_ballot_masked(bh, exec_hi);
            self.lp_set_both(carry_lo_w, Val::I32(w_lo));
            self.lp_set_both(carry_hi_w, Val::I32(w_hi));
        }
        Ok(())
    }

    /// Lowers `Fields::Ds` (LDS, `ds_swizzle_b32`, `ds_bpermute_b32`) in lane-pair mode.
    fn lp_ds(&mut self, inst: &Inst, b: usize, i: usize) -> Result<(), Why> {
        let name = inst.name();
        let guard_lo = self.lp_exec_guard(inst, 0)?;
        let guard_hi = self.lp_exec_guard(inst, 1)?;

        if name == "ds_bpermute_b32" {
            let Fields::Ds {
                dst,
                addr,
                data,
                offset0,
                offset1,
                gds,
            } = &inst.fields
            else {
                unreachable!()
            };
            if *gds {
                return Err("GDS");
            }
            let Some(Operand::Vector { reg, .. }) = *dst else {
                return Err("a permute result");
            };
            let offset = u32::from(*offset0) | (u32::from(*offset1) << 8);
            let c = self.cur;
            let z = self.s.m.i32(0);

            // Source data from BOTH halves (inactive source lanes supply 0).
            let a_lo = self.vgprs(inst, addr.as_ref().ok_or("a permute address")?, 1)?[0];
            let x_lo_raw = self.vgprs(inst, data.first().ok_or("a permute source")?, 1)?[0];
            let x_lo = match guard_lo {
                Some(g) => self.s.m.select(c, g, x_lo_raw, z),
                None => x_lo_raw,
            };

            self.lp_swap_half();
            let a_hi = self.vgprs(inst, addr.as_ref().ok_or("a permute address")?, 1);
            let x_hi_raw = self.vgprs(inst, data.first().ok_or("a permute source")?, 1);
            self.lp_swap_half();
            let a_hi = a_hi?[0];
            let x_hi_raw = x_hi_raw?[0];
            let x_hi = match guard_hi {
                Some(g) => self.s.m.select(c, g, x_hi_raw, z),
                None => x_hi_raw,
            };

            let mut permute_one = |addr_v: V| -> V {
                let o = self.s.m.i32(offset);
                let at = self.s.m.bin(c, Bin::Add, addr_v, o);
                let (k2, k31, k32) = (self.s.m.i32(2), self.s.m.i32(31), self.s.m.i32(32));
                let src = self.s.m.bin(c, Bin::LShr, at, k2);
                let idx = self.s.m.bin(c, Bin::And, src, k31);
                let hi_bit = self.s.m.bin(c, Bin::And, src, k32);
                let is_hi = self.s.m.cmp(c, pred::NE, hi_bit, z);
                let from_lo = self.read_lane(x_lo, idx);
                let from_hi = self.read_lane(x_hi, idx);
                self.s.m.select(c, is_hi, from_hi, from_lo)
            };

            let r_lo = permute_one(a_lo);
            let r_hi = permute_one(a_hi);
            self.s.flags |= flags::WAVE_OPS;

            self.write(inst, Reg::V(reg), r_lo, guard_lo);
            self.lp_swap_half();
            self.write(inst, Reg::V(reg), r_hi, guard_hi);
            self.lp_swap_half();
            return Ok(());
        }

        // `ds_swizzle_b32`, `ds_read*`, `ds_write*`, `ds_*` atomics.
        self.lane_pair.as_mut().unwrap().cur_guard = guard_lo;
        self.ds(inst, b, i)?;

        self.lp_swap_half();
        self.lane_pair.as_mut().unwrap().cur_guard = guard_hi;
        let r1 = self.ds(inst, b, i);
        self.lane_pair.as_mut().unwrap().cur_guard = None;
        self.lp_swap_half();
        r1?;

        // Emit TGSM memory fence ONLY (mode = 8, NO group sync bit 0!) after LDS
        // writes/atomics so intra-wave LDS writes are visible across Volta+/Ada ITS.
        if !(name.starts_with("ds_read") || name.starts_with("ds_swizzle")) {
            let mode = self.s.m.i32(8);
            let void = self.s.t.void;
            self.s
                .op(self.cur, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
        }
        Ok(())
    }

    /// Lowers `Fields::Buffer`, `Fields::Image`, or `Fields::Flat` across both halves.
    fn lp_mem_dual(&mut self, inst: &Inst, b: usize, i: usize) -> Result<(), Why> {
        let hguard_lo = self.lp_half_guard_of(inst.read(Reg::S(EXEC)))?;
        let hguard_hi = self.lp_half_guard_of(inst.read(Reg::S(EXEC + 1)))?;

        let run_one = |l: &mut Self| -> Result<(), Why> {
            match &inst.fields {
                Fields::Buffer { .. } => l.buffer(inst, b, i),
                Fields::Image { .. } => l.image(inst, b, i),
                Fields::Flat { .. } if inst.name().starts_with("global_") => l.flat(inst, b, i),
                Fields::Flat { .. } => Err("flat memory"),
                _ => unreachable!(),
            }
        };

        match hguard_lo {
            HalfGuard::Dead => self.lp_keep_old_vgpr_writes(inst),
            HalfGuard::Full | HalfGuard::Cond(_) => {
                self.lane_pair.as_mut().unwrap().cur_guard = match hguard_lo {
                    HalfGuard::Cond(g) => Some(g),
                    _ => None,
                };
                run_one(self)?;
            }
        }

        self.lp_swap_half();
        let r1 = match hguard_hi {
            HalfGuard::Dead => {
                self.lp_keep_old_vgpr_writes(inst);
                Ok(())
            }
            HalfGuard::Full | HalfGuard::Cond(_) => {
                self.lane_pair.as_mut().unwrap().cur_guard = match hguard_hi {
                    HalfGuard::Cond(g) => Some(g),
                    _ => None,
                };
                run_one(self)
            }
        };
        self.lane_pair.as_mut().unwrap().cur_guard = None;
        self.lp_swap_half();
        r1
    }

    /// Lowers a `RayQuery` SESE walk for both halves sequentially:
    /// half 0 runs `lower_rayquery_walk(wi)` -> `half1_entry_blk` -> half 1 runs
    /// `lower_rayquery_walk(wi)` -> `plan.exit`.
    fn lp_lower_rayquery_walk(&mut self, wi: usize) -> Result<(), Stop> {
        let plan = self.rq_plan.as_ref().expect("rq_plan").walks[wi].clone();
        let half1_entry_blk = self.s.m.new_block();

        // Half 0
        self.rq_exit_override = Some(half1_entry_blk);
        self.lower_rayquery_walk(wi)?;
        self.rq_exit_override = None;

        // If `MultiBlock`, allocate fresh DXIL blocks for half 1's candidate body.
        if let rayquery::BodyPlan::MultiBlock { ref body_order, .. } = plan.body {
            for &sb in body_order {
                self.block[sb] = Some(self.s.m.new_block());
                self.tail[sb] = None;
            }
        }

        // Half 1
        self.lp_swap_half();
        self.cur = half1_entry_blk;
        self.cur_ir = plan.head;
        let r1 = self.lower_rayquery_walk(wi);
        let comm_hi = self.rq_comm_cur.clone();
        self.lp_swap_half();
        r1?;

        // Mirror outgoing `rq_comm_out_hi` for `latch_exit_pred`.
        self.lane_pair.as_mut().unwrap().rq_comm_out_hi[plan.latch_exit_pred] = Some(comm_hi);
        Ok(())
    }

    /// Emits the exact wave-uniform terminator of console IR block `b`.
    fn lp_exit(&mut self, b: usize) -> Result<(), Stop> {
        let blk = &self.x.p.blocks[b];
        let offset = blk.insts.last().map_or(blk.offset, |i| i.machine.offset);
        let term = match blk.exit {
            Exit::End => Term::Ret,
            Exit::Indirect => return Err(unsupported(offset, "an indirect jump")),
            Exit::Jump(t) if self.counters.contains_key(&t) && self.rpo[t] <= self.rpo[b] => {
                let ok = self.count_iteration(t, pred::IULT);
                let abort = self.abort_block();
                Term::CondBr(ok, self.block[t].expect("reachable"), abort)
            }
            Exit::Jump(t) => {
                self.enter_loop(b, t, self.cur);
                Term::Br(self.block[t].expect("reachable"))
            }
            Exit::Branch { taken, not_taken } => {
                let last = blk
                    .insts
                    .last()
                    .ok_or_else(|| unsupported(offset, "branch without terminator"))?;
                let c = self.cur;
                let (cond, taken, not_taken) = match last.name() {
                    "s_cbranch_scc1" => {
                        let s = self
                            .scc_in(last)
                            .map_err(|w| unsupported(offset, w))?;
                        (s, taken, not_taken)
                    }
                    "s_cbranch_scc0" => {
                        let s = self
                            .scc_in(last)
                            .map_err(|w| unsupported(offset, w))?;
                        (s, not_taken, taken)
                    }
                    "s_cbranch_execz" | "s_cbranch_execnz" => {
                        let lo = self
                            .i32_of(
                                last.read(Reg::S(EXEC))
                                    .ok_or_else(|| unsupported(offset, "exec branch"))?,
                            )
                            .map_err(|w| unsupported(offset, w))?;
                        let hi = self
                            .i32_of(
                                last.read(Reg::S(EXEC + 1))
                                    .ok_or_else(|| unsupported(offset, "exec branch"))?,
                            )
                            .map_err(|w| unsupported(offset, w))?;
                        let any = self.s.m.bin(c, Bin::Or, lo, hi);
                        let z = self.s.m.i32(0);
                        let nz = self.s.m.cmp(c, pred::NE, any, z);
                        if last.name() == "s_cbranch_execnz" {
                            (nz, taken, not_taken)
                        } else {
                            (nz, not_taken, taken)
                        }
                    }
                    "s_cbranch_vccz" | "s_cbranch_vccnz" => {
                        let lo = self
                            .i32_of(
                                last.read(Reg::S(VCC))
                                    .ok_or_else(|| unsupported(offset, "vcc branch"))?,
                            )
                            .map_err(|w| unsupported(offset, w))?;
                        let hi = self
                            .i32_of(
                                last.read(Reg::S(VCC + 1))
                                    .ok_or_else(|| unsupported(offset, "vcc branch"))?,
                            )
                            .map_err(|w| unsupported(offset, w))?;
                        let any = self.s.m.bin(c, Bin::Or, lo, hi);
                        let z = self.s.m.i32(0);
                        let nz = self.s.m.cmp(c, pred::NE, any, z);
                        if last.name() == "s_cbranch_vccnz" {
                            (nz, taken, not_taken)
                        } else {
                            (nz, not_taken, taken)
                        }
                    }
                    other => return Err(unsupported(offset, other)),
                };

                let back =
                    |l: &Self, to: usize| l.counters.contains_key(&to) && l.rpo[to] <= l.rpo[b];
                let cond = if back(self, taken) {
                    let ok = self.count_iteration(taken, pred::IULT);
                    self.s.m.bin(self.cur, Bin::And, cond, ok)
                } else if back(self, not_taken) {
                    let stop = self.count_iteration(not_taken, pred::IUGE);
                    self.s.m.bin(self.cur, Bin::Or, cond, stop)
                } else {
                    cond
                };
                let (t, f) = (self.edge(b, taken), self.edge(b, not_taken));
                for (to, via) in [(taken, t), (not_taken, f)] {
                    if !back(self, to) {
                        let from = if Some(via) == self.block[to] {
                            self.cur
                        } else {
                            via
                        };
                        self.enter_loop(b, to, from);
                    }
                }
                Term::CondBr(cond, t, f)
            }
        };
        self.s.m.terminate(self.cur, term);
        Ok(())
    }

    /// Fills all half-0, half-1, `RayQuery` committed-state, and breakless-loop phis.
    fn lp_fill_phis(&mut self) -> Result<(), Stop> {
        // Fill half-0 + shared phis (`self.data_phis`).
        let phis_lo = std::mem::take(&mut self.data_phis);
        self.lp_fill_phi_list(&phis_lo)?;

        // Fill half-1 phis (`lp.data_phis_hi`).
        let phis_hi = std::mem::take(&mut self.lane_pair.as_mut().unwrap().data_phis_hi);
        self.lp_swap_half();
        let r1 = self.lp_fill_phi_list(&phis_hi);
        self.lp_swap_half();
        r1?;

        // Fill RayQuery committed-field phis for both halves.
        let p = self.x.p;
        let rq_phis_lo = std::mem::take(&mut self.rq_comm_phis);
        for (b, wi, slot, pv) in rq_phis_lo {
            let mut inc = Vec::new();
            for &q in &p.blocks[b].preds {
                if self.is_removed_rq_backedge(q, b) {
                    continue;
                }
                let Some(qb) = self.tail[q] else { continue };
                let qb = self.edges.get(&(q, b)).copied().unwrap_or(qb);
                let val = self.rq_comm_out[q]
                    .as_ref()
                    .map_or_else(|| self.s.m.i32(0), |c| c[wi][slot]);
                inc.push((val, qb));
            }
            self.s.m.set_phi(pv, inc);
        }
        let rq_phis_hi = std::mem::take(&mut self.lane_pair.as_mut().unwrap().rq_comm_phis_hi);
        for (b, wi, slot, pv) in rq_phis_hi {
            let mut inc = Vec::new();
            for &q in &p.blocks[b].preds {
                if self.is_removed_rq_backedge(q, b) {
                    continue;
                }
                let Some(qb) = self.tail[q] else { continue };
                let qb = self.edges.get(&(q, b)).copied().unwrap_or(qb);
                let val = self.lane_pair.as_ref().unwrap().rq_comm_out_hi[q]
                    .as_ref()
                    .map_or_else(|| self.s.m.i32(0), |c| c[wi][slot]);
                inc.push((val, qb));
            }
            self.s.m.set_phi(pv, inc);
        }

        // Fill breakless loop counter phis (if any).
        let counters: Vec<(V, Vec<(V, usize)>)> =
            self.counters.values().map(|(v, inc)| (*v, inc.clone())).collect();
        for (phi, inc) in counters {
            self.s.m.set_phi(phi, inc);
        }
        Ok(())
    }

    fn lp_fill_phi_list(&mut self, list: &[(V, usize, usize)]) -> Result<(), Stop> {
        let p = self.x.p;
        for &(v, b, i) in list {
            let phi = &p.blocks[b].phis[i];
            let bit = phi.reg == Reg::Scc;
            let numbers = !bit
                && phi
                    .args
                    .iter()
                    .any(|a| matches!(self.vals.get(a), Some(Val::I32(_))));
            let mut incoming = Vec::new();
            for (n, &q) in p.blocks[b].preds.iter().enumerate() {
                if self.is_removed_rq_backedge(q, b) {
                    continue;
                }
                let Some(qb) = self.tail[q] else { continue };
                let qb = self.edges.get(&(q, b)).copied().unwrap_or(qb);
                if !bit
                    && let Some(&ov) = self.walk_exit_overrides.get(&(b, q, phi.reg))
                {
                    incoming.push((ov, qb));
                    continue;
                }
                let arg = phi.args[n];
                if !self.vals.contains_key(&arg)
                    && let Some(&(param, dword)) = self.params.get(&arg)
                {
                    let val = self.user(param, dword);
                    self.vals.insert(arg, val);
                }
                let x = match (self.vals.get(&arg).copied(), bit) {
                    (Some(Val::I32(x)), false) | (Some(Val::Bit(x)), true) => x,
                    (Some(Val::Missing(_)) | None, false)
                        if numbers && self.dead(arg, &mut Vec::new()) =>
                    {
                        self.s.m.i32(0)
                    }
                    (Some(Val::Missing(why)), _) if self.read_phis.contains(&phi.value) => {
                        return Err(Stop::Retry(phi.value, why));
                    }
                    (_, false) => self.s.m.i32(0),
                    (_, true) => self.s.m.bool(false),
                };
                incoming.push((x, qb));
            }
            self.s.m.set_phi(v, incoming);
        }
        Ok(())
    }
}
