//! Offline RDNA2 software BVH traversal -> SM 6.6 / DXR 1.1 `RayQuery` lifter.
//!
//! Lifts Single-Entry Single-Exit (`SESE`) `image_bvh*_intersect_ray` traversal loops
//! and all associated `resource::MEMORY` (`global_load_*` / `s_load_*`) TLAS/BLAS node
//! reads into native DXIL 1.6 inline `RayQuery` (`allocateRayQuery`,
//! `rayQuery_TraceRayInline`, `rayQuery_Proceed.i1`,
//! `rayQuery_CommitNonOpaqueTriangleHit`, `rayQuery_StateScalar.*`,
//! `rayQuery_StateVector.f32`), binding each distinct TLAS descriptor-table slot as a
//! root `RaytracingAccelerationStructure` SRV at `t<SLOT_RTAS + k>, space 1`.
//!
//! Result: zero runtime BVH translation, zero software node emulation, zero
//! `SLOT_MEMORY (t254)` / `SLOT_FAULTS (u253)` bindings on lifted raytracing shaders.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::super::bitcode::{Attr, Bin, Cast, Term, V, pred};
use super::super::shader::{SLOT_RTAS, SLOT_RTAS_INST_META, SLOT_RTAS_POS_POOL};
use super::{Lower, MaskData, Parts, Stop, Val, Why, unsupported};

/// Per-walk committed metadata slots:
/// - `0..5`: `[InstanceId, Contribution, InstanceIndex, Geometry << 8, Primitive]`
/// - `5..17`: `CommittedObjectToWorld3x4` (`3 rows x 4 cols`, `f32` bitcast to `i32`)
/// - `17..26`: `R-04` committed hit triangle BLAS-space vertices `[v0.xyz, v1.xyz, v2.xyz]` (`f32` bitcast to `i32`)
pub(super) const RQ_COMM_MAX_SLOTS: usize = 26;
use crate::gfx10::{Fields, Operand};
use crate::ir::{EXEC, Exit, Inst, Program, Reg, Value};
use crate::native::{HwStage, RootType};
use crate::resource::{self, MEMORY, Site, Source};
use crate::structure::{Atom, Bool, Structured};

fn is_explicit_src_inst(inst: &Inst, r: Reg) -> bool {
    let check_op = |op: &Operand| match (*op, r) {
        (Operand::Vector { reg, dwords }, Reg::V(vr)) => vr >= reg && vr < reg + dwords,
        (Operand::Scalar { code, dwords }, Reg::S(sr)) => sr >= code && sr < code + dwords,
        _ => false,
    };
    match &inst.fields {
        Fields::Valu(vf) => vf.src.iter().any(check_op),
        Fields::Sop { src, .. } => src.iter().any(check_op),
        Fields::Flat { addr, saddr, .. } => {
            addr.iter().any(check_op) || saddr.iter().any(check_op)
        }
        Fields::Smem { base, soffset, .. } => check_op(base) || check_op(soffset),
        Fields::Buffer {
            addr,
            rsrc,
            soffset,
            data,
            ..
        } => {
            let nm = inst.name();
            let data_is_src = nm.contains("store") || nm.contains("atomic");
            check_op(addr)
                || check_op(rsrc)
                || check_op(soffset)
                || (data_is_src && data.iter().any(check_op))
        }
        Fields::Ds { addr, data, .. } => {
            addr.iter().any(check_op) || data.iter().any(check_op)
        }
        Fields::Image {
            addr, rsrc, data, ..
        } => {
            let nm = inst.name();
            let data_is_src = nm.contains("store") || nm.contains("atomic");
            addr.iter().any(check_op) || check_op(rsrc) || (data_is_src && check_op(data))
        }
        _ => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BvhField {
    RootPtr,
    InstanceId,
    Contribution,
    Base,
    InstanceIndex,
    Geometry,
    Primitive,
    ObjToWorldRow(u8),
    BlasHeader60,
    TriOrderByte,
    TriVertex,
}

impl BvhField {
    pub(super) fn comm_slot(self) -> Option<usize> {
        match self {
            Self::InstanceId => Some(0),
            Self::Contribution => Some(1),
            Self::InstanceIndex => Some(2),
            Self::Geometry => Some(3),
            Self::Primitive => Some(4),
            Self::RootPtr
            | Self::Base
            | Self::ObjToWorldRow(_)
            | Self::BlasHeader60
            | Self::TriOrderByte
            | Self::TriVertex => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum TminSpec {
    Const(u32),
    Val(Value),
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum MaskSpec {
    Const(u8),
    DynamicLow8(Value),
    DynamicShift24(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandMeaning {
    PreviousHitKind,
    CandT,
    BaryI,
    BaryJ,
    HitKind,
    RcpDenSign,
    Zero,
    One,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutMeaning {
    CommittedT,
    BaryI,
    BaryJ,
    HitKind,
    Instance,
    Hit,
    Zero,
    KeepInit,
    BodyCarried(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitCond {
    Eq(u32),
    Ne(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct BodyCarriedVgpr {
    pub reg: u8,
    /// SSA values read inside `[C..J)` that carry the incoming iteration value of `Reg::V(reg)`.
    pub in_vals: Vec<Value>,
    /// SSA value of `Reg::V(reg)` at the end of `[C..J)` (`None` if unchanged).
    pub end_val: Option<Value>,
}

#[derive(Debug, Clone)]
pub(crate) enum BodyPlan {
    None,
    MultiBlock {
        cb: usize,
        cand_entry: usize,
        jb: usize,
        j_start: usize,
        body_order: Vec<usize>,
        body_set: BTreeSet<usize>,
        dec_val: Value,
        cond: CommitCond,
        forced_atoms: HashMap<Atom, bool>,
        cand_inputs: Vec<(Value, CandMeaning)>,
        body_carried: Vec<BodyCarriedVgpr>,
    },
    SingleBlock {
        cb: usize,
        c_ii: usize,
        j_ii: usize,
        dec_val: Value,
        cond: CommitCond,
        forced_atoms: HashMap<Atom, bool>,
        cand_inputs: Vec<(Value, CandMeaning)>,
        body_carried: Vec<BodyCarriedVgpr>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Tlas {
    Root(usize),
    Heap(Site),
}

#[derive(Debug, Clone)]
pub(crate) struct WalkPlan {
    pub head: usize,
    pub exit: usize,
    pub ext_pred: usize,
    pub latch_exit_pred: usize,
    pub reg: BTreeSet<usize>,
    pub tlas: Tlas,
    /// `[tmax, ox, oy, oz, dx, dy, dz]` VGPR indices, evaluated at end of `ext_pred`.
    pub ray_entry_vals: [Option<Value>; 7],
    /// `EXEC` mask `Value` at end of `ext_pred`, if any.
    pub exec_entry_val: Option<Value>,
    pub tmin: TminSpec,
    pub instance_mask: MaskSpec,
    pub ray_flags: u32,
    pub dyn_ray_flags: Option<Value>,
    pub reads_vbuffer_pos: bool,
    pub body: BodyPlan,
    /// `(vr, out_ssa_val, init_ssa_val_at_ext_pred, meaning)`
    pub live_outs: Vec<(u8, Value, Option<Value>, OutMeaning)>,
}

#[derive(Debug, Clone)]
pub(crate) struct OutsideMemLoad {
    pub field: BvhField,
    pub src_walks: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct RayQueryPlan {
    /// Distinct `(title_root_slot, table_dword)` TLAS descriptor-table bindings (`<= 4`).
    pub tlas_views: Vec<(u8, u32)>,
    pub tlas_view_sites: HashSet<Site>,
    pub walks: Vec<WalkPlan>,
    pub head_to_walk: HashMap<usize, usize>,
    /// All IR blocks inside any walk's `reg`.
    pub all_sese_blocks: BTreeSet<usize>,
    /// IR blocks inside `all_sese_blocks` that are skipped (`reg \ ({head} U multi_body_blocks)`).
    pub skipped_blocks: HashSet<usize>,
    /// Multi-block candidate body blocks (handled inside `lower_rayquery_walk`, skipped by top-level `run_ir` loop).
    pub multi_body_blocks: HashSet<usize>,
    pub body_mem_loads: HashMap<Site, BvhField>,
    pub outside_mem_loads: HashMap<Site, OutsideMemLoad>,
    pub has_vbuffer_pos: bool,
}

impl RayQueryPlan {
    #[inline]
    pub(super) fn comm_slots(&self) -> usize {
        if self.has_vbuffer_pos {
            RQ_COMM_MAX_SLOTS
        } else {
            5
        }
    }
    pub(super) fn is_skipped_inst(&self, b: usize, i: usize) -> bool {
        if !self.all_sese_blocks.contains(&b) {
            return false;
        }
        if self.body_mem_loads.contains_key(&(b, i)) {
            return true;
        }
        for w in &self.walks {
            if !w.reg.contains(&b) {
                continue;
            }
            return match &w.body {
                BodyPlan::None => true,
                BodyPlan::MultiBlock {
                    jb,
                    j_start,
                    body_set,
                    ..
                } => !body_set.contains(&b) || (b == *jb && i >= *j_start),
                BodyPlan::SingleBlock { cb, c_ii, j_ii, .. } => {
                    !(b == *cb && i >= *c_ii && i < *j_ii)
                }
            };
        }
        true
    }
}

fn op_const_u32(op: &Operand) -> Option<u32> {
    match *op {
        Operand::Literal(x) => Some(x),
        Operand::Const(c) => resource::inline(c),
        _ => None,
    }
}

fn natural_loop(p: &Program, head: usize, latch: usize) -> BTreeSet<usize> {
    let mut body = BTreeSet::new();
    body.insert(head);
    let mut stack = vec![latch];
    while let Some(b) = stack.pop() {
        if body.insert(b) {
            for &pred in &p.blocks[b].preds {
                stack.push(pred);
            }
        }
    }
    body
}

fn compute_doms(p: &Program) -> Vec<BTreeSet<usize>> {
    let n = p.blocks.len();
    let all: BTreeSet<usize> = (0..n).collect();
    let mut dom = vec![all; n];
    if n > 0 {
        dom[0] = BTreeSet::from([0]);
    }
    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..n {
            if p.blocks[b].preds.is_empty() {
                continue;
            }
            let mut it = p.blocks[b].preds.iter();
            let first = *it.next().unwrap();
            let mut new_d = dom[first].clone();
            for &pr in it {
                new_d.retain(|x| dom[pr].contains(x));
            }
            new_d.insert(b);
            if new_d != dom[b] {
                dom[b] = new_d;
                changed = true;
            }
        }
    }
    dom
}

fn compute_pdoms(p: &Program) -> Vec<BTreeSet<usize>> {
    let n = p.blocks.len();
    let all: BTreeSet<usize> = (0..n).collect();
    let mut pdom = vec![all; n];
    for b in 0..n {
        if p.blocks[b].exit.successors().is_empty() {
            pdom[b] = BTreeSet::from([b]);
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            let succs = p.blocks[b].exit.successors();
            if succs.is_empty() {
                continue;
            }
            let mut it = succs.iter();
            let first = *it.next().unwrap();
            let mut new_p = pdom[first].clone();
            for &s in it {
                new_p.retain(|x| pdom[s].contains(x));
            }
            new_p.insert(b);
            if new_p != pdom[b] {
                pdom[b] = new_p;
                changed = true;
            }
        }
    }
    pdom
}

fn region_until(p: &Program, head: usize, exit: usize) -> BTreeSet<usize> {
    let mut vis = BTreeSet::new();
    let mut stack = vec![head];
    while let Some(b) = stack.pop() {
        if b == exit || !vis.insert(b) {
            continue;
        }
        for s in p.blocks[b].exit.successors() {
            if s != exit {
                stack.push(s);
            }
        }
    }
    vis
}

struct ValueMap<'a> {
    p: &'a Program,
    def_inst: HashMap<Value, (usize, usize)>,
    def_phi: HashMap<Value, (usize, usize)>,
}

impl<'a> ValueMap<'a> {
    fn new(p: &'a Program) -> Self {
        let mut def_inst = HashMap::new();
        let mut def_phi = HashMap::new();
        for (b, blk) in p.blocks.iter().enumerate() {
            for (pi, phi) in blk.phis.iter().enumerate() {
                def_phi.insert(phi.value, (b, pi));
            }
            for (ii, inst) in blk.insts.iter().enumerate() {
                for &(_, v) in &inst.writes {
                    def_inst.insert(v, (b, ii));
                }
            }
        }
        Self {
            p,
            def_inst,
            def_phi,
        }
    }

    fn const_of_op(&self, inst: &Inst, op: &Operand) -> Option<u32> {
        if let Some(k) = op_const_u32(op) {
            return Some(k);
        }
        let r = match *op {
            Operand::Scalar { code, .. } => Reg::S(code),
            Operand::Vector { reg, .. } => Reg::V(reg),
            _ => return None,
        };
        let v = inst.read(r)?;
        let &(b, ii) = self.def_inst.get(&v)?;
        let di = &self.p.blocks[b].insts[ii];
        match (di.name(), &di.fields) {
            ("s_mov_b32", Fields::Sop { src, .. }) => op_const_u32(&src[0]),
            ("v_mov_b32", Fields::Valu(vf)) => op_const_u32(&vf.src[0]),
            ("s_brev_b32", Fields::Sop { src, .. }) => op_const_u32(&src[0]).map(u32::reverse_bits),
            ("v_brev_b32", Fields::Valu(vf)) => op_const_u32(&vf.src[0]).map(u32::reverse_bits),
            _ => None,
        }
    }

    fn peel_moves(&self, mut v: Value) -> Value {
        for _ in 0..16 {
            if let Some(&(b, ii)) = self.def_inst.get(&v) {
                let di = &self.p.blocks[b].insts[ii];
                match (di.name(), &di.fields) {
                    ("v_mov_b32", Fields::Valu(vf)) => {
                        if let Operand::Vector { reg, .. } = vf.src[0]
                            && let Some(sv) = di.read(Reg::V(reg))
                        {
                            v = sv;
                            continue;
                        }
                        if let Operand::Scalar { code, .. } = vf.src[0]
                            && let Some(sv) = di.read(Reg::S(code))
                        {
                            v = sv;
                            continue;
                        }
                    }
                    ("s_mov_b32", Fields::Sop { src, .. }) => {
                        if let Operand::Scalar { code, .. } = src[0]
                            && let Some(sv) = di.read(Reg::S(code))
                        {
                            v = sv;
                            continue;
                        }
                    }
                    ("s_max_i32", Fields::Sop { src, .. }) => {
                        if src.len() == 2
                            && op_const_u32(&src[1]) == Some(0)
                            && let Operand::Scalar { code, .. } = src[0]
                            && let Some(sv) = di.read(Reg::S(code))
                        {
                            v = sv;
                            continue;
                        }
                    }
                    _ => {}
                }
            }
            break;
        }
        v
    }

    fn reaches_val(&self, start: Value, target: Value, reg: &BTreeSet<usize>) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![start];
        while let Some(v) = stack.pop() {
            let v = self.peel_moves(v);
            if v == target {
                return true;
            }
            if !seen.insert(v) {
                continue;
            }
            if let Some(&(b, pi)) = self.def_phi.get(&v)
                && reg.contains(&b)
            {
                for &a in &self.p.blocks[b].phis[pi].args {
                    stack.push(a);
                }
            }
        }
        false
    }

    fn find_view_origins(
        &self,
        start: Value,
        view_defs: &HashMap<Value, usize>,
        walk_reg: Option<&BTreeSet<usize>>,
        head: Option<usize>,
    ) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut seen = HashSet::new();
        let mut stack = vec![start];
        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some(&vid) = view_defs.get(&v) {
                out.insert(vid);
                continue;
            }
            if let Some(&(b, pi)) = self.def_phi.get(&v) {
                let phi = &self.p.blocks[b].phis[pi];
                for (ai, &arg) in phi.args.iter().enumerate() {
                    let pred = self.p.blocks[b].preds[ai];
                    if Some(b) == head && walk_reg.is_some_and(|r| r.contains(&pred)) {
                        continue;
                    }
                    stack.push(arg);
                }
            } else if let Some(&(b, ii)) = self.def_inst.get(&v) {
                let inst = &self.p.blocks[b].insts[ii];
                let nm = inst.name();
                if nm.starts_with("global_load")
                    || nm.starts_with("s_load")
                    || nm.starts_with("buffer_load")
                    || nm.starts_with("s_buffer_load")
                    || nm.starts_with("image_")
                {
                    continue;
                }
                for &(r, rv) in &inst.reads {
                    if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1) || r == Reg::Scc {
                        continue;
                    }
                    if inst.writes.iter().any(|w| w.0 == r) && !is_explicit_src_inst(inst, r) {
                        continue;
                    }
                    stack.push(rv);
                }
            }
        }
        out
    }

    fn is_outside_reg(&self, v: Value, reg: &BTreeSet<usize>) -> bool {
        !self.def_inst.get(&v).is_some_and(|&(db, _)| reg.contains(&db))
            && !self.def_phi.get(&v).is_some_and(|&(db, _)| reg.contains(&db))
    }

    fn peel_reg_invariant(&self, start: Value, reg: &BTreeSet<usize>) -> Value {
        let mut seen = HashSet::new();
        let mut stack = vec![start];
        let mut outside_leaves = HashSet::new();
        while let Some(raw) = stack.pop() {
            let v = self.peel_moves(raw);
            if !seen.insert(v) {
                continue;
            }
            if let Some(&(b, pi)) = self.def_phi.get(&v)
                && reg.contains(&b)
            {
                for &a in &self.p.blocks[b].phis[pi].args {
                    stack.push(a);
                }
            } else if self.is_outside_reg(v, reg) {
                outside_leaves.insert(v);
            } else {
                return self.peel_moves(start);
            }
        }
        if outside_leaves.len() == 1 {
            *outside_leaves.iter().next().unwrap()
        } else {
            self.peel_moves(start)
        }
    }

    fn classify_bvh_load(
        &self,
        site: Site,
        traversal_blocks: &BTreeSet<usize>,
        st: &Structured,
        in_body: bool,
        depth: u8,
    ) -> Result<BvhField, Why> {
        let inst = &self.p.blocks[site.0].insts[site.1];
        let nm = inst.name();
        let (lo_v, imm_off, dwords) = match &inst.fields {
            Fields::Flat {
                addr: Some(Operand::Vector { reg, .. }),
                offset,
                ..
            } if matches!(
                nm,
                "global_load_dword" | "global_load_dwordx3" | "global_load_dwordx4"
            ) => {
                let dw = match nm {
                    "global_load_dword" => 1u8,
                    "global_load_dwordx3" => 3,
                    _ => 4,
                };
                (
                    inst.read(Reg::V(*reg)).ok_or("BVH flat addr")?,
                    i32::from(*offset),
                    dw,
                )
            }
            Fields::Smem {
                base: Operand::Scalar { code, .. },
                offset,
                ..
            } if nm == "s_load_dword" => (
                inst.read(Reg::S(*code)).ok_or("BVH smem addr")?,
                *offset,
                1u8,
            ),
            _ => return Err("non-GI raytracing BVH memory access (gated off)"),
        };

        let mut const_or = imm_off as u32;
        let mut depends_on_blas_base = false;
        let mut has_dynamic_tri_off = false;
        let mut has_node_shift = false;
        let mut has_trav_input = false;

        let mut seen = HashSet::new();
        let mut work = vec![lo_v];
        while let Some(v) = work.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some(&(b, ii)) = self.def_inst.get(&v) {
                if traversal_blocks.contains(&b) {
                    has_trav_input = true;
                    continue;
                }
                let di = &self.p.blocks[b].insts[ii];
                let dnm = di.name();
                if matches!(dnm, "global_load_dword" | "s_load_dword") {
                    if depth < 3
                        && self.classify_bvh_load((b, ii), traversal_blocks, st, in_body, depth + 1)
                            == Ok(BvhField::Base)
                    {
                        depends_on_blas_base = true;
                    }
                    continue;
                }
                if dnm.starts_with("global_load")
                    || dnm.starts_with("s_load")
                    || dnm.starts_with("buffer_load")
                    || dnm.starts_with("s_buffer_load")
                    || dnm.starts_with("image_")
                    || dnm.starts_with("ds_")
                    || dnm.starts_with("v_cmp")
                    || dnm.starts_with("s_cmp")
                {
                    continue;
                }
                if matches!(
                    dnm,
                    "v_or_b32" | "s_or_b32" | "v_add_nc_u32" | "v_add_co_u32" | "s_add_u32" | "s_add_i32"
                ) {
                    let ops: Vec<Operand> = match &di.fields {
                        Fields::Valu(vf) => vf.src.clone(),
                        Fields::Sop { src, .. } => src.clone(),
                        _ => vec![],
                    };
                    for op in &ops {
                        if let Some(k) = op_const_u32(op)
                            && k < 256
                            && (k & 3) == 0
                            && k != 0
                        {
                            const_or = const_or.max(k);
                        }
                    }
                }
                if dnm == "v_lshl_add_u32"
                    && let Fields::Valu(vf) = &di.fields
                    && vf.src.len() == 3
                    && op_const_u32(&vf.src[1]) == Some(2)
                    && op_const_u32(&vf.src[2]) == Some(52)
                {
                    has_dynamic_tri_off = true;
                }
                if matches!(dnm, "v_lshlrev_b64" | "s_lshl_b64") {
                    let ops: Vec<Operand> = match &di.fields {
                        Fields::Valu(vf) => vf.src.clone(),
                        Fields::Sop { src, .. } => src.clone(),
                        _ => vec![],
                    };
                    if ops.iter().any(|o| op_const_u32(o) == Some(6)) {
                        has_node_shift = true;
                    }
                }
                // Bitmasks smaller than `~0xff` (`0xffff_ff00` TLAS base mask) and 32-bit shifts `>= 8`
                // are bitfield extractions/packings on dead `EXEC=0` arms, never 64-bit BVH base pointers.
                let is_bitfield_non_ptr = match (dnm, &di.fields) {
                    ("v_and_b32", Fields::Valu(vf)) => vf
                        .src
                        .iter()
                        .filter_map(op_const_u32)
                        .any(|m| m < 0xFFFF_FF00),
                    ("s_and_b32", Fields::Sop { src, .. }) => src
                        .iter()
                        .filter_map(op_const_u32)
                        .any(|m| m < 0xFFFF_FF00),
                    ("v_lshlrev_b32" | "v_lshrrev_b32", Fields::Valu(vf)) => {
                        vf.src.first().and_then(op_const_u32).is_some_and(|sh| sh >= 8)
                    }
                    _ => {
                        dnm.ends_with("_f32")
                            || dnm.ends_with("_f16")
                            || dnm.ends_with("_f64")
                            || dnm.starts_with("v_cvt_")
                            || dnm.starts_with("v_mul_")
                            || dnm.starts_with("v_fma_")
                            || dnm.starts_with("v_mad_")
                            || dnm.starts_with("v_rcp_")
                            || dnm.starts_with("v_rsq_")
                            || dnm.starts_with("v_bfe_")
                            || dnm.starts_with("v_bfi_")
                            || matches!(dnm, "v_and_or_b32" | "v_or3_b32" | "v_lshl_or_b32")
                    }
                };
                for &(r, rv) in &di.reads {
                    if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1) || r == Reg::Scc {
                        continue;
                    }
                    if dnm == "v_cndmask_b32" && matches!(r, Reg::S(_)) {
                        continue;
                    }
                    let is_self_keep = matches!(r, Reg::V(_))
                        && di.writes.iter().any(|w| w.0 == r)
                        && !is_explicit_src_inst(di, r);
                    if is_self_keep && st.guards[b][ii].is_none() {
                        continue;
                    }
                    if is_bitfield_non_ptr && !is_self_keep {
                        continue;
                    }
                    if !is_bitfield_non_ptr && is_self_keep {
                        continue;
                    }
                    work.push(rv);
                }
            } else if let Some(&(b, pi)) = self.def_phi.get(&v) {
                if traversal_blocks.contains(&b) {
                    has_trav_input = true;
                    continue;
                }
                for &arg in &self.p.blocks[b].phis[pi].args {
                    work.push(arg);
                }
            }
        }

        if depends_on_blas_base {
            if dwords == 3 && !in_body && has_node_shift {
                return Ok(BvhField::TriVertex);
            }
            if dwords == 1 {
                if has_dynamic_tri_off || const_or == 52 || const_or == 56 {
                    return Ok(BvhField::Primitive);
                }
                if const_or == 48 {
                    return Ok(BvhField::Geometry);
                }
                if !in_body && const_or == 60 {
                    return if has_node_shift {
                        Ok(BvhField::TriOrderByte)
                    } else {
                        Ok(BvhField::BlasHeader60)
                    };
                }
            }
            return Err("unrecognized raytracing BVH triangle/BLAS load");
        }

        if matches!(dwords, 3 | 4) && !in_body {
            return match const_or {
                0 | 64 => Ok(BvhField::ObjToWorldRow(0)),
                16 | 80 => Ok(BvhField::ObjToWorldRow(1)),
                32 | 96 => Ok(BvhField::ObjToWorldRow(2)),
                _ => Err("unrecognized wide raytracing BVH instance load"),
            };
        }

        if !in_body && !has_trav_input && !has_node_shift && const_or == 48 {
            return Ok(BvhField::RootPtr);
        }
        match const_or {
            48 => Ok(BvhField::InstanceId),
            52 => Ok(BvhField::Contribution),
            56 | 60 => Ok(BvhField::Base),
            112 => Ok(BvhField::InstanceIndex),
            _ => Err("unrecognized raytracing BVH instance load"),
        }
    }
}

fn ssa_at_end_of_block(
    p: &Program,
    doms: &[BTreeSet<usize>],
    prev_walks: &[WalkPlan],
    mut cb: usize,
    target_reg: Reg,
) -> Option<Value> {
    loop {
        if let Some(pw) = prev_walks.iter().find(|pw| pw.reg.contains(&cb)) {
            if let Reg::V(vr) = target_reg
                && let Some(&(_, out_v, _, _)) =
                    pw.live_outs.iter().find(|&&(r, _, _, _)| r == vr)
            {
                return Some(out_v);
            }
            cb = pw.ext_pred;
            continue;
        }
        for inst in p.blocks[cb].insts.iter().rev() {
            if let Some(wv) = inst.write(target_reg) {
                return Some(wv);
            }
        }
        for phi in &p.blocks[cb].phis {
            if phi.reg == target_reg {
                return Some(phi.value);
            }
        }
        if cb == 0 {
            return p
                .inputs
                .iter()
                .find(|&&(r, _)| r == target_reg)
                .map(|&(_, v)| v);
        }
        let strict: Vec<usize> = doms[cb].iter().copied().filter(|&d| d != cb).collect();
        cb = *strict
            .iter()
            .find(|&&d| strict.iter().all(|&o| doms[d].contains(&o)))?;
    }
}

fn extract_mask_and_flags(
    vm: &ValueMap,
    p: &Program,
    reg: &BTreeSet<usize>,
    body_blocks: &BTreeSet<usize>,
    has_opq_cmpx: bool,
) -> Result<(MaskSpec, u32, Option<Value>), Why> {
    // 1. Instance mask from test on `[instance + 48]` (`global_load_dwordx4` or `s_load_dwordx4` inside `reg`):
    let mut inst_w0_vals = Vec::new();
    for &b in reg {
        if body_blocks.contains(&b) {
            continue;
        }
        for inst in &p.blocks[b].insts {
            if matches!(inst.name(), "global_load_dwordx4" | "s_load_dwordx4")
                && let Some(&(_, v0)) = inst.writes.first()
            {
                inst_w0_vals.push(v0);
            }
        }
    }

    let read_op_val = |inst: &Inst, op: &Operand| -> Option<Value> {
        match *op {
            Operand::Scalar { code, .. } => inst.read(Reg::S(code)),
            Operand::Vector { reg: vr, .. } => inst.read(Reg::V(vr)),
            _ => None,
        }
    };

    let dynamic_mask_from_val = |ov: Value| -> Option<MaskSpec> {
        let pov = vm.peel_reg_invariant(ov, reg);
        if let Some(&(db, di)) = vm.def_inst.get(&pov) {
            let dinst = &p.blocks[db].insts[di];
            match (dinst.name(), &dinst.fields) {
                ("s_lshl_b32", Fields::Sop { src, .. }) if src.len() >= 2 => {
                    if vm.const_of_op(dinst, &src[1]) == Some(24)
                        && let Some(sv) = read_op_val(dinst, &src[0])
                    {
                        let psv = vm.peel_reg_invariant(sv, reg);
                        if vm.is_outside_reg(psv, reg) {
                            return Some(MaskSpec::DynamicLow8(psv));
                        }
                    }
                }
                ("v_lshlrev_b32", Fields::Valu(vf)) if vf.src.len() >= 2 => {
                    if vm.const_of_op(dinst, &vf.src[0]) == Some(24)
                        && let Some(sv) = read_op_val(dinst, &vf.src[1])
                    {
                        let psv = vm.peel_reg_invariant(sv, reg);
                        if vm.is_outside_reg(psv, reg) {
                            return Some(MaskSpec::DynamicLow8(psv));
                        }
                    }
                }
                _ => {}
            }
        }
        if vm.is_outside_reg(pov, reg) {
            Some(MaskSpec::DynamicShift24(pov))
        } else {
            None
        }
    };

    let mask_from_shr = |shifted_v: Option<Value>, sh: u32| -> Option<u8> {
        if !(24..=31).contains(&sh) {
            return None;
        }
        if let Some(sv) = shifted_v {
            for &sb in reg {
                if body_blocks.contains(&sb) {
                    continue;
                }
                for sinst in &p.blocks[sb].insts {
                    match (sinst.name(), &sinst.fields) {
                        ("v_and_b32", Fields::Valu(vf)) => {
                            let uses_sv = sinst
                                .reads
                                .iter()
                                .any(|&(_, rv)| vm.reaches_val(rv, sv, reg));
                            if uses_sv {
                                for op in &vf.src {
                                    if let Some(m) = vm.const_of_op(sinst, op) {
                                        let bits = ((m & 0xFF) << (sh - 24)) & 0xFF;
                                        if bits != 0 {
                                            return Some(bits as u8);
                                        }
                                    }
                                }
                            }
                        }
                        ("s_and_b32", Fields::Sop { src, .. }) => {
                            let uses_sv = sinst
                                .reads
                                .iter()
                                .any(|&(_, rv)| vm.reaches_val(rv, sv, reg));
                            if uses_sv {
                                for op in src {
                                    if let Some(m) = vm.const_of_op(sinst, op) {
                                        let bits = ((m & 0xFF) << (sh - 24)) & 0xFF;
                                        if bits != 0 {
                                            return Some(bits as u8);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if sh == 30 {
            Some(0x40)
        } else if sh == 31 {
            Some(0x80)
        } else {
            Some(((0xFFu32 << (sh - 24)) & 0xFF) as u8)
        }
    };

    let mask_from_lt_const = |k: u32| -> Option<u8> {
        if k == 0x3FFF_FFFF {
            return Some(0xC0);
        }
        if k == 0x00FF_FFFF {
            return Some(0xFF);
        }
        for sh in 24..=31u32 {
            if k == (1u32 << sh).wrapping_sub(1) {
                return Some(((!0u32 << (sh - 24)) & 0xFF) as u8);
            }
        }
        None
    };

    let mask_from_ge_pow2 = |k: u32| -> Option<u8> {
        for sh in 24..=31u32 {
            if k == (1u32 << sh) {
                return Some(((!0u32 << (sh - 24)) & 0xFF) as u8);
            }
        }
        None
    };

    let mut mask: Option<MaskSpec> = None;
    let mut force_non_opaque = false;
    let mut cull_non_opaque = false;
    let mut cull_flag: Option<u32> = None;
    let mut dyn_ray_flags: Option<Value> = None;
    let mut state_pop_regs = HashSet::new();
    let mut state_zero_regs = HashSet::new();
    let mut dyn_flag_cnd_vals = HashSet::new();

    for &b in reg {
        if body_blocks.contains(&b) {
            continue;
        }
        for inst in &p.blocks[b].insts {
            let nm = inst.name();
            let reads_w0 = inst.reads.iter().any(|&(r, rv)| {
                !matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1)
                    && inst_w0_vals.iter().any(|&w0| vm.reaches_val(rv, w0, reg))
            });
            if reads_w0 {
                match (nm, &inst.fields) {
                    ("v_and_b32", Fields::Valu(vf)) => {
                        for op in &vf.src {
                            if let Some(k) = vm.const_of_op(inst, op) {
                                if (k & 0x00FF_FFFF) == 0 && (k >> 24) != 0 {
                                    mask = Some(MaskSpec::Const((k >> 24) as u8));
                                }
                            } else if let Some(ov) = read_op_val(inst, op)
                                && !inst_w0_vals.iter().any(|&w0| vm.reaches_val(ov, w0, reg))
                                && let Some(dm) = dynamic_mask_from_val(ov)
                            {
                                mask = Some(dm);
                            }
                        }
                    }
                    ("s_and_b32", Fields::Sop { src, .. }) => {
                        for op in src {
                            if let Some(k) = vm.const_of_op(inst, op) {
                                if (k & 0x00FF_FFFF) == 0 && (k >> 24) != 0 {
                                    mask = Some(MaskSpec::Const((k >> 24) as u8));
                                }
                            } else if let Some(ov) = read_op_val(inst, op)
                                && !inst_w0_vals.iter().any(|&w0| vm.reaches_val(ov, w0, reg))
                                && let Some(dm) = dynamic_mask_from_val(ov)
                            {
                                mask = Some(dm);
                            }
                        }
                    }
                    ("v_cmp_lt_u32" | "v_cmp_gt_u32" | "v_cmp_le_u32" | "v_cmp_ge_u32", Fields::Valu(vf)) => {
                        for op in &vf.src {
                            if let Some(k) = vm.const_of_op(inst, op)
                                && let Some(m) = mask_from_lt_const(k).or_else(|| mask_from_ge_pow2(k))
                            {
                                mask = Some(MaskSpec::Const(m));
                            }
                        }
                    }
                    ("s_cmp_lt_u32" | "s_cmp_gt_u32" | "s_cmp_le_u32" | "s_cmp_ge_u32", Fields::Sop { src, .. }) => {
                        for op in src {
                            if let Some(k) = vm.const_of_op(inst, op)
                                && let Some(m) = mask_from_lt_const(k).or_else(|| mask_from_ge_pow2(k))
                            {
                                mask = Some(MaskSpec::Const(m));
                            }
                        }
                    }
                    ("v_cmp_lt_i32" | "v_cmp_ge_i32" | "v_cmp_gt_i32" | "v_cmp_le_i32", Fields::Valu(vf)) => {
                        if vf.src.iter().any(|op| vm.const_of_op(inst, op) == Some(0)) {
                            mask = Some(MaskSpec::Const(0x80));
                        }
                    }
                    ("s_cmp_lt_i32" | "s_cmp_ge_i32" | "s_cmp_gt_i32" | "s_cmp_le_i32", Fields::Sop { src, .. }) => {
                        if src.iter().any(|op| vm.const_of_op(inst, op) == Some(0)) {
                            mask = Some(MaskSpec::Const(0x80));
                        }
                    }
                    ("s_bitcmp0_b32" | "s_bitcmp1_b32", Fields::Sop { src, .. }) if src.len() >= 2 => {
                        if let Some(sh) = vm.const_of_op(inst, &src[1])
                            && (24..=31).contains(&sh)
                        {
                            mask = Some(MaskSpec::Const(1u8 << (sh - 24)));
                        }
                    }
                    ("v_ashrrev_i32", Fields::Valu(vf)) => {
                        if vm.const_of_op(inst, &vf.src[0]) == Some(31) {
                            mask = Some(MaskSpec::Const(0x80));
                        }
                    }
                    ("s_ashr_i32", Fields::Sop { src, .. }) if src.len() >= 2 => {
                        if vm.const_of_op(inst, &src[1]) == Some(31) {
                            mask = Some(MaskSpec::Const(0x80));
                        }
                    }
                    ("v_lshrrev_b32", Fields::Valu(vf)) => {
                        if let Some(sh) = vm.const_of_op(inst, &vf.src[0])
                            && let Some(m) = mask_from_shr(inst.writes.first().map(|w| w.1), sh)
                        {
                            mask = Some(MaskSpec::Const(m));
                        }
                    }
                    ("s_lshr_b32", Fields::Sop { src, .. }) if src.len() >= 2 => {
                        if let Some(sh) = vm.const_of_op(inst, &src[1])
                            && let Some(m) = mask_from_shr(inst.writes.first().map(|w| w.1), sh)
                        {
                            mask = Some(MaskSpec::Const(m));
                        }
                    }
                    ("v_bfe_u32", Fields::Valu(vf)) if vf.src.len() >= 3 => {
                        if let (Some(sh), Some(w)) = (
                            vm.const_of_op(inst, &vf.src[1]),
                            vm.const_of_op(inst, &vf.src[2]),
                        ) && (24..=31).contains(&sh)
                            && (1..=8).contains(&w)
                        {
                            let bits = (((1u32 << w) - 1) << (sh - 24)) & 0xFF;
                            if bits != 0 {
                                mask = Some(MaskSpec::Const(bits as u8));
                            }
                        }
                    }
                    ("s_bfe_u32", Fields::Sop { src, .. }) if src.len() >= 2 => {
                        if let Some(pk) = vm.const_of_op(inst, &src[1]) {
                            let sh = pk & 0x1F;
                            let w = (pk >> 16) & 0x7F;
                            if (24..=31).contains(&sh) && (1..=8).contains(&w) {
                                let bits = (((1u32 << w) - 1) << (sh - 24)) & 0xFF;
                                if bits != 0 {
                                    mask = Some(MaskSpec::Const(bits as u8));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            // Face culling multiplier: `v_mul_i32_i24 dst, 1 | -1 | 0, winding` (without SDWA)
            if nm == "v_mul_i32_i24"
                && let Fields::Valu(vf) = &inst.fields
                && vf.sdwa.is_none()
                && vf.src.len() == 2
                && let Some(c) = op_const_u32(&vf.src[0])
            {
                if c == 1 {
                    cull_flag = Some(0x10); // RAY_FLAG_CULL_BACK_FACING_TRIANGLES
                } else if c == (-1i32 as u32) {
                    cull_flag = Some(0x20); // RAY_FLAG_CULL_FRONT_FACING_TRIANGLES
                } else if c == 0 {
                    cull_flag = Some(0);
                }
            }

            // `FORCE_NON_OPAQUE`: instance pass ORs `8` into opacity field (`(x & 3) | 8`)
            if nm == "v_and_or_b32"
                && let Fields::Valu(vf) = &inst.fields
                && vf.src.len() == 3
                && op_const_u32(&vf.src[1]) == Some(3)
                && op_const_u32(&vf.src[2]) == Some(8)
            {
                force_non_opaque = true;
            }
            if nm == "v_or_b32"
                && let Fields::Valu(vf) = &inst.fields
                && vf.src.len() == 2
                && op_const_u32(&vf.src[0]) == Some(8)
                && let Operand::Vector { reg: sr, .. } = vf.src[1]
                && let Some(sv) = inst.read(Reg::V(sr))
                && let Some(&(db, di)) = vm.def_inst.get(&sv)
                && p.blocks[db].insts[di].name() == "v_and_b32"
            {
                force_non_opaque = true;
            }

            // `CULL_NON_OPAQUE` in bodyless walks: `v_cmp_{eq,ne}_u32 _, 1, opq` where `opq` comes from `v_and_or_b32`
            if !has_opq_cmpx
                && matches!(nm, "v_cmp_eq_u32" | "v_cmp_ne_u32")
                && let Fields::Valu(vf) = &inst.fields
                && vf.src.len() >= 2
                && op_const_u32(&vf.src[0]) == Some(1)
                && let Some(rv) = read_op_val(inst, &vf.src[1])
                && let Some(&(db, di)) = vm.def_inst.get(&vm.peel_moves(rv))
                && p.blocks[db].insts[di].name() == "v_and_or_b32"
            {
                cull_non_opaque = true;
            }

            // Dynamic per-lane ray flags (`RTShadowTrace32*` far walks): `v_cndmask_b32 tmp, 128, 192, _`
            if !has_opq_cmpx
                && nm == "v_cndmask_b32"
                && let Fields::Valu(vf) = &inst.fields
                && vf.src.len() >= 2
                && ((vm.const_of_op(inst, &vf.src[0]) == Some(128)
                    && vm.const_of_op(inst, &vf.src[1]) == Some(192))
                    || (vm.const_of_op(inst, &vf.src[0]) == Some(192)
                        && vm.const_of_op(inst, &vf.src[1]) == Some(128)))
                && let Some(&(_, wv)) = inst.writes.first()
            {
                dyn_flag_cnd_vals.insert(wv);
            }

            // State-machine register tracking for `ACCEPT_FIRST_HIT_AND_END_SEARCH (0x04)`:
            // `state_vr` has both `{3, 4}` (stack push/pop) and `{0, 3}` (immediate exit on commit).
            if nm == "v_cndmask_b32"
                && let Fields::Valu(vf) = &inst.fields
                && vf.src.len() >= 2
                && let Some(Operand::Vector { reg: dvr, .. }) = vf.dst
            {
                let (c0, c1) = (op_const_u32(&vf.src[0]), op_const_u32(&vf.src[1]));
                if (c0 == Some(3) && c1 == Some(4)) || (c0 == Some(4) && c1 == Some(3)) {
                    state_pop_regs.insert(dvr);
                } else if (c0 == Some(3) && c1 == Some(0)) || (c0 == Some(0) && c1 == Some(3)) {
                    state_zero_regs.insert(dvr);
                }
            }
        }
    }

    if !dyn_flag_cnd_vals.is_empty() {
        for &b in reg {
            if body_blocks.contains(&b) {
                continue;
            }
            for inst in &p.blocks[b].insts {
                if inst.name() == "v_and_b32"
                    && let Fields::Valu(vf) = &inst.fields
                    && vf.src.len() == 2
                {
                    let r0 = read_op_val(inst, &vf.src[0]);
                    let r1 = read_op_val(inst, &vf.src[1]);
                    if r0.is_some_and(|v| dyn_flag_cnd_vals.contains(&vm.peel_moves(v)))
                        && let Some(ov) = r1
                    {
                        let pov = vm.peel_reg_invariant(ov, reg);
                        if vm.is_outside_reg(pov, reg) {
                            dyn_ray_flags = Some(pov);
                        }
                    } else if r1.is_some_and(|v| dyn_flag_cnd_vals.contains(&vm.peel_moves(v)))
                        && let Some(ov) = r0
                    {
                        let pov = vm.peel_reg_invariant(ov, reg);
                        if vm.is_outside_reg(pov, reg) {
                            dyn_ray_flags = Some(pov);
                        }
                    }
                }
            }
        }
    }

    let first_hit = !state_pop_regs.is_disjoint(&state_zero_regs);
    let instance_mask = mask.ok_or("unrecognized BVH instance mask")?;
    let mut flags = 0x200u32; // RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES (R-02)
    if dyn_ray_flags.is_some() {
        if first_hit {
            flags |= 0x04;
        }
    } else {
        flags |= cull_flag.unwrap_or(0);
        if first_hit {
            flags |= 0x04; // RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH
        }
        if !has_opq_cmpx {
            if cull_non_opaque {
                flags |= 0x80; // RAY_FLAG_CULL_NON_OPAQUE
            } else {
                flags |= 0x01; // RAY_FLAG_FORCE_OPAQUE
            }
        } else if force_non_opaque {
            flags |= 0x02; // RAY_FLAG_FORCE_NON_OPAQUE
        }
    }
    Ok((instance_mask, flags, dyn_ray_flags))
}

impl RayQueryPlan {
    pub(crate) fn analyze(parts: &Parts) -> Result<Option<Self>, Why> {
        let p = parts.p;
        let st = parts.st;
        let res = parts.res;
        let np = parts.native;

        let mut bvh_blocks = BTreeSet::new();
        for (bi, blk) in p.blocks.iter().enumerate() {
            if blk.insts.iter().any(|i| i.name().starts_with("image_bvh")) {
                bvh_blocks.insert(bi);
            }
        }
        if bvh_blocks.is_empty() {
            return Ok(None);
        }
        if np.stage != HwStage::Cs {
            return Err("raytracing outside compute");
        }

        let vm = ValueMap::new(p);
        let doms = compute_doms(p);
        let pdoms = compute_pdoms(p);

        // 1. Identify candidate TLAS `s_load_dwordx4` descriptor loads from `RootType::Table`.
        let mut raw_views: Vec<(u8, u32)> = Vec::new();
        let mut raw_view_sites: Vec<(Site, usize)> = Vec::new();
        let mut raw_view_defs: HashMap<Value, usize> = HashMap::new();
        let mut heap_sites = Vec::new();
        let mut heap_defs = HashMap::new();
        for &(site, addr) in &res.scalar {
            if addr.param < np.layout.len() {
                let rp = np.layout[addr.param];
                let load = &p.blocks[site.0].insts[site.1];
                if rp.root == RootType::ResourceHeap && load.name() == "s_load_dwordx4" {
                    for &(_, v) in &load.writes {
                        heap_defs.insert(v, heap_sites.len());
                    }
                    heap_sites.push(site);
                }
                if rp.root == RootType::Table && addr.dynamic.is_none() && addr.offset % 32 == 0 {
                    let used_by_non_bvh = res.descriptors.iter().any(|d| {
                        let un = p.blocks[d.site.0].insts[d.site.1].name();
                        !un.starts_with("image_bvh")
                            && d.source
                                .leaves()
                                .into_iter()
                                .any(|l| matches!(*l, Source::Loaded { load, .. } if load == site))
                    });
                    if !used_by_non_bvh {
                        let key_pair = (rp.slot, addr.offset / 4);
                        let vid = raw_views
                            .iter()
                            .position(|&kp| kp == key_pair)
                            .unwrap_or_else(|| {
                                let id = raw_views.len();
                                raw_views.push(key_pair);
                                id
                            });
                        raw_view_sites.push((site, vid));
                        for &(_, wv) in &p.blocks[site.0].insts[site.1].writes {
                            raw_view_defs.insert(wv, vid);
                        }
                    }
                }
            }
        }

        // Keep only `vid`s actually feeding `image_bvh*` or `MEMORY` accesses!
        let mut used_raw_vids = BTreeSet::new();
        for &(site, addr) in &res.scalar {
            if addr.param == MEMORY {
                for &(_, rv) in &p.blocks[site.0].insts[site.1].reads {
                    used_raw_vids.extend(vm.find_view_origins(rv, &raw_view_defs, None, None));
                }
            }
        }
        for &b in &bvh_blocks {
            for inst in &p.blocks[b].insts {
                if inst.name().starts_with("image_bvh") {
                    for &(_, rv) in &inst.reads {
                        used_raw_vids.extend(vm.find_view_origins(rv, &raw_view_defs, None, None));
                    }
                }
            }
        }
        if used_raw_vids.len() > 4 {
            return Err("unsupported TLAS view count for RayQuery");
        }
        let mut remap_vid = HashMap::new();
        let mut tlas_views = Vec::new();
        for raw_id in used_raw_vids {
            let new_id = tlas_views.len();
            tlas_views.push(raw_views[raw_id]);
            remap_vid.insert(raw_id, new_id);
        }
        let mut tlas_view_sites = HashSet::new();
        for (site, raw_id) in raw_view_sites {
            if remap_vid.contains_key(&raw_id) {
                tlas_view_sites.insert(site);
            }
        }
        let mut view_defs = HashMap::new();
        for (wv, raw_id) in raw_view_defs {
            if let Some(&new_id) = remap_vid.get(&raw_id) {
                view_defs.insert(wv, new_id);
            }
        }

        // 2. Discover outer `image_bvh*` natural loops and their SESE regions `(head, exit)`.
        let mut walk_loops: Vec<(usize, BTreeSet<usize>)> = Vec::new();
        for head in 0..p.blocks.len() {
            let mut loop_blocks = BTreeSet::new();
            for &pr in &p.blocks[head].preds {
                if doms[pr].contains(&head) {
                    loop_blocks.extend(natural_loop(p, head, pr));
                }
            }
            if !loop_blocks.is_empty() && loop_blocks.iter().any(|b| bvh_blocks.contains(b)) {
                walk_loops.push((head, loop_blocks));
            }
        }
        let rpo_init = crate::ir::reverse_postorder(&p.blocks);
        let mut rpo_pos = vec![usize::MAX; p.blocks.len()];
        for (idx, &b) in rpo_init.iter().enumerate() {
            rpo_pos[b] = idx;
        }
        // Keep only natural loops that are the innermost enclosing loop of at least one `image_bvh*`
        // block (excluding outer application multi-ray loops such as `CS_ComputeClosestDepth`'s 8-ray loop),
        // then drop inner bottom-level sub-loops nested inside a 32-bit top-level BVH walk loop.
        let mut innermost_bvh_loops: Vec<(usize, BTreeSet<usize>)> = Vec::new();
        for &bb in &bvh_blocks {
            if let Some(best) = walk_loops
                .iter()
                .filter(|(_, body)| body.contains(&bb))
                .min_by_key(|(_, body)| body.len())
                && !innermost_bvh_loops.iter().any(|(h, _)| *h == best.0)
            {
                innermost_bvh_loops.push(best.clone());
            }
        }
        let mut outer_walks: Vec<(usize, BTreeSet<usize>)> = Vec::new();
        for (h1, b1) in &innermost_bvh_loops {
            let nested = innermost_bvh_loops
                .iter()
                .any(|(h2, b2)| h2 != h1 && b2.len() > b1.len() && b1.is_subset(b2));
            if !nested && rpo_pos[*h1] != usize::MAX {
                outer_walks.push((*h1, b1.clone()));
            }
        }
        outer_walks.sort_by_key(|&(h, _)| rpo_pos[h]);
        if outer_walks.is_empty() {
            return Err("non-loop image_bvh traversal (gated off)");
        }

        let mut all_sese_blocks = BTreeSet::new();
        let mut walk_regs = Vec::new();
        for &(head, ref nat) in &outer_walks {
            let cand_pdoms: Vec<usize> = pdoms[head]
                .iter()
                .copied()
                .filter(|x| *x != head && !nat.contains(x))
                .collect();
            let exit = cand_pdoms
                .iter()
                .copied()
                .find(|&x| cand_pdoms.iter().all(|&y| pdoms[x].contains(&y)))
                .ok_or("BVH walk without post-dominator exit")?;
            let reg = region_until(p, head, exit);
            // Verify SESE: no block in `reg` other than `head` has a predecessor outside `reg`!
            for &rb in &reg {
                if rb != head && p.blocks[rb].preds.iter().any(|pr| !reg.contains(pr)) {
                    return Err("non-SESE BVH traversal region");
                }
            }
            if !reg.is_disjoint(&all_sese_blocks) {
                return Err("overlapping BVH traversal regions");
            }
            all_sese_blocks.extend(reg.iter().copied());
            walk_regs.push((head, exit, reg));
        }
        if !bvh_blocks.is_subset(&all_sese_blocks) {
            return Err("image_bvh outside SESE loop (gated off)");
        }

        // 3. Classify all outside-walk `MEMORY` loads & record `val_used_as_inst_ptr` / `val_used_as_tri_ptr`.
        let mut outside_mem_loads = HashMap::new();
        let mut val_used_as_inst_ptr = HashSet::new();
        let mut val_used_as_tri_ptr = HashSet::new();
        for &(site, addr) in &res.scalar {
            if addr.param != MEMORY || all_sese_blocks.contains(&site.0) {
                continue;
            }
            let fld = vm.classify_bvh_load(site, &all_sese_blocks, st, false, 0)?;
            if matches!(fld, BvhField::RootPtr | BvhField::BlasHeader60) {
                outside_mem_loads.insert(
                    site,
                    OutsideMemLoad {
                        field: fld,
                        src_walks: Vec::new(),
                    },
                );
                continue;
            }
            let inst = &p.blocks[site.0].insts[site.1];
            let Fields::Flat {
                addr: Some(Operand::Vector { reg: ar, .. }),
                ..
            } = &inst.fields
            else {
                if matches!(fld, BvhField::Base | BvhField::TriOrderByte) {
                    outside_mem_loads.insert(
                        site,
                        OutsideMemLoad {
                            field: fld,
                            src_walks: Vec::new(),
                        },
                    );
                    continue;
                }
                return Err("outside BVH load not flat");
            };
            let lo_v = inst.read(Reg::V(*ar)).ok_or("outside BVH addr")?;
            let mut seen = HashSet::new();
            let mut work = vec![lo_v];
            let mut src_walks_set = BTreeSet::new();
            while let Some(v) = work.pop() {
                if !seen.insert(v) {
                    continue;
                }
                let def_b = vm
                    .def_inst
                    .get(&v)
                    .map(|&(b, _)| b)
                    .or_else(|| vm.def_phi.get(&v).map(|&(b, _)| b));
                if let Some(wb) = def_b
                    && all_sese_blocks.contains(&wb)
                {
                    let w_idx = walk_regs
                        .iter()
                        .position(|(_, _, r)| r.contains(&wb))
                        .ok_or("walk index")?;
                    src_walks_set.insert(w_idx);
                    if matches!(
                        fld,
                        BvhField::Geometry
                            | BvhField::Primitive
                            | BvhField::TriOrderByte
                            | BvhField::TriVertex
                    ) {
                        val_used_as_tri_ptr.insert(v);
                    } else {
                        val_used_as_inst_ptr.insert(v);
                    }
                    continue;
                }
                if let Some(&(b, ii)) = vm.def_inst.get(&v) {
                    let di = &p.blocks[b].insts[ii];
                    let dnm = di.name();
                    if matches!(dnm, "global_load_dword" | "s_load_dword")
                        && vm.classify_bvh_load((b, ii), &all_sese_blocks, st, false, 1)
                            == Ok(BvhField::Base)
                    {
                        for &(r, rv) in &di.reads {
                            if !matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                && r != Reg::Scc
                            {
                                work.push(rv);
                            }
                        }
                        continue;
                    }
                    if dnm.starts_with("global_load")
                        || dnm.starts_with("s_load")
                        || dnm.starts_with("buffer_load")
                        || dnm.starts_with("s_buffer_load")
                        || dnm.starts_with("image_")
                        || dnm.starts_with("ds_")
                        || dnm.starts_with("v_cmp")
                        || dnm.starts_with("s_cmp")
                    {
                        continue;
                    }
                    let is_non_ptr_op = dnm.ends_with("_f32")
                        || dnm.ends_with("_f16")
                        || dnm.ends_with("_f64")
                        || dnm.starts_with("v_cvt_")
                        || dnm.starts_with("v_mul_")
                        || dnm.starts_with("v_fma_")
                        || dnm.starts_with("v_mad_")
                        || dnm.starts_with("v_rcp_")
                        || dnm.starts_with("v_rsq_");
                    for &(r, rv) in &di.reads {
                        if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1) || r == Reg::Scc {
                            continue;
                        }
                        if dnm == "v_cndmask_b32" && matches!(r, Reg::S(_)) {
                            continue;
                        }
                        let is_self_keep =
                            di.writes.iter().any(|w| w.0 == r) && !is_explicit_src_inst(di, r);
                        if is_self_keep && st.guards[b][ii].is_none() {
                            continue;
                        }
                        if is_non_ptr_op && !is_self_keep {
                            continue;
                        }
                        work.push(rv);
                    }
                } else if let Some(&(b, pi)) = vm.def_phi.get(&v) {
                    for &arg in &p.blocks[b].phis[pi].args {
                        work.push(arg);
                    }
                }
            }
            if src_walks_set.is_empty()
                && !matches!(
                    fld,
                    BvhField::RootPtr
                        | BvhField::Base
                        | BvhField::BlasHeader60
                        | BvhField::TriOrderByte
                )
            {
                return Err("unlinked outside BVH memory load");
            }
            outside_mem_loads.insert(
                site,
                OutsideMemLoad {
                    field: fld,
                    src_walks: src_walks_set.into_iter().collect(),
                },
            );
        }

        // Also reject any outside `MEMORY` store/atomic if present in an `image_bvh*` shader!
        for (ob, oblk) in p.blocks.iter().enumerate() {
            if all_sese_blocks.contains(&ob) {
                continue;
            }
            for (oii, _oinst) in oblk.insts.iter().enumerate() {
                if res
                    .scalar
                    .iter()
                    .any(|&(s, a)| s == (ob, oii) && a.param == MEMORY)
                    && !outside_mem_loads.contains_key(&(ob, oii))
                {
                    return Err("non-GI raytracing MEMORY store/atomic (gated off)");
                }
            }
        }

        let rpo_all = crate::ir::reverse_postorder(&p.blocks);
        let mem_sites: HashSet<Site> = res
            .scalar
            .iter()
            .filter(|&&(_, a)| a.param == MEMORY)
            .map(|&(s, _)| s)
            .collect();

        // Precompute each walk's ray registers at `ext_pred` so live-out analysis sees subsequent walks' ray reads!
        let mut walk_ray_regs = Vec::with_capacity(walk_regs.len());
        let mut walk_ext_preds = Vec::with_capacity(walk_regs.len());
        for &(head, _, ref reg) in &walk_regs {
            let ext_preds: Vec<usize> = p.blocks[head]
                .preds
                .iter()
                .copied()
                .filter(|pr| !reg.contains(pr))
                .collect();
            if ext_preds.len() != 1 {
                return Err("BVH walk without unique external entry");
            }
            walk_ext_preds.push(ext_preds[0]);

            let mut tests: Vec<(usize, usize, usize, bool)> = Vec::new();
            for &b in reg {
                for (ii, inst) in p.blocks[b].insts.iter().enumerate() {
                    if inst.name().starts_with("image_bvh") {
                        tests.push((
                            b,
                            ii,
                            inst.machine.offset,
                            inst.name() == "image_bvh64_intersect_ray",
                        ));
                    }
                }
            }
            tests.sort_by_key(|t| t.2);
            let &(tb, tii, _, wide) = &tests[0];
            let tinst = &p.blocks[tb].insts[tii];
            let Fields::Image { addr, .. } = &tinst.fields else {
                return Err("BVH image fields");
            };
            let mut aregs = Vec::new();
            for a in addr {
                if let Operand::Vector { reg: ar, dwords } = *a {
                    aregs.extend((0..dwords).map(|k| ar + k));
                }
            }
            let start_r = if wide { 2 } else { 1 };
            let rregs: [u8; 7] = aregs
                .get(start_r..start_r + 7)
                .and_then(|s| s.try_into().ok())
                .ok_or("BVH ray registers")?;
            walk_ray_regs.push((tests, rregs));
        }

        let mut walks = Vec::with_capacity(walk_regs.len());
        let mut head_to_walk = HashMap::new();
        let mut skipped_blocks: HashSet<usize> = all_sese_blocks.iter().copied().collect();
        let mut multi_body_blocks = HashSet::new();
        let mut body_mem_loads = HashMap::new();

        for (wi, &(head, exit, ref reg)) in walk_regs.iter().enumerate() {
            skipped_blocks.remove(&head);
            head_to_walk.insert(head, wi);
            let ext_pred = walk_ext_preds[wi];
            let latch_exit_pred = p.blocks[exit]
                .preds
                .iter()
                .copied()
                .filter(|pr| reg.contains(pr))
                .max_by_key(|&pr| rpo_all.iter().position(|&x| x == pr).unwrap_or(0))
                .ok_or("BVH walk exit pred")?;

            let (ref tests, ray_regs) = walk_ray_regs[wi];
            let &(tb, tii, _, wide) = &tests[0];
            let &(lb, lii, _, _) = tests.last().unwrap();

            // TLAS view index `0..4`
            let tinst = &p.blocks[tb].insts[tii];
            let Fields::Image { addr, rsrc, .. } = &tinst.fields else {
                unreachable!()
            };
            let tlas_start_v = if wide {
                let Operand::Vector { reg: ar, .. } = addr[0] else {
                    return Err("BVH64 node addr");
                };
                tinst.read(Reg::V(ar)).ok_or("BVH64 node val")?
            } else {
                let Operand::Scalar { code, .. } = *rsrc else {
                    return Err("BVH32 rsrc");
                };
                tinst.read(Reg::S(code)).ok_or("BVH32 rsrc val")?
            };
            let tviews = vm.find_view_origins(tlas_start_v, &view_defs, Some(reg), Some(head));
            let heap = vm.find_view_origins(tlas_start_v, &heap_defs, Some(reg), Some(head));
            if tviews.len() + heap.len() != 1 {
                if std::env::var_os("GTA6_SHADER_TRACE_INPUTS").is_some() {
                    eprintln!("TLAS origins: walk={wi} wide={wide} head={head} start={tlas_start_v:?} candidates={tviews:?} views={tlas_views:?}");
                    for &(b, i, offset, _) in tests {
                        let op = &p.blocks[b].insts[i];
                        for &(r, value) in &op.reads {
                            let outer = vm.find_view_origins(value, &view_defs, Some(reg), Some(head));
                            let all = vm.find_view_origins(value, &view_defs, None, None);
                            if !all.is_empty() || value == tlas_start_v {
                                eprintln!("BVH input: pc={offset:#x} block={b} reg={r:?} value={value:?} outer={outer:?} all={all:?}");
                            }
                        }
                    }
                }
                return Err("ambiguous TLAS view for BVH walk");
            }
            let tlas = if let Some(&id) = heap.first() {
                let site = heap_sites[id];
                tlas_view_sites.insert(site);
                Tlas::Heap(site)
            } else {
                Tlas::Root(*tviews.first().unwrap())
            };

            let mut ray_entry_vals = [None; 7];
            for (ri, &rr) in ray_regs.iter().enumerate() {
                ray_entry_vals[ri] = ssa_at_end_of_block(p, &doms, &walks, ext_pred, Reg::V(rr));
            }
            let exec_entry_val = ssa_at_end_of_block(p, &doms, &walks, ext_pred, Reg::S(EXEC));
            let tmax_reg = ray_regs[0];

            // Leaf `bvh_res[0..4]` -> `rcp_den`, `cand_t`, `cand_bary_i`, `cand_bary_j`
            let linst = &p.blocks[lb].insts[lii];
            let Fields::Image {
                data: Operand::Vector { reg: res_reg, .. },
                ..
            } = &linst.fields
            else {
                return Err("BVH leaf result");
            };
            let bvh_res: [Value; 4] = [
                linst.write(Reg::V(*res_reg)).ok_or("bvh_res0")?,
                linst.write(Reg::V(*res_reg + 1)).ok_or("bvh_res1")?,
                linst.write(Reg::V(*res_reg + 2)).ok_or("bvh_res2")?,
                linst.write(Reg::V(*res_reg + 3)).ok_or("bvh_res3")?,
            ];

            let mut rcp_den_v = None;
            for &b in reg {
                for inst in &p.blocks[b].insts {
                    if inst.name() == "v_rcp_f32"
                        && inst
                            .reads
                            .iter()
                            .any(|&(_, rv)| vm.reaches_val(rv, bvh_res[1], reg))
                    {
                        rcp_den_v = inst.writes.first().map(|w| w.1);
                    }
                }
            }
            let rcp_den = rcp_den_v.ok_or("missing BVH rcp_den")?;

            let find_mul = |partner: Value| -> Option<Value> {
                for &b in reg {
                    for inst in &p.blocks[b].insts {
                        if matches!(inst.name(), "v_mul_legacy_f32" | "v_mul_f32")
                            && let Fields::Valu(vf) = &inst.fields
                            && vf.src.len() == 2
                        {
                            let r0 = match vf.src[0] {
                                Operand::Vector { reg: vr, .. } => inst.read(Reg::V(vr)),
                                _ => None,
                            };
                            let r1 = match vf.src[1] {
                                Operand::Vector { reg: vr, .. } => inst.read(Reg::V(vr)),
                                _ => None,
                            };
                            let ok01 = r0.is_some_and(|x| vm.peel_moves(x) == rcp_den)
                                && r1.is_some_and(|y| vm.reaches_val(y, partner, reg));
                            let ok10 = r1.is_some_and(|x| vm.peel_moves(x) == rcp_den)
                                && r0.is_some_and(|y| vm.reaches_val(y, partner, reg));
                            if ok01 || ok10 {
                                return inst.writes.first().map(|w| w.1);
                            }
                        }
                    }
                }
                None
            };
            let cand_t = find_mul(bvh_res[0]).ok_or("missing BVH cand_t")?;
            let cand_bary_i = find_mul(bvh_res[2]);
            let cand_bary_j = find_mul(bvh_res[3]);

            // Extract general `tmin` (`0.0`, non-zero float constant, or pre-walk loop-invariant register)
            let tmax_entry_peeled = ray_entry_vals[0].map(|v| vm.peel_reg_invariant(v, reg));
            let mut tmin_spec: Option<TminSpec> = None;
            for &b in reg {
                for inst in &p.blocks[b].insts {
                    let inm = inst.name();
                    if (inm.starts_with("v_cmp_") || inm.starts_with("v_cmpx_"))
                        && inm.ends_with("_f32")
                        && !inm.contains("class")
                        && let Fields::Valu(vf) = &inst.fields
                        && vf.src.len() >= 2
                    {
                        let op_val = |op: &Operand| -> Option<Value> {
                            match *op {
                                Operand::Vector { reg: vr, .. } => inst.read(Reg::V(vr)),
                                Operand::Scalar { code, .. } => inst.read(Reg::S(code)),
                                _ => None,
                            }
                        };
                        let is_cand0 =
                            op_val(&vf.src[0]).is_some_and(|v| vm.reaches_val(v, cand_t, reg));
                        let is_cand1 =
                            op_val(&vf.src[1]).is_some_and(|v| vm.reaches_val(v, cand_t, reg));
                        let other_op = if is_cand1 && !is_cand0 {
                            Some(&vf.src[0])
                        } else if is_cand0 && !is_cand1 {
                            Some(&vf.src[1])
                        } else {
                            None
                        };
                        if let Some(oop) = other_op {
                            if let Some(k) = vm.const_of_op(inst, oop) {
                                tmin_spec = Some(TminSpec::Const(k));
                                break;
                            } else if let Some(ov) = op_val(oop) {
                                let pov = vm.peel_reg_invariant(ov, reg);
                                if vm.is_outside_reg(pov, reg) && Some(pov) != tmax_entry_peeled {
                                    tmin_spec = Some(TminSpec::Val(pov));
                                }
                            }
                        }
                    }
                }
                if matches!(tmin_spec, Some(TminSpec::Const(_))) {
                    break;
                }
            }
            let tmin = tmin_spec.ok_or("missing BVH tmin compare")?;

            // Detect `opq_cmpx`: `v_cmpx_ne_u32 exec, 1, opq` where `opq` comes from `v_and_or_b32`
            let mut opq_cmpx: Option<(usize, usize)> = None;
            for &b in reg {
                for (ii, inst) in p.blocks[b].insts.iter().enumerate() {
                    if inst.name() == "v_cmpx_ne_u32"
                        && let Fields::Valu(vf) = &inst.fields
                        && op_const_u32(&vf.src[0]) == Some(1)
                        && let Operand::Vector { reg: vr, .. } = vf.src[1]
                        && let Some(rv) = inst.read(Reg::V(vr))
                        && let Some(&(db, di)) = vm.def_inst.get(&rv)
                        && p.blocks[db].insts[di].name() == "v_and_or_b32"
                    {
                        opq_cmpx = Some((b, ii));
                    }
                }
            }

            let reads_vbuffer_pos = outside_mem_loads.values().any(|om| {
                om.src_walks.contains(&wi)
                    && matches!(om.field, BvhField::TriVertex | BvhField::ObjToWorldRow(_))
            });

            // Build `BodyPlan` if `opq_cmpx` is present!
            let mut body_blocks_set = BTreeSet::new();
            let mut single_range: Option<(usize, usize, usize)> = None;
            let body = if let Some((cb, cii)) = opq_cmpx {
                let exec_cand_v = p.blocks[cb].insts[cii]
                    .write(Reg::S(EXEC))
                    .ok_or("opq_cmpx exec")?;
                let &b_cand = st.masks.get(&exec_cand_v).ok_or("opq_cmpx mask")?;
                let mut forced_atoms = HashMap::new();
                let mut cur_b = b_cand;
                while cur_b != Bool::TRUE {
                    let (atom, lo, hi) = st.bools.node(cur_b).ok_or("opq_cmpx false")?;
                    if lo == Bool::FALSE {
                        forced_atoms.insert(atom, true);
                        cur_b = hi;
                    } else if hi == Bool::FALSE {
                        forced_atoms.insert(atom, false);
                        cur_b = lo;
                    } else {
                        return Err("non-cube candidate EXEC mask");
                    }
                }

                if cii + 2 == p.blocks[cb].insts.len()
                    && p.blocks[cb].insts[cii + 1].name() == "s_cbranch_execz"
                {
                    let Exit::Branch {
                        taken: merge_blk,
                        not_taken: cand_entry,
                    } = p.blocks[cb].exit
                    else {
                        return Err("candidate branch");
                    };
                    let sub = region_until(p, cand_entry, merge_blk);
                    let j_preds: Vec<usize> = p.blocks[merge_blk]
                        .preds
                        .iter()
                        .copied()
                        .filter(|pr| sub.contains(pr))
                        .collect();
                    if j_preds.len() != 1 {
                        return Err("multi-exit candidate body");
                    }
                    let jb = j_preds[0];
                    let j_start = p.blocks[jb]
                        .insts
                        .iter()
                        .position(|i| {
                            i.name() == "v_cmp_eq_u32"
                                && matches!(&i.fields, Fields::Valu(vf) if op_const_u32(&vf.src[0]) == Some(u32::MAX))
                        })
                        .ok_or("missing candidate commit compare")?;
                    let Fields::Valu(jvf) = &p.blocks[jb].insts[j_start].fields else {
                        unreachable!()
                    };
                    let Operand::Vector { reg: dec_reg, .. } = jvf.src[1] else {
                        return Err("candidate decision reg");
                    };
                    let dec_val = p.blocks[jb].insts[j_start]
                        .read(Reg::V(dec_reg))
                        .ok_or("candidate decision val")?;

                    body_blocks_set = sub.clone();
                    for &sb in &sub {
                        skipped_blocks.remove(&sb);
                        multi_body_blocks.insert(sb);
                    }
                    let body_order: Vec<usize> = rpo_all
                        .iter()
                        .copied()
                        .filter(|b| sub.contains(b))
                        .collect();

                    // Classify in-body `MEMORY` loads
                    let trav_outside_body: BTreeSet<usize> =
                        reg.difference(&sub).copied().collect();
                    let mut mem_addr_vals = HashSet::new();
                    let mut mwork = Vec::new();
                    for &sb in &sub {
                        for sii in 0..p.blocks[sb].insts.len() {
                            if mem_sites.contains(&(sb, sii)) {
                                let bf = vm.classify_bvh_load(
                                    (sb, sii),
                                    &trav_outside_body,
                                    st,
                                    true,
                                    0,
                                )?;
                                if bf == BvhField::RootPtr {
                                    return Err("unexpected RootPtr load inside candidate body");
                                }
                                body_mem_loads.insert((sb, sii), bf);
                                let minsts = &p.blocks[sb].insts[sii];
                                for &(mr, mv) in &minsts.reads {
                                    if matches!(mr, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                        || mr == Reg::Scc
                                    {
                                        continue;
                                    }
                                    if minsts.writes.iter().any(|w| w.0 == mr)
                                        && !is_explicit_src_inst(minsts, mr)
                                    {
                                        continue;
                                    }
                                    if mem_addr_vals.insert(mv) {
                                        mwork.push(mv);
                                    }
                                }
                            }
                        }
                    }
                    while let Some(v) = mwork.pop() {
                        if let Some(&(db, di)) = vm.def_inst.get(&v)
                            && sub.contains(&db)
                        {
                            if body_mem_loads.contains_key(&(db, di)) {
                                continue;
                            }
                            let dinst = &p.blocks[db].insts[di];
                            for &(rr, rrv) in &dinst.reads {
                                if matches!(rr, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                    || rr == Reg::Scc
                                {
                                    continue;
                                }
                                if dinst.writes.iter().any(|w| w.0 == rr)
                                    && !is_explicit_src_inst(dinst, rr)
                                {
                                    continue;
                                }
                                if mem_addr_vals.insert(rrv) {
                                    mwork.push(rrv);
                                }
                            }
                        } else if let Some(&(db, pi)) = vm.def_phi.get(&v)
                            && sub.contains(&db)
                        {
                            for &a in &p.blocks[db].phis[pi].args {
                                if mem_addr_vals.insert(a) {
                                    mwork.push(a);
                                }
                            }
                        }
                    }

                    let mut jb_cand_vals = HashSet::new();
                    let mut previous_kind = HashSet::new();
                    for jii in (j_start + 1)..p.blocks[jb].insts.len() {
                        let jinst = &p.blocks[jb].insts[jii];
                        if jinst.name() == "v_cndmask_b32"
                            && let Fields::Valu(vf) = &jinst.fields
                            && let Some(Operand::Vector { reg: sr, .. }) = vf.src.get(1)
                            && let Some(sv) = jinst.read(Reg::V(*sr))
                        {
                            jb_cand_vals.insert(vm.peel_moves(sv));
                            // The false arm retains the previous committed face. It
                            // is also read by two-sided material tests before commit.
                            if let Some(&(db, di)) = vm.def_inst.get(&vm.peel_moves(sv))
                                && p.blocks[db].insts[di].name() == "v_xor_b32"
                                && let Operand::Vector { reg: old, .. } = vf.src[0]
                                && let Some(v) = jinst.read(Reg::V(old))
                            {
                                previous_kind.insert(vm.peel_moves(v));
                            }
                        }
                    }

                    let is_body_carried = |vr: u8| -> bool {
                        let mut any_b = false;
                        for &b in reg {
                            for (ii, winst) in p.blocks[b].insts.iter().enumerate() {
                                if winst.write(Reg::V(vr)).is_some() {
                                    let in_b = sub.contains(&b) && !(b == jb && ii >= j_start);
                                    if !in_b {
                                        return false;
                                    }
                                    any_b = true;
                                }
                            }
                        }
                        any_b
                    };

                    // Helper: SSA value of `Reg::V(vr)` right before `jb[j_start]` inside `sub`
                    let ssa_at_body_end = |vr: u8| -> Option<Value> {
                        let mut cb_cur = jb;
                        let mut first_blk = true;
                        loop {
                            let slice = if first_blk {
                                &p.blocks[cb_cur].insts[..j_start]
                            } else {
                                &p.blocks[cb_cur].insts[..]
                            };
                            first_blk = false;
                            for inst in slice.iter().rev() {
                                if let Some(wv) = inst.write(Reg::V(vr)) {
                                    return Some(wv);
                                }
                            }
                            for phi in &p.blocks[cb_cur].phis {
                                if phi.reg == Reg::V(vr) {
                                    return Some(phi.value);
                                }
                            }
                            if cb_cur == cand_entry {
                                return None;
                            }
                            let strict: Vec<usize> = doms[cb_cur]
                                .iter()
                                .copied()
                                .filter(|&d| d != cb_cur && sub.contains(&d))
                                .collect();
                            cb_cur = *strict
                                .iter()
                                .find(|&&d| strict.iter().all(|&o| doms[d].contains(&o)))?;
                        }
                    };

                    let mut cand_map: BTreeMap<usize, (Value, CandMeaning)> = BTreeMap::new();
                    let mut carried_map: BTreeMap<u8, Vec<Value>> = BTreeMap::new();

                    // Pre-register ALL body-carried VGPRs (`vr` modified ONLY inside `sub`)!
                    for vr in 0..=255u8 {
                        if is_body_carried(vr) {
                            carried_map.entry(vr).or_default();
                        }
                    }

                    for &sb in &sub {
                        for phi in &p.blocks[sb].phis {
                            if matches!(phi.reg, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                || phi.reg == Reg::Scc
                            {
                                continue;
                            }
                            for &arg in &phi.args {
                                let def_in_trav = vm
                                    .def_inst
                                    .get(&arg)
                                    .is_some_and(|&(db, _)| reg.contains(&db) && !sub.contains(&db))
                                    || vm
                                        .def_phi
                                        .get(&arg)
                                        .is_some_and(|&(db, _)| reg.contains(&db) && !sub.contains(&db));
                                if !def_in_trav {
                                    continue;
                                }
                                match phi.reg {
                                    Reg::V(vr) => {
                                        if let Some(vlist) = carried_map.get_mut(&vr) {
                                            if !vlist.contains(&arg) {
                                                vlist.push(arg);
                                            }
                                        } else {
                                            let peeled = vm.peel_moves(arg);
                                            let cm = if peeled == cand_t {
                                                CandMeaning::CandT
                                            } else if Some(peeled) == cand_bary_i {
                                                CandMeaning::BaryI
                                            } else if Some(peeled) == cand_bary_j {
                                                CandMeaning::BaryJ
                                            } else if let Some(&(db, di)) = vm.def_inst.get(&peeled)
                                                && p.blocks[db].insts[di].name() == "v_xor_b32"
                                            {
                                                CandMeaning::HitKind
                                            } else if jb_cand_vals.contains(&peeled)
                                                || mem_addr_vals.contains(&arg)
                                                || mem_addr_vals.contains(&peeled)
                                            {
                                                CandMeaning::One
                                            } else {
                                                CandMeaning::Zero
                                            };
                                            cand_map.entry(arg.0 as usize).or_insert((arg, cm));
                                        }
                                    }
                                    Reg::S(_) => {
                                        cand_map
                                            .entry(arg.0 as usize)
                                            .or_insert((arg, CandMeaning::One));
                                    }
                                    Reg::Scc => unreachable!(),
                                }
                            }
                        }
                        let end_ii = if sb == jb {
                            j_start
                        } else {
                            p.blocks[sb].insts.len()
                        };
                        for sii in 0..end_ii {
                            if body_mem_loads.contains_key(&(sb, sii)) {
                                continue;
                            }
                            let sinst = &p.blocks[sb].insts[sii];
                            for &(r, rv) in &sinst.reads {
                                if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                    || r == Reg::Scc
                                {
                                    continue;
                                }
                                let def_in_trav = vm
                                    .def_inst
                                    .get(&rv)
                                    .is_some_and(|&(db, _)| reg.contains(&db) && !sub.contains(&db))
                                    || vm.def_phi.get(&rv).is_some_and(|&(db, _)| {
                                        reg.contains(&db) && !sub.contains(&db)
                                    });
                                if !def_in_trav {
                                    continue;
                                }
                                match r {
                                    Reg::V(vr) => {
                                        if let Some(vlist) = carried_map.get_mut(&vr) {
                                            if !vlist.contains(&rv) {
                                                vlist.push(rv);
                                            }
                                            continue;
                                        }
                                        if sinst.writes.iter().any(|w| w.0 == r)
                                            && !is_explicit_src_inst(sinst, r)
                                        {
                                            // Implicit EXEC-keep read of scratch VGPR first written inside `sub`
                                            cand_map.entry(rv.0 as usize).or_insert((rv, CandMeaning::Zero));
                                            continue;
                                        }
                                        let peeled = vm.peel_moves(rv);
                                        let cm = if previous_kind.contains(&peeled) {
                                            CandMeaning::PreviousHitKind
                                        } else if peeled == cand_t {
                                            CandMeaning::CandT
                                        } else if Some(peeled) == cand_bary_i {
                                            CandMeaning::BaryI
                                        } else if Some(peeled) == cand_bary_j {
                                            CandMeaning::BaryJ
                                        } else if let Some(&(db, di)) = vm.def_inst.get(&peeled)
                                            && p.blocks[db].insts[di].name() == "v_xor_b32"
                                        {
                                            CandMeaning::HitKind
                                        } else if jb_cand_vals.contains(&peeled)
                                            || mem_addr_vals.contains(&rv)
                                            || mem_addr_vals.contains(&peeled)
                                        {
                                            CandMeaning::One
                                        } else {
                                            if std::env::var_os("GTA6_SHADER_TRACE_INPUTS").is_some() {
                                                let def = vm.def_inst.get(&peeled).map(|&(b,i)| &p.blocks[b].insts[i]);
                                                let phi = vm.def_phi.get(&peeled).map(|&(b,i)| (b,&p.blocks[b].phis[i]));
                                                eprintln!("candidate walk={wi} use={:#x} {r:?} {rv:?} peeled={peeled:?} def={def:?} phi={phi:?} t={cand_t:?} i={cand_bary_i:?} j={cand_bary_j:?}", sinst.machine.offset);
                                            }
                                            return Err("unrecognized multi-block candidate input");
                                        };
                                        cand_map.insert(rv.0 as usize, (rv, cm));
                                    }
                                    Reg::S(_) => {
                                        // Wave-shared `inst_ptr` SGPRs (`s_cmp_lg_u32 s_inst_ptr, 0` guarding
                                        // `[blas + 48]` geometry-index lookup) and dead `MEMORY` base SGPRs:
                                        // feed non-null `1`.
                                        cand_map.insert(rv.0 as usize, (rv, CandMeaning::One));
                                    }
                                    Reg::Scc => unreachable!(),
                                }
                            }
                        }
                    }

                    let body_carried: Vec<BodyCarriedVgpr> = carried_map
                        .into_iter()
                        .map(|(vr, in_vals)| BodyCarriedVgpr {
                            reg: vr,
                            in_vals,
                            end_val: ssa_at_body_end(vr),
                        })
                        .collect();

                    BodyPlan::MultiBlock {
                        cb,
                        cand_entry,
                        jb,
                        j_start,
                        body_order,
                        body_set: sub,
                        dec_val,
                        cond: CommitCond::Eq(u32::MAX),
                        forced_atoms,
                        cand_inputs: cand_map.into_values().collect(),
                        body_carried,
                    }
                } else {
                    // Single-block volume/portal back-face body inside `cb`
                    let mut j_cmp_ii = None;
                    let mut dec_val = None;
                    for ii in (cii + 1)..p.blocks[cb].insts.len() {
                        let inst = &p.blocks[cb].insts[ii];
                        if inst.name() == "v_cmp_eq_u32"
                            && let Fields::Valu(vf) = &inst.fields
                            && op_const_u32(&vf.src[0]) == Some(0xFE)
                            && let Operand::Vector { reg: dreg, .. } = vf.src[1]
                        {
                            j_cmp_ii = Some(ii);
                            dec_val = inst.read(Reg::V(dreg));
                        }
                    }
                    let j_cmp = j_cmp_ii.ok_or("missing single-block commit compare")?;
                    let dec_val = dec_val.ok_or("missing single-block decision val")?;
                    let (c_ii, j_ii) = (cii + 1, j_cmp + 2);
                    single_range = Some((cb, c_ii, j_ii));

                    let is_body_carried = |vr: u8| -> bool {
                        let mut any_b = false;
                        for &b in reg {
                            for (ii, winst) in p.blocks[b].insts.iter().enumerate() {
                                if winst.write(Reg::V(vr)).is_some() {
                                    let in_b = b == cb && ii >= c_ii && ii < j_ii;
                                    if !in_b {
                                        return false;
                                    }
                                    any_b = true;
                                }
                            }
                        }
                        any_b
                    };

                    let mut cand_map: BTreeMap<usize, (Value, CandMeaning)> = BTreeMap::new();
                    let mut carried_map: BTreeMap<u8, Vec<Value>> = BTreeMap::new();
                    for vr in 0..=255u8 {
                        if is_body_carried(vr) {
                            carried_map.entry(vr).or_default();
                        }
                    }

                    for sii in c_ii..j_ii {
                        if mem_sites.contains(&(cb, sii)) {
                            return Err("unexpected MEMORY load in single-block volume body");
                        }
                        let sinst = &p.blocks[cb].insts[sii];
                        for &(r, rv) in &sinst.reads {
                            if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1)
                                || r == Reg::Scc
                            {
                                continue;
                            }
                            let def_in_trav = vm.def_inst.get(&rv).is_some_and(|&(db, di)| {
                                reg.contains(&db) && !(db == cb && di >= c_ii && di < j_ii)
                            }) || vm.def_phi.get(&rv).is_some_and(|&(db, _)| reg.contains(&db));
                            if !def_in_trav {
                                continue;
                            }
                            match r {
                                Reg::V(vr) => {
                                    if let Some(vlist) = carried_map.get_mut(&vr) {
                                        if !vlist.contains(&rv) {
                                            vlist.push(rv);
                                        }
                                        continue;
                                    }
                                    if sinst.writes.iter().any(|w| w.0 == r)
                                        && !is_explicit_src_inst(sinst, r)
                                    {
                                        cand_map
                                            .entry(rv.0 as usize)
                                            .or_insert((rv, CandMeaning::Zero));
                                        continue;
                                    }
                                    let peeled = vm.peel_moves(rv);
                                    let cm = if peeled == cand_t {
                                        CandMeaning::CandT
                                    } else if peeled == rcp_den {
                                        CandMeaning::RcpDenSign
                                    } else if sinst.name() == "v_bfe_u32" {
                                        CandMeaning::Zero
                                    } else {
                                        return Err("unrecognized single-block candidate input");
                                    };
                                    cand_map.insert(rv.0 as usize, (rv, cm));
                                }
                                Reg::S(_) => {
                                    if sinst.name() == "v_bfe_u32" {
                                        cand_map.insert(rv.0 as usize, (rv, CandMeaning::Zero));
                                    } else {
                                        return Err(
                                            "unexpected traversal SGPR read in single-block body",
                                        );
                                    }
                                }
                                Reg::Scc => unreachable!(),
                            }
                        }
                    }

                    let body_carried: Vec<BodyCarriedVgpr> = carried_map
                        .into_iter()
                        .map(|(vr, in_vals)| {
                            let mut end_v = None;
                            for sii in (c_ii..j_ii).rev() {
                                if let Some(wv) = p.blocks[cb].insts[sii].write(Reg::V(vr)) {
                                    end_v = Some(wv);
                                    break;
                                }
                            }
                            BodyCarriedVgpr {
                                reg: vr,
                                in_vals,
                                end_val: end_v,
                            }
                        })
                        .collect();

                    BodyPlan::SingleBlock {
                        cb,
                        c_ii,
                        j_ii,
                        dec_val,
                        cond: CommitCond::Ne(0xFE),
                        forced_atoms,
                        cand_inputs: cand_map.into_values().collect(),
                        body_carried,
                    }
                }
            } else {
                BodyPlan::None
            };

            // Reject any `MEMORY` store/atomic inside `reg`!
            for &b in reg {
                for (ii, inst) in p.blocks[b].insts.iter().enumerate() {
                    if mem_sites.contains(&(b, ii)) && !inst.name().starts_with("global_load_") && !inst.name().starts_with("s_load_") {
                        return Err("non-GI raytracing in-walk MEMORY store/atomic");
                    }
                }
            }

            // 4. Collect & classify all live-out VGPRs of `reg`!
            let mut explicit_outside_vals = HashSet::new();
            let mut lstack = Vec::new();
            for (ob, oblk) in p.blocks.iter().enumerate() {
                if all_sese_blocks.contains(&ob) {
                    continue;
                }
                for (oii, oinst) in oblk.insts.iter().enumerate() {
                    if mem_sites.contains(&(ob, oii)) {
                        if let Fields::Flat {
                            addr: Some(Operand::Vector { reg: ar, .. }),
                            ..
                        } = oinst.fields
                            && let Some(av) = oinst.read(Reg::V(ar))
                            && explicit_outside_vals.insert(av)
                        {
                            lstack.push(av);
                        }
                        continue;
                    }
                    for &(r, rv) in &oinst.reads {
                        if oinst.writes.iter().any(|w| w.0 == r) && !is_explicit_src_inst(oinst, r)
                        {
                            continue;
                        }
                        if explicit_outside_vals.insert(rv) {
                            lstack.push(rv);
                        }
                    }
                }
            }
            for (owi, &(ohead, _, _)) in walk_regs.iter().enumerate() {
                if ohead == head {
                    continue;
                }
                let oext = walk_ext_preds[owi];
                if !all_sese_blocks.contains(&oext) {
                    for &rr in &walk_ray_regs[owi].1 {
                        if let Some(ev) = ssa_at_end_of_block(p, &doms, &[], oext, Reg::V(rr))
                            && explicit_outside_vals.insert(ev)
                        {
                            lstack.push(ev);
                        }
                    }
                }
            }
            while let Some(v) = lstack.pop() {
                if let Some(&(pb, pi)) = vm.def_phi.get(&v)
                    && !all_sese_blocks.contains(&pb)
                {
                    for (ai, &arg) in p.blocks[pb].phis[pi].args.iter().enumerate() {
                        let pr = p.blocks[pb].preds[ai];
                        if all_sese_blocks.contains(&pr) && !reg.contains(&pr) {
                            continue;
                        }
                        if explicit_outside_vals.insert(arg) {
                            lstack.push(arg);
                        }
                    }
                } else if let Some(&(ib, iii)) = vm.def_inst.get(&v)
                    && !all_sese_blocks.contains(&ib)
                    && mem_sites.contains(&(ib, iii))
                {
                    continue;
                } else if let Some(&(ib, iii)) = vm.def_inst.get(&v)
                    && !all_sese_blocks.contains(&ib)
                    && st.guards[ib][iii].is_some()
                {
                    let ginst = &p.blocks[ib].insts[iii];
                    for &(r, rv) in &ginst.reads {
                        if matches!(r, Reg::S(c) if c == EXEC || c == EXEC + 1) || r == Reg::Scc {
                            continue;
                        }
                        let is_exp = is_explicit_src_inst(ginst, r);
                        let is_kept_of_v = ginst.write(r) == Some(v);
                        if (is_exp || is_kept_of_v) && explicit_outside_vals.insert(rv) {
                            lstack.push(rv);
                        }
                    }
                }
            }

            // Collect ALL `(vr, out_v)` values defined in `reg` that cross to outside `all_sese_blocks`
            // (including EVERY `Phi` at `exit` from `latch_exit_pred` so `fill_phis` always has an incoming value!).
            let mut raw_outs: BTreeMap<u8, Value> = BTreeMap::new();
            for phi in &p.blocks[exit].phis {
                if let Reg::V(vr) = phi.reg {
                    for (pi, &pr) in p.blocks[exit].preds.iter().enumerate() {
                        if reg.contains(&pr) {
                            let av = phi.args[pi];
                            if vm.def_inst.get(&av).is_some_and(|&(db, _)| reg.contains(&db))
                                || vm.def_phi.get(&av).is_some_and(|&(db, _)| reg.contains(&db))
                            {
                                raw_outs.insert(vr, av);
                            }
                        }
                    }
                }
            }
            for (ob, oblk) in p.blocks.iter().enumerate() {
                if all_sese_blocks.contains(&ob) {
                    continue;
                }
                for phi in &oblk.phis {
                    if let Reg::V(vr) = phi.reg {
                        for &av in &phi.args {
                            if vm.def_inst.get(&av).is_some_and(|&(db, _)| reg.contains(&db))
                                || vm.def_phi.get(&av).is_some_and(|&(db, _)| reg.contains(&db))
                            {
                                raw_outs.entry(vr).or_insert(av);
                            }
                        }
                    }
                }
                for oinst in &oblk.insts {
                    for &(r, rv) in &oinst.reads {
                        if let Reg::V(vr) = r
                            && (vm.def_inst.get(&rv).is_some_and(|&(db, _)| reg.contains(&db))
                                || vm.def_phi.get(&rv).is_some_and(|&(db, _)| reg.contains(&db)))
                        {
                            raw_outs.insert(vr, rv);
                        }
                    }
                }
            }

            let carried_slice = match &body {
                BodyPlan::None => &[][..],
                BodyPlan::MultiBlock { body_carried, .. }
                | BodyPlan::SingleBlock { body_carried, .. } => body_carried.as_slice(),
            };

            let walk_has_tri_ptr = val_used_as_tri_ptr.iter().any(|v| {
                vm.def_inst.get(v).is_some_and(|&(db, _)| reg.contains(&db))
                    || vm.def_phi.get(v).is_some_and(|&(db, _)| reg.contains(&db))
            });

            let mut scalar_pass_counters: HashSet<u8> = HashSet::new();
            for &b in reg {
                if body_blocks_set.contains(&b) {
                    continue;
                }
                for inst in &p.blocks[b].insts {
                    if matches!(inst.name(), "s_add_i32" | "s_add_u32")
                        && let Fields::Sop {
                            dst: Some(Operand::Scalar { code, dwords: 1 }),
                            src,
                            ..
                        } = &inst.fields
                        && src.iter().any(|op| op_const_u32(op) == Some(1))
                        && src
                            .iter()
                            .any(|op| matches!(op, Operand::Scalar { code: c, .. } if c == code))
                    {
                        scalar_pass_counters.insert(*code);
                    }
                }
            }

            let mut live_outs = Vec::new();
            for (vr, out_v) in raw_outs {
                let init_v = ssa_at_end_of_block(p, &doms, &walks, ext_pred, Reg::V(vr));
                if let Some(bc_idx) = carried_slice.iter().position(|bc| bc.reg == vr) {
                    live_outs.push((vr, out_v, init_v, OutMeaning::BodyCarried(bc_idx)));
                    continue;
                }
                if !explicit_outside_vals.contains(&out_v)
                    && !p.blocks[exit].phis.iter().any(|ph| {
                        ph.reg == Reg::V(vr) && explicit_outside_vals.contains(&ph.value)
                    })
                {
                    live_outs.push((vr, out_v, init_v, OutMeaning::KeepInit));
                    continue;
                }

                let mut trav_writes = Vec::new();
                for &b in reg {
                    for (ii, inst) in p.blocks[b].insts.iter().enumerate() {
                        if inst.write(Reg::V(vr)).is_some() {
                            let in_b = match (&body, single_range) {
                                (BodyPlan::MultiBlock { jb, j_start, .. }, _) => {
                                    body_blocks_set.contains(&b) && !(b == *jb && ii >= *j_start)
                                }
                                (_, Some((scb, c_ii, j_ii))) => {
                                    b == scb && ii >= c_ii && ii < j_ii
                                }
                                _ => false,
                            };
                            if !in_b {
                                trav_writes.push((b, ii));
                            }
                        }
                    }
                }

                let init_const = init_v.and_then(|iv| {
                    let piv = vm.peel_moves(iv);
                    let &(db, di) = vm.def_inst.get(&piv)?;
                    let dinst = &p.blocks[db].insts[di];
                    match (dinst.name(), &dinst.fields) {
                        ("v_mov_b32", Fields::Valu(vf)) => op_const_u32(&vf.src[0]),
                        ("s_mov_b32", Fields::Sop { src, .. }) => op_const_u32(&src[0]),
                        _ => None,
                    }
                });

                let mut reg_sources = HashSet::new();
                let mut rstack = vec![out_v];
                while let Some(sv) = rstack.pop() {
                    if !reg_sources.insert(sv) {
                        continue;
                    }
                    if let Some(&(db, pi)) = vm.def_phi.get(&sv)
                        && reg.contains(&db)
                    {
                        for &a in &p.blocks[db].phis[pi].args {
                            rstack.push(a);
                        }
                    } else if let Some(&(db, di)) = vm.def_inst.get(&sv)
                        && reg.contains(&db)
                    {
                        let dinst = &p.blocks[db].insts[di];
                        if matches!(dinst.name(), "v_mov_b32" | "v_cndmask_b32")
                            && let Fields::Valu(vf) = &dinst.fields
                        {
                            for op in vf.src.iter().take(2) {
                                if let Operand::Vector { reg: sr, .. } = *op
                                    && let Some(nxt) = dinst.read(Reg::V(sr))
                                {
                                    rstack.push(nxt);
                                }
                            }
                        }
                    }
                }
                let has_hit_kind_def = reg_sources.iter().any(|&sv| {
                    vm.def_inst.get(&sv).is_some_and(|&(db, di)| {
                        reg.contains(&db) && {
                            let dnm = p.blocks[db].insts[di].name();
                            dnm == "v_xor_b32"
                                || (dnm == "v_cndmask_b32"
                                    && matches!(&p.blocks[db].insts[di].fields, Fields::Valu(dvf) if op_const_u32(&dvf.src[0]) == Some(0xFF)))
                        }
                    })
                });

                let meaning = if vr == tmax_reg || reg_sources.contains(&cand_t) {
                    OutMeaning::CommittedT
                } else if cand_bary_i.is_some_and(|bi| reg_sources.contains(&bi)) {
                    OutMeaning::BaryI
                } else if cand_bary_j.is_some_and(|bj| reg_sources.contains(&bj)) {
                    OutMeaning::BaryJ
                } else if has_hit_kind_def {
                    OutMeaning::HitKind
                } else if val_used_as_inst_ptr.contains(&out_v) {
                    OutMeaning::Instance
                } else if val_used_as_tri_ptr.contains(&out_v) {
                    OutMeaning::Hit
                } else if ray_regs[1..].contains(&vr) {
                    OutMeaning::KeepInit
                } else {
                    let is_zero_cnt = trav_writes.iter().any(|&(wb, wii)| {
                        let wi_inst = &p.blocks[wb].insts[wii];
                        match (wi_inst.name(), &wi_inst.fields) {
                            ("v_add_nc_u32" | "v_add_co_u32", Fields::Valu(vf)) => {
                                vf.src.iter().take(2).any(|op| op_const_u32(op) == Some(1))
                            }
                            ("v_cndmask_b32", Fields::Valu(vf)) => vf
                                .src
                                .iter()
                                .take(2)
                                .any(|op| op_const_u32(op) == Some(u32::MAX)),
                            ("v_mov_b32", Fields::Valu(vf)) => {
                                vf.src.first().and_then(op_const_u32) == Some(u32::MAX)
                                    || matches!(
                                        vf.src.first(),
                                        Some(Operand::Scalar { code, dwords: 1 })
                                            if scalar_pass_counters.contains(code)
                                    )
                            }
                            _ => false,
                        }
                    });
                    let only_commit_movs = !trav_writes.is_empty()
                        && trav_writes.iter().all(|&(wb, wii)| {
                            matches!(p.blocks[wb].insts[wii].name(), "v_mov_b32" | "v_cndmask_b32")
                        });
                    let written_at_commit = match &body {
                        BodyPlan::SingleBlock { cb, j_ii, .. } => {
                            only_commit_movs
                                && trav_writes
                                    .iter()
                                    .any(|&(wb, wii)| wb == *cb && wii >= *j_ii)
                        }
                        BodyPlan::MultiBlock { jb, j_start, .. } => {
                            init_const == Some(0)
                                && only_commit_movs
                                && trav_writes
                                    .iter()
                                    .any(|&(wb, wii)| wb == *jb && wii > *j_start)
                        }
                        BodyPlan::None => init_const == Some(0) && only_commit_movs,
                    };
                    if is_zero_cnt {
                        OutMeaning::Zero
                    } else if !walk_has_tri_ptr && written_at_commit {
                        OutMeaning::Hit
                    } else {
                        OutMeaning::KeepInit
                    }
                };
                live_outs.push((vr, out_v, init_v, meaning));
            }

            let (instance_mask, ray_flags, dyn_ray_flags) = extract_mask_and_flags(
                &vm,
                p,
                reg,
                &body_blocks_set,
                opq_cmpx.is_some(),
            )?;

            if reads_vbuffer_pos && matches!(tlas, Tlas::Heap(_)) {
                return Err("heap TLAS without instance metadata binding");
            }
            walks.push(WalkPlan {
                head,
                exit,
                ext_pred,
                latch_exit_pred,
                reg: reg.clone(),
                tlas,
                ray_entry_vals,
                exec_entry_val,
                tmin,
                instance_mask,
                ray_flags,
                dyn_ray_flags,
                reads_vbuffer_pos,
                body,
                live_outs,
            });
        }

        let has_vbuffer_pos = walks.iter().any(|w| w.reads_vbuffer_pos);
        Ok(Some(RayQueryPlan {
            tlas_views,
            tlas_view_sites,
            walks,
            head_to_walk,
            all_sese_blocks,
            skipped_blocks,
            multi_body_blocks,
            body_mem_loads,
            outside_mem_loads,
            has_vbuffer_pos,
        }))
    }
}

impl<'a> Lower<'a> {
    /// Use the same registers for the same TLAS across all PSOs, independent of walk order.
    pub(super) fn init_rayquery_handles(&mut self) {
        let Some(ref plan) = self.rq_plan else {
            return;
        };
        let views = plan.tlas_views.clone();
        let walk_flags: Vec<u32> = plan.walks.iter().map(|w| w.ray_flags).collect();
        let has_pos = plan.has_vbuffer_pos;
        let pos_views: HashSet<usize> = plan
            .walks
            .iter()
            .filter(|w| w.reads_vbuffer_pos)
            .filter_map(|w| match w.tlas { Tlas::Root(k) => Some(k), Tlas::Heap(_) => None })
            .collect();
        for (k, (slot, dword)) in views.into_iter().enumerate() {
            assert!(slot == 1 && dword % 8 == 0 && dword < 128, "TLAS slot={slot} dword={dword}");
            let binding = (dword / 8) as u8;
            let rtas_slot = SLOT_RTAS + binding;
            let h = self.s.rtas_srv_handle(rtas_slot);
            self.rq_rtas_handles.push(h);
            if pos_views.contains(&k) {
                let im_h = self.s.root_srv_handle(SLOT_RTAS_INST_META + binding);
                self.rq_inst_meta_handles.push(Some(im_h));
            } else {
                self.rq_inst_meta_handles.push(None);
            }
        }
        if has_pos {
            self.rq_pos_pool_handle = Some(self.s.root_srv_handle(SLOT_RTAS_POS_POOL));
        }
        // Allocate one per-walk `RayQuery` handle in `entry` so it dominates all blocks.
        let entry = self.s.entry;
        let i32t = self.s.t.i32;
        for flags in walk_flags {
            let cf = self.s.m.i32(flags);
            let rq = self
                .s
                .op(entry, "allocateRayQuery", Attr::NoUnwind, i32t, 178, &[cf]);
            self.rq_handles.push(rq);
        }
    }

    /// Evaluates an in-body `MEMORY` load (`Candidate*` intrinsic) inside `while (Proceed(rq))`.
    pub(super) fn rayquery_body_mem_flat(
        &mut self,
        inst: &Inst,
        b: usize,
        i: usize,
        field: BvhField,
    ) -> Result<(), Why> {
        let Fields::Flat {
            dst: Some(Operand::Vector { reg, .. }),
            ..
        } = inst.fields
        else {
            return Err("candidate BVH load dst");
        };
        let guard = self.guard(b, i)?;
        let rq = self.rq_active_handle.ok_or("no active RayQuery in body")?;
        let c = self.cur;
        let i32t = self.s.t.i32;
        let x = match field {
            BvhField::RootPtr => self.s.m.i32(1),
            BvhField::Base => self.s.m.i32(0),
            BvhField::InstanceId => {
                self.s
                    .op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 202, &[rq])
            }
            BvhField::Contribution => {
                self.s
                    .op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 214, &[rq])
            }
            BvhField::InstanceIndex => {
                self.s
                    .op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 201, &[rq])
            }
            BvhField::Geometry => {
                let g = self
                    .s
                    .op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 203, &[rq]);
                let k8 = self.s.m.i32(8);
                self.s.m.bin(c, Bin::Shl, g, k8)
            }
            BvhField::Primitive => {
                self.s
                    .op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 204, &[rq])
            }
            BvhField::ObjToWorldRow(_)
            | BvhField::BlasHeader60
            | BvhField::TriOrderByte
            | BvhField::TriVertex => return Err("unexpected VBuffer BVH load inside candidate body"),
        };
        self.write(inst, Reg::V(reg), x, guard);
        Ok(())
    }

    /// Evaluates an outside-walk `MEMORY` load (`RootPtr = 1`, `Base = 0`, `Committed*`,
    /// `CommittedObjectToWorld3x4`, or `R-04` hit-triangle BLAS-space vertices).
    pub(super) fn rayquery_outside_mem_flat(
        &mut self,
        inst: &Inst,
        b: usize,
        i: usize,
        om: &OutsideMemLoad,
    ) -> Result<(), Why> {
        let Fields::Flat {
            dst: Some(Operand::Vector { reg, dwords }),
            addr,
            offset,
            ..
        } = &inst.fields
        else {
            return Err("outside BVH load dst");
        };
        let guard = self.guard(b, i)?;
        let c = self.cur;
        let pick_slot = |this: &mut Self, tag_opt: Option<V>, slot: usize| -> V {
            if om.src_walks.len() == 1 {
                this.rq_comm_cur[om.src_walks[0]][slot]
            } else {
                let tag = tag_opt.expect("multi-walk tag");
                let mut acc = this.rq_comm_cur[om.src_walks[0]][slot];
                for &wi in &om.src_walks[1..] {
                    let want = this.s.m.i32(wi as u32 + 1);
                    let eq = this.s.m.cmp(c, pred::EQ, tag, want);
                    let wval = this.rq_comm_cur[wi][slot];
                    acc = this.s.m.select(c, eq, wval, acc);
                }
                acc
            }
        };

        let eff_lo_and_tag = |this: &mut Self, need_eff: bool| -> Result<(Option<V>, Option<V>), Why> {
            if !need_eff && om.src_walks.len() <= 1 {
                return Ok((None, None));
            }
            let Some(Operand::Vector { reg: areg, .. }) = *addr else {
                return Err("outside BVH addr reg");
            };
            let av = inst.read(Reg::V(areg)).ok_or("outside BVH addr val")?;
            let mut lo = this.i32_of(av)?;
            if *offset != 0 {
                let off_v = this.s.m.i32(i32::from(*offset) as u32);
                lo = this.s.m.bin(c, Bin::Add, lo, off_v);
            }
            let tag = if om.src_walks.len() > 1 {
                let k7 = this.s.m.i32(7);
                Some(this.s.m.bin(c, Bin::LShr, lo, k7))
            } else {
                None
            };
            Ok((Some(lo), tag))
        };

        match om.field {
            BvhField::RootPtr => {
                let x = self.s.m.i32(1);
                self.write(inst, Reg::V(*reg), x, guard);
            }
            BvhField::Base => {
                let x = self.s.m.i32(0);
                self.write(inst, Reg::V(*reg), x, guard);
            }
            BvhField::BlasHeader60 => {
                let x = self.s.m.i32(0x007F_7F7F);
                self.write(inst, Reg::V(*reg), x, guard);
            }
            BvhField::TriOrderByte => {
                let x = self.s.m.i32(0x0909_0909);
                self.write(inst, Reg::V(*reg), x, guard);
            }
            BvhField::ObjToWorldRow(row) => {
                let (_, tag) = eff_lo_and_tag(self, false)?;
                let cnt = (*dwords).min(4);
                for col in 0..cnt {
                    let slot = 5 + (row as usize) * 4 + (col as usize);
                    let x = pick_slot(self, tag, slot);
                    self.write(inst, Reg::V(*reg + col), x, guard);
                }
            }
            BvhField::TriVertex => {
                let (eff_opt, tag) = eff_lo_and_tag(self, true)?;
                let eff_lo = eff_opt.unwrap();
                let m3f = self.s.m.i32(0x3F);
                let sub = self.s.m.bin(c, Bin::And, eff_lo, m3f);
                let k12 = self.s.m.i32(12);
                let k24 = self.s.m.i32(24);
                let is_v1 = self.s.m.cmp(c, pred::EQ, sub, k12);
                let is_v2 = self.s.m.cmp(c, pred::EQ, sub, k24);
                for comp in 0..3usize {
                    let v0 = pick_slot(self, tag, 17 + comp);
                    let v1 = pick_slot(self, tag, 20 + comp);
                    let v2 = pick_slot(self, tag, 23 + comp);
                    let v01 = self.s.m.select(c, is_v1, v1, v0);
                    let vc = self.s.m.select(c, is_v2, v2, v01);
                    self.write(inst, Reg::V(*reg + comp as u8), vc, guard);
                }
            }
            fld => {
                let (_, tag) = eff_lo_and_tag(self, false)?;
                let slot = fld.comm_slot().unwrap();
                let x = pick_slot(self, tag, slot);
                self.write(inst, Reg::V(*reg), x, guard);
            }
        }
        Ok(())
    }

    /// Lowers SESE walk `wi` at `w.head`, including any `[C..J)` candidate body,
    /// terminating into `w.exit`.
    pub(super) fn lower_rayquery_walk(&mut self, wi: usize) -> Result<(), Stop> {
        let plan = self.rq_plan.as_ref().expect("rq_plan").walks[wi].clone();
        let offset = self.x.p.blocks[plan.head].offset;
        let rq = self.rq_handles[wi];
        let rtas_h = match plan.tlas {
            Tlas::Root(k) => self.rq_rtas_handles[k],
            Tlas::Heap(site) => {
                let index = self.heap_index(site, 0, false).map_err(|w| unsupported(offset, w))?;
                self.s.flags |= crate::emit::shader::flags::RAYTRACING_TIER_1_1;
                self.s.heap_handle(self.cur, index, false, true, (16, 0))
            }
        };

        let walk_entry_blk = self.cur;
        let (i32t, f32t, i1t, voidt) = (self.s.t.i32, self.s.t.f32, self.s.t.i1, self.s.t.void);
        let zero_i32 = self.s.m.i32(0);
        let zero_f32 = self.s.m.f32(0);

        // 1. Evaluate `exec_on` and the 7 ray registers `[tmax, ox, oy, oz, dx, dy, dz]` at `walk_entry_blk`.
        let exec_on = if self.lane_pair.is_some() {
            match plan.exec_entry_val {
                Some(ev) => self
                    .lp_value_bit(ev)
                    .map_err(|w| unsupported(offset, w))?,
                None => self.s.m.bool(true),
            }
        } else {
            match plan.exec_entry_val {
                Some(ev) => {
                    if let Some(&bm) = self.x.st.masks.get(&ev) {
                        self.boolean(bm, walk_entry_blk)
                            .map_err(|w| unsupported(offset, w))?
                    } else {
                        self.s.m.bool(true)
                    }
                }
                None => self.s.m.bool(true),
            }
        };

        let mut ray_f = [zero_f32; 7];
        for (ri, slot) in ray_f.iter_mut().enumerate() {
            let bits = match plan.ray_entry_vals[ri] {
                Some(rv) => self.i32_of(rv).map_err(|w| unsupported(offset, w))?,
                None => zero_i32,
            };
            *slot = self.as_float(bits);
        }
        let [tmax, ox, oy, oz, dx, dy, dz] = ray_f;

        // Evaluate pre-walk `init_v` for all live-outs & body-carried VGPRs at `walk_entry_blk`.
        let mut init_live_outs: Vec<V> = Vec::with_capacity(plan.live_outs.len());
        for &(_, _, init_opt, _) in &plan.live_outs {
            let iv = match init_opt {
                Some(v) => self.i32_of(v).map_err(|w| unsupported(offset, w))?,
                None => zero_i32,
            };
            init_live_outs.push(iv);
        }

        let carried_list: Vec<BodyCarriedVgpr> = match &plan.body {
            BodyPlan::None => Vec::new(),
            BodyPlan::MultiBlock { body_carried, .. }
            | BodyPlan::SingleBlock { body_carried, .. } => body_carried.clone(),
        };
        let mut carried_inits: Vec<V> = Vec::with_capacity(carried_list.len());
        let prev_walks = self.rq_plan.as_ref().expect("rq_plan").walks[..wi].to_vec();
        let doms_for_init = compute_doms(self.x.p);
        for bc in &carried_list {
            let iv = match ssa_at_end_of_block(
                self.x.p,
                &doms_for_init,
                &prev_walks,
                plan.ext_pred,
                Reg::V(bc.reg),
            ) {
                Some(v) => self.i32_of(v).map_err(|w| unsupported(offset, w))?,
                None => zero_i32,
            };
            carried_inits.push(iv);
        }

        // Evaluate `tmin` (clamped to `max(tmin, 0.0f)` for D3D12 DXR), dynamic `instance_mask`, and `dyn_ray_flags` at `walk_entry_blk`.
        let c = self.cur;
        let tmin = match plan.tmin {
            TminSpec::Const(bits) => {
                let f = f32::from_bits(bits);
                if f.is_nan() {
                    self.s.m.f32(bits)
                } else if f > 0.0 {
                    self.s.m.f32(bits)
                } else {
                    zero_f32
                }
            }
            TminSpec::Val(tv) => {
                let tbits = self.i32_of(tv).map_err(|w| unsupported(offset, w))?;
                let traw = self.as_float(tbits);
                let t_ord = self.s.m.cmp(c, pred::ORD, traw, traw);
                let t_pos = self.s.m.cmp(c, pred::OGT, traw, zero_f32);
                let clamped = self.s.m.select(c, t_pos, traw, zero_f32);
                self.s.m.select(c, t_ord, clamped, traw)
            }
        };
        let mask_entry_v = match plan.instance_mask {
            MaskSpec::Const(m) => self.s.m.i32(u32::from(m)),
            MaskSpec::DynamicLow8(mv) => {
                let raw = self.i32_of(mv).map_err(|w| unsupported(offset, w))?;
                let ff = self.s.m.i32(0xFF);
                self.s.m.bin(c, Bin::And, raw, ff)
            }
            MaskSpec::DynamicShift24(mv) => {
                let raw = self.i32_of(mv).map_err(|w| unsupported(offset, w))?;
                let k24 = self.s.m.i32(24);
                self.s.m.bin(c, Bin::LShr, raw, k24)
            }
        };
        let dyn_flags_entry_v = match plan.dyn_ray_flags {
            None => zero_i32,
            Some(fv) => {
                let raw = self.i32_of(fv).map_err(|w| unsupported(offset, w))?;
                let ff = self.s.m.i32(0xFF);
                self.s.m.bin(c, Bin::And, raw, ff)
            }
        };

        // `ray_valid = exec_on && (tmin <=_ole tmax) && ord(ox,oy,oz) && ord(dx,dy,dz)`
        let tmax_ok = self.s.m.cmp(c, pred::OLE, tmin, tmax);
        let o_ord1 = self.s.m.cmp(c, pred::ORD, ox, oy);
        let o_ord2 = self.s.m.cmp(c, pred::ORD, oz, dx);
        let d_ord = self.s.m.cmp(c, pred::ORD, dy, dz);
        let ord_a = self.s.m.bin(c, Bin::And, o_ord1, o_ord2);
        let ord_all = self.s.m.bin(c, Bin::And, ord_a, d_ord);
        let valid_t = self.s.m.bin(c, Bin::And, tmax_ok, ord_all);
        let ray_valid = self.s.m.bin(c, Bin::And, exec_on, valid_t);

        let do_trace_blk = self.s.m.new_block();
        let check_commit_blk = self.s.m.new_block();
        let on_hit_blk = self.s.m.new_block();
        let walk_done_blk = self.s.m.new_block();

        self.s
            .m
            .terminate(walk_entry_blk, Term::CondBr(ray_valid, do_trace_blk, walk_done_blk));

        // 2. `do_trace_blk`: call `rayQuery_TraceRayInline` + optional `while (Proceed(rq))` loop!
        self.cur = do_trace_blk;
        self.s.op(
            do_trace_blk,
            "rayQuery_TraceRayInline",
            Attr::NoUnwind,
            voidt,
            179,
            &[
                rq,
                rtas_h,
                dyn_flags_entry_v,
                mask_entry_v,
                ox,
                oy,
                oz,
                tmin,
                dx,
                dy,
                dz,
                tmax,
            ],
        );

        let mut carried_after_loop: Vec<V> = carried_inits.clone();

        match &plan.body {
            BodyPlan::None => {
                let p0 = self
                    .s
                    .op(do_trace_blk, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                let proceed_hdr = self.s.m.new_block();
                let proceed_latch = self.s.m.new_block();
                self.s
                    .m
                    .terminate(do_trace_blk, Term::CondBr(p0, proceed_hdr, check_commit_blk));
                self.s.m.terminate(proceed_hdr, Term::Br(proceed_latch));
                let pn = self
                    .s
                    .op(proceed_latch, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                self.s
                    .m
                    .terminate(proceed_latch, Term::CondBr(pn, proceed_hdr, check_commit_blk));
            }
            BodyPlan::MultiBlock {
                cb,
                cand_entry,
                jb,
                j_start,
                body_order,
                dec_val,
                cond,
                forced_atoms,
                cand_inputs,
                ..
            } => {
                let p0 = self
                    .s
                    .op(do_trace_blk, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                let proceed_hdr = self.s.m.new_block();
                let abort_blk = self.s.m.new_block();
                let proceed_body_blk = self.s.m.new_block();
                let body_latch = self.s.m.new_block();
                self.s
                    .m
                    .terminate(do_trace_blk, Term::CondBr(p0, proceed_hdr, check_commit_blk));

                self.cur = proceed_hdr;
                let iter_phi = self.s.m.phi(proceed_hdr, i32t);
                let mut hdr_phis = Vec::with_capacity(carried_list.len());
                for bc in &carried_list {
                    let phi_v = self.s.m.phi(proceed_hdr, i32t);
                    for &iv in &bc.in_vals {
                        self.vals.insert(iv, Val::I32(phi_v));
                    }
                    hdr_phis.push(phi_v);
                }
                let cap_lim = self.s.m.i32(0xFFFF);
                let over_cap = self.s.m.cmp(proceed_hdr, pred::IUGE, iter_phi, cap_lim);
                self.s.m.terminate(
                    proceed_hdr,
                    Term::CondBr(over_cap, abort_blk, proceed_body_blk),
                );

                self.s
                    .op(abort_blk, "rayQuery_Abort", Attr::NoUnwind, voidt, 181, &[rq]);
                self.s.m.terminate(abort_blk, Term::Br(check_commit_blk));

                self.cur = proceed_body_blk;
                self.populate_candidate_inputs(rq, cand_inputs);

                // Lower `body_order` (`cand_entry .. jb[..j_start]`) with `rq_forced_atoms` active!
                let cand_dxil_blk = self.block[*cand_entry].expect("cand_entry block");
                self.tail[*cb] = Some(self.cur);
                self.s.m.terminate(self.cur, Term::Br(cand_dxil_blk));

                self.rq_active_handle = Some(rq);
                self.rq_forced_atoms = forced_atoms.clone();
                let saved_lp = self.lane_pair.take();
                let body_data_phis_start = self.data_phis.len();
                let body_pending_masks_start = self.pending_masks.len();

                for &sb in body_order {
                    self.cur = self.block[sb].expect("body block");
                    self.cur_ir = sb;
                    for (pi, phi) in self.x.p.blocks[sb].phis.iter().enumerate() {
                        let val = match phi.reg {
                            Reg::S(c_reg) if c_reg == EXEC || c_reg == EXEC + 1 => {
                                Val::Missing("a lane mask")
                            }
                            _ if self.bad.contains_key(&phi.value) => {
                                Val::Missing(self.bad[&phi.value])
                            }
                            Reg::Scc => {
                                let v = self.s.m.phi(self.cur, i1t);
                                self.data_phis.push((v, sb, pi));
                                Val::Bit(v)
                            }
                            _ => {
                                let v = self.s.m.phi(self.cur, i32t);
                                self.data_phis.push((v, sb, pi));
                                Val::I32(v)
                            }
                        };
                        self.vals.insert(phi.value, val);
                    }
                    let end_ii = if sb == *jb {
                        *j_start
                    } else {
                        self.x.p.blocks[sb].insts.len()
                    };
                    let mut ii = 0;
                    while ii < end_ii {
                        self.inst(sb, ii)?;
                        if let Some(sec_end) = self
                            .sections
                            .get(&sb)
                            .and_then(|s| s.get(&ii))
                            .map(|s| s.end)
                            && sec_end <= end_ii
                        {
                            for j in ii + 1..sec_end {
                                self.section_inst(sb, j, ii);
                            }
                            ii = sec_end;
                            continue;
                        }
                        ii += 1;
                    }
                    if sb != *jb {
                        self.mask_ok = self.mask_data == MaskData::Console;
                        self.tail[sb] = Some(self.cur);
                        self.exit(sb)?;
                    } else {
                        self.tail[sb] = Some(self.cur);
                    }
                }

                if saved_lp.is_some() {
                    let body_masks: Vec<_> = self.pending_masks.drain(body_pending_masks_start..).collect();
                    let body_phis: Vec<_> = self.data_phis.drain(body_data_phis_start..).collect();
                    let saved_all_masks = std::mem::replace(&mut self.pending_masks, body_masks);
                    let saved_all_phis = std::mem::replace(&mut self.data_phis, body_phis);
                    self.fill_phis()?;
                    self.pending_masks = saved_all_masks;
                    self.data_phis = saved_all_phis;
                    self.mask_phis.clear();
                    self.bools.clear();
                }
                self.lane_pair = saved_lp;
                self.rq_forced_atoms.clear();
                self.rq_active_handle = None;

                // At end of `jb[..j_start]`: emit commit test & close `hdr_phis`!
                let dec_v = self.i32_of(*dec_val).map_err(|w| unsupported(offset, w))?;
                let mut back_vals = Vec::with_capacity(carried_list.len());
                for (bi, bc) in carried_list.iter().enumerate() {
                    let bv = match bc.end_val {
                        Some(ev) => self.i32_of(ev).map_err(|w| unsupported(offset, w))?,
                        None => hdr_phis[bi],
                    };
                    back_vals.push(bv);
                }

                let do_commit = match *cond {
                    CommitCond::Eq(k) => {
                        let kv = self.s.m.i32(k);
                        self.s.m.cmp(self.cur, pred::EQ, dec_v, kv)
                    }
                    CommitCond::Ne(k) => {
                        let kv = self.s.m.i32(k);
                        self.s.m.cmp(self.cur, pred::NE, dec_v, kv)
                    }
                };
                let commit_blk = self.s.m.new_block();
                self.s
                    .m
                    .terminate(self.cur, Term::CondBr(do_commit, commit_blk, body_latch));
                self.s.op(
                    commit_blk,
                    "rayQuery_CommitNonOpaqueTriangleHit",
                    Attr::NoUnwind,
                    voidt,
                    182,
                    &[rq],
                );
                self.s.m.terminate(commit_blk, Term::Br(body_latch));

                // `body_latch`: call `Proceed(rq)` again and loop back to `proceed_hdr` or exit to `check_commit_blk`.
                let one_iter = self.s.m.i32(1);
                let next_iter = self.s.m.bin(body_latch, Bin::Add, iter_phi, one_iter);
                let pn = self
                    .s
                    .op(body_latch, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                self.s
                    .m
                    .terminate(body_latch, Term::CondBr(pn, proceed_hdr, check_commit_blk));

                self.s.m.set_phi(
                    iter_phi,
                    vec![(zero_i32, do_trace_blk), (next_iter, body_latch)],
                );
                for (bi, phi_v) in hdr_phis.iter().copied().enumerate() {
                    self.s.m.set_phi(
                        phi_v,
                        vec![(carried_inits[bi], do_trace_blk), (back_vals[bi], body_latch)],
                    );
                    let after_phi = self.s.m.phi(check_commit_blk, i32t);
                    self.s.m.set_phi(
                        after_phi,
                        vec![
                            (carried_inits[bi], do_trace_blk),
                            (phi_v, abort_blk),
                            (back_vals[bi], body_latch),
                        ],
                    );
                    carried_after_loop[bi] = after_phi;
                }
            }
            BodyPlan::SingleBlock {
                cb,
                c_ii,
                j_ii,
                dec_val,
                cond,
                forced_atoms,
                cand_inputs,
                ..
            } => {
                let p0 = self
                    .s
                    .op(do_trace_blk, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                let proceed_hdr = self.s.m.new_block();
                let abort_blk = self.s.m.new_block();
                let proceed_body_blk = self.s.m.new_block();
                let body_latch = self.s.m.new_block();
                self.s
                    .m
                    .terminate(do_trace_blk, Term::CondBr(p0, proceed_hdr, check_commit_blk));

                self.cur = proceed_hdr;
                let iter_phi = self.s.m.phi(proceed_hdr, i32t);
                let mut hdr_phis = Vec::with_capacity(carried_list.len());
                for bc in &carried_list {
                    let phi_v = self.s.m.phi(proceed_hdr, i32t);
                    for &iv in &bc.in_vals {
                        self.vals.insert(iv, Val::I32(phi_v));
                    }
                    hdr_phis.push(phi_v);
                }
                let cap_lim = self.s.m.i32(0xFFFF);
                let over_cap = self.s.m.cmp(proceed_hdr, pred::IUGE, iter_phi, cap_lim);
                self.s.m.terminate(
                    proceed_hdr,
                    Term::CondBr(over_cap, abort_blk, proceed_body_blk),
                );

                self.s
                    .op(abort_blk, "rayQuery_Abort", Attr::NoUnwind, voidt, 181, &[rq]);
                self.s.m.terminate(abort_blk, Term::Br(check_commit_blk));

                self.cur = proceed_body_blk;
                self.cur_ir = *cb;
                self.populate_candidate_inputs(rq, cand_inputs);

                self.rq_active_handle = Some(rq);
                self.rq_forced_atoms = forced_atoms.clone();
                let saved_lp = self.lane_pair.take();
                for sii in *c_ii..*j_ii {
                    self.inst(*cb, sii)?;
                }
                self.lane_pair = saved_lp;
                self.rq_forced_atoms.clear();
                self.rq_active_handle = None;

                let dec_v = self.i32_of(*dec_val).map_err(|w| unsupported(offset, w))?;
                let mut back_vals = Vec::with_capacity(carried_list.len());
                for (bi, bc) in carried_list.iter().enumerate() {
                    let bv = match bc.end_val {
                        Some(ev) => self.i32_of(ev).map_err(|w| unsupported(offset, w))?,
                        None => hdr_phis[bi],
                    };
                    back_vals.push(bv);
                }

                let do_commit = match *cond {
                    CommitCond::Eq(k) => {
                        let kv = self.s.m.i32(k);
                        self.s.m.cmp(self.cur, pred::EQ, dec_v, kv)
                    }
                    CommitCond::Ne(k) => {
                        let kv = self.s.m.i32(k);
                        self.s.m.cmp(self.cur, pred::NE, dec_v, kv)
                    }
                };
                let commit_blk = self.s.m.new_block();
                self.s
                    .m
                    .terminate(self.cur, Term::CondBr(do_commit, commit_blk, body_latch));
                self.s.op(
                    commit_blk,
                    "rayQuery_CommitNonOpaqueTriangleHit",
                    Attr::NoUnwind,
                    voidt,
                    182,
                    &[rq],
                );
                self.s.m.terminate(commit_blk, Term::Br(body_latch));

                let one_iter = self.s.m.i32(1);
                let next_iter = self.s.m.bin(body_latch, Bin::Add, iter_phi, one_iter);
                let pn = self
                    .s
                    .op(body_latch, "rayQuery_Proceed.i1", Attr::NoUnwind, i1t, 180, &[rq]);
                self.s
                    .m
                    .terminate(body_latch, Term::CondBr(pn, proceed_hdr, check_commit_blk));

                self.s.m.set_phi(
                    iter_phi,
                    vec![(zero_i32, do_trace_blk), (next_iter, body_latch)],
                );
                for (bi, phi_v) in hdr_phis.iter().copied().enumerate() {
                    self.s.m.set_phi(
                        phi_v,
                        vec![(carried_inits[bi], do_trace_blk), (back_vals[bi], body_latch)],
                    );
                    let after_phi = self.s.m.phi(check_commit_blk, i32t);
                    self.s.m.set_phi(
                        after_phi,
                        vec![
                            (carried_inits[bi], do_trace_blk),
                            (phi_v, abort_blk),
                            (back_vals[bi], body_latch),
                        ],
                    );
                    carried_after_loop[bi] = after_phi;
                }
            }
        }

        // 3. `check_commit_blk`: test `CommittedStatus(rq) == 1` (`COMMITTED_TRIANGLE_HIT`)
        self.cur = check_commit_blk;
        let status = self.s.op(
            check_commit_blk,
            "rayQuery_StateScalar.i32",
            Attr::ReadOnly,
            i32t,
            184,
            &[rq],
        );
        let one_i32 = self.s.m.i32(1);
        let is_hit = self.s.m.cmp(check_commit_blk, pred::EQ, status, one_i32);
        self.s
            .m
            .terminate(check_commit_blk, Term::CondBr(is_hit, on_hit_blk, walk_done_blk));

        // 4. `on_hit_blk`: read `Committed*` intrinsics ONLY when `CommittedStatus(rq) == 1`!
        self.cur = on_hit_blk;
        let comm_t_f = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 200, &[rq]);
        let comm_t = self.as_int(comm_t_f);
        let c0 = self.s.m.i8(0);
        let c1 = self.s.m.i8(1);
        let comm_bi_f = self.s.op(
            on_hit_blk,
            "rayQuery_StateVector.f32",
            Attr::ReadOnly,
            f32t,
            194,
            &[rq, c0],
        );
        let comm_bi = self.as_int(comm_bi_f);
        let comm_bj_f = self.s.op(
            on_hit_blk,
            "rayQuery_StateVector.f32",
            Attr::ReadOnly,
            f32t,
            194,
            &[rq, c1],
        );
        let comm_bj = self.as_int(comm_bj_f);
        let comm_ff_b = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1t, 192, &[rq]);
        let (k_fe, k_ff) = (self.s.m.i32(0xFE), self.s.m.i32(0xFF));
        let comm_hk = self.s.m.select(on_hit_blk, comm_ff_b, k_fe, k_ff);

        let comm_inst_id = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 208, &[rq]);
        let comm_contrib = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 215, &[rq]);
        let comm_inst_idx = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 207, &[rq]);
        let comm_geom_raw = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 209, &[rq]);
        let k8 = self.s.m.i32(8);
        let comm_geom_shl8 = self.s.m.bin(on_hit_blk, Bin::Shl, comm_geom_raw, k8);
        let comm_prim = self
            .s
            .op(on_hit_blk, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 210, &[rq]);
        let mut hit_fields = [zero_i32; RQ_COMM_MAX_SLOTS];
        hit_fields[0] = comm_inst_id;
        hit_fields[1] = comm_contrib;
        hit_fields[2] = comm_inst_idx;
        hit_fields[3] = comm_geom_shl8;
        hit_fields[4] = comm_prim;

        let base_hit_tag = self.s.m.i32((wi as u32 + 1) << 4);
        let no_pos_hit_tag = self.s.m.i32(((wi as u32 + 1) << 4) | 4);
        let tri_hit_tag = if plan.reads_vbuffer_pos {
            for row in 0..3u32 {
                let row_v = self.s.m.i32(row);
                for col in 0..4u8 {
                    let col_v = self.s.m.i8(col);
                    let mf = self.s.op(
                        self.cur,
                        "rayQuery_StateMatrix.f32",
                        Attr::ReadOnly,
                        f32t,
                        188,
                        &[rq, row_v, col_v],
                    );
                    hit_fields[5 + (row as usize) * 4 + (col as usize)] = self.as_int(mf);
                }
            }
            let (has_pos, tri_v_bits) = self.emit_r04_tri_vertices(
                match plan.tlas { Tlas::Root(k) => k, Tlas::Heap(_) => unreachable!() },
                comm_inst_idx,
                comm_geom_raw,
                comm_prim,
            );
            hit_fields[17..26].copy_from_slice(&tri_v_bits);
            self.s
                .m
                .select(self.cur, has_pos, base_hit_tag, no_pos_hit_tag)
        } else {
            base_hit_tag
        };
        let final_on_hit_blk = self.cur;
        self.s.m.terminate(final_on_hit_blk, Term::Br(walk_done_blk));

        // 5. `walk_done_blk`: join live-outs & `rq_comm_cur[wi][0..comm_slots]`, then branch to `plan.exit`!
        let comm_slots = self.rq_plan.as_ref().expect("rq_plan").comm_slots();
        self.cur = walk_done_blk;
        self.cur_ir = plan.latch_exit_pred;

        for slot in 0..comm_slots {
            let p_comm = self.s.m.phi(walk_done_blk, i32t);
            self.s.m.set_phi(
                p_comm,
                vec![
                    (zero_i32, walk_entry_blk),
                    (zero_i32, check_commit_blk),
                    (hit_fields[slot], final_on_hit_blk),
                ],
            );
            self.rq_comm_cur[wi][slot] = p_comm;
        }

        for (li, &(vr, out_v, _, meaning)) in plan.live_outs.iter().enumerate() {
            let init_vr = init_live_outs[li];
            let final_v = match meaning {
                OutMeaning::KeepInit => init_vr,
                OutMeaning::BodyCarried(bc_idx) => {
                    let bc_after = carried_after_loop[bc_idx];
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (init_vr, walk_entry_blk),
                            (bc_after, check_commit_blk),
                            (bc_after, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::CommittedT => {
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (init_vr, walk_entry_blk),
                            (init_vr, check_commit_blk),
                            (comm_t, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::BaryI => {
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (init_vr, walk_entry_blk),
                            (init_vr, check_commit_blk),
                            (comm_bi, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::BaryJ => {
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (init_vr, walk_entry_blk),
                            (init_vr, check_commit_blk),
                            (comm_bj, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::HitKind => {
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (init_vr, walk_entry_blk),
                            (init_vr, check_commit_blk),
                            (comm_hk, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::Hit => {
                    let entry_miss = self.s.m.select(walk_entry_blk, exec_on, zero_i32, init_vr);
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (entry_miss, walk_entry_blk),
                            (zero_i32, check_commit_blk),
                            (tri_hit_tag, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::Instance => {
                    let entry_miss = self.s.m.select(walk_entry_blk, exec_on, zero_i32, init_vr);
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (entry_miss, walk_entry_blk),
                            (zero_i32, check_commit_blk),
                            (base_hit_tag, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
                OutMeaning::Zero => {
                    let entry_z = self.s.m.select(walk_entry_blk, exec_on, zero_i32, init_vr);
                    let p_out = self.s.m.phi(walk_done_blk, i32t);
                    self.s.m.set_phi(
                        p_out,
                        vec![
                            (entry_z, walk_entry_blk),
                            (zero_i32, check_commit_blk),
                            (zero_i32, final_on_hit_blk),
                        ],
                    );
                    p_out
                }
            };
            self.vals.insert(out_v, Val::I32(final_v));
            self.walk_exit_overrides
                .insert((plan.exit, plan.latch_exit_pred, Reg::V(vr)), final_v);
        }

        // Record outgoing `rq_comm_out` for `plan.latch_exit_pred`
        self.rq_comm_out[plan.latch_exit_pred] = Some(self.rq_comm_cur.clone());
        self.block[plan.latch_exit_pred] = Some(walk_done_blk);
        self.tail[plan.latch_exit_pred] = Some(walk_done_blk);
        if let Some(next_blk) = self.rq_exit_override {
            self.s.m.terminate(walk_done_blk, Term::Br(next_blk));
            return Ok(());
        }
        // Critical-edge split if `plan.exit` has >= 2 reachable preds, matching `Lower::exit`!
        let to_blk = self.edge(plan.latch_exit_pred, plan.exit);
        let from_for_counter = if Some(to_blk) == self.block[plan.exit] {
            walk_done_blk
        } else {
            to_blk
        };
        self.enter_loop(plan.latch_exit_pred, plan.exit, from_for_counter);
        self.s.m.terminate(walk_done_blk, Term::Br(to_blk));
        Ok(())
    }

    fn populate_candidate_inputs(&mut self, rq: V, cand_inputs: &[(Value, CandMeaning)]) {
        if cand_inputs.iter().any(|&(_, cm)| cm == CandMeaning::PreviousHitKind) {
            let entry = self.cur;
            let hit = self.s.m.new_block();
            let join = self.s.m.new_block();
            let status = self.s.op(entry, "rayQuery_StateScalar.i32", Attr::ReadOnly, self.s.t.i32, 184, &[rq]);
            let one = self.s.m.i32(1);
            let tri = self.s.m.cmp(entry, pred::EQ, status, one);
            self.s.m.terminate(entry, Term::CondBr(tri, hit, join));
            let front = self.s.op(hit, "rayQuery_StateScalar.i1", Attr::ReadOnly, self.s.t.i1, 192, &[rq]);
            let (fe, ff, miss) = (self.s.m.i32(0xfe), self.s.m.i32(0xff), self.s.m.i32(0));
            let kind = self.s.m.select(hit, front, fe, ff);
            self.s.m.terminate(hit, Term::Br(join));
            let result = self.s.m.phi(join, self.s.t.i32);
            self.s.m.set_phi(result, vec![(miss, entry), (kind, hit)]);
            for &(v, cm) in cand_inputs {
                if cm == CandMeaning::PreviousHitKind { self.vals.insert(v, Val::I32(result)); }
            }
            self.cur = join;
        }
        let c = self.cur;
        let (f32t, i1t) = (self.s.t.f32, self.s.t.i1);
        for &(val, cm) in cand_inputs {
            let x = match cm {
                CandMeaning::PreviousHitKind => continue,
                CandMeaning::CandT => {
                    let tf = self
                        .s
                        .op(c, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 199, &[rq]);
                    self.as_int(tf)
                }
                CandMeaning::BaryI => {
                    let k0 = self.s.m.i8(0);
                    let bf = self.s.op(
                        c,
                        "rayQuery_StateVector.f32",
                        Attr::ReadOnly,
                        f32t,
                        193,
                        &[rq, k0],
                    );
                    self.as_int(bf)
                }
                CandMeaning::BaryJ => {
                    let k1 = self.s.m.i8(1);
                    let bf = self.s.op(
                        c,
                        "rayQuery_StateVector.f32",
                        Attr::ReadOnly,
                        f32t,
                        193,
                        &[rq, k1],
                    );
                    self.as_int(bf)
                }
                CandMeaning::HitKind => {
                    let ff = self
                        .s
                        .op(c, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1t, 191, &[rq]);
                    let (fe, kff) = (self.s.m.i32(0xFE), self.s.m.i32(0xFF));
                    self.s.m.select(c, ff, fe, kff)
                }
                CandMeaning::RcpDenSign => {
                    let ff = self
                        .s
                        .op(c, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1t, 191, &[rq]);
                    let (pos1, neg1) = (
                        self.s.m.i32(1.0f32.to_bits()),
                        self.s.m.i32((-1.0f32).to_bits()),
                    );
                    self.s.m.select(c, ff, pos1, neg1)
                }
                CandMeaning::Zero => self.s.m.i32(0),
                CandMeaning::One => self.s.m.i32(1),
            };
            self.vals.insert(val, Val::I32(x));
        }
    }

    /// Loads `R-04` hit-triangle BLAS-space `float3` vertices `(v0, v1, v2)` from native
    /// `SLOT_RTAS_INST_META + binding` (`t208..t223`) and `SLOT_RTAS_POS_POOL` (`t243`),
    /// reading live VB/IB/`Transform3x4` buffers via permanent raw SRV slots (`heap_handle_clamped(..., false)`).
    /// Returns `(has_valid_nondegenerate_pos: i1, [v0.x..v2.z as i32 bits])` and updates `self.cur`.
    fn emit_r04_tri_vertices(
        &mut self,
        tlas_view_idx: usize,
        inst_idx: V,
        geom_idx: V,
        prim_idx: V,
    ) -> (V, [V; 9]) {
        let pos_pool_h = self.rq_pos_pool_handle.expect("rq_pos_pool_handle");
        let inst_meta_h = self.rq_inst_meta_handles[tlas_view_idx].expect("rq_inst_meta_handle");
        let (i32t, f32t, i1t, res_t) = (self.s.t.i32, self.s.t.f32, self.s.t.i1, self.s.t.res_ret);
        let iu = self.s.m.undef(i32t);
        let align4 = self.s.m.i32(4);
        let (m1, m2, m3, m4) = (
            self.s.m.i8(1),
            self.s.m.i8(3),
            self.s.m.i8(7),
            self.s.m.i8(15),
        );
        let zero_i = self.s.m.i32(0);
        let zero_f = self.s.m.f32(0);
        let false_b = self.s.m.bool(false);

        let entry_blk = self.cur;
        let chk_geom_blk = self.s.m.new_block();
        let load_gdesc_blk = self.s.m.new_block();
        let load_idx_blk = self.s.m.new_block();
        let ib_fetch_blk = self.s.m.new_block();
        let chk_vtx_blk = self.s.m.new_block();
        let load_vtx_blk = self.s.m.new_block();
        let xf_blk = self.s.m.new_block();
        let post_xf_blk = self.s.m.new_block();
        let done_blk = self.s.m.new_block();

        // 1. `entry_blk`: `meta_off = inst_meta[inst_idx]`
        self.cur = entry_blk;
        let k2 = self.s.m.i32(2);
        let im_off = self.s.m.bin(entry_blk, Bin::Shl, inst_idx, k2);
        let im_res = self.s.op(
            entry_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[inst_meta_h, im_off, iu, m1, align4],
        );
        let im_f0 = self.s.m.extract(entry_blk, im_res, 0);
        let meta_off = self.as_int(im_f0);
        let all_ones = self.s.m.i32(u32::MAX);
        let meta_ok = self.s.m.cmp(entry_blk, pred::NE, meta_off, all_ones);
        self.s
            .m
            .terminate(entry_blk, Term::CondBr(meta_ok, chk_geom_blk, done_blk));

        // 2. `chk_geom_blk`: `geom_cnt = pos_pool[meta_off]`
        self.cur = chk_geom_blk;
        let gc_res = self.s.op(
            chk_geom_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[pos_pool_h, meta_off, iu, m1, align4],
        );
        let gc_f0 = self.s.m.extract(chk_geom_blk, gc_res, 0);
        let geom_cnt = self.as_int(gc_f0);
        let geom_ok = self.s.m.cmp(chk_geom_blk, pred::IULT, geom_idx, geom_cnt);
        self.s.m.terminate(
            chk_geom_blk,
            Term::CondBr(geom_ok, load_gdesc_blk, done_blk),
        );

        // 3. `load_gdesc_blk`: 48-byte `BlasGeomMeta` at `meta_off + 16 + 48 * geom_idx`
        self.cur = load_gdesc_blk;
        let k48 = self.s.m.i32(48);
        let k16 = self.s.m.i32(16);
        let k32 = self.s.m.i32(32);
        let g_mul = self.s.m.bin(load_gdesc_blk, Bin::Mul, geom_idx, k48);
        let g_hdr = self.s.m.bin(load_gdesc_blk, Bin::Add, meta_off, k16);
        let g_off0 = self.s.m.bin(load_gdesc_blk, Bin::Add, g_hdr, g_mul);
        let g_off1 = self.s.m.bin(load_gdesc_blk, Bin::Add, g_off0, k16);
        let g_off2 = self.s.m.bin(load_gdesc_blk, Bin::Add, g_off0, k32);
        let gd0 = self.s.op(
            load_gdesc_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[pos_pool_h, g_off0, iu, m4, align4],
        );
        let gd1 = self.s.op(
            load_gdesc_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[pos_pool_h, g_off1, iu, m4, align4],
        );
        let gd2 = self.s.op(
            load_gdesc_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[pos_pool_h, g_off2, iu, m2, align4],
        );
        let gd0_0 = self.s.m.extract(load_gdesc_blk, gd0, 0);
        let gd0_1 = self.s.m.extract(load_gdesc_blk, gd0, 1);
        let gd0_2 = self.s.m.extract(load_gdesc_blk, gd0, 2);
        let gd0_3 = self.s.m.extract(load_gdesc_blk, gd0, 3);
        let gd1_0 = self.s.m.extract(load_gdesc_blk, gd1, 0);
        let gd1_1 = self.s.m.extract(load_gdesc_blk, gd1, 1);
        let gd1_2 = self.s.m.extract(load_gdesc_blk, gd1, 2);
        let gd1_3 = self.s.m.extract(load_gdesc_blk, gd1, 3);
        let gd2_0 = self.s.m.extract(load_gdesc_blk, gd2, 0);
        let gd2_1 = self.s.m.extract(load_gdesc_blk, gd2, 1);
        let vb_slot = self.as_int(gd0_0);
        let vb_off = self.as_int(gd0_1);
        let vb_stride_fmt = self.as_int(gd0_2);
        let vtx_cnt = self.as_int(gd0_3);
        let ib_slot = self.as_int(gd1_0);
        let ib_off = self.as_int(gd1_1);
        let ifmt = self.as_int(gd1_2);
        let tri_cnt = self.as_int(gd1_3);
        let xf_slot = self.as_int(gd2_0);
        let xf_off = self.as_int(gd2_1);

        let has_vb = self.s.m.cmp(load_gdesc_blk, pred::NE, vb_slot, zero_i);
        let in_tri = self.s.m.cmp(load_gdesc_blk, pred::IULT, prim_idx, tri_cnt);
        let prim_ok = self.s.m.bin(load_gdesc_blk, Bin::And, has_vb, in_tri);
        self.s.m.terminate(
            load_gdesc_blk,
            Term::CondBr(prim_ok, load_idx_blk, done_blk),
        );

        // 4. `load_idx_blk` -> optional `ib_fetch_blk` -> `chk_vtx_blk`
        let k1 = self.s.m.i32(1);
        let k3 = self.s.m.i32(3);
        let seq_i0 = self.s.m.bin(load_idx_blk, Bin::Mul, prim_idx, k3);
        let seq_i1 = self.s.m.bin(load_idx_blk, Bin::Add, seq_i0, k1);
        let seq_i2 = self.s.m.bin(load_idx_blk, Bin::Add, seq_i0, k2);
        let is_indexed = self.s.m.cmp(load_idx_blk, pred::NE, ifmt, zero_i);
        let has_ib = self.s.m.cmp(load_idx_blk, pred::NE, ib_slot, zero_i);
        let use_ib = self.s.m.bin(load_idx_blk, Bin::And, is_indexed, has_ib);
        self.s
            .m
            .terminate(load_idx_blk, Term::CondBr(use_ib, ib_fetch_blk, chk_vtx_blk));

        let ib_h = self
            .s
            .heap_handle_clamped(ib_fetch_blk, ib_slot, false, true, (11, 0), false);
        let k57 = self.s.m.i32(57);
        let is_r16 = self.s.m.cmp(ib_fetch_blk, pred::EQ, ifmt, k57);
        let k6 = self.s.m.i32(6);
        let k12 = self.s.m.i32(12);
        let step_b = self.s.m.select(ib_fetch_blk, is_r16, k6, k12);
        let tri_b = self.s.m.bin(ib_fetch_blk, Bin::Mul, prim_idx, step_b);
        let raw_ib_at = self.s.m.bin(ib_fetch_blk, Bin::Add, ib_off, tri_b);
        let mask_align4 = self.s.m.i32(!3u32);
        let aligned_ib_at = self.s.m.bin(ib_fetch_blk, Bin::And, raw_ib_at, mask_align4);
        let ib_ld = self.s.op(
            ib_fetch_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[ib_h, aligned_ib_at, iu, m3, align4],
        );
        self.cur = ib_fetch_blk;
        let ib_f0 = self.s.m.extract(ib_fetch_blk, ib_ld, 0);
        let ib_f1 = self.s.m.extract(ib_fetch_blk, ib_ld, 1);
        let ib_f2 = self.s.m.extract(ib_fetch_blk, ib_ld, 2);
        let id0 = self.as_int(ib_f0);
        let id1 = self.as_int(ib_f1);
        let id2 = self.as_int(ib_f2);
        let m_ffff = self.s.m.i32(0xFFFF);
        let odd_half = self.s.m.bin(ib_fetch_blk, Bin::And, raw_ib_at, k2);
        let is_odd = self.s.m.cmp(ib_fetch_blk, pred::NE, odd_half, zero_i);
        let id0_lo = self.s.m.bin(ib_fetch_blk, Bin::And, id0, m_ffff);
        let id0_hi = self.s.m.bin(ib_fetch_blk, Bin::LShr, id0, k16);
        let id1_lo = self.s.m.bin(ib_fetch_blk, Bin::And, id1, m_ffff);
        let id1_hi = self.s.m.bin(ib_fetch_blk, Bin::LShr, id1, k16);
        let r16_0 = self.s.m.select(ib_fetch_blk, is_odd, id0_hi, id0_lo);
        let r16_1 = self.s.m.select(ib_fetch_blk, is_odd, id1_lo, id0_hi);
        let r16_2 = self.s.m.select(ib_fetch_blk, is_odd, id1_hi, id1_lo);
        let f_i0 = self.s.m.select(ib_fetch_blk, is_r16, r16_0, id0);
        let f_i1 = self.s.m.select(ib_fetch_blk, is_r16, r16_1, id1);
        let f_i2 = self.s.m.select(ib_fetch_blk, is_r16, r16_2, id2);
        self.s.m.terminate(ib_fetch_blk, Term::Br(chk_vtx_blk));

        let i0 = self.s.m.phi(chk_vtx_blk, i32t);
        let i1 = self.s.m.phi(chk_vtx_blk, i32t);
        let i2 = self.s.m.phi(chk_vtx_blk, i32t);
        self.s
            .m
            .set_phi(i0, vec![(seq_i0, load_idx_blk), (f_i0, ib_fetch_blk)]);
        self.s
            .m
            .set_phi(i1, vec![(seq_i1, load_idx_blk), (f_i1, ib_fetch_blk)]);
        self.s
            .m
            .set_phi(i2, vec![(seq_i2, load_idx_blk), (f_i2, ib_fetch_blk)]);
        let v0_ok = self.s.m.cmp(chk_vtx_blk, pred::IULT, i0, vtx_cnt);
        let v1_ok = self.s.m.cmp(chk_vtx_blk, pred::IULT, i1, vtx_cnt);
        let v2_ok = self.s.m.cmp(chk_vtx_blk, pred::IULT, i2, vtx_cnt);
        let v01_ok = self.s.m.bin(chk_vtx_blk, Bin::And, v0_ok, v1_ok);
        let v_all_ok = self.s.m.bin(chk_vtx_blk, Bin::And, v01_ok, v2_ok);
        self.s
            .m
            .terminate(chk_vtx_blk, Term::CondBr(v_all_ok, load_vtx_blk, done_blk));

        // 5. `load_vtx_blk`: decode 3 vertices from `vb_h` (`R32G32B32_FLOAT` + 16-bit formats)
        self.cur = load_vtx_blk;
        let vb_h = self
            .s
            .heap_handle_clamped(load_vtx_blk, vb_slot, false, true, (11, 0), false);
        let m_24 = self.s.m.i32(0x00FF_FFFF);
        let k24 = self.s.m.i32(24);
        let stride = self.s.m.bin(load_vtx_blk, Bin::And, vb_stride_fmt, m_24);
        let vfmt = self.s.m.bin(load_vtx_blk, Bin::LShr, vb_stride_fmt, k24);
        let (f10, f11, f13, f34, f35, f37) = (
            self.s.m.i32(10),
            self.s.m.i32(11),
            self.s.m.i32(13),
            self.s.m.i32(34),
            self.s.m.i32(35),
            self.s.m.i32(37),
        );
        let is_f16_3 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f10);
        let is_f16_2 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f34);
        let is_f16 = self.s.m.bin(load_vtx_blk, Bin::Or, is_f16_3, is_f16_2);
        let is_un16_3 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f11);
        let is_un16_2 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f35);
        let is_un16 = self.s.m.bin(load_vtx_blk, Bin::Or, is_un16_3, is_un16_2);
        let is_sn16_3 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f13);
        let is_sn16_2 = self.s.m.cmp(load_vtx_blk, pred::EQ, vfmt, f37);
        let is_sn16 = self.s.m.bin(load_vtx_blk, Bin::Or, is_sn16_3, is_sn16_2);
        let is_2d_a = self.s.m.bin(load_vtx_blk, Bin::Or, is_f16_2, is_un16_2);
        let is_2d = self.s.m.bin(load_vtx_blk, Bin::Or, is_2d_a, is_sn16_2);

        let inv_65535 = self.s.m.f32((1.0f32 / 65535.0f32).to_bits());
        let inv_32767 = self.s.m.f32((1.0f32 / 32767.0f32).to_bits());
        let neg_one_f = self.s.m.f32((-1.0f32).to_bits());

        let mut raw_v = [[zero_f; 3]; 3];
        for (vi, idx_v) in [i0, i1, i2].into_iter().enumerate() {
            let v_rel = self.s.m.bin(load_vtx_blk, Bin::Mul, idx_v, stride);
            let v_at = self.s.m.bin(load_vtx_blk, Bin::Add, vb_off, v_rel);
            let v_al = self.s.m.bin(load_vtx_blk, Bin::And, v_at, mask_align4);
            let v_ld = self.s.op(
                load_vtx_blk,
                "rawBufferLoad.f32",
                Attr::ReadOnly,
                res_t,
                139,
                &[vb_h, v_al, iu, m3, align4],
            );
            let vf0 = self.s.m.extract(load_vtx_blk, v_ld, 0);
            let vf1 = self.s.m.extract(load_vtx_blk, v_ld, 1);
            let vf2 = self.s.m.extract(load_vtx_blk, v_ld, 2);
            let vd0 = self.as_int(vf0);
            let vd1 = self.as_int(vf1);
            let vd2 = self.as_int(vf2);
            let v_odd_b = self.s.m.bin(load_vtx_blk, Bin::And, v_at, k2);
            let v_odd = self.s.m.cmp(load_vtx_blk, pred::NE, v_odd_b, zero_i);
            let vd0_hi = self.s.m.bin(load_vtx_blk, Bin::LShr, vd0, k16);
            let vd1_sh = self.s.m.bin(load_vtx_blk, Bin::Shl, vd1, k16);
            let vd1_hi = self.s.m.bin(load_vtx_blk, Bin::LShr, vd1, k16);
            let vd2_sh = self.s.m.bin(load_vtx_blk, Bin::Shl, vd2, k16);
            let w0_odd = self.s.m.bin(load_vtx_blk, Bin::Or, vd0_hi, vd1_sh);
            let w1_odd = self.s.m.bin(load_vtx_blk, Bin::Or, vd1_hi, vd2_sh);
            let w0 = self.s.m.select(load_vtx_blk, v_odd, w0_odd, vd0);
            let w1 = self.s.m.select(load_vtx_blk, v_odd, w1_odd, vd1);
            let hs = [
                self.s.m.bin(load_vtx_blk, Bin::And, w0, m_ffff),
                self.s.m.bin(load_vtx_blk, Bin::LShr, w0, k16),
                self.s.m.bin(load_vtx_blk, Bin::And, w1, m_ffff),
            ];
            let f32s = [vf0, vf1, vf2];
            for comp in 0..3 {
                let h = hs[comp];
                let as_f16 = self
                    .s
                    .op(load_vtx_blk, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[h]);
                let uf = self.s.m.cast(load_vtx_blk, Cast::UiToFp, h, f32t);
                let as_un16 = self.s.m.bin(load_vtx_blk, Bin::Mul, uf, inv_65535);
                let sh_up = self.s.m.bin(load_vtx_blk, Bin::Shl, h, k16);
                let sext = self.s.m.bin(load_vtx_blk, Bin::AShr, sh_up, k16);
                let sf = self.s.m.cast(load_vtx_blk, Cast::SiToFp, sext, f32t);
                let sn_raw = self.s.m.bin(load_vtx_blk, Bin::Mul, sf, inv_32767);
                let as_sn16 = self.s.op(
                    load_vtx_blk,
                    "binary.f32",
                    Attr::ReadNone,
                    f32t,
                    35,
                    &[sn_raw, neg_one_f],
                );
                let mut c_val = f32s[comp];
                c_val = self.s.m.select(load_vtx_blk, is_f16, as_f16, c_val);
                c_val = self.s.m.select(load_vtx_blk, is_un16, as_un16, c_val);
                c_val = self.s.m.select(load_vtx_blk, is_sn16, as_sn16, c_val);
                if comp == 2 {
                    c_val = self.s.m.select(load_vtx_blk, is_2d, zero_f, c_val);
                }
                raw_v[vi][comp] = c_val;
            }
        }

        let has_xf = self.s.m.cmp(load_vtx_blk, pred::NE, xf_slot, zero_i);
        self.s
            .m
            .terminate(load_vtx_blk, Term::CondBr(has_xf, xf_blk, post_xf_blk));

        // 6. Optional `xf_blk`: apply geometry `Transform3x4`
        let xf_h = self
            .s
            .heap_handle_clamped(xf_blk, xf_slot, false, true, (11, 0), false);
        let xf_off1 = self.s.m.bin(xf_blk, Bin::Add, xf_off, k16);
        let xf_off2 = self.s.m.bin(xf_blk, Bin::Add, xf_off, k32);
        let xr0 = self.s.op(
            xf_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[xf_h, xf_off, iu, m4, align4],
        );
        let xr1 = self.s.op(
            xf_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[xf_h, xf_off1, iu, m4, align4],
        );
        let xr2 = self.s.op(
            xf_blk,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_t,
            139,
            &[xf_h, xf_off2, iu, m4, align4],
        );
        let rows = [xr0, xr1, xr2];
        let mut xf_v = [[zero_f; 3]; 3];
        for vi in 0..3 {
            for r in 0..3 {
                let m0 = self.s.m.extract(xf_blk, rows[r], 0);
                let m1_f = self.s.m.extract(xf_blk, rows[r], 1);
                let m2_f = self.s.m.extract(xf_blk, rows[r], 2);
                let m3_f = self.s.m.extract(xf_blk, rows[r], 3);
                let p0 = self.s.m.bin(xf_blk, Bin::Mul, m0, raw_v[vi][0]);
                let p1 = self.s.m.bin(xf_blk, Bin::Mul, m1_f, raw_v[vi][1]);
                let p2 = self.s.m.bin(xf_blk, Bin::Mul, m2_f, raw_v[vi][2]);
                let s01 = self.s.m.bin(xf_blk, Bin::Add, p0, p1);
                let s012 = self.s.m.bin(xf_blk, Bin::Add, s01, p2);
                xf_v[vi][r] = self.s.m.bin(xf_blk, Bin::Add, s012, m3_f);
            }
        }
        self.s.m.terminate(xf_blk, Term::Br(post_xf_blk));

        // 7. `post_xf_blk`: join BLAS-space `(v0, v1, v2)` & verify non-degenerate cross product > 0
        self.cur = post_xf_blk;
        let mut blas_v = [[zero_f; 3]; 3];
        let mut blas_bits = [zero_i; 9];
        for vi in 0..3 {
            for c_i in 0..3 {
                let pv = self.s.m.phi(post_xf_blk, f32t);
                self.s.m.set_phi(
                    pv,
                    vec![(raw_v[vi][c_i], load_vtx_blk), (xf_v[vi][c_i], xf_blk)],
                );
                blas_v[vi][c_i] = pv;
                blas_bits[vi * 3 + c_i] = self.as_int(pv);
            }
        }
        let e1 = [
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[1][0], blas_v[0][0]),
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[1][1], blas_v[0][1]),
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[1][2], blas_v[0][2]),
        ];
        let e2 = [
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[2][0], blas_v[0][0]),
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[2][1], blas_v[0][1]),
            self.s.m.bin(post_xf_blk, Bin::Sub, blas_v[2][2], blas_v[0][2]),
        ];
        let cx_a = self.s.m.bin(post_xf_blk, Bin::Mul, e1[1], e2[2]);
        let cx_b = self.s.m.bin(post_xf_blk, Bin::Mul, e1[2], e2[1]);
        let cx = self.s.m.bin(post_xf_blk, Bin::Sub, cx_a, cx_b);
        let cy_a = self.s.m.bin(post_xf_blk, Bin::Mul, e1[2], e2[0]);
        let cy_b = self.s.m.bin(post_xf_blk, Bin::Mul, e1[0], e2[2]);
        let cy = self.s.m.bin(post_xf_blk, Bin::Sub, cy_a, cy_b);
        let cz_a = self.s.m.bin(post_xf_blk, Bin::Mul, e1[0], e2[1]);
        let cz_b = self.s.m.bin(post_xf_blk, Bin::Mul, e1[1], e2[0]);
        let cz = self.s.m.bin(post_xf_blk, Bin::Sub, cz_a, cz_b);
        let cx2 = self.s.m.bin(post_xf_blk, Bin::Mul, cx, cx);
        let cy2 = self.s.m.bin(post_xf_blk, Bin::Mul, cy, cy);
        let cz2 = self.s.m.bin(post_xf_blk, Bin::Mul, cz, cz);
        let cxy2 = self.s.m.bin(post_xf_blk, Bin::Add, cx2, cy2);
        let clen2 = self.s.m.bin(post_xf_blk, Bin::Add, cxy2, cz2);
        let non_degen = self.s.m.cmp(post_xf_blk, pred::OGT, clen2, zero_f);
        self.s.m.terminate(post_xf_blk, Term::Br(done_blk));

        // 8. `done_blk`: join `has_pos` and `[v0.x..v2.z]`
        self.cur = done_blk;
        let has_pos_phi = self.s.m.phi(done_blk, i1t);
        self.s.m.set_phi(
            has_pos_phi,
            vec![
                (false_b, entry_blk),
                (false_b, chk_geom_blk),
                (false_b, load_gdesc_blk),
                (false_b, chk_vtx_blk),
                (non_degen, post_xf_blk),
            ],
        );
        let mut out_bits = [zero_i; 9];
        for k in 0..9 {
            let vp = self.s.m.phi(done_blk, i32t);
            self.s.m.set_phi(
                vp,
                vec![
                    (zero_i, entry_blk),
                    (zero_i, chk_geom_blk),
                    (zero_i, load_gdesc_blk),
                    (zero_i, chk_vtx_blk),
                    (blas_bits[k], post_xf_blk),
                ],
            );
            out_bits[k] = vp;
        }
        (has_pos_phi, out_bits)
    }
}
