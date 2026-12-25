//! Clean-up of a finished module before it is written: the lowering emits
//! one instruction after another as the console code names them, and
//! nothing stands between it and the driver's compiler. Every pass here is
//! exact: the module computes the same values and has the same effects for
//! every input.
//!
//! - [`DEAD`]: instructions without an effect whose result nothing reads
//!   are left out (the lowering computes every dword of every register a
//!   console instruction writes; a guarded write reads the register's old
//!   value whether anything reads the new one or not).
//! - [`FOLD`]: integer arithmetic on constants is done here, and identities
//!   (`x + 0`, `x & -1`, a select between a value and itself, a cast there
//!   and back, a join of one value) give their operand. Float arithmetic is
//!   left alone: `x + 0.0` and `x * 1.0` are not `x` for every `x`.
//! - [`REUSE`]: an instruction without an effect whose operands are those
//!   of an earlier one that every path to it has run gives that one's
//!   result (a descriptor handle made again in each block, an index clamped
//!   again, a register read as a float again). Also a float value kept as
//!   `i32` bits crosses its phi/select as a float, dropping both bitcasts.
//! - [`FACTS`]: in the blocks only one side of a branch leads to, the
//!   branch's condition is that side's constant, and so is what the
//!   condition was made of (both terms of an `and` that held, the opposite
//!   comparison). The lowering branches on a lane's condition and then
//!   guards each instruction behind the branch with the same condition.
//! - [`LOADS`]: within a block, a read of the same place as an earlier read
//!   gives that one's result while no store, atomic, barrier or other call
//!   with an effect stands between them (another thread's unsynchronised
//!   store may fall between any two reads or before both: the title's code
//!   cannot tell which).
//!
//! Which passes run is `emit::shader_opt()` (`VICTORY_SHADER_OPT`), part of
//! the translation and so of the shader cache's key.

use std::collections::{HashMap, HashSet};

use super::{
    Attr, Bin, Cast, Const, Func, MdDef, Module, Op, Term, Ty, TypeDef, V, for_each_operand, pred,
    successors,
};

/// Dead-code elimination.
pub const DEAD: u32 = 1;
/// Constants folded, identities removed.
pub const FOLD: u32 = 2;
/// One instruction for one value, and one float value through a phi/select.
pub const REUSE: u32 = 4;
/// What a branch taken says about its condition.
pub const FACTS: u32 = 8;
/// One read for one place within a block, while nothing is stored.
pub const LOADS: u32 = 16;
/// Not a pass over the module: the lowering of a first-lane read in a
/// wave64 program run as two host waves skips the exchange that asks which
/// half has a lane where every lane is in EXEC (`lower.rs`,
/// `v_readfirstlane_b32`).
pub const FIRST: u32 = 32;
/// The passes over the module.
pub const MODULE: u32 = DEAD | FOLD | REUSE | FACTS | LOADS;
/// Every pass.
pub const ALL: u32 = MODULE | FIRST;

/// What the instructions a module writes use, of the features a shader
/// declares by flag (the validator's "flags must match usage").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// A wave or quad operation.
    pub wave_ops: bool,
    /// A 64-bit integer, as a result or an operand.
    pub int64: bool,
    /// A typed load of several components from a UAV.
    pub typed_uav_loads: bool,
    /// A handle from the view heap.
    pub heap_views: bool,
    /// A handle from the sampler heap.
    pub heap_samplers: bool,
    /// A 64-bit atomic.
    pub atomic64: bool,
}

/// What makes two instructions without an effect the same value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Bin(u8, V, V),
    Cast(u8, Ty, V),
    Cmp(u8, V, V),
    Select(V, V, V),
    Extract(V, u32),
    Call(u32, Vec<V>),
    Gep(Ty, V, Vec<V>),
    Load(V),
}

/// An `i32` value that is the bit pattern of a float (`bitcast float -> i32`),
/// a 32-bit constant read as float bits, or `undef`. Used to carry a float
/// through a phi/select without the two bitcasts around it.
#[derive(Clone, Copy)]
enum FloatInput {
    Value(V),
    Bits(u32),
    Undef,
}

/// The blocks reached from the entry, each after the blocks that dominate
/// it, and each block's children in the dominator tree.
pub(crate) struct Tree {
    pub(crate) order: Vec<usize>,
    pub(crate) children: Vec<Vec<usize>>,
    /// Per block: the reached blocks that branch to it, once per edge.
    pub(crate) preds: Vec<Vec<usize>>,
}

/// The comparison that holds exactly when `p` does not (floats 0-15,
/// integers 32-41).
fn opposite(p: u8) -> u8 {
    match p {
        0..=15 => 15 - p,
        pred::EQ => pred::NE,
        pred::NE => pred::EQ,
        pred::IUGT => pred::IULE,
        pred::IULE => pred::IUGT,
        pred::IUGE => pred::IULT,
        pred::IULT => pred::IUGE,
        pred::SGT => pred::SLE,
        pred::SLE => pred::SGT,
        pred::SGE => pred::SLT,
        _ => pred::SGE,
    }
}

/// Swaps the `<` (bit 2) and `>` (bit 1) bits of a 4-bit IEEE float predicate
/// mask `{eq:1, gt:2, lt:4, uno:8}` for operand reversal `(a, b) <-> (b, a)`.
fn swap_fcmp(p: u8) -> u8 {
    (p & 0b1001) | ((p & 0b0010) << 1) | ((p & 0b0100) >> 1)
}

/// Exact IEEE-754 binary16 -> binary32 conversion for non-NaN half values
/// (`(h & 0x7FFF) <= 0x7C00`), returning `None` for NaN payloads.
fn f16_to_f32_bits_non_nan(h: u32) -> Option<u32> {
    let h = h & 0xFFFF;
    let sign = (h & 0x8000) << 16;
    let exp = (h >> 10) & 0x1F;
    let mant = h & 0x03FF;
    match exp {
        0 => {
            if mant == 0 {
                Some(sign)
            } else {
                // Subnormal: mant * 2^-24. Shift left until bit 10 is set.
                let lz = mant.leading_zeros() - 21; // 1..=10
                let exp32 = 127 - 14 - lz;
                let mant32 = ((mant << lz) & 0x03FF) << 13;
                Some(sign | (exp32 << 23) | mant32)
            }
        }
        31 => {
            if mant == 0 {
                Some(sign | 0x7F80_0000)
            } else {
                None
            }
        }
        _ => Some(sign | ((exp + 112) << 23) | (mant << 13)),
    }
}

/// Exact inverse check: returns `Some(h16)` if an `f32` bit pattern is
/// representable without any rounding loss in IEEE-754 binary16 (excluding NaN).
fn f32_bits_as_exact_f16(bits: u32) -> Option<u32> {
    let sign = (bits >> 31) & 1;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;
    if exp == 0 {
        return (mant == 0).then_some(sign << 15);
    }
    if exp == 255 {
        return (mant == 0).then_some((sign << 15) | 0x7C00);
    }
    let e16 = exp - 112;
    if (1..=30).contains(&e16) {
        if (mant & 0x1FFF) == 0 {
            return Some((sign << 15) | ((e16 as u32) << 10) | (mant >> 13));
        }
        return None;
    }
    if (-9..=0).contains(&e16) {
        let shift = (1 - e16) as u32; // 1..=10
        let full = 0x0080_0000 | mant;
        let low_bits = 13 + shift;
        if (full & ((1u32 << low_bits) - 1)) == 0 {
            return Some((sign << 15) | (full >> low_bits));
        }
    }
    None
}

fn f32_step_down(f: f32) -> f32 {
    if f == 0.0 {
        -f32::from_bits(1)
    } else if f > 0.0 {
        f32::from_bits(f.to_bits() - 1)
    } else {
        f32::from_bits(f.to_bits() + 1)
    }
}

fn f32_step_up(f: f32) -> f32 {
    if f == 0.0 {
        f32::from_bits(1)
    } else if f > 0.0 {
        f32::from_bits(f.to_bits() + 1)
    } else {
        f32::from_bits(f.to_bits() - 1)
    }
}

/// Outward lower bound in `f32` precision (with FTZ subnormal safety).
fn f32_outward_lo(x: f64) -> Option<f64> {
    if !x.is_finite() {
        return None;
    }
    if x > 0.0 && x < f64::from(f32::MIN_POSITIVE) {
        return Some(0.0);
    }
    let f = x as f32;
    if !f.is_finite() {
        return None;
    }
    let mut r = if f64::from(f) <= x { f } else { f32_step_down(f) };
    if !r.is_finite() {
        return None;
    }
    if r > 0.0 && r < f32::MIN_POSITIVE {
        r = 0.0;
    }
    Some(f64::from(r))
}

/// Outward upper bound in `f32` precision (with FTZ subnormal safety).
fn f32_outward_hi(x: f64) -> Option<f64> {
    if !x.is_finite() {
        return None;
    }
    if x < 0.0 && x > -f64::from(f32::MIN_POSITIVE) {
        return Some(0.0);
    }
    let f = x as f32;
    if !f.is_finite() {
        return None;
    }
    let mut r = if f64::from(f) >= x { f } else { f32_step_up(f) };
    if !r.is_finite() {
        return None;
    }
    if r < 0.0 && r > -f32::MIN_POSITIVE {
        r = 0.0;
    }
    Some(f64::from(r))
}

/// True if `[lo, hi]` may contain any half-integer `k + 0.5`.
pub(crate) fn interval_contains_half_int(lo: f64, hi: f64) -> bool {
    if !lo.is_finite() || !hi.is_finite() || lo.abs() > 1e7 || hi.abs() > 1e7 {
        return true;
    }
    (lo - 0.5).ceil() <= (hi - 0.5).floor()
}

/// True if `[lo, hi]` may contain any odd quarter-integer `k ± 0.25`.
pub(crate) fn interval_contains_quarter_int(lo: f64, hi: f64) -> bool {
    if !lo.is_finite() || !hi.is_finite() || lo.abs() > 1e7 || hi.abs() > 1e7 {
        return true;
    }
    (lo - 0.25).ceil() <= (hi - 0.25).floor() || (lo + 0.25).ceil() <= (hi + 0.25).floor()
}

/// What holds in the block being walked: values that are a known bit there,
/// comparisons (by their operands) with a known outcome, and allowed 4-bit
/// outcome masks `{eq:1, gt:2, lt:4, uno:8}` for ordered/unordered float pairs.
#[derive(Default)]
struct Facts {
    bits: HashMap<V, bool>,
    compares: HashMap<(u8, V, V), bool>,
    fcmp_masks: HashMap<(V, V), u8>,
}

/// The facts a block added, to forget when its part of the tree is done.
#[derive(Default)]
struct Learned {
    bits: Vec<V>,
    compares: Vec<(u8, V, V)>,
    fcmp_undo: Vec<((V, V), Option<u8>)>,
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 { !0 } else { (1 << bits) - 1 }
}

/// `x` of `bits` bits as a signed number.
fn signed(bits: u32, x: u64) -> i64 {
    if bits < 64 && x >> (bits - 1) & 1 != 0 {
        (x | !mask(bits)) as i64
    } else {
        x as i64
    }
}

/// What `v` stands for after the replacements so far.
fn resolve(repl: &[Option<V>], mut v: V) -> V {
    while let V::Inst(i) = v {
        match repl[i as usize] {
            Some(r) => v = r,
            None => break,
        }
    }
    v
}

/// Replaces every value `op` reads by `f` of it.
fn map_operands(op: &mut Op, mut f: impl FnMut(V) -> V) {
    match op {
        Op::Bin(_, a, b)
        | Op::BinStrict(_, a, b)
        | Op::FDivArcp(a, b)
        | Op::Cmp(_, a, b)
        | Op::Store(a, b)
        | Op::AtomicRmw(_, a, b) => {
            *a = f(*a);
            *b = f(*b);
        }
        Op::Cast(_, v) | Op::Extract(v, _) | Op::Load(v) => *v = f(*v),
        Op::Select(a, b, c) | Op::CmpXchg(a, b, c) => {
            *a = f(*a);
            *b = f(*b);
            *c = f(*c);
        }
        Op::Call(_, args) => args.iter_mut().for_each(|a| *a = f(*a)),
        Op::Phi(inc) => inc.iter_mut().for_each(|x| x.0 = f(x.0)),
        Op::Gep(_, p, idx) => {
            *p = f(*p);
            idx.iter_mut().for_each(|i| *i = f(*i));
        }
    }
}

/// What a call does besides returning its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    /// Nothing, and the result depends on the arguments alone for the whole
    /// run of the shader (arithmetic, handles, inputs, constant buffers,
    /// resource sizes).
    Pure,
    /// Nothing, but the result depends on memory a store may change
    /// (buffer and texture reads).
    Reads,
    /// Nothing, but the result depends on which lanes run the instruction
    /// (wave and quad operations).
    Lanes,
    /// Stores, atomics, barriers, outputs, discards: always kept.
    Writes,
}

pub(super) fn effect(f: &Func) -> Effect {
    let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
    match f.attr {
        Some(Attr::ReadNone) => Effect::Pure,
        // A shader cannot write a constant buffer. Keep `getDimensions` as
        // `Effect::Reads` (same-block reuse only): hoisting/reusing it across
        // basic blocks triggers an AMD `amdxc64.dll` null-dereference crash on
        // RDNA4 (RX 9070) when compiling compute shaders with dynamic handles.
        Some(Attr::ReadOnly) if name.starts_with("cbufferLoadLegacy") => Effect::Pure,
        Some(Attr::ReadOnly) if name.starts_with("wave") => Effect::Lanes,
        Some(Attr::ReadOnly) => Effect::Reads,
        // Declared with the attribute of calls that have effects, and have
        // none: they read the other lanes' values.
        _ if name.starts_with("wave") || name.starts_with("quad") => Effect::Lanes,
        _ => Effect::Writes,
    }
}

impl Module {
    /// Runs the clean-up passes named in `passes` ([`ALL`]: every one).
    pub(crate) fn optimise(&mut self, passes: u32) {
        // Re-run existing simplification/DCE passes whenever `fold_empty_edges`
        // shortens trampoline edges in the CFG (cap 8 rounds), since removing
        // empty edge blocks can expose new single-predecessor branch facts,
        // redundant phis, and dead instructions. Keep `localize_heap_handles`
        // strictly after this loop so per-block OI-006/OI-008 handle isolation
        // is never undone by a subsequent `merge`.
        for round in 0..8 {
            if passes & (FOLD | REUSE | FACTS | LOADS) != 0 {
                // Values merged in one round can make two joins the same in
                // the next (a loop's registers that only go round), and a
                // branch that goes one way leaves blocks with one way in.
                for _ in 0..4 {
                    let mut changed = self.merge(passes);
                    if passes & FOLD != 0 {
                        changed |= self.prune();
                        if round <= 1 {
                            changed |= self.sink_guarded_selects();
                        }
                    }
                    if !changed {
                        break;
                    }
                }
            }
            if passes & DEAD != 0 {
                if passes & FOLD != 0 {
                    self.trim_standalone_cos_zero_guard();
                }
                self.drop_dead();
            }
            let folded_cfg = self.fold_empty_edges();
            if !folded_cfg || passes & (FOLD | REUSE | FACTS | LOADS) == 0 {
                break;
            }
        }
        if passes & (FOLD | REUSE | DEAD) == (FOLD | REUSE | DEAD)
            && self.collapse_pure_any_load_dags()
        {
            self.drop_dead();
            for _ in 0..4 {
                let mut changed = self.merge(passes);
                changed |= self.prune();
                if !changed {
                    break;
                }
            }
            self.drop_dead();
            if self.fold_empty_edges() {
                self.drop_dead();
            }
        }
        self.localize_heap_handles();
        if self.fold_empty_edges() && passes & DEAD != 0 {
            self.drop_dead();
        }
        if passes & REUSE != 0 && self.float_through_phi_select() && passes & DEAD != 0 {
            self.drop_dead();
        }
        if passes & (FOLD | DEAD) == (FOLD | DEAD) {
            let mut trimmed_any = false;
            for _ in 0..4 {
                if !self.trim_max_min_signed_zero_guard() {
                    break;
                }
                trimmed_any = true;
                self.drop_dead();
            }
            if trimmed_any && passes & REUSE != 0 && self.float_through_phi_select() {
                self.drop_dead();
            }
        }
        self.guard_sunk_input_sample_coords();
    }

    /// AMD RDNA2 (`32.0.21045.35002`, `amdxc64.dll` pass `0xa0e320` -> IL->SC
    /// `0xcdef1c`) null-dereference guard (OI-020):
    ///
    /// In Pixel Shaders, `32.0.21045.35002` enables entry-block sinking of
    /// `IL_OP_MOV(INTERP)` (`dx.op.loadInput.f32`) down to the LCA of its
    /// non-entry uses (`0xa0e59c`). When a non-entry implicit-derivative sample
    /// (`sample`, `sampleBias`, `sampleCmp`, `calculateLOD`) with a uniform
    /// handle reads a BB-0 `loadInput.f32` directly as a coordinate while that
    /// input has no uses in BB 0, AMD SC can visit the coordinate-assembly
    /// `IL_OP_MOV` (`SC_OP_MOV_32 = 0x47c`) before the sunk input `MOV` has
    /// been lowered to SC-IR (`operand[0] == NULL`), dereferencing NULL at
    /// `amdxc64.dll+0xcdef1c` (`0xC0000005`).
    ///
    /// Materializing a strict IEEE-754 identity (`fadd float %coord, -0.0`,
    /// bit-exact for all finite values, `+0.0`, `-0.0`, `±Inf`, and `qNaN`,
    /// no fast-math flags) in the sample's block decouples the coordinate
    /// assembly from the BB-0 `MOV(INTERP)` without adding waterfall overhead
    /// or altering any floating-point bit pattern.
    fn guard_sunk_input_sample_coords(&mut self) {
        if !self.pixel || self.blocks.len() <= 1 {
            return;
        }
        let Some(&li_fn) = self.func_ids.get("dx.op.loadInput.f32") else {
            return;
        };
        let deriv_fns: Vec<(u32, usize)> = [
            ("dx.op.sample.f32", 7usize),
            ("dx.op.sampleBias.f32", 7usize),
            ("dx.op.sampleCmp.f32", 7usize),
            ("dx.op.calculateLOD.f32", 6usize),
        ]
        .into_iter()
        .filter_map(|(name, coord_end)| self.func_ids.get(name).map(|&fid| (fid, coord_end)))
        .collect();
        if deriv_fns.is_empty() {
            return;
        }
        let ann_fn = self.func_ids.get("dx.op.annotateHandle").copied();
        let heap_fn = self.func_ids.get("dx.op.createHandleFromHeap").copied();
        let i1_ty = self.type_ids.get(&TypeDef::Int(1)).copied().map(Ty);
        let true_v = i1_ty.and_then(|t| self.const_ids.get(&(t, Const::Int(-1))).copied()).map(V::Const);

        // Collect all BB-0 `dx.op.loadInput.f32` instructions.
        let mut entry_load_inputs: HashSet<u32> = HashSet::new();
        for &id in &self.blocks[0].body {
            if let Op::Call(f, _) = self.insts[id as usize].op
                && f == li_fn
            {
                entry_load_inputs.insert(id);
            }
        }
        if entry_load_inputs.is_empty() {
            return;
        }

        // Any BB-0 `loadInput.f32` already used inside BB 0 has LCA == BB 0,
        // so `0xa0e320` (`0xa0e5c0: cmp [rdi+0x168], rax; je SKIP`) never sinks it.
        let mut used_in_entry: HashSet<u32> = HashSet::new();
        for &id in &self.blocks[0].body {
            for_each_operand(&self.insts[id as usize].op, |v| {
                if let V::Inst(u) = v
                    && entry_load_inputs.contains(&u)
                {
                    used_in_entry.insert(u);
                }
            });
        }
        if let Some(Term::CondBr(V::Inst(u), _, _)) = self.blocks[0].term
            && entry_load_inputs.contains(&u)
        {
            used_in_entry.insert(u);
        }
        let sinkable: HashSet<u32> = entry_load_inputs
            .into_iter()
            .filter(|id| !used_in_entry.contains(id))
            .collect();
        if sinkable.is_empty() {
            return;
        }

        // First scan whether any non-entry uniform implicit-derivative sample
        // directly consumes a sinkable BB-0 `loadInput.f32` coordinate.
        let is_non_uniform_handle = |handle: V, insts: &[super::Inst]| -> bool {
            let Some(t) = true_v else { return false };
            let (Some(af), Some(hf)) = (ann_fn, heap_fn) else { return false };
            if let V::Inst(ai) = handle
                && let Op::Call(f1, ref aargs) = insts[ai as usize].op
                && f1 == af
                && let Some(&V::Inst(hi)) = aargs.get(1)
                && let Op::Call(f2, ref hargs) = insts[hi as usize].op
                && f2 == hf
            {
                return hargs.get(3) == Some(&t);
            }
            false
        };

        let mut any_hit = false;
        for b in 1..self.blocks.len() {
            for &id in &self.blocks[b].body {
                if let Op::Call(f, ref args) = self.insts[id as usize].op
                    && let Some(&(_, coord_end)) = deriv_fns.iter().find(|&&(df, _)| df == f)
                    && !is_non_uniform_handle(args[1], &self.insts)
                {
                    let end = coord_end.min(args.len());
                    if args[3..end].iter().any(|v| matches!(v, V::Inst(u) if sinkable.contains(u))) {
                        any_hit = true;
                        break;
                    }
                }
            }
            if any_hit {
                break;
            }
        }
        if !any_hit {
            return;
        }

        let f32_ty = self.float();
        let neg_zero = self.f32(0x8000_0000);

        for b in 1..self.blocks.len() {
            let old_body = std::mem::take(&mut self.blocks[b].body);
            let mut new_body = Vec::with_capacity(old_body.len() + 4);
            let mut guarded_in_block: HashMap<u32, V> = HashMap::new();

            for id in old_body {
                let coord_end = match &self.insts[id as usize].op {
                    Op::Call(f, args) => deriv_fns
                        .iter()
                        .find(|&&(df, _)| df == *f)
                        .filter(|_| !is_non_uniform_handle(args[1], &self.insts))
                        .map(|&(_, end)| end.min(args.len())),
                    _ => None,
                };
                if let Some(end) = coord_end {
                    let mut needed: Vec<(usize, u32)> = Vec::new();
                    if let Op::Call(_, ref args) = self.insts[id as usize].op {
                        for ci in 3..end {
                            if let V::Inst(u) = args[ci]
                                && sinkable.contains(&u)
                            {
                                needed.push((ci, u));
                            }
                        }
                    }
                    if !needed.is_empty() {
                        let mut to_patch: Vec<(usize, V)> = Vec::with_capacity(needed.len());
                        for (ci, u) in needed {
                            let g = *guarded_in_block.entry(u).or_insert_with(|| {
                                let gid = self.insts.len() as u32;
                                self.insts.push(super::Inst {
                                    ty: f32_ty,
                                    op: Op::BinStrict(Bin::Add, V::Inst(u), neg_zero),
                                });
                                new_body.push(gid);
                                V::Inst(gid)
                            });
                            to_patch.push((ci, g));
                        }
                        if let Op::Call(_, ref mut args) = self.insts[id as usize].op {
                            for (ci, g) in to_patch {
                                args[ci] = g;
                            }
                        }
                    }
                }
                new_body.push(id);
            }
            self.blocks[b].body = new_body;
        }
    }

    /// Lowering gives every forward edge into a join its own empty
    /// block (`edge` in `lower.rs`). In a large state machine those
    /// trampolines are most of the CFG: each one adds an extra
    /// predecessor to the join's phis, and the driver then materialises
    /// a copy for that edge. Fold an empty block whose only reachable
    /// predecessor is `p` back into `p`: `p` branches straight to the
    /// join and the join's phi names `p` instead. This is value
    /// preserving (no instruction lived in the empty block, and `p`
    /// already reaches it on exactly the same path) and never adds a
    /// predecessor a phi did not already have.
    fn fold_empty_edges(&mut self) -> bool {
        let nb = self.blocks.len();
        // Reachability from the entry. Lower can leave unreachable
        // blocks behind; wiring one of those into a reachable phi would
        // make an invalid function.
        let mut reach = vec![false; nb];
        let mut todo = vec![0usize];
        while let Some(b) = todo.pop() {
            if reach[b] {
                continue;
            }
            reach[b] = true;
            if let Some(t) = self.blocks[b].term {
                match t {
                    Term::Br(x) => todo.push(x),
                    Term::CondBr(_, x, y) => {
                        todo.push(x);
                        todo.push(y);
                    }
                    Term::Ret => {}
                }
            }
        }
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); nb];
        for p in 0..nb {
            if !reach[p] {
                continue;
            }
            if let Some(t) = self.blocks[p].term {
                match t {
                    Term::Br(x) => {
                        if reach[x] {
                            preds[x].push(p);
                        }
                    }
                    Term::CondBr(_, x, y) => {
                        if reach[x] {
                            preds[x].push(p);
                        }
                        if y != x && reach[y] {
                            preds[y].push(p);
                        }
                    }
                    Term::Ret => {}
                }
            }
        }
        let mut changed = false;
        loop {
        let mut did = false;
        for e in 1..nb {
            if !reach[e] || !self.blocks[e].phis.is_empty() || !self.blocks[e].body.is_empty() {
                continue;
            }
            let Some(Term::Br(t)) = self.blocks[e].term else {
                continue;
            };
            if t == e || t == 0 || !reach[t] || preds[e].len() != 1 {
                continue;
            }
            let p = preds[e][0];
            if p == t {
                continue;
            }
            match self.blocks[p].term {
                Some(Term::Br(x)) if x == e => {}
                Some(Term::CondBr(_, x, y)) => {
                    // Two edges from p to e collapse the phi's predecessor
                    // identity; an edge from p straight to t would make p
                    // appear twice at t's join.
                    if (x == e && y == e) || (x == e && y == t) || (y == e && x == t) {
                        continue;
                    }
                }
                _ => continue,
            }
            let tphis = self.blocks[t].phis.clone();
            let mut ok = true;
            for &pi in &tphis {
                let Op::Phi(inc) = &self.insts[pi as usize].op else {
                    continue;
                };
                let has_e = inc.iter().any(|&(_, q)| q == e);
                if !has_e || inc.iter().any(|&(_, q)| q == p) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            for &pi in &tphis {
                if let Op::Phi(inc) = &mut self.insts[pi as usize].op {
                    for (_, q) in inc.iter_mut() {
                        if *q == e {
                            *q = p;
                        }
                    }
                }
            }
            match &mut self.blocks[p].term {
                Some(Term::Br(x)) => {
                    if *x == e {
                        *x = t;
                    }
                }
                Some(Term::CondBr(_, x, y)) => {
                    if *x == e {
                        *x = t;
                    }
                    if *y == e {
                        *y = t;
                    }
                }
                _ => {}
            }
            preds[e].clear();
            preds[t].retain(|&q| q != e);
            if !preds[t].contains(&p) {
                preds[t].push(p);
            }
            reach[e] = false;
            self.blocks[e].term = Some(Term::Ret);
            changed = true;
            did = true;
        }
        if !did {
            return changed;
        }
        }
    }

    /// Ensures every `createHandleFromHeap` + `annotateHandle` pair lives in
    /// the exact basic block that consumes it, never shares one raw heap handle
    /// across distinct `annotateHandle` properties, and gives non-entry
    /// `dx.op.getDimensions` calls a dedicated `nonUniformIndex = true` heap
    /// handle (except when the handle is already wave-uniform inside an
    /// explicit waterfall loop governed by `waveReadLaneFirst.i32`, where
    /// forcing `nonUniformIndex = true` creates a contradictory nested
    /// waterfall that crashes AMD RDNA2 `amdxc64.dll` `32.0.21045` SC PBQP).
    /// AMD RDNA4's `amdxc64.dll` compiler null-dereferences at `0x8` when
    /// non-waterfall `getDimensions` runs inside divergent control flow on a
    /// `nonUniformIndex = false` heap handle or when dynamic heap handles cross
    /// basic blocks.
    pub(crate) fn localize_heap_handles(&mut self) {
        let Some(&heap_fn) = self.func_ids.get("dx.op.createHandleFromHeap") else {
            return;
        };
        let Some(&ann_fn) = self.func_ids.get("dx.op.annotateHandle") else {
            return;
        };
        let t_bool = self.bool(true);
        let wf_fn = self.func_ids.get("dx.op.waveReadLaneFirst.i32").copied();
        let mut def_block = vec![usize::MAX; self.insts.len()];
        let mut heap_uses = vec![0u32; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &i in &blk.body {
                def_block[i as usize] = b;
                if let Op::Call(f, args) = &self.insts[i as usize].op
                    && *f == ann_fn
                    && let Some(&V::Inst(h)) = args.get(1)
                {
                    heap_uses[h as usize] = heap_uses[h as usize].saturating_add(1);
                }
            }
        }
        let waterfall_wfs = wf_fn
            .map(|wf| self.collect_waterfall_first_lanes(wf, &def_block))
            .unwrap_or_default();
        let mut changed = false;
        let num_blocks = self.blocks.len();
        for b in 0..num_blocks {
            let old_body = std::mem::take(&mut self.blocks[b].body);
            let mut new_body = Vec::with_capacity(old_body.len());
            let mut local: HashMap<(Vec<V>, V), V> = HashMap::new();
            for i in old_body {
                let mut replacements: Vec<(usize, V)> = Vec::new();
                if let Op::Call(f, args) = &self.insts[i as usize].op
                    && *f != ann_fn
                {
                    let is_divergent_get_dim =
                        b != 0 && self.funcs[*f as usize].name.contains("getDimensions");
                    let args_cloned = args.clone();
                    for (pos, arg) in args_cloned.into_iter().enumerate() {
                        let V::Inst(ann_i) = arg else { continue };
                        let (ann_ty, Op::Call(af, ann_args)) = (
                            self.insts[ann_i as usize].ty,
                            &self.insts[ann_i as usize].op,
                        ) else {
                            continue;
                        };
                        if *af != ann_fn || ann_args.len() != 3 {
                            continue;
                        }
                        let (op_216, V::Inst(heap_i), props) =
                            (ann_args[0], ann_args[1], ann_args[2])
                        else {
                            continue;
                        };
                        let (heap_ty, Op::Call(hf, heap_args)) = (
                            self.insts[heap_i as usize].ty,
                            &self.insts[heap_i as usize].op,
                        ) else {
                            continue;
                        };
                        if *hf != heap_fn {
                            continue;
                        }
                        let mut heap_args = heap_args.clone();
                        if is_divergent_get_dim && heap_args.len() == 4 {
                            // RDNA2 PBQP guard: when `lower.rs` emitted a uniform
                            // (`nonUniformIndex = false`) `getDimensions` handle inside
                            // an explicit waterfall loop whose index derives from that
                            // loop's `waveReadLaneFirst.i32`, all active lanes in the
                            // iteration share the exact scalarized index. Forcing
                            // `nonUniformIndex = true` here instructs `amdxc64` to emit
                            // a redundant nested waterfall on an already-scalar SGPR
                            // index, crashing RDNA2 `32.0.21045` SC PBQP (`+0xD5AAB0` /
                            // `+0xD5AE70`, `from_spill`/`pbqp_pre_color`) with 0xC0000005.
                            let is_waterfall_uniform = heap_args[3] != t_bool
                                && !waterfall_wfs.is_empty()
                                && self.value_uses_any(heap_args[1], &waterfall_wfs, 8);
                            if !is_waterfall_uniform {
                                // OI-006 (+0xe8f875, same-block) & OI-008 (+0xb96e2b, cross-block):
                                // In pixel shaders, LKI-05 wraps dynamic heap indices in
                                // `waveReadLaneFirst.i32`. Whether a uniform (`nonUniformIndex = false`)
                                // `sample*` / `load*` handle shares the exact clamped SSA value in the
                                // same block (OI-006) or emits its own `waveReadLaneFirst.i32(%x)` on
                                // the same underlying `%x` in a dominated block that `amdxc64.dll` GVN
                                // unifies (OI-008, e.g. `PS_AlphaPrepass_Fire`), `amdxc64.dll` proves
                                // the `getDimensions` index wave-uniform, ignores `nonUniformIndex = true`,
                                // merges the descriptors, and crashes with `0xC0000005`. Re-clamping the
                                // pre-`waveReadLaneFirst` index for all pixel-shader divergent (`b != 0`)
                                // `getDimensions` handles keeps every `sample*` / `load*` handle on its
                                // `LKI-05` first-lane index while preventing descriptor merging.
                                if self.pixel
                                    && let Some(wf) = wf_fn
                                    && let Some(raw_clamped) = self.peel_wave_first_lane(
                                        heap_args[1],
                                        wf,
                                        &mut new_body,
                                        5,
                                    )
                                {
                                    heap_args[1] = raw_clamped;
                                }
                                heap_args[3] = t_bool;
                            }
                            let new_heap_id = self.insts.len() as u32;
                            self.insts.push(super::Inst {
                                ty: heap_ty,
                                op: Op::Call(heap_fn, heap_args),
                            });
                            new_body.push(new_heap_id);
                            let new_ann_id = self.insts.len() as u32;
                            self.insts.push(super::Inst {
                                ty: ann_ty,
                                op: Op::Call(ann_fn, vec![op_216, V::Inst(new_heap_id), props]),
                            });
                            new_body.push(new_ann_id);
                            replacements.push((pos, V::Inst(new_ann_id)));
                            continue;
                        }
                        let same_block_exclusive = def_block.get(ann_i as usize) == Some(&b)
                            && def_block.get(heap_i as usize) == Some(&b)
                            && heap_uses.get(heap_i as usize).copied().unwrap_or(0) <= 1;
                        if same_block_exclusive {
                            local.entry((heap_args, props)).or_insert(V::Inst(ann_i));
                            continue;
                        }
                        let new_ann = if let Some(&existing) = local.get(&(heap_args.clone(), props))
                        {
                            existing
                        } else {
                            let new_heap_id = self.insts.len() as u32;
                            self.insts.push(super::Inst {
                                ty: heap_ty,
                                op: Op::Call(heap_fn, heap_args.clone()),
                            });
                            new_body.push(new_heap_id);
                            let new_ann_id = self.insts.len() as u32;
                            self.insts.push(super::Inst {
                                ty: ann_ty,
                                op: Op::Call(ann_fn, vec![op_216, V::Inst(new_heap_id), props]),
                            });
                            new_body.push(new_ann_id);
                            let v = V::Inst(new_ann_id);
                            local.insert((heap_args, props), v);
                            v
                        };
                        replacements.push((pos, new_ann));
                    }
                }
                if !replacements.is_empty() {
                    if let Op::Call(_, args) = &mut self.insts[i as usize].op {
                        for (pos, v) in replacements {
                            args[pos] = v;
                        }
                    }
                    changed = true;
                }
                new_body.push(i);
            }
            self.blocks[b].body = new_body;
        }
        if changed {
            self.drop_dead();
        }
    }

    /// Collects every `dx.op.waveReadLaneFirst.i32(118, lane_val)` instruction
    /// that governs a waterfall loop back-edge (`br i1 cond, t, f` where `t` or `f`
    /// jumps back to the block defining the `waveReadLaneFirst`, and `cond` compares
    /// that `waveReadLaneFirst` against `lane_val`, directly or via boolean combinators).
    fn collect_waterfall_first_lanes(&self, wf_fn: u32, def_block: &[usize]) -> HashSet<u32> {
        let mut out = HashSet::new();
        for blk in &self.blocks {
            let Some(Term::CondBr(cond, t, f)) = blk.term else {
                continue;
            };
            let mut work = vec![(cond, 6u8)];
            while let Some((v, depth)) = work.pop() {
                let V::Inst(id) = v else { continue };
                match self.insts[id as usize].op {
                    Op::Cmp(p, a, b) if p == pred::EQ || p == pred::NE => {
                        for (cand, other) in [(a, b), (b, a)] {
                            if let V::Inst(wf_id) = cand
                                && let Op::Call(cf, ref args) = self.insts[wf_id as usize].op
                                && cf == wf_fn
                                && args.len() == 2
                                && args[1] == other
                            {
                                let wf_blk =
                                    def_block.get(wf_id as usize).copied().unwrap_or(usize::MAX);
                                if wf_blk == t || wf_blk == f {
                                    out.insert(wf_id);
                                }
                            }
                        }
                    }
                    Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) if depth > 0 => {
                        work.push((a, depth - 1));
                        work.push((b, depth - 1));
                    }
                    Op::Select(c, a, b) if depth > 0 => {
                        work.push((c, depth - 1));
                        work.push((a, depth - 1));
                        work.push((b, depth - 1));
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Returns `true` iff `v` derives its scalar value from any instruction ID in
    /// `targets` through pure index arithmetic/clamping within `depth` hops.
    fn value_uses_any(&self, v: V, targets: &HashSet<u32>, depth: u8) -> bool {
        let V::Inst(id) = v else { return false };
        if targets.contains(&id) {
            return true;
        }
        if depth == 0 {
            return false;
        }
        match self.insts[id as usize].op {
            Op::Bin(_, a, b) | Op::BinStrict(_, a, b) => {
                self.value_uses_any(a, targets, depth - 1)
                    || self.value_uses_any(b, targets, depth - 1)
            }
            Op::Select(_, a, b) => {
                self.value_uses_any(a, targets, depth - 1)
                    || self.value_uses_any(b, targets, depth - 1)
            }
            Op::Cast(_, a) => self.value_uses_any(a, targets, depth - 1),
            _ => false,
        }
    }

    /// Clones a small clamp expression (`select` / `icmp` / `sub` / `binary.i32`) rooted
    /// at `v` while replacing `dx.op.waveReadLaneFirst.i32(118, x)` leaves with `x`.
    /// Returns `None` if `v` does not contain a `waveReadLaneFirst.i32` leaf within `depth`.
    fn peel_wave_first_lane(
        &mut self,
        v: V,
        wf_fn: u32,
        new_body: &mut Vec<u32>,
        depth: u8,
    ) -> Option<V> {
        if depth == 0 {
            return None;
        }
        let V::Inst(id) = v else { return None };
        let ty = self.insts[id as usize].ty;
        match self.insts[id as usize].op.clone() {
            Op::Call(f, args) if f == wf_fn && args.len() == 2 => Some(args[1]),
            Op::Bin(op, a, b) => {
                let na = self.peel_wave_first_lane(a, wf_fn, new_body, depth - 1);
                let nb = self.peel_wave_first_lane(b, wf_fn, new_body, depth - 1);
                if na.is_none() && nb.is_none() {
                    return None;
                }
                let nid = self.insts.len() as u32;
                self.insts.push(super::Inst {
                    ty,
                    op: Op::Bin(op, na.unwrap_or(a), nb.unwrap_or(b)),
                });
                new_body.push(nid);
                Some(V::Inst(nid))
            }
            Op::Cmp(p, a, b) => {
                let na = self.peel_wave_first_lane(a, wf_fn, new_body, depth - 1);
                let nb = self.peel_wave_first_lane(b, wf_fn, new_body, depth - 1);
                if na.is_none() && nb.is_none() {
                    return None;
                }
                let nid = self.insts.len() as u32;
                self.insts.push(super::Inst {
                    ty,
                    op: Op::Cmp(p, na.unwrap_or(a), nb.unwrap_or(b)),
                });
                new_body.push(nid);
                Some(V::Inst(nid))
            }
            Op::Select(c, t, e) => {
                let nc = self.peel_wave_first_lane(c, wf_fn, new_body, depth - 1);
                let nt = self.peel_wave_first_lane(t, wf_fn, new_body, depth - 1);
                let ne = self.peel_wave_first_lane(e, wf_fn, new_body, depth - 1);
                if nc.is_none() && nt.is_none() && ne.is_none() {
                    return None;
                }
                let nid = self.insts.len() as u32;
                self.insts.push(super::Inst {
                    ty,
                    op: Op::Select(nc.unwrap_or(c), nt.unwrap_or(t), ne.unwrap_or(e)),
                });
                new_body.push(nid);
                Some(V::Inst(nid))
            }
            _ => None,
        }
    }

    /// Per function: what a call of it does.
    pub(super) fn effects(&self) -> Vec<Effect> {
        self.funcs.iter().map(effect).collect()
    }

    /// The blocks reached from the entry.
    pub(super) fn reached(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        if self.blocks.is_empty() {
            return seen;
        }
        let mut stack = vec![0usize];
        seen[0] = true;
        while let Some(b) = stack.pop() {
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    pub(crate) fn dominator_tree(&self) -> Tree {
        let n = self.blocks.len();
        let succs = |b: usize| successors(self.blocks[b].term);
        // Reverse postorder, as `write` lays the blocks out.
        let mut seen = vec![false; n];
        let mut post = Vec::new();
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let (b, k) = *top;
            top.1 += 1;
            match succs(b).get(k) {
                Some(&s) if !seen[s] => {
                    seen[s] = true;
                    stack.push((s, 0));
                }
                Some(_) => {}
                None => {
                    post.push(b);
                    stack.pop();
                }
            }
        }
        post.reverse();
        let order = post;
        let mut number = vec![usize::MAX; n];
        for (k, &b) in order.iter().enumerate() {
            number[b] = k;
        }
        let mut preds = vec![Vec::new(); n];
        for &b in &order {
            for &s in succs(b).iter() {
                preds[s].push(b);
            }
        }
        // Immediate dominators (Cooper, Harvey and Kennedy's iteration).
        let mut idom = vec![usize::MAX; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    if new == usize::MAX {
                        new = p;
                        continue;
                    }
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while number[x] > number[y] {
                            x = idom[x];
                        }
                        while number[y] > number[x] {
                            y = idom[y];
                        }
                    }
                    new = x;
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); n];
        for &b in &order[1..] {
            children[idom[b]].push(b);
        }
        Tree {
            order,
            children,
            preds,
        }
    }

    /// Notes that `v` (an i1) is `holds` in the block being walked, and what
    /// follows from it for the values `v` was made of.
    fn learn(&self, v: V, holds: bool, facts: &mut Facts, learned: &mut Learned, depth: u32) {
        let V::Inst(i) = v else { return };
        if facts.bits.contains_key(&v) {
            return;
        }
        facts.bits.insert(v, holds);
        learned.bits.push(v);
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            // Both terms of an `and` that holds hold; neither of an `or`
            // that does not.
            Op::Bin(Bin::And, a, b) if holds => {
                self.learn(a, true, facts, learned, depth - 1);
                self.learn(b, true, facts, learned, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds => {
                self.learn(a, false, facts, learned, depth - 1);
                self.learn(b, false, facts, learned, depth - 1);
            }
            Op::Bin(Bin::Xor, a, b) => {
                let (x, k) = match (self.int_k(a), self.int_k(b)) {
                    (None, Some((1, k))) => (a, k),
                    (Some((1, k)), None) => (b, k),
                    _ => return,
                };
                self.learn(x, holds != (k != 0), facts, learned, depth - 1);
            }
            // The opposite comparison of the same operands, plus full 4-bit
            // outcome-set refinement for IEEE float comparisons.
            Op::Cmp(p, a, b) => {
                let key = (opposite(p), a, b);
                if let std::collections::hash_map::Entry::Vacant(e) = facts.compares.entry(key) {
                    e.insert(!holds);
                    learned.compares.push(key);
                }
                if p <= 15 {
                    let allowed = if holds { p } else { 15 - p };
                    let (na, nb) = (self.norm_fcmp_val(a), self.norm_fcmp_val(b));
                    let mut refine = |pair: (V, V), m: u8| {
                        let prev = facts.fcmp_masks.get(&pair).copied();
                        let next = prev.unwrap_or(15) & m;
                        if prev != Some(next) {
                            facts.fcmp_masks.insert(pair, next);
                            learned.fcmp_undo.push((pair, prev));
                        }
                    };
                    refine((na, nb), allowed);
                    if na != nb {
                        refine((nb, na), swap_fcmp(allowed));
                    }
                }
            }
            _ => {}
        }
    }

    /// Normalizes `-0.0` constants to `+0.0` for `fcmp` fact keys (every IEEE
    /// `fcmp` predicate treats `+0.0` and `-0.0` identically).
    fn norm_fcmp_val(&self, v: V) -> V {
        if let V::Const(c) = v
            && let Const::Float(0x8000_0000) = self.consts[c as usize].1
        {
            // Canonical sentinel: map -0.0 onto a value that matches +0.0 if present.
            if let Some(&pos_zero) = self.consts.iter().enumerate().find_map(|(i, (_, k))| {
                matches!(k, Const::Float(0)).then_some(i)
            }).map(|i| V::Const(i as u32)).as_ref() {
                return pos_zero;
            }
        }
        v
    }

    fn int_bits(&self, ty: Ty) -> Option<u32> {
        match self.types[ty.0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// An integer constant's width and value (the bits of that width).
    fn int_k(&self, v: V) -> Option<(u32, u64)> {
        let V::Const(i) = v else { return None };
        let (ty, Const::Int(x)) = &self.consts[i as usize] else {
            return None;
        };
        let bits = self.int_bits(*ty)?;
        Some((bits, *x as u64 & mask(bits)))
    }

    /// The constant `x` of the integer type `ty`, kept sign-extended as
    /// [`Module::i32`] and [`Module::bool`] keep theirs.
    fn k(&mut self, ty: Ty, bits: u32, x: u64) -> V {
        self.int_const(ty, signed(bits, x & mask(bits)))
    }

    /// Sound bitwise upper mask for a 32-bit integer value `v`: any bit clear
    /// in the returned mask is guaranteed 0 in `v` for every input.
    fn bitmask_u32(&self, v: V, depth: u32) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return k as u32;
        }
        if depth == 0 {
            return u32::MAX;
        }
        let V::Inst(i) = v else { return u32::MAX };
        if self.int_bits(self.insts[i as usize].ty) != Some(32) {
            return u32::MAX;
        }
        match self.insts[i as usize].op {
            Op::Bin(Bin::And, a, b) => {
                self.bitmask_u32(a, depth - 1) & self.bitmask_u32(b, depth - 1)
            }
            Op::Bin(Bin::Or | Bin::Xor, a, b) => {
                self.bitmask_u32(a, depth - 1) | self.bitmask_u32(b, depth - 1)
            }
            Op::Bin(Bin::LShr, a, b) => match self.int_k(b) {
                Some((32, s)) if s < 32 => self.bitmask_u32(a, depth - 1) >> (s as u32),
                _ => u32::MAX,
            },
            Op::Bin(Bin::Shl, a, b) => match self.int_k(b) {
                Some((32, s)) if s < 32 => self.bitmask_u32(a, depth - 1) << (s as u32),
                _ => u32::MAX,
            },
            Op::Select(_, t, f) => {
                self.bitmask_u32(t, depth - 1) | self.bitmask_u32(f, depth - 1)
            }
            Op::Cast(Cast::ZExt, x) => match self.int_bits(self.type_of(x)) {
                Some(b) if b < 32 => (1u32 << b) - 1,
                _ => u32::MAX,
            },
            Op::Call(f, ref args) => match self.funcs[f as usize].name.as_str() {
                "dx.op.waveReadLaneFirst.i32" if args.len() == 2 => {
                    self.bitmask_u32(args[1], depth - 1)
                }
                "dx.op.legacyF32ToF16" => 0xFFFF,
                _ => u32::MAX,
            },
            _ => u32::MAX,
        }
    }

    /// Sound unsigned lower bound for a 32-bit integer value `v` (`min_u32(v) <= v`).
    fn min_u32(&self, v: V, depth: u32) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return k as u32;
        }
        if depth == 0 {
            return 0;
        }
        let V::Inst(i) = v else { return 0 };
        if self.int_bits(self.insts[i as usize].ty) != Some(32) {
            return 0;
        }
        match &self.insts[i as usize].op {
            Op::Bin(Bin::Or, a, b) => self
                .min_u32(*a, depth - 1)
                .max(self.min_u32(*b, depth - 1)),
            Op::Bin(Bin::Add, a, b) => {
                let (ma, mb) = (self.max_u32(*a, depth - 1), self.max_u32(*b, depth - 1));
                if ma.checked_add(mb).is_some() {
                    self.min_u32(*a, depth - 1) + self.min_u32(*b, depth - 1)
                } else {
                    0
                }
            }
            Op::Bin(Bin::LShr, a, b) => match self.int_k(*b) {
                Some((32, s)) if s < 32 => self.min_u32(*a, depth - 1) >> (s as u32),
                _ => 0,
            },
            Op::Select(_, t, f) => self
                .min_u32(*t, depth - 1)
                .min(self.min_u32(*f, depth - 1)),
            Op::Call(f, args) => match self.funcs[*f as usize].name.as_str() {
                "dx.op.binary.i32" if args.len() == 3 => match self.int_k(args[0]) {
                    Some((32, 39)) => self
                        .min_u32(args[1], depth - 1)
                        .max(self.min_u32(args[2], depth - 1)),
                    Some((32, 40)) => self
                        .min_u32(args[1], depth - 1)
                        .min(self.min_u32(args[2], depth - 1)),
                    _ => 0,
                },
                "dx.op.waveReadLaneFirst.i32" if args.len() == 2 => {
                    self.min_u32(args[1], depth - 1)
                }
                _ => 0,
            },
            _ => 0,
        }
    }

    /// Sound unsigned upper bound for a 32-bit integer value `v` (`v <= max_u32(v)`).
    fn max_u32(&self, v: V, depth: u32) -> u32 {
        let mut bound = self.bitmask_u32(v, depth);
        if depth == 0 {
            return bound;
        }
        if let V::Inst(i) = v
            && self.int_bits(self.insts[i as usize].ty) == Some(32)
        {
            match &self.insts[i as usize].op {
                Op::Bin(Bin::And, a, b) => {
                    bound = bound
                        .min(self.max_u32(*a, depth - 1))
                        .min(self.max_u32(*b, depth - 1));
                }
                Op::Bin(Bin::LShr, a, b) => {
                    if let Some((32, s)) = self.int_k(*b)
                        && s < 32
                    {
                        bound = bound.min(self.max_u32(*a, depth - 1) >> (s as u32));
                    }
                }
                Op::Bin(Bin::Add, a, b) => {
                    let (ma, mb) = (self.max_u32(*a, depth - 1), self.max_u32(*b, depth - 1));
                    if let Some(sum) = ma.checked_add(mb) {
                        bound = bound.min(sum);
                    }
                }
                Op::Bin(Bin::Mul, a, b) => {
                    let (ma, mb) = (self.max_u32(*a, depth - 1), self.max_u32(*b, depth - 1));
                    if let Some(prod) = ma.checked_mul(mb) {
                        bound = bound.min(prod);
                    }
                }
                Op::Bin(Bin::Sub, a, b) => {
                    let lo_a = self.min_u32(*a, depth - 1);
                    let hi_b = self.max_u32(*b, depth - 1);
                    if lo_a >= hi_b {
                        let hi_a = self.max_u32(*a, depth - 1);
                        let lo_b = self.min_u32(*b, depth - 1);
                        bound = bound.min(hi_a - lo_b);
                    }
                }
                Op::Bin(Bin::URem, a, b) => {
                    bound = bound.min(self.max_u32(*a, depth - 1));
                    if let Some((32, y)) = self.int_k(*b)
                        && y > 0
                    {
                        bound = bound.min((y as u32) - 1);
                    }
                }
                Op::Bin(Bin::UDiv, a, b) => {
                    if let Some((32, y)) = self.int_k(*b)
                        && y > 0
                    {
                        bound = bound.min(self.max_u32(*a, depth - 1) / (y as u32));
                    }
                }
                Op::Select(_, t, f) => {
                    bound =
                        bound.min(self.max_u32(*t, depth - 1).max(self.max_u32(*f, depth - 1)));
                }
                Op::Call(f, args) => match self.funcs[*f as usize].name.as_str() {
                    "dx.op.binary.i32" if args.len() == 3 => match self.int_k(args[0]) {
                        Some((32, 39)) => {
                            bound = bound.min(
                                self.max_u32(args[1], depth - 1)
                                    .max(self.max_u32(args[2], depth - 1)),
                            );
                        }
                        Some((32, 40)) => {
                            bound = bound
                                .min(self.max_u32(args[1], depth - 1))
                                .min(self.max_u32(args[2], depth - 1));
                        }
                        _ => {}
                    },
                    "dx.op.waveReadLaneFirst.i32" if args.len() == 2 => {
                        bound = bound.min(self.max_u32(args[1], depth - 1));
                    }
                    "dx.op.unaryBits.i32"
                        if args.len() == 2 && self.int_k(args[0]) == Some((32, 31)) =>
                    {
                        bound = bound.min(32);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        bound
    }

    /// Full-depth O(N) wave-uniformity table for Wave32 targets: identifies SSA
    /// instructions guaranteed identical across every active lane of the wave
    /// (constants, `groupId`, uniform `cbufferLoadLegacy`, read-only SRV loads at
    /// uniform coordinates, wave broadcasts in uniformly-reached blocks before any
    /// `discard`, uniform phis in uniformly-reached blocks, and pure ops on
    /// uniform operands).
    fn compute_wave32_uniform_table(&self, tree: &Tree) -> Vec<bool> {
        let nb = self.blocks.len();
        let ni = self.insts.len();
        let mut rpo_pos = vec![usize::MAX; nb];
        for (pos, &b) in tree.order.iter().enumerate() {
            rpo_pos[b] = pos;
        }
        let mut uniform_inst = vec![false; ni];
        let mut uniform_block_exit = vec![false; nb];

        let is_readonly_srv = |h: V| -> bool {
            let V::Inst(ai) = h else { return false };
            let Op::Call(f, args) = &self.insts[ai as usize].op else {
                return false;
            };
            if self.funcs[*f as usize].name != "dx.op.annotateHandle" {
                return false;
            }
            let Some(&V::Const(props)) = args.get(2) else {
                return false;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return false;
            };
            let Some(&f0) = fields.first() else {
                return false;
            };
            matches!(self.consts[f0 as usize].1, Const::Int(kind) if (kind & 0x1000) == 0)
        };

        for &b in &tree.order {
            let block_uniform = if b == 0 {
                tree.preds[0].is_empty()
            } else {
                !tree.preds[b].is_empty()
                    && tree.preds[b].iter().all(|&p| {
                        rpo_pos[p] < rpo_pos[b]
                            && uniform_block_exit[p]
                            && match self.blocks[p].term {
                                Some(Term::CondBr(c, _, _)) => {
                                    matches!(c, V::Const(_))
                                        || matches!(c, V::Inst(ci) if uniform_inst[ci as usize])
                                }
                                _ => true,
                            }
                    })
            };
            if block_uniform {
                for &pid in &self.blocks[b].phis {
                    if let Op::Phi(ref incoming) = self.insts[pid as usize].op
                        && !incoming.is_empty()
                        && incoming.iter().all(|&(v, _)| {
                            matches!(v, V::Const(_))
                                || matches!(v, V::Inst(vi) if uniform_inst[vi as usize])
                        })
                    {
                        uniform_inst[pid as usize] = true;
                    }
                }
            }
            let mut live_uniform = block_uniform;
            for &id in &self.blocks[b].body {
                let val_u = |v: V| -> bool {
                    matches!(v, V::Const(_))
                        || matches!(v, V::Inst(vi) if uniform_inst[vi as usize])
                };
                let is_u = match &self.insts[id as usize].op {
                    Op::Bin(_, a, b)
                    | Op::BinStrict(_, a, b)
                    | Op::FDivArcp(a, b)
                    | Op::Cmp(_, a, b) => val_u(*a) && val_u(*b),
                    Op::Cast(_, a) | Op::Extract(a, _) => val_u(*a),
                    Op::Select(c, t, f) => val_u(*c) && val_u(*t) && val_u(*f),
                    Op::Call(f, args) => {
                        let name = self.funcs[*f as usize].name.as_str();
                        if name == "dx.op.discard" {
                            live_uniform = false;
                            false
                        } else if name == "dx.op.groupId.i32" {
                            true
                        } else if name.starts_with("dx.op.waveReadLaneFirst.")
                            || name.starts_with("dx.op.waveActive")
                            || name == "dx.op.waveAnyTrue"
                            || name == "dx.op.waveAllTrue"
                        {
                            live_uniform
                        } else if name.starts_with("dx.op.cbufferLoadLegacy.") && args.len() >= 3 {
                            val_u(args[1]) && val_u(args[2])
                        } else if name == "dx.op.createHandleFromBinding" && args.len() >= 4 {
                            self.int_k(args[3]).is_some_and(|(_, k)| k == 0) && val_u(args[2])
                        } else if name == "dx.op.annotateHandle" && args.len() >= 2 {
                            val_u(args[1])
                        } else if name == "dx.op.createHandleFromHeap" && args.len() >= 4 {
                            self.int_k(args[3]).is_some_and(|(_, k)| k == 0) && val_u(args[1])
                        } else if (name.starts_with("dx.op.rawBufferLoad.")
                            || name.starts_with("dx.op.bufferLoad.")
                            || name.starts_with("dx.op.textureLoad."))
                            && args.len() >= 2
                        {
                            is_readonly_srv(args[1]) && args.iter().all(|&a| val_u(a))
                        } else if name.starts_with("dx.op.unary.")
                            || name.starts_with("dx.op.binary.")
                            || name.starts_with("dx.op.tertiary.")
                            || name.starts_with("dx.op.unaryBits.")
                            || name == "dx.op.legacyF16ToF32"
                            || name == "dx.op.legacyF32ToF16"
                        {
                            args.iter().all(|&a| val_u(a))
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                uniform_inst[id as usize] = is_u;
            }
            uniform_block_exit[b] = live_uniform;
        }
        uniform_inst
    }

    /// True if `v` is provably wave-uniform across all active lanes wherever it
    /// is evaluated: constants, `groupId`, uniform `cbufferLoadLegacy`, wave
    /// broadcasts defined in the non-loop entry block before any `discard`, and
    /// pure ops on wave-uniform operands.
    fn is_wave_uniform(&self, v: V, entry_wave_ok: &[bool], depth: u8) -> bool {
        if matches!(v, V::Const(_)) {
            return true;
        }
        if depth == 0 {
            return false;
        }
        let V::Inst(i) = v else { return false };
        let d = depth - 1;
        match &self.insts[i as usize].op {
            Op::Bin(_, a, b) | Op::BinStrict(_, a, b) | Op::FDivArcp(a, b) | Op::Cmp(_, a, b) => {
                self.is_wave_uniform(*a, entry_wave_ok, d)
                    && self.is_wave_uniform(*b, entry_wave_ok, d)
            }
            Op::Cast(_, a) | Op::Extract(a, _) => self.is_wave_uniform(*a, entry_wave_ok, d),
            Op::Select(c, t, f) => {
                self.is_wave_uniform(*c, entry_wave_ok, d)
                    && self.is_wave_uniform(*t, entry_wave_ok, d)
                    && self.is_wave_uniform(*f, entry_wave_ok, d)
            }
            Op::Call(f, args) => {
                let name = self.funcs[*f as usize].name.as_str();
                if name == "dx.op.groupId.i32" {
                    true
                } else if name.starts_with("dx.op.waveReadLaneFirst.")
                    || name.starts_with("dx.op.waveActive")
                    || name == "dx.op.waveAnyTrue"
                    || name == "dx.op.waveAllTrue"
                {
                    entry_wave_ok.get(i as usize).copied().unwrap_or(false)
                } else if name.starts_with("dx.op.cbufferLoadLegacy.") && args.len() >= 3 {
                    self.is_wave_uniform(args[1], entry_wave_ok, d)
                        && self.is_wave_uniform(args[2], entry_wave_ok, d)
                } else if name == "dx.op.createHandleFromBinding" && args.len() >= 4 {
                    self.int_k(args[3]).is_some_and(|(_, k)| k == 0)
                        && self.is_wave_uniform(args[2], entry_wave_ok, d)
                } else if name == "dx.op.annotateHandle" && args.len() >= 2 {
                    self.is_wave_uniform(args[1], entry_wave_ok, d)
                } else if name == "dx.op.createHandleFromHeap" && args.len() >= 4 {
                    self.int_k(args[3]).is_some_and(|(_, k)| k == 0)
                        && self.is_wave_uniform(args[1], entry_wave_ok, d)
                } else if name.starts_with("dx.op.unary.")
                    || name.starts_with("dx.op.binary.")
                    || name.starts_with("dx.op.tertiary.")
                    || name.starts_with("dx.op.unaryBits.")
                    || name == "dx.op.legacyF16ToF32"
                    || name == "dx.op.legacyF32ToF16"
                {
                    args.iter()
                        .all(|&a| self.is_wave_uniform(a, entry_wave_ok, d))
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// Conservative finite `f32` value interval `[lo, hi]` (represented in
    /// `f64` with outward `f32` rounding and FTZ handling). `Some((lo, hi))`
    /// proves `v` is never `NaN` or `±Inf` and always lies in `[lo, hi]`.
    pub(crate) fn f32_finite_range(&self, v: V, depth: u8) -> Option<(f64, f64)> {
        if let V::Const(c) = v
            && let Const::Float(bits) = self.consts[c as usize].1
        {
            let f = f32::from_bits(bits);
            return f.is_finite().then_some((f64::from(f), f64::from(f)));
        }
        if depth == 0 {
            return None;
        }
        let V::Inst(i) = v else { return None };
        let d = depth - 1;
        let fin_const = |x: V| -> Option<f64> {
            let V::Const(c) = x else { return None };
            let Const::Float(bits) = self.consts[c as usize].1 else {
                return None;
            };
            let f = f32::from_bits(bits);
            f.is_finite().then_some(f64::from(f))
        };
        match &self.insts[i as usize].op {
            Op::Cast(Cast::UiToFp, x) => {
                let hi = f32_outward_hi(f64::from(self.max_u32(*x, 4)))?;
                Some((0.0, hi))
            }
            Op::Cast(Cast::SiToFp, x) if self.int_bits(self.type_of(*x)) == Some(32) => {
                Some((-2147483648.0, 2147483648.0))
            }
            Op::Cast(Cast::Bitcast, x) => {
                if let V::Inst(xi) = *x
                    && let Op::Cast(Cast::Bitcast, src) = self.insts[xi as usize].op
                    && matches!(self.types[self.type_of(src).0 as usize], TypeDef::Float)
                {
                    self.f32_finite_range(src, d)
                } else {
                    None
                }
            }
            Op::Bin(op, a, b) | Op::BinStrict(op, a, b)
                if matches!(op, Bin::Add | Bin::Sub | Bin::Mul) =>
            {
                let (a0, a1) = self.f32_finite_range(*a, d)?;
                let (b0, b1) = self.f32_finite_range(*b, d)?;
                match op {
                    Bin::Add => Some((f32_outward_lo(a0 + b0)?, f32_outward_hi(a1 + b1)?)),
                    Bin::Sub => Some((f32_outward_lo(a0 - b1)?, f32_outward_hi(a1 - b0)?)),
                    Bin::Mul => {
                        let p = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
                        let lo = p.into_iter().fold(f64::INFINITY, f64::min);
                        let hi = p.into_iter().fold(f64::NEG_INFINITY, f64::max);
                        Some((f32_outward_lo(lo)?, f32_outward_hi(hi)?))
                    }
                    _ => None,
                }
            }
            Op::Select(_, t, f) => {
                let (t0, t1) = self.f32_finite_range(*t, d)?;
                let (f0, f1) = self.f32_finite_range(*f, d)?;
                Some((t0.min(f0), t1.max(f1)))
            }
            Op::Call(fid, args) => match self.funcs[*fid as usize].name.as_str() {
                "dx.op.unary.f32" if args.len() >= 2 => {
                    let opc = self.int_k(args[0])?.1;
                    match opc {
                        // FAbs
                        6 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            if lo >= 0.0 {
                                Some((lo, hi))
                            } else if hi <= 0.0 {
                                Some((-hi, -lo))
                            } else {
                                Some((0.0, (-lo).max(hi)))
                            }
                        }
                        // Saturate: always finite in [0.0, 1.0] (even for NaN/±Inf).
                        7 => match self.f32_finite_range(args[1], d) {
                            Some((lo, hi)) => Some((lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0))),
                            None => Some((0.0, 1.0)),
                        },
                        // Cos / Sin on bounded finite angles.
                        12 | 13 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            (lo.abs() <= 1e7 && hi.abs() <= 1e7).then_some((-1.0, 1.0))
                        }
                        // Frc on finite input -> [0.0, 1.0].
                        22 => {
                            let _ = self.f32_finite_range(args[1], d)?;
                            Some((0.0, 1.0))
                        }
                        // Sqrt on non-negative finite input.
                        24 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            if lo < 0.0 {
                                return None;
                            }
                            Some((f32_outward_lo(lo.sqrt())?, f32_outward_hi(hi.sqrt())?))
                        }
                        // Round_{ne,ni,pi,z}.
                        26 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            Some((lo.round_ties_even(), hi.round_ties_even()))
                        }
                        27 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            Some((lo.floor(), hi.floor()))
                        }
                        28 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            Some((lo.ceil(), hi.ceil()))
                        }
                        29 => {
                            let (lo, hi) = self.f32_finite_range(args[1], d)?;
                            Some((lo.trunc(), hi.trunc()))
                        }
                        _ => None,
                    }
                }
                "dx.op.binary.f32" if args.len() >= 3 => {
                    let opc = self.int_k(args[0])?.1;
                    if !matches!(opc, 35 | 36) {
                        return None;
                    }
                    let (a, b) = (args[1], args[2]);
                    if let (Some((a0, a1)), Some((b0, b1))) =
                        (self.f32_finite_range(a, d), self.f32_finite_range(b, d))
                    {
                        return Some(if opc == 35 {
                            (a0.max(b0), a1.max(b1))
                        } else {
                            (a0.min(b0), a1.min(b1))
                        });
                    }
                    // Direct two-sided clamp on an otherwise unknown operand:
                    // `FMax(FMin(x, hi), lo)` -> `[lo, max(lo, hi)]` and
                    // `FMin(FMax(x, lo), hi)` -> `[min(lo, hi), hi]` (even for NaN/±Inf).
                    let (outer_k, inner_v) = if let Some(k) = fin_const(b) {
                        (k, a)
                    } else if let Some(k) = fin_const(a) {
                        (k, b)
                    } else {
                        return None;
                    };
                    let V::Inst(ii) = inner_v else { return None };
                    let Op::Call(ifid, iargs) = &self.insts[ii as usize].op else {
                        return None;
                    };
                    if self.funcs[*ifid as usize].name != "dx.op.binary.f32" || iargs.len() < 3 {
                        return None;
                    }
                    let want_inner = if opc == 35 { 36 } else { 35 };
                    if self.int_k(iargs[0]).map(|x| x.1) != Some(want_inner) {
                        return None;
                    }
                    let inner_k = fin_const(iargs[2]).or_else(|| fin_const(iargs[1]))?;
                    if opc == 35 {
                        Some((outer_k, outer_k.max(inner_k)))
                    } else {
                        Some((inner_k.min(outer_k), outer_k))
                    }
                }
                "dx.op.tertiary.f32" if args.len() >= 4 && self.int_k(args[0]) == Some((32, 46)) => {
                    let (a0, a1) = self.f32_finite_range(args[1], d)?;
                    let (b0, b1) = self.f32_finite_range(args[2], d)?;
                    let (c0, c1) = self.f32_finite_range(args[3], d)?;
                    let p = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
                    let pm0 = f32_outward_lo(p.into_iter().fold(f64::INFINITY, f64::min))?;
                    let pm1 = f32_outward_hi(p.into_iter().fold(f64::NEG_INFINITY, f64::max))?;
                    Some((f32_outward_lo(pm0 + c0)?, f32_outward_hi(pm1 + c1)?))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// True if `v` (an `f32` value) is mathematically guaranteed non-NaN for
    /// every bit pattern of all external inputs.
    fn is_non_nan_f32(&self, v: V, depth: u32) -> bool {
        if let V::Const(c) = v
            && let Const::Float(bits) = self.consts[c as usize].1
        {
            return !f32::from_bits(bits).is_nan();
        }
        if depth == 0 {
            return false;
        }
        let V::Inst(i) = v else { return false };
        match &self.insts[i as usize].op {
            Op::Cast(Cast::UiToFp | Cast::SiToFp, _) => true,
            Op::Call(f, args) => match self.funcs[*f as usize].name.as_str() {
                "dx.op.unary.f32" if args.len() >= 2 => match self.int_k(args[0]) {
                    Some((32, 7)) => true, // Saturate
                    Some((32, 6 | 21 | 26..=29)) => self.is_non_nan_f32(args[1], depth - 1),
                    _ => false,
                },
                "dx.op.binary.f32" if args.len() >= 3 => match self.int_k(args[0]) {
                    Some((32, 35 | 36)) => {
                        self.is_non_nan_f32(args[1], depth - 1)
                            || self.is_non_nan_f32(args[2], depth - 1)
                    }
                    _ => false,
                },
                _ => false,
            },
            Op::Bin(Bin::Sub, z, x) | Op::BinStrict(Bin::Sub, z, x) => {
                if let V::Const(c) = *z
                    && let Const::Float(bits) = self.consts[c as usize].1
                    && (bits & 0x7FFF_FFFF) == 0
                {
                    self.is_non_nan_f32(*x, depth - 1)
                } else {
                    false
                }
            }
            Op::Select(_, a, b) => {
                self.is_non_nan_f32(*a, depth - 1) && self.is_non_nan_f32(*b, depth - 1)
            }
            _ => false,
        }
    }

    /// True if `f32` value `v` is provably an exact IEEE-754 binary16 value
    /// (so `legacyF16ToF32(legacyF32ToF16(v))` is bit-for-bit identical to `v`,
    /// including signed zero, subnormals, infinities, and quiet NaNs from
    /// `legacyF16ToF32`).
    pub(crate) fn is_exact_f16_f32(&self, v: V, depth: u32) -> bool {
        if let V::Const(c) = v
            && let Const::Float(bits) = self.consts[c as usize].1
        {
            return f32_bits_as_exact_f16(bits).is_some();
        }
        if depth == 0 {
            return false;
        }
        let V::Inst(i) = v else { return false };
        match &self.insts[i as usize].op {
            Op::Call(f, args) => match self.funcs[*f as usize].name.as_str() {
                "dx.op.legacyF16ToF32" => true,
                "dx.op.unary.f32" if args.len() >= 2 => match self.int_k(args[0]) {
                    // FAbs and Saturate ([0.0, 1.0]) preserve exact f16 representability.
                    Some((32, 6 | 7)) => self.is_exact_f16_f32(args[1], depth - 1),
                    _ => false,
                },
                "dx.op.binary.f32" if args.len() >= 3 => match self.int_k(args[0]) {
                    // FMax and FMin return one of their two inputs (exact f16 if both are).
                    Some((32, 35 | 36)) => {
                        self.is_exact_f16_f32(args[1], depth - 1)
                            && self.is_exact_f16_f32(args[2], depth - 1)
                    }
                    _ => false,
                },
                _ => false,
            },
            Op::Bin(Bin::Sub, z, x) | Op::BinStrict(Bin::Sub, z, x) => {
                // Float negation `-x` flips only the sign bit.
                if let V::Const(c) = *z
                    && let Const::Float(bits) = self.consts[c as usize].1
                    && (bits & 0x7FFF_FFFF) == 0
                {
                    self.is_exact_f16_f32(*x, depth - 1)
                } else {
                    false
                }
            }
            Op::Select(_, a, b) => {
                self.is_exact_f16_f32(*a, depth - 1) && self.is_exact_f16_f32(*b, depth - 1)
            }
            _ => false,
        }
    }

    /// True if `v` (peeling masks preserving bits `[15:0]`) is a direct 16-bit
    /// floating-point sign/abs bit-twiddle (`and(x, 0x7FFF)`, `xor(x, 0x8000)`,
    /// or `or(x, 0x8000)` on the low 16 bits).
    ///
    /// On RDNA4 (`gfx1201`), `amdxc64.dll` folds `legacyF16ToF32(and(0x7FFF, x))`
    /// and `legacyF16ToF32(xor(0x8000, x))` into `v_cvt_f32_f16_e64 |x.l|` /
    /// `-x.l`, breaking its `buffer_store_d16_format_*` matcher and degrading the
    /// store to 32-bit `buffer_store_format_x` (saturating `R16_UINT` /
    /// `R16G16B16A16_UINT` UAVs to `0xFFFF`, e.g. `CS_FormulaOperation` ABS/NEG).
    fn is_f16_sign_bit_twiddle(&self, mut v: V) -> bool {
        for _ in 0..4 {
            let V::Inst(id) = v else { return false };
            match self.insts[id as usize].op {
                Op::Bin(Bin::And, a, b) => {
                    if let Some((32, m)) = self.int_k(b) {
                        if (m & 0xFFFF) == 0xFFFF {
                            v = a;
                            continue;
                        }
                        return (m & 0xFFFF) == 0x7FFF;
                    }
                    if let Some((32, m)) = self.int_k(a) {
                        if (m & 0xFFFF) == 0xFFFF {
                            v = b;
                            continue;
                        }
                        return (m & 0xFFFF) == 0x7FFF;
                    }
                    return false;
                }
                Op::Bin(Bin::Xor | Bin::Or, a, b) => {
                    if let Some((32, m)) = self.int_k(b) {
                        return (m & 0xFFFF) == 0x8000;
                    }
                    if let Some((32, m)) = self.int_k(a) {
                        return (m & 0xFFFF) == 0x8000;
                    }
                    return false;
                }
                _ => return false,
            }
        }
        false
    }

    /// The value instruction `i` is known to have without it, if any: a
    /// constant or an earlier value. May instead give `i` simpler operands
    /// (`changed` says so).
    fn simplify(&mut self, i: u32, changed: &mut bool, keep_d16_widen: bool) -> Option<V> {
        let ty = self.insts[i as usize].ty;
        match self.insts[i as usize].op {
            Op::Bin(op, a, b) => {
                // Floats: `x + 0.0`, `x * 1.0` and the like are not `x` for
                // every `x` (a negative zero, a signalling NaN).
                let bits = self.int_bits(ty)?;
                let (ka, kb) = (self.int_k(a).map(|k| k.1), self.int_k(b).map(|k| k.1));
                let all = mask(bits);
                if let (Some(x), Some(y)) = (ka, kb) {
                    // A shift by the width or more and a division by zero
                    // have no defined result: left as they are.
                    let amount = u32::try_from(y).ok().filter(|&y| y < bits);
                    let r = match op {
                        Bin::Add => x.wrapping_add(y),
                        Bin::Sub => x.wrapping_sub(y),
                        Bin::Mul => x.wrapping_mul(y),
                        Bin::And => x & y,
                        Bin::Or => x | y,
                        Bin::Xor => x ^ y,
                        Bin::Shl => x << amount?,
                        Bin::LShr => x >> amount?,
                        Bin::AShr => (signed(bits, x) >> amount?) as u64,
                        Bin::UDiv if y != 0 => x / y,
                        Bin::URem if y != 0 => x % y,
                        _ => return None,
                    };
                    return Some(self.k(ty, bits, r));
                }
                match (op, ka, kb) {
                    (
                        Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::LShr | Bin::AShr,
                        _,
                        Some(0),
                    ) => Some(a),
                    (Bin::Add | Bin::Or | Bin::Xor, Some(0), _) => Some(b),
                    (Bin::Mul | Bin::UDiv, _, Some(1)) => Some(a),
                    (Bin::Mul, Some(1), _) => Some(b),
                    (Bin::Mul | Bin::And, _, Some(0)) => Some(b),
                    (Bin::Mul | Bin::And, Some(0), _) => Some(a),
                    (Bin::And, _, Some(m)) if m == all => Some(a),
                    (Bin::And, Some(m), _) if m == all => Some(b),
                    (Bin::And, _, Some(m))
                        if bits == 32 && (self.bitmask_u32(a, 4) & !(m as u32)) == 0 =>
                    {
                        Some(a)
                    }
                    (Bin::And, Some(m), _)
                        if bits == 32 && (self.bitmask_u32(b, 4) & !(m as u32)) == 0 =>
                    {
                        Some(b)
                    }
                    (Bin::And, _, Some(m))
                        if bits == 32 && (self.bitmask_u32(a, 4) & (m as u32)) == 0 =>
                    {
                        Some(self.k(ty, bits, 0))
                    }
                    (Bin::And, Some(m), _)
                        if bits == 32 && (self.bitmask_u32(b, 4) & (m as u32)) == 0 =>
                    {
                        Some(self.k(ty, bits, 0))
                    }
                    // Combine nested constant masks `and(and(x, m1), m2) -> and(x, m1 & m2)`
                    // and drop disjoint `or` arms under `and`, `lshr`, `shl` (half-pack/unpack).
                    (Bin::And, _, Some(m)) if bits == 32 => {
                        if let V::Inst(ai) = a {
                            match self.insts[ai as usize].op {
                                Op::Bin(Bin::And, x, y) => {
                                    let inner = if let Some((32, m1)) = self.int_k(y) {
                                        Some((x, m1 as u32))
                                    } else if let Some((32, m1)) = self.int_k(x) {
                                        Some((y, m1 as u32))
                                    } else {
                                        None
                                    };
                                    if let Some((x, m1)) = inner {
                                        let combined = m1 & (m as u32);
                                        if combined == 0 {
                                            return Some(self.i32(0));
                                        }
                                        let mk = self.i32(combined);
                                        self.insts[i as usize].op = Op::Bin(Bin::And, x, mk);
                                        *changed = true;
                                        return None;
                                    }
                                }
                                Op::Bin(Bin::Or, x, y) => {
                                    let mu = m as u32;
                                    if (self.bitmask_u32(x, 4) & mu) == 0 {
                                        self.insts[i as usize].op = Op::Bin(Bin::And, y, b);
                                        *changed = true;
                                        return None;
                                    }
                                    if (self.bitmask_u32(y, 4) & mu) == 0 {
                                        self.insts[i as usize].op = Op::Bin(Bin::And, x, b);
                                        *changed = true;
                                        return None;
                                    }
                                }
                                _ => {}
                            }
                        }
                        None
                    }
                    (Bin::And, Some(m), _) if bits == 32 => {
                        if let V::Inst(bi) = b
                            && let Op::Bin(Bin::Or, x, y) = self.insts[bi as usize].op
                        {
                            let mu = m as u32;
                            if (self.bitmask_u32(x, 4) & mu) == 0 {
                                self.insts[i as usize].op = Op::Bin(Bin::And, a, y);
                                *changed = true;
                                return None;
                            }
                            if (self.bitmask_u32(y, 4) & mu) == 0 {
                                self.insts[i as usize].op = Op::Bin(Bin::And, a, x);
                                *changed = true;
                                return None;
                            }
                        }
                        None
                    }
                    (Bin::LShr, _, Some(s)) if bits == 32 && s < 32 => {
                        let su = s as u32;
                        if let V::Inst(ai) = a {
                            match self.insts[ai as usize].op {
                                Op::Bin(Bin::Or, x, y) => {
                                    let keep_sign_pack = |arm: V| -> bool {
                                        if !keep_d16_widen || su != 16 {
                                            return false;
                                        }
                                        let V::Inst(yi) = arm else { return false };
                                        matches!(
                                            self.insts[yi as usize].op,
                                            Op::Bin(Bin::Shl, inner, sh)
                                                if self.int_k(sh) == Some((32, 16))
                                                    && self.is_f16_sign_bit_twiddle(inner)
                                        )
                                    };
                                    if (self.bitmask_u32(x, 4) >> su) == 0 && !keep_sign_pack(y) {
                                        self.insts[i as usize].op = Op::Bin(Bin::LShr, y, b);
                                        *changed = true;
                                        return None;
                                    }
                                    if (self.bitmask_u32(y, 4) >> su) == 0 && !keep_sign_pack(x) {
                                        self.insts[i as usize].op = Op::Bin(Bin::LShr, x, b);
                                        *changed = true;
                                        return None;
                                    }
                                }
                                Op::Bin(Bin::Shl, x, s1)
                                    if self.int_k(s1) == Some((32, s))
                                        && (self.bitmask_u32(x, 4) & !(u32::MAX >> su)) == 0
                                        && !(keep_d16_widen
                                            && su == 16
                                            && self.is_f16_sign_bit_twiddle(x)) =>
                                {
                                    return Some(x);
                                }
                                _ => {}
                            }
                        }
                        None
                    }
                    (Bin::Shl, _, Some(s)) if bits == 32 && s < 32 => {
                        let su = s as u32;
                        if let V::Inst(ai) = a
                            && let Op::Bin(Bin::Or, x, y) = self.insts[ai as usize].op
                        {
                            if (self.bitmask_u32(x, 4) << su) == 0 {
                                self.insts[i as usize].op = Op::Bin(Bin::Shl, y, b);
                                *changed = true;
                                return None;
                            }
                            if (self.bitmask_u32(y, 4) << su) == 0 {
                                self.insts[i as usize].op = Op::Bin(Bin::Shl, x, b);
                                *changed = true;
                                return None;
                            }
                        }
                        None
                    }
                    (Bin::Or, _, Some(m)) if m == all => Some(b),
                    (Bin::Or, Some(m), _) if m == all => Some(a),
                    (Bin::And | Bin::Or, _, _) if a == b => Some(a),
                    (Bin::Sub | Bin::Xor, _, _) if a == b => Some(self.k(ty, bits, 0)),
                    (Bin::URem, _, Some(1)) => Some(self.k(ty, bits, 0)),
                    (Bin::UDiv, _, Some(y)) if y > 1 && y.is_power_of_two() && y.trailing_zeros() < bits => {
                        let shift = self.k(ty, bits, u64::from(y.trailing_zeros()));
                        self.insts[i as usize].op = Op::Bin(Bin::LShr, a, shift);
                        *changed = true;
                        None
                    }
                    (Bin::URem, _, Some(y)) if y > 1 && y.is_power_of_two() => {
                        let m = self.k(ty, bits, y - 1);
                        self.insts[i as usize].op = Op::Bin(Bin::And, a, m);
                        *changed = true;
                        None
                    }
                    (Bin::Mul, _, Some(y)) if y > 1 && y.is_power_of_two() && y.trailing_zeros() < bits => {
                        let shift = self.k(ty, bits, u64::from(y.trailing_zeros()));
                        self.insts[i as usize].op = Op::Bin(Bin::Shl, a, shift);
                        *changed = true;
                        None
                    }
                    (Bin::Mul, Some(x), _) if x > 1 && x.is_power_of_two() && x.trailing_zeros() < bits => {
                        let shift = self.k(ty, bits, u64::from(x.trailing_zeros()));
                        self.insts[i as usize].op = Op::Bin(Bin::Shl, b, shift);
                        *changed = true;
                        None
                    }
                    _ => None,
                }
            }
            Op::Cmp(p, a, b) if p <= pred::TRUE => {
                // Two float constants compare one way (`v_mul_legacy` asks
                // whether its constant factor is zero).
                let (V::Const(x), V::Const(y)) = (a, b) else {
                    return None;
                };
                let (Const::Float(x), Const::Float(y)) =
                    (&self.consts[x as usize].1, &self.consts[y as usize].1)
                else {
                    return None;
                };
                let (x, y) = (f32::from_bits(*x), f32::from_bits(*y));
                let unordered = x.is_nan() || y.is_nan();
                // Bits 0-2 of a predicate: equal, greater, less; bit 3:
                // or unordered.
                let holds = if unordered {
                    p & 8 != 0
                } else {
                    (p & 1 != 0 && x == y) || (p & 2 != 0 && x > y) || (p & 4 != 0 && x < y)
                };
                Some(self.bool(holds))
            }
            Op::Cmp(p, a, b) => {
                if !(pred::EQ..=pred::SLE).contains(&p) {
                    return None;
                }
                let holds = |x: u64, y: u64, bits: u32| {
                    let (sx, sy) = (signed(bits, x), signed(bits, y));
                    match p {
                        pred::EQ => x == y,
                        pred::NE => x != y,
                        pred::IUGT => x > y,
                        pred::IUGE => x >= y,
                        pred::IULT => x < y,
                        pred::IULE => x <= y,
                        pred::SGT => sx > sy,
                        pred::SGE => sx >= sy,
                        pred::SLT => sx < sy,
                        _ => sx <= sy,
                    }
                };
                if let (Some((bits, x)), Some((_, y))) = (self.int_k(a), self.int_k(b)) {
                    return Some(self.bool(holds(x, y, bits)));
                }
                if a == b {
                    return Some(self.bool(holds(0, 0, 32)));
                }
                // A bit widened and tested again is the bit.
                if p == pred::NE
                    && self.int_k(b).is_some_and(|k| k.1 == 0)
                    && let V::Inst(z) = a
                    && let Op::Cast(Cast::ZExt, x) = self.insts[z as usize].op
                    && self.type_of(x) == ty
                {
                    return Some(x);
                }
                // Unsigned 32-bit range proofs (eliminates provably in-bounds
                // heap clamps and simplifies bounded `guard_zero` checks).
                if self.int_bits(self.type_of(a)) == Some(32) {
                    let (lo_a, hi_a) = (self.min_u32(a, 5), self.max_u32(a, 5));
                    let (lo_b, hi_b) = (self.min_u32(b, 5), self.max_u32(b, 5));
                    let known = match p {
                        pred::IUGE if hi_a < lo_b => Some(false),
                        pred::IUGE if lo_a >= hi_b => Some(true),
                        pred::IULT if hi_a < lo_b => Some(true),
                        pred::IULT if lo_a >= hi_b => Some(false),
                        pred::IUGT if hi_a <= lo_b => Some(false),
                        pred::IUGT if lo_a > hi_b => Some(true),
                        pred::IULE if hi_a <= lo_b => Some(true),
                        pred::IULE if lo_a > hi_b => Some(false),
                        pred::EQ if hi_a < lo_b || lo_a > hi_b => Some(false),
                        pred::NE if hi_a < lo_b || lo_a > hi_b => Some(true),
                        _ => None,
                    };
                    if let Some(h) = known {
                        return Some(self.bool(h));
                    }
                    // `is_nan_f32`: `icmp ugt (and (bitcast float x to i32), 0x7FFF_FFFF), 0x7F80_0000`
                    // folds to `false` whenever `x` is provably non-NaN.
                    if p == pred::IUGT
                        && self.int_k(b) == Some((32, 0x7F80_0000))
                        && let V::Inst(ai) = a
                        && let Op::Bin(Bin::And, x, y) = self.insts[ai as usize].op
                    {
                        let bits_val = if self.int_k(y) == Some((32, 0x7FFF_FFFF)) {
                            Some(x)
                        } else if self.int_k(x) == Some((32, 0x7FFF_FFFF)) {
                            Some(y)
                        } else {
                            None
                        };
                        if let Some(V::Inst(bi)) = bits_val
                            && let Op::Cast(Cast::Bitcast, fsrc) = self.insts[bi as usize].op
                            && matches!(self.types[self.type_of(fsrc).0 as usize], TypeDef::Float)
                            && self.is_non_nan_f32(fsrc, 5)
                        {
                            return Some(self.bool(false));
                        }
                    }
                    // `guard_zero` range check `(x - 1) >=u k`: when `x <= k`
                    // (with `k < u32::MAX`), only `x == 0` wraps to `u32::MAX >= k`.
                    if p == pred::IUGE
                        && let Some((32, k)) = self.int_k(b)
                        && (k as u32) < u32::MAX
                        && let V::Inst(ai) = a
                    {
                        let inner_x = match self.insts[ai as usize].op {
                            Op::Bin(Bin::Sub, x, one)
                                if self.int_k(one) == Some((32, 1)) =>
                            {
                                Some(x)
                            }
                            Op::Bin(Bin::Add, x, neg1)
                                if self.int_k(neg1) == Some((32, u64::from(u32::MAX))) =>
                            {
                                Some(x)
                            }
                            Op::Bin(Bin::Add, neg1, x)
                                if self.int_k(neg1) == Some((32, u64::from(u32::MAX))) =>
                            {
                                Some(x)
                            }
                            _ => None,
                        };
                        if let Some(x) = inner_x
                            && self.max_u32(x, 5) <= (k as u32)
                        {
                            let zero = self.i32(0);
                            self.insts[i as usize].op = Op::Cmp(pred::EQ, x, zero);
                            *changed = true;
                            return None;
                        }
                    }
                }
                // On Wave32, `1 << WaveGetLaneIndex()` has bit `lane in 0..31` set and
                // is always nonzero; folding it removes dead lane_pairs guards when an
                // EXEC half simplifies to `-1` via phi/constant propagation.
                if crate::emit::lower::host_max_wave() == 32
                    && matches!(p, pred::EQ | pred::NE)
                {
                    let non_zero_side = if self.int_k(b).is_some_and(|k| k.1 == 0) {
                        Some(a)
                    } else if self.int_k(a).is_some_and(|k| k.1 == 0) {
                        Some(b)
                    } else {
                        None
                    };
                    if let Some(V::Inst(shl_i)) = non_zero_side
                        && let Op::Bin(Bin::Shl, one, V::Inst(lane_i)) =
                            self.insts[shl_i as usize].op
                        && self.int_k(one) == Some((32, 1))
                        && let Op::Call(f, _) = self.insts[lane_i as usize].op
                        && self.funcs[f as usize].name == "dx.op.waveGetLaneIndex"
                    {
                        return Some(self.bool(p == pred::NE));
                    }
                }
                None
            }
            Op::Select(c, mut t, mut f) => {
                if let Some((_, c)) = self.int_k(c) {
                    return Some(if c != 0 { t } else { f });
                }
                // Under the same (or stronger/weaker) condition an inner select
                // resolves to one of its operands (two guarded writes in a row).
                let mut inner = false;
                while let V::Inst(x) = t
                    && let Op::Select(c2, t2, _) = self.insts[x as usize].op
                    && self.cond_implies(c, c2, 4)
                {
                    (t, inner) = (t2, true);
                }
                while let V::Inst(x) = f
                    && let Op::Select(c2, _, f2) = self.insts[x as usize].op
                    && self.cond_implies(c2, c, 4)
                {
                    (f, inner) = (f2, true);
                }
                if t == f {
                    return Some(t);
                }
                if self.int_bits(ty) == Some(1) {
                    let kt = self.int_k(t).map(|k| k.1);
                    let kf = self.int_k(f).map(|k| k.1);
                    if kt == Some(1) && kf == Some(0) {
                        return Some(c);
                    }
                    // `select(c, t, false)` == `and(c, t)`, and
                    // `select(c, t, and(c, x))` == `and(c, t)` (when `c` is false
                    // `and(c, x)` is false).
                    if kf == Some(0)
                        || matches!(
                            f,
                            V::Inst(fi)
                                if matches!(
                                    self.insts[fi as usize].op,
                                    Op::Bin(Bin::And, a, b) if a == c || b == c
                                )
                        )
                    {
                        if let V::Inst(fi) = f
                            && let Op::Bin(Bin::And, a, b) = self.insts[fi as usize].op
                            && ((a == c && b == t) || (b == c && a == t))
                        {
                            return Some(f);
                        }
                        self.insts[i as usize].op = Op::Bin(Bin::And, c, t);
                        *changed = true;
                        return None;
                    }
                    // `select(c, true, f)` == `or(c, f)`, and
                    // `select(c, or(c, x), f)` == `or(c, f)`.
                    if kt == Some(1)
                        || matches!(
                            t,
                            V::Inst(ti)
                                if matches!(
                                    self.insts[ti as usize].op,
                                    Op::Bin(Bin::Or, a, b) if a == c || b == c
                                )
                        )
                    {
                        if let V::Inst(ti) = t
                            && let Op::Bin(Bin::Or, a, b) = self.insts[ti as usize].op
                            && ((a == c && b == f) || (b == c && a == f))
                        {
                            return Some(t);
                        }
                        self.insts[i as usize].op = Op::Bin(Bin::Or, c, f);
                        *changed = true;
                        return None;
                    }
                    // Under `c == true`, `and(c, x)` is `x`; under `c == false`, `or(c, x)` is `x`.
                    if let V::Inst(ti) = t
                        && let Op::Bin(Bin::And, a, b) = self.insts[ti as usize].op
                    {
                        if a == c {
                            (t, inner) = (b, true);
                        } else if b == c {
                            (t, inner) = (a, true);
                        }
                    }
                    if let V::Inst(fi) = f
                        && let Op::Bin(Bin::Or, a, b) = self.insts[fi as usize].op
                    {
                        if a == c {
                            (f, inner) = (b, true);
                        } else if b == c {
                            (f, inner) = (a, true);
                        }
                    }
                    if t == f {
                        return Some(t);
                    }
                }
                if inner {
                    self.insts[i as usize].op = Op::Select(c, t, f);
                    *changed = true;
                }
                // Post-opt pruning of `trig_turns` guards once earlier passes
                // expose narrower finite ranges or fold `Round_ne(x)` to `±0.0`.
                if matches!(self.types[ty.0 as usize], TypeDef::Float)
                    && let V::Inst(ci) = c
                    && let Op::Cmp(pred::OEQ, ca, cb) = self.insts[ci as usize].op
                {
                    let is_fzero = |v: V| -> bool {
                        matches!(
                            v,
                            V::Const(k) if matches!(
                                self.consts[k as usize].1,
                                Const::Float(bits) if (bits & 0x7FFF_FFFF) == 0
                            )
                        )
                    };
                    let fconst = |v: V| -> Option<f32> {
                        let V::Const(k) = v else { return None };
                        match self.consts[k as usize].1 {
                            Const::Float(bits) => Some(f32::from_bits(bits)),
                            _ => None,
                        }
                    };
                    // 1) `select(fcmp oeq x, ±0.0, x, fsub(x, w))`:
                    let zero_cmp_x = if is_fzero(cb) && ca == t {
                        Some(ca)
                    } else if is_fzero(ca) && cb == t {
                        Some(cb)
                    } else {
                        None
                    };
                    if let Some(x) = zero_cmp_x
                        && let V::Inst(fi) = f
                        && let Op::Bin(Bin::Sub, rx, w) | Op::BinStrict(Bin::Sub, rx, w) =
                            self.insts[fi as usize].op
                        && rx == x
                    {
                        if is_fzero(w) && self.f32_finite_range(x, 6).is_some() {
                            return Some(x);
                        }
                        let is_round_ne_x = matches!(
                            w,
                            V::Inst(wi) if matches!(
                                &self.insts[wi as usize].op,
                                Op::Call(uf, uargs)
                                    if self.funcs[*uf as usize].name == "dx.op.unary.f32"
                                        && uargs.len() == 2
                                        && self.int_k(uargs[0]) == Some((32, 26))
                                        && uargs[1] == x
                            )
                        );
                        if is_round_ne_x
                            && let Some((lo, hi)) = self.f32_finite_range(x, 6)
                        {
                            if lo >= -0.5 && hi <= 0.5 {
                                return Some(x);
                            }
                            if lo > 0.0 || hi < 0.0 {
                                return Some(f);
                            }
                        }
                    }
                    // 2) `select(fcmp oeq size_v, 0.5|0.25, +0.0, r)` where `size_v` is
                    // either `FAbs(p)` or an already-simplified positive `p`:
                    if is_fzero(t) {
                        let (size_v, at_v) = if let Some(at) = fconst(cb) {
                            (ca, Some(at))
                        } else if let Some(at) = fconst(ca) {
                            (cb, Some(at))
                        } else {
                            (ca, None)
                        };
                        if let Some(at) = at_v
                            && (at == 0.5 || at == 0.25)
                        {
                            let at64 = f64::from(at);
                            let mut impossible = false;
                            if let Some((lo, hi)) = self.f32_finite_range(size_v, 6)
                                && (at64 < lo || at64 > hi)
                            {
                                impossible = true;
                            }
                            if !impossible
                                && let V::Inst(si) = size_v
                                && let Op::Call(uf, uargs) = &self.insts[si as usize].op
                                && self.funcs[*uf as usize].name == "dx.op.unary.f32"
                                && uargs.len() == 2
                                && self.int_k(uargs[0]) == Some((32, 6))
                            {
                                let p = uargs[1];
                                if let Some((lo, hi)) = self.f32_finite_range(p, 6) {
                                    let abs_lo = if lo >= 0.0 {
                                        lo
                                    } else if hi <= 0.0 {
                                        -hi
                                    } else {
                                        0.0
                                    };
                                    let abs_hi = (-lo).max(hi);
                                    if at64 < abs_lo || at64 > abs_hi {
                                        impossible = true;
                                    }
                                }
                                if !impossible {
                                    // Also peel `p = trig_turns_part(x)` to check `x`'s tighter range.
                                    let orig_x = match p {
                                        V::Inst(pi) => match self.insts[pi as usize].op {
                                            Op::Select(_, sx, sf) => match sf {
                                                V::Inst(sfi) => match self.insts[sfi as usize].op {
                                                    Op::Bin(Bin::Sub, rx, w)
                                                    | Op::BinStrict(Bin::Sub, rx, w)
                                                        if rx == sx
                                                            && matches!(
                                                                w,
                                                                V::Inst(wi) if matches!(
                                                                    &self.insts[wi as usize].op,
                                                                    Op::Call(rf, rargs)
                                                                        if self.funcs[*rf as usize]
                                                                            .name
                                                                            == "dx.op.unary.f32"
                                                                            && rargs.len() == 2
                                                                            && self.int_k(rargs[0])
                                                                                == Some((32, 26))
                                                                            && rargs[1] == sx
                                                                )
                                                            ) =>
                                                    {
                                                        Some(sx)
                                                    }
                                                    _ => None,
                                                },
                                                _ => None,
                                            },
                                            Op::Bin(Bin::Sub, rx, w)
                                            | Op::BinStrict(Bin::Sub, rx, w)
                                                if matches!(
                                                    w,
                                                    V::Inst(wi) if matches!(
                                                        &self.insts[wi as usize].op,
                                                        Op::Call(rf, rargs)
                                                            if self.funcs[*rf as usize].name
                                                                == "dx.op.unary.f32"
                                                                && rargs.len() == 2
                                                                && self.int_k(rargs[0])
                                                                    == Some((32, 26))
                                                                && rargs[1] == rx
                                                    )
                                                ) =>
                                            {
                                                Some(rx)
                                            }
                                            _ => None,
                                        },
                                        _ => None,
                                    };
                                    if let Some(x) = orig_x
                                        && let Some((lo, hi)) = self.f32_finite_range(x, 6)
                                    {
                                        impossible = if at == 0.25 {
                                            !interval_contains_quarter_int(lo, hi)
                                        } else {
                                            !interval_contains_half_int(lo, hi)
                                        };
                                    }
                                }
                            }
                            if impossible {
                                return Some(f);
                            }
                        }
                    }
                }
                None
            }
            Op::Cast(op, x) => {
                let from = self.type_of(x);
                let through = match x {
                    V::Inst(y) => match self.insts[y as usize].op {
                        Op::Cast(op2, z) => Some((op2, z)),
                        _ => None,
                    },
                    _ => None,
                };
                match op {
                    Cast::Bitcast => {
                        if from == ty {
                            return Some(x);
                        }
                        // There and back: the bits are the same.
                        if let Some((Cast::Bitcast, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        let V::Const(c) = x else { return None };
                        let to_float = matches!(self.types[ty.0 as usize], TypeDef::Float);
                        match self.consts[c as usize].1 {
                            Const::Int(bits) if to_float && self.int_bits(from) == Some(32) => {
                                Some(self.f32(bits as u32))
                            }
                            Const::Float(bits) if self.int_bits(ty) == Some(32) => {
                                Some(self.int_const(ty, i64::from(bits as i32)))
                            }
                            _ => None,
                        }
                    }
                    Cast::ZExt | Cast::SExt | Cast::Trunc => {
                        let to = self.int_bits(ty)?;
                        if let Some((bits, k)) = self.int_k(x) {
                            let k = if op == Cast::SExt {
                                signed(bits, k) as u64
                            } else {
                                k
                            };
                            return Some(self.k(ty, to, k));
                        }
                        // Widened and narrowed again.
                        if op == Cast::Trunc
                            && let Some((Cast::ZExt | Cast::SExt, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        None
                    }
                    Cast::FpToUi if self.int_bits(ty) == Some(32) => {
                        let V::Const(c) = x else { return None };
                        let Const::Float(bits) = self.consts[c as usize].1 else {
                            return None;
                        };
                        let fv = f32::from_bits(bits);
                        if fv.is_finite() && (0.0..4294967296.0).contains(&fv) {
                            Some(self.i32(fv as u32))
                        } else {
                            None
                        }
                    }
                    Cast::FpToSi if self.int_bits(ty) == Some(32) => {
                        let V::Const(c) = x else { return None };
                        let Const::Float(bits) = self.consts[c as usize].1 else {
                            return None;
                        };
                        let fv = f32::from_bits(bits);
                        if fv.is_finite() && (-2147483648.0..2147483648.0).contains(&fv) {
                            Some(self.i32((fv as i32) as u32))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            Op::Call(f, ref args) if self.int_bits(ty) == Some(32) => {
                let name = self.funcs[f as usize].name.as_str();
                if name == "dx.op.binary.i32" && args.len() == 3 {
                    let (op_arg, a, b) = (args[0], args[1], args[2]);
                    let opc = self.int_k(op_arg)?.1;
                    if (37..=40).contains(&opc) && a == b {
                        return Some(a);
                    }
                    let (ka, kb) = (
                        self.int_k(a).map(|k| k.1 as u32),
                        self.int_k(b).map(|k| k.1 as u32),
                    );
                    if let (Some(x), Some(y)) = (ka, kb) {
                        let r = match opc {
                            37 => (x as i32).max(y as i32) as u32,
                            38 => (x as i32).min(y as i32) as u32,
                            39 => x.max(y),
                            40 => x.min(y),
                            _ => return None,
                        };
                        return Some(self.i32(r));
                    }
                    if opc == 40 {
                        if let Some(y) = kb {
                            if self.max_u32(a, 6) <= y {
                                return Some(a);
                            }
                            if let V::Inst(inner) = a
                                && let Op::Call(f2, inner_args) = &self.insts[inner as usize].op
                                && *f2 == f
                                && inner_args.len() == 3
                                && inner_args[0] == op_arg
                                && let Some((_, k1)) = self.int_k(inner_args[2])
                            {
                                let z = inner_args[1];
                                let merged = self.i32((k1 as u32).min(y));
                                self.insts[i as usize].op = Op::Call(f, vec![op_arg, z, merged]);
                                *changed = true;
                                return None;
                            }
                        }
                        if let Some(x) = ka
                            && self.max_u32(b, 6) <= x
                        {
                            return Some(b);
                        }
                    } else if opc == 39 {
                        if kb == Some(0) {
                            return Some(a);
                        }
                        if ka == Some(0) {
                            return Some(b);
                        }
                    }
                    None
                // dx.op.unary.i32 opcode 30 (Bfrev). Integer only, so no
                // strict-FP semantics are involved; the folded bit test is
                // paired with fold_empty_edges to keep the driver's SGPR
                // allocation out of a swap storm (docs section 15).
                } else if name == "dx.op.unary.i32" && args.len() == 2 {
                    let (opc, x) = (self.int_k(args[0])?.1, self.int_k(args[1])?.1 as u32);
                    match opc {
                        30 => Some(self.i32(x.reverse_bits())),
                        _ => None,
                    }
                } else if name == "dx.op.unaryBits.i32" && args.len() == 2 {
                    let (opc, x) = (self.int_k(args[0])?.1, self.int_k(args[1])?.1 as u32);
                    let r = match opc {
                        30 => x.reverse_bits(),
                        31 => x.count_ones(),
                        32 => {
                            if x == 0 {
                                u32::MAX
                            } else {
                                x.trailing_zeros()
                            }
                        }
                        _ => return None,
                    };
                    Some(self.i32(r))
                } else if name == "dx.op.legacyF32ToF16" && args.len() == 2 {
                    let x = args[1];
                    // 1) Exact binary16 constant (RNE and RTZ give identical bits; excludes NaN).
                    if let V::Const(c) = x
                        && let Const::Float(bits) = self.consts[c as usize].1
                        && let Some(h16) = f32_bits_as_exact_f16(bits)
                    {
                        return Some(self.i32(h16));
                    }
                    let safe_f16_source = |v: V| -> Option<(V, bool)> {
                        let V::Inst(vi) = v else { return None };
                        let Op::Call(inner_f, inner_args) = &self.insts[vi as usize].op else {
                            return None;
                        };
                        if self.funcs[*inner_f as usize].name != "dx.op.legacyF16ToF32"
                            || inner_args.len() != 2
                        {
                            return None;
                        }
                        let h = inner_args[1];
                        let bm = self.bitmask_u32(h, 4);
                        let non_nan_exp = (bm & 0x7C00) != 0x7C00;
                        let from_f32_to_f16 = matches!(
                            h,
                            V::Inst(hi) if matches!(
                                &self.insts[hi as usize].op,
                                Op::Call(hf, hargs)
                                    if self.funcs[*hf as usize].name == "dx.op.legacyF32ToF16"
                                        && hargs.len() == 2
                            )
                        );
                        if non_nan_exp || from_f32_to_f16 {
                            Some((h, bm <= 0xFFFF))
                        } else {
                            None
                        }
                    };
                    // 2) `legacyF32ToF16(legacyF16ToF32(h))` when `h` cannot alter NaN payloads.
                    if let Some((h, low16_clean)) = safe_f16_source(x) {
                        if low16_clean {
                            return Some(h);
                        }
                        let mask16 = self.i32(0xFFFF);
                        self.insts[i as usize].op = Op::Bin(Bin::And, h, mask16);
                        *changed = true;
                        return None;
                    }
                    // 3) `legacyF32ToF16(select(c, a, b))` -> `select(c, ha, hb)` when both
                    // arms are exact f16 constants or clean 16-bit safe `legacyF16ToF32(h)`.
                    if let V::Inst(xi) = x
                        && let Op::Select(c, a, b) = self.insts[xi as usize].op
                    {
                        enum NarrowArm {
                            Const(u32),
                            Val(V),
                        }
                        let classify = |v: V| -> Option<NarrowArm> {
                            if let V::Const(k) = v
                                && let Const::Float(bits) = self.consts[k as usize].1
                                && let Some(h16) = f32_bits_as_exact_f16(bits)
                            {
                                return Some(NarrowArm::Const(h16));
                            }
                            if let Some((h, true)) = safe_f16_source(v) {
                                return Some(NarrowArm::Val(h));
                            }
                            None
                        };
                        if let (Some(na), Some(nb)) = (classify(a), classify(b)) {
                            let ha = match na {
                                NarrowArm::Const(k) => self.i32(k),
                                NarrowArm::Val(v) => v,
                            };
                            let hb = match nb {
                                NarrowArm::Const(k) => self.i32(k),
                                NarrowArm::Val(v) => v,
                            };
                            self.insts[i as usize].op = Op::Select(c, ha, hb);
                            *changed = true;
                            return None;
                        }
                    }
                    None
                } else {
                    None
                }
            }
            Op::Call(f, ref args)
                if self.funcs[f as usize].name == "dx.op.legacyF16ToF32" && args.len() == 2 =>
            {
                let op_arg = args[0];
                let arg = args[1];
                // Constant non-NaN f16 -> exact f32 constant (unless this widen
                // directly feeds a typed `d16` UAV store; see `d16_store_widen`).
                if !keep_d16_widen
                    && let Some((32, k)) = self.int_k(arg)
                    && let Some(fbits) = f16_to_f32_bits_non_nan(k as u32)
                {
                    return Some(self.f32(fbits));
                }
                if let V::Inst(arg_i) = arg {
                    let arg_op = self.insts[arg_i as usize].op.clone();
                    match arg_op {
                        // `dx.op.legacyF16ToF32` reads only bits [15:0] of its `i32` operand:
                        // strip masks that preserve [15:0] and high-half-only Or/Xor/Add terms,
                        // unless doing so on a `d16` UAV store widening would directly expose a
                        // 16-bit sign/abs bit-twiddle (`and 0x7FFF` / `xor 0x8000` / `or 0x8000`)
                        // that RDNA4 `amdxc64.dll` folds into `v_cvt_f32_f16 |x|` / `-x` and
                        // degrades to 32-bit `buffer_store_format_x`.
                        Op::Bin(Bin::And, a, b) => {
                            let inner = if self
                                .int_k(b)
                                .is_some_and(|(bits, m)| bits == 32 && (m & 0xFFFF) == 0xFFFF)
                            {
                                Some(a)
                            } else if self
                                .int_k(a)
                                .is_some_and(|(bits, m)| bits == 32 && (m & 0xFFFF) == 0xFFFF)
                            {
                                Some(b)
                            } else {
                                None
                            };
                            if let Some(x) = inner
                                && !(keep_d16_widen && self.is_f16_sign_bit_twiddle(x))
                            {
                                self.insts[i as usize].op = Op::Call(f, vec![op_arg, x]);
                                *changed = true;
                                return None;
                            }
                        }
                        Op::Bin(Bin::Or | Bin::Xor | Bin::Add, a, b) => {
                            let inner = if (self.bitmask_u32(a, 4) & 0xFFFF) == 0 {
                                Some(b)
                            } else if (self.bitmask_u32(b, 4) & 0xFFFF) == 0 {
                                Some(a)
                            } else {
                                None
                            };
                            if let Some(x) = inner
                                && !(keep_d16_widen && self.is_f16_sign_bit_twiddle(x))
                            {
                                self.insts[i as usize].op = Op::Call(f, vec![op_arg, x]);
                                *changed = true;
                                return None;
                            }
                        }
                        // Exact provably-lossless roundtrip: `f16->f32` of `f32->f16(x)`
                        // when `x` is already an exact f16 value. Never remove when
                        // directly feeding a typed `d16` UAV store (`bufferStore.f32` /
                        // `textureStore.f32`), so `amdxc64.dll` still lowers to
                        // `buffer_store_d16_format_*` for `R16G16B16A16_UINT`/`SINT` UAVs.
                        Op::Call(inner_f, inner_args)
                            if !keep_d16_widen
                                && self.funcs[inner_f as usize].name == "dx.op.legacyF32ToF16"
                                && inner_args.len() == 2
                                && self.is_exact_f16_f32(inner_args[1], 4) =>
                        {
                            return Some(inner_args[1]);
                        }
                        // `legacyF16ToF32(select(c, k1, k2))` -> `select(c, f1, f2)` for
                        // non-NaN f16 constants.
                        Op::Select(c, a, b) if !keep_d16_widen => {
                            if let (Some((32, ka)), Some((32, kb))) =
                                (self.int_k(a), self.int_k(b))
                                && let (Some(fa), Some(fb)) = (
                                    f16_to_f32_bits_non_nan(ka as u32),
                                    f16_to_f32_bits_non_nan(kb as u32),
                                )
                            {
                                let (va, vb) = (self.f32(fa), self.f32(fb));
                                self.insts[i as usize].op = Op::Select(c, va, vb);
                                *changed = true;
                                return None;
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            Op::Call(f, ref args)
                if self.funcs[f as usize].name == "dx.op.binary.f32" && args.len() == 3 =>
            {
                let (op_arg, a, b) = (args[0], args[1], args[2]);
                let opc = self.int_k(op_arg)?.1;
                if !matches!(opc, 35 | 36) {
                    return None;
                }
                // `FMax(x, x) == x` and `FMin(x, x) == x` (including ±0.0, ±Inf, qNaN).
                if a == b {
                    return Some(a);
                }
                let fbits = |v: V| -> Option<u32> {
                    let V::Const(c) = v else { return None };
                    match self.consts[c as usize].1 {
                        Const::Float(bits) => Some(bits),
                        _ => None,
                    }
                };
                let (ba, bb) = (fbits(a), fbits(b));
                // DXIL FMax/FMin returns the non-NaN operand if one is NaN.
                if let Some(xa) = ba
                    && f32::from_bits(xa).is_nan()
                {
                    return Some(b);
                }
                if let Some(xb) = bb
                    && f32::from_bits(xb).is_nan()
                {
                    return Some(a);
                }
                // Both constants: fold using RDNA2 total order (`-0.0 < +0.0`).
                if let (Some(xa), Some(xb)) = (ba, bb) {
                    let (fa, fb) = (f32::from_bits(xa), f32::from_bits(xb));
                    let a_lt_b =
                        fa < fb || (fa == fb && xa == 0x8000_0000 && xb == 0x0000_0000);
                    return Some(if (opc == 35) ^ a_lt_b { a } else { b });
                }
                // Nested idempotent `FMax(FMax(x, y), y)` and constant merge
                // `FMax(FMax(x, k1), k2) -> FMax(x, max(k1, k2))` (and FMin dual).
                let check_nested = |m: &Self, outer_inner: V, outer_other: V| -> Option<(V, V)> {
                    let V::Inst(ii) = outer_inner else { return None };
                    let Op::Call(f2, iargs) = &m.insts[ii as usize].op else {
                        return None;
                    };
                    if *f2 != f || iargs.len() != 3 || iargs[0] != op_arg {
                        return None;
                    }
                    let (ia, ib) = (iargs[1], iargs[2]);
                    if ia == outer_other || ib == outer_other {
                        return Some((outer_inner, outer_inner));
                    }
                    let ko = fbits(outer_other)?;
                    let (x, ki) = if let Some(k1) = fbits(ib) {
                        (ia, k1)
                    } else if let Some(k1) = fbits(ia) {
                        (ib, k1)
                    } else {
                        return None;
                    };
                    let (fo, fi) = (f32::from_bits(ko), f32::from_bits(ki));
                    if fo.is_nan() || fi.is_nan() {
                        return None;
                    }
                    let i_lt_o =
                        fi < fo || (fi == fo && ki == 0x8000_0000 && ko == 0x0000_0000);
                    let best_bits = if (opc == 35) ^ i_lt_o { ki } else { ko };
                    let best_v = if best_bits == ko {
                        outer_other
                    } else if fbits(ib) == Some(ki) {
                        ib
                    } else {
                        ia
                    };
                    Some((x, best_v))
                };
                if let Some((x, best)) = check_nested(self, a, b) {
                    if x == a && best == a {
                        return Some(a);
                    }
                    self.insts[i as usize].op = Op::Call(f, vec![op_arg, x, best]);
                    *changed = true;
                    return None;
                }
                if let Some((x, best)) = check_nested(self, b, a) {
                    if x == b && best == b {
                        return Some(b);
                    }
                    self.insts[i as usize].op = Op::Call(f, vec![op_arg, x, best]);
                    *changed = true;
                    return None;
                }
                // `FMax(Saturate(x), k <= +0.0) == Saturate(x)` and
                // `FMin(Saturate(x), k >= 1.0) == Saturate(x)`.
                let is_sat = |v: V| -> bool {
                    matches!(
                        v,
                        V::Inst(vi) if matches!(
                            &self.insts[vi as usize].op,
                            Op::Call(uf, uargs)
                                if self.funcs[*uf as usize].name == "dx.op.unary.f32"
                                    && uargs.len() >= 2
                                    && self.int_k(uargs[0]) == Some((32, 7))
                        )
                    )
                };
                if opc == 35 {
                    if let Some(kb) = bb
                        && f32::from_bits(kb) <= 0.0
                        && is_sat(a)
                    {
                        return Some(a);
                    }
                    if let Some(ka) = ba
                        && f32::from_bits(ka) <= 0.0
                        && is_sat(b)
                    {
                        return Some(b);
                    }
                } else {
                    if let Some(kb) = bb
                        && f32::from_bits(kb) >= 1.0
                        && is_sat(a)
                    {
                        return Some(a);
                    }
                    if let Some(ka) = ba
                        && f32::from_bits(ka) >= 1.0
                        && is_sat(b)
                    {
                        return Some(b);
                    }
                }
                None
            }
            Op::Call(f, ref args)
                if self.funcs[f as usize].name == "dx.op.unary.f32" && args.len() == 2 =>
            {
                let (op_arg, x) = (args[0], args[1]);
                let opc = self.int_k(op_arg)?.1;
                if let V::Const(c) = x
                    && let Const::Float(bits) = self.consts[c as usize].1
                {
                    let fv = f32::from_bits(bits);
                    match opc {
                        6 if !fv.is_nan() => return Some(self.f32(bits & 0x7FFF_FFFF)),
                        7 => {
                            let r = if fv.is_nan() || fv <= 0.0 {
                                0u32
                            } else if fv >= 1.0 {
                                1.0f32.to_bits()
                            } else {
                                bits
                            };
                            return Some(self.f32(r));
                        }
                        26 if fv.is_finite() => return Some(self.f32(fv.round_ties_even().to_bits())),
                        27 if fv.is_finite() => return Some(self.f32(fv.floor().to_bits())),
                        28 if fv.is_finite() => return Some(self.f32(fv.ceil().to_bits())),
                        29 if fv.is_finite() => return Some(self.f32(fv.trunc().to_bits())),
                        _ => {}
                    }
                }
                if matches!(opc, 6 | 7 | 26..=29)
                    && let Some((lo, hi)) = self.f32_finite_range(x, 6)
                {
                    match opc {
                        6 if lo > 0.0 => return Some(x),
                        7 if lo > 0.0 && hi <= 1.0 => return Some(x),
                        26..=29 => {
                            let (rl, rh) = match opc {
                                26 => (lo.round_ties_even(), hi.round_ties_even()),
                                27 => (lo.floor(), hi.floor()),
                                28 => (lo.ceil(), hi.ceil()),
                                _ => (lo.trunc(), hi.trunc()),
                            };
                            if rl == rh && (rl != 0.0 || lo > 0.0 || hi < 0.0) {
                                let bits = if rl == 0.0 {
                                    if hi < 0.0 { 0x8000_0000u32 } else { 0u32 }
                                } else {
                                    (rl as f32).to_bits()
                                };
                                return Some(self.f32(bits));
                            }
                        }
                        _ => {}
                    }
                }
                if let V::Inst(xi) = x {
                    match &self.insts[xi as usize].op {
                        Op::Call(uf, uargs) if *uf == f && uargs.len() == 2 => {
                            let uopc = self.int_k(uargs[0]).map(|k| k.1);
                            // Idempotent unary ops: FAbs(FAbs), FAbs(Sat), Sat(Sat), Round(Round).
                            if (opc == 6 && matches!(uopc, Some(6 | 7)))
                                || (opc == 7 && uopc == Some(7))
                                || (matches!(opc, 26..=29) && uopc == Some(opc))
                            {
                                return Some(x);
                            }
                        }
                        // `FAbs(-y) == FAbs(y)` for all floats (including ±0.0 and NaN).
                        Op::Bin(Bin::Sub, z, y) | Op::BinStrict(Bin::Sub, z, y)
                            if opc == 6
                                && matches!(
                                    *z,
                                    V::Const(c) if matches!(
                                        self.consts[c as usize].1,
                                        Const::Float(bits) if (bits & 0x7FFF_FFFF) == 0
                                    )
                                ) =>
                        {
                            let inner_y = *y;
                            self.insts[i as usize].op = Op::Call(f, vec![op_arg, inner_y]);
                            *changed = true;
                            return None;
                        }
                        _ => {}
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// For a standalone `Cos(angle)` (`uses[angle] == 1`) emitted by
    /// `trig_turns`, drops the `-0.0`-preserving `select(x == 0, x, raw_part)`
    /// guard whenever every use of `part` is exclusively `angle` plus optional
    /// `FAbs(part)` calls (`cos(-0) == cos(+0) == 1.0` and `fabs(-0) == fabs(+0)`).
    /// Rewrites BOTH `angle` and those `FAbs(part)` calls to `raw_part` so
    /// `part` and `is_zero` die completely without extending `raw_part`'s live
    /// range on paired `Sin+Cos`.
    fn trim_standalone_cos_zero_guard(&mut self) -> bool {
        let n = self.insts.len();
        if n == 0 {
            return false;
        }
        let mut uses = vec![0u32; n];
        let mut term_used = vec![false; n];
        let mut fabs_users: HashMap<u32, Vec<u32>> = HashMap::new();
        for blk in &self.blocks {
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                uses[c as usize] = uses[c as usize].saturating_add(1);
                term_used[c as usize] = true;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                let op = &self.insts[id as usize].op;
                for_each_operand(op, |v| {
                    if let V::Inst(src) = v {
                        uses[src as usize] = uses[src as usize].saturating_add(1);
                    }
                });
                if let Op::Call(f, args) = op
                    && self.funcs[*f as usize].name == "dx.op.unary.f32"
                    && args.len() == 2
                    && self.int_k(args[0]) == Some((32, 6))
                    && let V::Inst(src) = args[1]
                {
                    fabs_users.entry(src).or_default().push(id);
                }
            }
        }
        let is_fzero = |v: V| -> bool {
            matches!(
                v,
                V::Const(k) if matches!(
                    self.consts[k as usize].1,
                    Const::Float(bits) if (bits & 0x7FFF_FFFF) == 0
                )
            )
        };
        let is_fin_fconst = |v: V| -> bool {
            matches!(
                v,
                V::Const(k) if matches!(
                    self.consts[k as usize].1,
                    Const::Float(bits) if f32::from_bits(bits).is_finite()
                )
            )
        };
        let mut rewrites: Vec<(u32, V, V)> = Vec::new(); // (inst_id, old_part, raw_part)
        for blk in &self.blocks {
            for &id in &blk.body {
                let Op::Call(f, args) = &self.insts[id as usize].op else {
                    continue;
                };
                // `dx.op.unary.f32(12, angle)` == `Cos(angle)`
                if self.funcs[*f as usize].name != "dx.op.unary.f32"
                    || args.len() != 2
                    || self.int_k(args[0]) != Some((32, 12))
                {
                    continue;
                }
                let V::Inst(ang_i) = args[1] else { continue };
                if uses[ang_i as usize] != 1 || term_used[ang_i as usize] {
                    continue;
                }
                let (part_v, other_is_fin) = match self.insts[ang_i as usize].op {
                    Op::Bin(Bin::Mul, a, b) | Op::BinStrict(Bin::Mul, a, b) => {
                        if is_fin_fconst(b) {
                            (a, true)
                        } else if is_fin_fconst(a) {
                            (b, true)
                        } else {
                            (a, false)
                        }
                    }
                    _ => continue,
                };
                if !other_is_fin {
                    continue;
                }
                let V::Inst(part_i) = part_v else { continue };
                if term_used[part_i as usize] {
                    continue;
                }
                let Op::Select(cond_v, x, raw_part) = self.insts[part_i as usize].op else {
                    continue;
                };
                let V::Inst(cond_i) = cond_v else { continue };
                let Op::Cmp(pred::OEQ, ca, cb) = self.insts[cond_i as usize].op else {
                    continue;
                };
                let zero_cmp_ok = (ca == x && is_fzero(cb)) || (cb == x && is_fzero(ca));
                if !zero_cmp_ok {
                    continue;
                }
                let V::Inst(raw_i) = raw_part else { continue };
                let (Op::Bin(Bin::Sub, rx, whole) | Op::BinStrict(Bin::Sub, rx, whole)) =
                    self.insts[raw_i as usize].op
                else {
                    continue;
                };
                if rx != x {
                    continue;
                }
                let is_round_ne_x = matches!(
                    whole,
                    V::Inst(wi) if matches!(
                        &self.insts[wi as usize].op,
                        Op::Call(uf, uargs)
                            if self.funcs[*uf as usize].name == "dx.op.unary.f32"
                                && uargs.len() == 2
                                && self.int_k(uargs[0]) == Some((32, 26))
                                && uargs[1] == x
                    )
                );
                if !is_round_ne_x {
                    continue;
                }
                let fabs_list = fabs_users.get(&part_i);
                let expected = 1 + fabs_list.map_or(0, |v| v.len() as u32);
                if uses[part_i as usize] != expected {
                    continue;
                }
                rewrites.push((ang_i, part_v, raw_part));
                if let Some(list) = fabs_list {
                    for &fi in list {
                        rewrites.push((fi, part_v, raw_part));
                    }
                }
            }
        }
        if rewrites.is_empty() {
            return false;
        }
        for (inst_id, old_v, new_v) in rewrites {
            map_operands(&mut self.insts[inst_id as usize].op, |v| {
                if v == old_v { new_v } else { v }
            });
        }
        true
    }

    /// Matches the Wave32 `max_min` signed-zero fixup emitted by `lower.rs::max_min`
    /// (`select(cmp EQ (and (or(ia, ib), 0x7FFF_FFFF), 0), signed_zero, FMax/FMin(a, b))`,
    /// including constant-folded forms when one operand is `±0.0`) and returns
    /// `Some((r, a, b))` where `r` is the underlying `FMax`/`FMin` result.
    fn match_max_min_zero_guard(&self, sel_id: u32) -> Option<(V, V, V)> {
        let Op::Select(cond_v, signed_v, r) = self.insts[sel_id as usize].op else {
            return None;
        };
        let V::Inst(ri) = r else { return None };
        let Op::Call(rf, rargs) = &self.insts[ri as usize].op else {
            return None;
        };
        if self.funcs[*rf as usize].name != "dx.op.binary.f32" || rargs.len() != 3 {
            return None;
        }
        if !matches!(self.int_k(rargs[0]), Some((32, 35 | 36))) {
            return None;
        }
        let (a, b) = (rargs[1], rargs[2]);

        // Match `cond_v = cmp EQ (and(either_v, 0x7FFF_FFFF), 0)`.
        let V::Inst(ci) = cond_v else { return None };
        let Op::Cmp(pred::EQ, cl, cr) = self.insts[ci as usize].op else {
            return None;
        };
        let masked_v = if self.int_k(cr) == Some((32, 0)) {
            cl
        } else if self.int_k(cl) == Some((32, 0)) {
            cr
        } else {
            return None;
        };
        let V::Inst(mi) = masked_v else { return None };
        let Op::Bin(Bin::And, ma, mb) = self.insts[mi as usize].op else {
            return None;
        };
        let either_v = if self.int_k(mb) == Some((32, 0x7FFF_FFFF)) {
            ma
        } else if self.int_k(ma) == Some((32, 0x7FFF_FFFF)) {
            mb
        } else {
            return None;
        };

        let is_fzero_const = |fv: V| -> bool {
            matches!(
                fv,
                V::Const(k) if matches!(
                    self.consts[k as usize].1,
                    Const::Float(bits) if (bits & 0x7FFF_FFFF) == 0
                )
            )
        };
        let is_izero_or_sign_const = |iv: V| -> bool {
            matches!(self.int_k(iv), Some((32, 0 | 0x8000_0000)))
        };
        let matches_i32_bits_of_f32 = |iv: V, fv: V| -> bool {
            if let V::Const(fk) = fv
                && let Const::Float(fb) = self.consts[fk as usize].1
            {
                return self.int_k(iv) == Some((32, u64::from(fb)));
            }
            matches!(
                iv,
                V::Inst(ii) if matches!(self.insts[ii as usize].op, Op::Cast(Cast::Bitcast, src) if src == fv)
            )
        };

        let either_ok = if let V::Inst(ei) = either_v
            && let Op::Bin(Bin::Or, x, y) = self.insts[ei as usize].op
        {
            (matches_i32_bits_of_f32(x, a) && matches_i32_bits_of_f32(y, b))
                || (matches_i32_bits_of_f32(x, b) && matches_i32_bits_of_f32(y, a))
        } else {
            (is_fzero_const(b) && matches_i32_bits_of_f32(either_v, a))
                || (is_fzero_const(a) && matches_i32_bits_of_f32(either_v, b))
        };
        if !either_ok {
            return None;
        }

        // Verify `signed_v` evaluates to ±0.0 whenever `cond_v` holds (`a, b ∈ {+0.0, -0.0}`).
        let signed_ok = is_fzero_const(signed_v)
            || signed_v == a
            || signed_v == b
            || matches!(
                signed_v,
                V::Inst(si) if matches!(
                    self.insts[si as usize].op,
                    Op::Cast(Cast::Bitcast, sv) if matches!(
                        sv,
                        V::Inst(bi) if matches!(
                            self.insts[bi as usize].op,
                            Op::Bin(Bin::And | Bin::Or, x, y)
                                if (matches_i32_bits_of_f32(x, a) && (matches_i32_bits_of_f32(y, b) || is_izero_or_sign_const(y)))
                                    || (matches_i32_bits_of_f32(x, b) && (matches_i32_bits_of_f32(y, a) || is_izero_or_sign_const(y)))
                                    || (is_izero_or_sign_const(x) && (matches_i32_bits_of_f32(y, a) || matches_i32_bits_of_f32(y, b)))
                        )
                    )
                )
            );
        if !signed_ok {
            return None;
        }
        Some((r, a, b))
    }

    /// Elides Wave32 `max_min` signed-zero fixup `select`s whenever post-fold
    /// interval bounds prove at least one operand is strictly normal non-zero,
    /// OR every live transitive user of the `select` is provably invariant to
    /// `+0.0` vs `-0.0` (e.g. `FCmp`, `FAbs`, `Cos`, `Exp`, `Log`, `FpToSi`,
    /// `FpToUi`, `FAdd`/`FSub` with a finite normal non-zero constant, or chains
    /// of `FAdd`/`FSub`/`FMul`/`FMad`/`FMax`/`FMin`/`Saturate`/`Round`/`Sin`/
    /// `Sqrt`/`Dot`/`Select`/`Phi` feeding such sinks). Never elides when any
    /// user reads raw sign bits (`Bitcast`), divides (`Div`/`Rcp`/`Rsqrt`),
    /// converts to f16 (`legacyF32ToF16`), takes `Frc`, or stores/samples.
    fn trim_max_min_signed_zero_guard(&mut self) -> bool {
        let n = self.insts.len();
        if n == 0 {
            return false;
        }
        let mut users: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut term_used = vec![false; n];
        for blk in &self.blocks {
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                term_used[c as usize] = true;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v {
                        users[src as usize].push(id);
                    }
                });
            }
        }
        let is_finite_nonzero_fconst = |v: V| -> bool {
            let V::Const(k) = v else { return false };
            let Const::Float(bits) = self.consts[k as usize].1 else {
                return false;
            };
            let exp = bits & 0x7F80_0000;
            exp != 0 && exp != 0x7F80_0000
        };
        let min_pos = f64::from(f32::MIN_POSITIVE);
        let range_nonzero = |v: V| -> bool {
            self.f32_finite_range(v, 6)
                .is_some_and(|(lo, hi)| lo >= min_pos || hi <= -min_pos)
        };

        let mut repl: Vec<Option<V>> = vec![None; n];
        let mut changed = false;

        for blk in &self.blocks {
            for &sel_id in &blk.body {
                let Some((r, a, b)) = self.match_max_min_zero_guard(sel_id) else {
                    continue;
                };
                if term_used[sel_id as usize] {
                    continue;
                }
                let mut can_elide = range_nonzero(a) || range_nonzero(b);
                if !can_elide {
                    // Bounded DFS over all transitive users of `sel_id`.
                    let mut stack = vec![sel_id];
                    let mut visited = HashSet::new();
                    visited.insert(sel_id);
                    let mut all_safe = true;
                    while let Some(cur) = stack.pop() {
                        if visited.len() > 64 {
                            all_safe = false;
                            break;
                        }
                        for &uid in &users[cur as usize] {
                            if term_used[uid as usize] {
                                all_safe = false;
                                break;
                            }
                            let cur_v = V::Inst(cur);
                            let action = match &self.insts[uid as usize].op {
                                // Float comparisons treat +0.0 and -0.0 identically.
                                Op::Cmp(p, _, _) if *p <= 15 => 0u8,
                                // Float-to-int conversions map both +0.0 and -0.0 to 0.
                                Op::Cast(Cast::FpToSi | Cast::FpToUi, _) => 0,
                                Op::Bin(Bin::Add | Bin::Sub, x, y)
                                | Op::BinStrict(Bin::Add | Bin::Sub, x, y) => {
                                    let other_nonzero = (*x == cur_v && is_finite_nonzero_fconst(*y))
                                        || (*y == cur_v && is_finite_nonzero_fconst(*x));
                                    if other_nonzero { 0 } else { 1 }
                                }
                                Op::Bin(Bin::Mul, _, _) | Op::BinStrict(Bin::Mul, _, _) => 1,
                                Op::Select(c, _, _) if *c != cur_v => 1,
                                Op::Phi(_) => 1,
                                Op::Call(fid, args) => match self.funcs[*fid as usize].name.as_str() {
                                    "dx.op.isSpecialFloat.f32" => 0,
                                    "dx.op.unary.f32" if args.len() >= 2 => match self.int_k(args[0]) {
                                        // FAbs, Cos, Exp, Log: bit-identical for +0.0 and -0.0.
                                        Some((32, 6 | 12 | 21 | 23)) => 0,
                                        // Saturate, Sin, Sqrt, Round_*: only sign of zero can differ.
                                        Some((32, 7 | 13 | 24 | 26..=29)) => 1,
                                        _ => 2,
                                    },
                                    "dx.op.binary.f32"
                                        if args.len() >= 3
                                            && matches!(self.int_k(args[0]), Some((32, 35 | 36))) =>
                                    {
                                        1
                                    }
                                    "dx.op.tertiary.f32"
                                        if args.len() >= 4 && self.int_k(args[0]) == Some((32, 46)) =>
                                    {
                                        if args[3] != cur_v && is_finite_nonzero_fconst(args[3]) {
                                            0
                                        } else {
                                            1
                                        }
                                    }
                                    "dx.op.dot2.f32" | "dx.op.dot3.f32" | "dx.op.dot4.f32" => 1,
                                    _ => 2,
                                },
                                _ => 2,
                            };
                            match action {
                                0 => {} // Terminal safe sink
                                1 => {
                                    if visited.insert(uid) {
                                        stack.push(uid);
                                    }
                                }
                                _ => {
                                    all_safe = false;
                                    break;
                                }
                            }
                        }
                        if !all_safe {
                            break;
                        }
                    }
                    can_elide = all_safe;
                }
                if can_elide {
                    repl[sel_id as usize] = Some(r);
                    changed = true;
                }
            }
        }
        if !changed {
            return false;
        }
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut self.insts[id as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// True if every set bit in 32-bit mask `strong` is guaranteed set in `weak`
    /// (`(strong & !weak) == 0`), proven syntactically.
    fn u32_bits_subset(&self, strong: V, weak: V, depth: u32) -> bool {
        if strong == weak {
            return true;
        }
        if self.int_k(strong) == Some((32, 0)) || self.int_k(weak) == Some((32, 0xFFFF_FFFF)) {
            return true;
        }
        if depth == 0 {
            return false;
        }
        if let V::Inst(si) = strong {
            match self.insts[si as usize].op {
                Op::Bin(Bin::And, a, b) => {
                    if self.u32_bits_subset(a, weak, depth - 1)
                        || self.u32_bits_subset(b, weak, depth - 1)
                    {
                        return true;
                    }
                }
                Op::Select(_, t, f) => {
                    if self.u32_bits_subset(t, weak, depth - 1)
                        && self.u32_bits_subset(f, weak, depth - 1)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        if let V::Inst(wi) = weak
            && let Op::Bin(Bin::Or, a, b) = self.insts[wi as usize].op
        {
            return self.u32_bits_subset(strong, a, depth - 1)
                || self.u32_bits_subset(strong, b, depth - 1);
        }
        false
    }

    /// True if boolean `strong` logically implies boolean `weak`
    /// (`strong == true => weak == true`), proven syntactically.
    fn cond_implies(&self, strong: V, weak: V, depth: u32) -> bool {
        if strong == weak {
            return true;
        }
        if self.int_k(strong).is_some_and(|k| k.1 == 0)
            || self.int_k(weak).is_some_and(|k| k.1 != 0)
        {
            return true;
        }
        if depth == 0 {
            return false;
        }
        let V::Inst(si) = strong else { return false };
        // Lane-pair guard implication: `((w_strong & m) != 0) => ((w_weak & m) != 0)`
        // whenever `w_strong` is a bitwise subset of `w_weak`.
        if let V::Inst(wi) = weak
            && let Op::Cmp(pred::NE, sa, sb) = self.insts[si as usize].op
            && let Op::Cmp(pred::NE, wa, wb) = self.insts[wi as usize].op
        {
            let s_nz = if self.int_k(sb) == Some((32, 0)) {
                Some(sa)
            } else if self.int_k(sa) == Some((32, 0)) {
                Some(sb)
            } else {
                None
            };
            let w_nz = if self.int_k(wb) == Some((32, 0)) {
                Some(wa)
            } else if self.int_k(wa) == Some((32, 0)) {
                Some(wb)
            } else {
                None
            };
            if let (Some(V::Inst(smi)), Some(V::Inst(wmi))) = (s_nz, w_nz)
                && let Op::Bin(Bin::And, s0, s1) = self.insts[smi as usize].op
                && let Op::Bin(Bin::And, w0, w1) = self.insts[wmi as usize].op
            {
                let sub = (s1 == w1 && self.u32_bits_subset(s0, w0, 6))
                    || (s1 == w0 && self.u32_bits_subset(s0, w1, 6))
                    || (s0 == w1 && self.u32_bits_subset(s1, w0, 6))
                    || (s0 == w0 && self.u32_bits_subset(s1, w1, 6));
                if sub {
                    return true;
                }
            }
        }
        match self.insts[si as usize].op {
            Op::Bin(Bin::And, a, b) => {
                self.cond_implies(a, weak, depth - 1) || self.cond_implies(b, weak, depth - 1)
            }
            Op::Select(c, t, f) => {
                if self.int_k(f).is_some_and(|k| k.1 == 0) {
                    self.cond_implies(c, weak, depth - 1) || self.cond_implies(t, weak, depth - 1)
                } else if self.int_k(t).is_some_and(|k| k.1 == 0) {
                    self.cond_implies(f, weak, depth - 1)
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// True if call `f` is a total, side-effect-free ALU intrinsic that never
    /// reads memory, descriptors, constant buffers, or wave state.
    fn is_pure_alu_call(&self, f: u32) -> bool {
        matches!(
            self.funcs[f as usize].name.as_str(),
            "dx.op.unary.f32"
                | "dx.op.binary.f32"
                | "dx.op.tertiary.f32"
                | "dx.op.unary.i32"
                | "dx.op.binary.i32"
                | "dx.op.unaryBits.i32"
                | "dx.op.quaternary.i32"
                | "dx.op.legacyF16ToF32"
                | "dx.op.legacyF32ToF16"
                | "dx.op.dot2.f32"
                | "dx.op.dot3.f32"
                | "dx.op.dot4.f32"
                | "dx.op.isSpecialFloat.f32"
        )
    }

    /// Eliminates intermediate guarded `select(g, new, old)` instructions whose
    /// `old` (or `new`) arm can never be observed: if every transitive use of
    /// `s` flows exclusively through total, side-effect-free ALU instructions
    /// into the `true` arm of `select(g', ..., ...)` where `g' => g` (and never
    /// reaches any load, store, handle, wave op, phi, or branch condition),
    /// then `s` is equivalent to `new` (and symmetrically `old` when absorbed
    /// under the `false` arm of `g => g'`).
    fn sink_guarded_selects(&mut self) -> bool {
        let n = self.insts.len();
        if n == 0 {
            return false;
        }
        let mut users: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut term_used = vec![false; n];
        let mut selects: Vec<u32> = Vec::new();
        for blk in &self.blocks {
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                term_used[c as usize] = true;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                let op = &self.insts[id as usize].op;
                if matches!(op, Op::Select(..))
                    && self.tags.get(&id) != Some(&super::Tag::Clamp)
                {
                    selects.push(id);
                }
                for_each_operand(op, |v| {
                    if let V::Inst(src) = v {
                        let list = &mut users[src as usize];
                        if list.last().copied() != Some(id) {
                            list.push(id);
                        }
                    }
                });
            }
        }
        if selects.is_empty() {
            return false;
        }

        // Compute per-block dominating branch facts `(cond, is_true)` so any user
        // (including memory loads/stores/atomics and phi incoming edges) living under
        // a dominating `CondBr(c, ...)` that proves `g == want_true` absorbs `select(g, ...)`.
        let nb = self.blocks.len();
        let mut inst_block = vec![usize::MAX; n];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &id in blk.phis.iter().chain(&blk.body) {
                inst_block[id as usize] = b;
            }
        }
        let tree = self.dominator_tree();
        let mut dom_visited = vec![false; nb];
        let mut tin = vec![0u32; nb];
        let mut tout = vec![0u32; nb];
        let mut block_facts: Vec<Vec<(V, bool)>> = vec![Vec::new(); nb];
        let mut dfs_stack: Vec<(usize, bool, Vec<(V, bool)>)> = Vec::with_capacity(nb * 2);
        let mut timer = 0u32;
        if nb > 0 {
            dfs_stack.push((0, false, Vec::new()));
        }
        while let Some((b, exit, facts)) = dfs_stack.pop() {
            if exit {
                tout[b] = timer;
                continue;
            }
            if dom_visited[b] {
                continue;
            }
            dom_visited[b] = true;
            timer += 1;
            tin[b] = timer;
            dfs_stack.push((b, true, Vec::new()));
            let term = self.blocks[b].term;
            for &child in &tree.children[b] {
                let mut cf = facts.clone();
                if let Some(Term::CondBr(cond, bt, bf)) = term
                    && bt != bf
                {
                    if child == bt && tree.preds[bt].len() == 1 {
                        cf.push((cond, true));
                    } else if child == bf && tree.preds[bf].len() == 1 {
                        cf.push((cond, false));
                    }
                }
                dfs_stack.push((child, false, cf));
            }
            block_facts[b] = facts;
        }
        let strictly_dominates = |a: usize, b: usize| -> bool {
            a < nb && b < nb && a != b && tin[a] > 0 && tin[b] > tin[a] && tout[b] <= tout[a]
        };
        let fact_proves = |b: usize, g: V, want_true: bool| -> bool {
            if b >= nb || !dom_visited[b] {
                return false;
            }
            block_facts[b].iter().any(|&(fc, is_true)| {
                if want_true {
                    is_true && self.cond_implies(fc, g, 6)
                } else {
                    !is_true && self.cond_implies(g, fc, 6)
                }
            })
        };

        let is_total_alu_or_safe_tex = |inst_id: u32, uv: V| -> bool {
            match &self.insts[inst_id as usize].op {
                Op::Bin(op, ..) | Op::BinStrict(op, ..) => {
                    !matches!(op, Bin::UDiv | Bin::SDiv | Bin::URem)
                }
                Op::FDivArcp(..)
                | Op::Cast(..)
                | Op::Cmp(..)
                | Op::Select(..)
                | Op::Extract(..) => true,
                Op::Call(fid, args) => {
                    if self.is_pure_alu_call(*fid) {
                        return true;
                    }
                    // Read-only hardware-bounds-checked texture ops already execute
                    // unconditionally on inactive lanes; sinking a guard through
                    // coordinate/LOD/cmp operands (NEVER the resource or sampler
                    // handle!) is exact when every extract of the result is absorbed
                    // under an equal or stronger guard.
                    match self.funcs[*fid as usize].name.as_str() {
                        "dx.op.sampleLevel.f32"
                        | "dx.op.sampleCmpLevelZero.f32"
                        | "dx.op.sampleGrad.f32" => {
                            args.len() >= 3 && args[1] != uv && args[2] != uv
                        }
                        "dx.op.textureLoad.f32" | "dx.op.textureLoad.i32" => {
                            args.len() >= 2 && args[1] != uv
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        };

        // Helper: `waveActiveBallot(bit)` whose sole use is `extract(b, 0)` masked by
        // `And(..., exec_word)` where `(exec_word & lane_mask) != 0` implies `g` (when
        // `want_true`), so inactive lanes' `bit` is masked out to 0 and unobservable.
        let ballot_masked_by_g = |ballot_id: u32, g: V, want_true: bool| -> bool {
            if !want_true {
                return false;
            }
            let Op::Call(fid, _) = &self.insts[ballot_id as usize].op else {
                return false;
            };
            if self.funcs[*fid as usize].name != "dx.op.waveActiveBallot" {
                return false;
            }
            if term_used[ballot_id as usize] || users[ballot_id as usize].is_empty() {
                return false;
            }
            // Extract `g` as `cmp NE (And(g_word, lane_mask), 0)`.
            let V::Inst(gi) = g else { return false };
            let Op::Cmp(pred::NE, ga, gb) = self.insts[gi as usize].op else {
                return false;
            };
            let g_nz = if self.int_k(gb) == Some((32, 0)) {
                ga
            } else if self.int_k(ga) == Some((32, 0)) {
                gb
            } else {
                return false;
            };
            let V::Inst(gmi) = g_nz else { return false };
            let Op::Bin(Bin::And, gm0, gm1) = self.insts[gmi as usize].op else {
                return false;
            };
            let is_lane_bit_mask = |v: V| -> bool {
                let V::Inst(id) = v else { return false };
                let Op::Bin(Bin::Shl, one, lane) = self.insts[id as usize].op else {
                    return false;
                };
                if self.int_k(one) != Some((32, 1)) {
                    return false;
                }
                matches!(
                    lane,
                    V::Inst(li) if matches!(
                        &self.insts[li as usize].op,
                        Op::Call(lf, _) if self.funcs[*lf as usize].name == "dx.op.waveGetLaneIndex"
                    )
                )
            };
            let g_exec_word = if is_lane_bit_mask(gm1) {
                gm0
            } else if is_lane_bit_mask(gm0) {
                gm1
            } else {
                return false;
            };
            // Every user of `ballot_id` must be `Extract(_, 0)`, and every user of that
            // extract must be `Bin(And, extract, mask)` where `mask` is a bitwise subset
            // of `g_exec_word` (the EXEC word inside `g`).
            users[ballot_id as usize].iter().all(|&ex_id| {
                if term_used[ex_id as usize] || users[ex_id as usize].is_empty() {
                    return false;
                }
                if !matches!(self.insts[ex_id as usize].op, Op::Extract(_, 0)) {
                    return false;
                }
                let ex_v = V::Inst(ex_id);
                users[ex_id as usize].iter().all(|&and_id| {
                    if let Op::Bin(Bin::And, aa, ab) = self.insts[and_id as usize].op {
                        let other = if aa == ex_v {
                            ab
                        } else if ab == ex_v {
                            aa
                        } else {
                            return false;
                        };
                        self.u32_bits_subset(other, g_exec_word, 6)
                    } else {
                        false
                    }
                })
            })
        };

        let mut seen_stamp = vec![0u32; n];
        let mut cur_stamp = 0u32;
        let mut work = Vec::with_capacity(64);
        let mut all_uses_absorbed = |start: u32, g: V, want_true: bool| -> bool {
            if term_used[start as usize] || users[start as usize].is_empty() {
                return false;
            }
            let g_def_blk = match g {
                V::Inst(gi) => inst_block[gi as usize],
                _ => usize::MAX,
            };
            cur_stamp = cur_stamp.wrapping_add(1);
            if cur_stamp == 0 {
                seen_stamp.fill(0);
                cur_stamp = 1;
            }
            work.clear();
            work.push(start);
            seen_stamp[start as usize] = cur_stamp;
            let mut visited_cnt = 1usize;
            while let Some(u) = work.pop() {
                if term_used[u as usize] {
                    return false;
                }
                let uv = V::Inst(u);
                for &usr in &users[u as usize] {
                    let usr_op = &self.insts[usr as usize].op;
                    if let Op::Phi(inc) = usr_op {
                        let phi_absorbed = !inc.is_empty()
                            && inc.iter().all(|&(val, pb)| {
                                val != uv || fact_proves(pb, g, want_true)
                            });
                        if phi_absorbed {
                            continue;
                        }
                        if g_def_blk != usize::MAX
                            && strictly_dominates(g_def_blk, inst_block[usr as usize])
                        {
                            if seen_stamp[usr as usize] != cur_stamp {
                                if visited_cnt >= 4096 {
                                    return false;
                                }
                                seen_stamp[usr as usize] = cur_stamp;
                                visited_cnt += 1;
                                work.push(usr);
                            }
                            continue;
                        }
                        return false;
                    } else if fact_proves(inst_block[usr as usize], g, want_true) {
                        continue;
                    }
                    if let Op::Select(g2, st, sf) = *usr_op {
                        let absorbed = if want_true {
                            st == uv && g2 != uv && sf != uv && self.cond_implies(g2, g, 6)
                        } else {
                            sf == uv && g2 != uv && st != uv && self.cond_implies(g, g2, 6)
                        };
                        if absorbed {
                            continue;
                        }
                    }
                    if want_true
                        && let Op::Bin(Bin::And, ba, bb) = *usr_op
                        && self.int_bits(self.insts[usr as usize].ty) == Some(1)
                    {
                        let other = if ba == uv && bb != uv {
                            Some(bb)
                        } else if bb == uv && ba != uv {
                            Some(ba)
                        } else {
                            None
                        };
                        if other.is_some_and(|o| self.cond_implies(o, g, 6)) {
                            continue;
                        }
                    }
                    if ballot_masked_by_g(usr, g, want_true) {
                        continue;
                    }
                    if !is_total_alu_or_safe_tex(usr, uv) {
                        return false;
                    }
                    if seen_stamp[usr as usize] != cur_stamp {
                        if visited_cnt >= 4096 {
                            return false;
                        }
                        seen_stamp[usr as usize] = cur_stamp;
                        visited_cnt += 1;
                        work.push(usr);
                    }
                }
            }
            true
        };

        let mut repl: Vec<Option<V>> = vec![None; n];
        let mut partial: Vec<(u32, V, V)> = Vec::new();
        let mut any = false;
        for s in selects {
            let Op::Select(g, t, f) = self.insts[s as usize].op else {
                continue;
            };
            if all_uses_absorbed(s, g, true) {
                repl[s as usize] = Some(t);
                any = true;
            } else if all_uses_absorbed(s, g, false) {
                repl[s as usize] = Some(f);
                any = true;
            } else {
                // Partial per-use sinking: even if one external user keeps `s` alive,
                // bypass `s` at direct absorbed uses (e.g. `bitcast` chains whose own
                // uses are all absorbed under `g`, or dominated blocks/select arms).
                let sv = V::Inst(s);
                for &usr in &users[s as usize] {
                    let ub = inst_block[usr as usize];
                    match self.insts[usr as usize].op {
                        Op::Phi(_) => {}
                        Op::Select(g2, st, sf) => {
                            if st == sv && g2 != sv && sf != sv && self.cond_implies(g2, g, 6) {
                                partial.push((usr, sv, t));
                            } else if sf == sv
                                && g2 != sv
                                && st != sv
                                && self.cond_implies(g, g2, 6)
                            {
                                partial.push((usr, sv, f));
                            } else if fact_proves(ub, g, true) || all_uses_absorbed(usr, g, true) {
                                partial.push((usr, sv, t));
                            } else if fact_proves(ub, g, false) || all_uses_absorbed(usr, g, false)
                            {
                                partial.push((usr, sv, f));
                            }
                        }
                        _ => {
                            if fact_proves(ub, g, true) {
                                partial.push((usr, sv, t));
                            } else if fact_proves(ub, g, false) {
                                partial.push((usr, sv, f));
                            } else if is_total_alu_or_safe_tex(usr, sv) {
                                if all_uses_absorbed(usr, g, true) {
                                    partial.push((usr, sv, t));
                                } else if all_uses_absorbed(usr, g, false) {
                                    partial.push((usr, sv, f));
                                }
                            }
                        }
                    }
                }
            }
        }
        if !any && partial.is_empty() {
            return false;
        }
        for (usr, sv, rep) in partial {
            if repl[usr as usize].is_some() {
                continue;
            }
            let r = resolve(&repl, rep);
            match &mut self.insts[usr as usize].op {
                Op::Select(_, st, sf) => {
                    if *st == sv {
                        *st = r;
                        any = true;
                    } else if *sf == sv {
                        *sf = r;
                        any = true;
                    }
                }
                op => {
                    map_operands(op, |v| {
                        if v == sv {
                            any = true;
                            r
                        } else {
                            v
                        }
                    });
                }
            }
        }
        if !any {
            return false;
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&i| repl[i as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// Whether `i` is an unguarded 32-bit integer phi/select that can carry
    /// float bits directly when every use reinterprets it as a float.
    fn float_join_candidate(&self, i: u32) -> bool {
        let inst = &self.insts[i as usize];
        self.int_bits(inst.ty) == Some(32)
            && matches!(inst.op, Op::Phi(_) | Op::Select(..))
            && !self.tags.contains_key(&i)
    }

    /// If `v` is an `i32` whose bits mean a float (`bitcast float -> i32`,
    /// a 32-bit constant, or undef), returns how to spell that float value.
    fn float_input(&self, v: V, int_ty: Ty, float_ty: Ty) -> Option<FloatInput> {
        if !matches!(self.types[float_ty.0 as usize], TypeDef::Float) {
            return None;
        }
        match v {
            V::Inst(b) => {
                let inst = &self.insts[b as usize];
                if inst.ty == int_ty
                    && let Op::Cast(Cast::Bitcast, src) = inst.op
                    && self.type_of(src) == float_ty
                {
                    Some(FloatInput::Value(src))
                } else {
                    None
                }
            }
            V::Const(c) => {
                let ty = self.type_of(v);
                if ty != int_ty || self.int_bits(ty) != Some(32) {
                    return None;
                }
                match self.consts[c as usize].1 {
                    Const::Int(x) => Some(FloatInput::Bits(x as u32)),
                    Const::Undef => Some(FloatInput::Undef),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn materialize_float_input(&mut self, input: FloatInput, float_ty: Ty) -> V {
        match input {
            FloatInput::Value(v) => v,
            FloatInput::Bits(bits) => self.f32(bits),
            FloatInput::Undef => self.undef(float_ty),
        }
    }

    /// Carry a float value through an `i32` phi/select instead of bitcasting
    /// every input to `i32` and then bitcasting the result back to float.
    ///
    /// Only a phi/select whose every input is `bitcast float -> i32` (or a
    /// 32-bit constant, read with the same bits) and whose every use is
    /// `bitcast i32 -> float` is changed. `bitcast` is a bit-preserving
    /// bijection and phi/select choose a whole value, so moving the bitcast
    /// past them is exact for every bit pattern, including NaN payloads and
    /// signed zeros; no instruction is re-ordered across any side effect.
    /// Guarded (tagged) selects are left alone.
    fn float_through_phi_select(&mut self) -> bool {
        let n = self.insts.len();
        if n == 0 {
            return false;
        }
        let mut bad = vec![false; n];
        // Intrusive lists of the float-bitcast users of each join candidate.
        let mut head = vec![u32::MAX; n];
        let mut next = vec![u32::MAX; n];
        for b in 0..self.blocks.len() {
            if let Some(Term::CondBr(V::Inst(c), _, _)) = self.blocks[b].term
                && self.float_join_candidate(c)
            {
                bad[c as usize] = true;
            }
            for &uid in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                let inst = &self.insts[uid as usize];
                // Only `bitcast <i32> -> float` reinterprets a join as a float.
                let bc = if matches!(self.types[inst.ty.0 as usize], TypeDef::Float) {
                    match inst.op {
                        Op::Cast(Cast::Bitcast, V::Inst(src)) => Some(src),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(src) = bc
                    && self.float_join_candidate(src)
                {
                    next[uid as usize] = head[src as usize];
                    head[src as usize] = uid;
                }
                // A join stays an i32 unless every operand use is one of
                // those direct float bitcasts. Terminator uses are marked
                // above; any other operand use (phi incoming, select arm,
                // store, call argument, integer op, other cast) disqualifies.
                for_each_operand(&inst.op, |v| {
                    if let V::Inst(j) = v
                        && self.float_join_candidate(j)
                        && bc != Some(j)
                    {
                        bad[j as usize] = true;
                    }
                });
            }
        }
        // Collect in block/instruction order so the result is deterministic.
        let mut changes: Vec<(u32, Ty, Vec<u32>)> = Vec::new();
        for b in 0..self.blocks.len() {
            for &p in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                if !self.float_join_candidate(p)
                    || bad[p as usize]
                    || head[p as usize] == u32::MAX
                {
                    continue;
                }
                let mut target_ty: Option<Ty> = None;
                let mut users = Vec::new();
                let mut u = head[p as usize];
                while u != u32::MAX {
                    let ty = self.insts[u as usize].ty;
                    if !matches!(self.types[ty.0 as usize], TypeDef::Float) {
                        target_ty = None;
                        break;
                    }
                    match target_ty {
                        None => target_ty = Some(ty),
                        Some(t) if t == ty => {}
                        _ => {
                            target_ty = None;
                            break;
                        }
                    }
                    users.push(u);
                    u = next[u as usize];
                }
                let Some(ty) = target_ty else {
                    continue;
                };
                let int_ty = self.insts[p as usize].ty;
                let inputs_ok = match &self.insts[p as usize].op {
                    Op::Phi(inc) => inc
                        .iter()
                        .all(|&(v, _)| self.float_input(v, int_ty, ty).is_some()),
                    Op::Select(_, t, f) => {
                        self.float_input(*t, int_ty, ty).is_some()
                            && self.float_input(*f, int_ty, ty).is_some()
                    }
                    _ => false,
                };
                if inputs_ok {
                    changes.push((p, ty, users));
                }
            }
        }
        if changes.is_empty() {
            return false;
        }
        let mut repl: Vec<Option<V>> = vec![None; n];
        let mut removed = vec![false; n];
        for (p, ty, users) in changes {
            let int_ty = self.insts[p as usize].ty;
            let op = self.insts[p as usize].op.clone();
            match op {
                Op::Phi(inc) => {
                    let mut new_inc = Vec::with_capacity(inc.len());
                    for (v, from) in inc {
                        let input = self.float_input(v, int_ty, ty).unwrap();
                        let v = self.materialize_float_input(input, ty);
                        new_inc.push((v, from));
                    }
                    self.insts[p as usize].op = Op::Phi(new_inc);
                }
                Op::Select(c, t, f) => {
                    let ti = self.float_input(t, int_ty, ty).unwrap();
                    let fi = self.float_input(f, int_ty, ty).unwrap();
                    let t = self.materialize_float_input(ti, ty);
                    let f = self.materialize_float_input(fi, ty);
                    self.insts[p as usize].op = Op::Select(c, t, f);
                }
                _ => unreachable!(),
            }
            self.insts[p as usize].ty = ty;
            for u in users {
                repl[u as usize] = Some(V::Inst(p));
                removed[u as usize] = true;
            }
        }
        for b in 0..self.blocks.len() {
            if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                self.blocks[b].term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        for b in 0..self.blocks.len() {
            let ids: Vec<u32> = self.blocks[b]
                .phis
                .iter()
                .chain(&self.blocks[b].body)
                .copied()
                .collect();
            for id in ids {
                map_operands(&mut self.insts[id as usize].op, |v| resolve(&repl, v));
            }
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&i| !removed[i as usize]);
        }
        true
    }

    /// What kind of instruction `i` is for merging.
    fn class(&self, effects: &[Effect], i: u32) -> Effect {
        match &self.insts[i as usize].op {
            Op::Bin(..)
            | Op::BinStrict(..)
            | Op::FDivArcp(..)
            | Op::Cast(..)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Gep(..) => Effect::Pure,
            Op::Load(p) => {
                // A constant table reads the same whatever is stored.
                let base = match *p {
                    V::Inst(g) => match &self.insts[g as usize].op {
                        Op::Gep(_, base, _) => *base,
                        _ => *p,
                    },
                    _ => *p,
                };
                match base {
                    V::Global(g) if self.globals[g as usize].init.is_some() => Effect::Pure,
                    _ => Effect::Reads,
                }
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => Effect::Writes,
            Op::Phi(_) => Effect::Lanes,
            Op::Call(f, _) => effects[*f as usize],
        }
    }

    fn key(&self, i: u32) -> Option<Key> {
        let inst = &self.insts[i as usize];
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                // Integer sums, products and bit operations whichever way
                // round; float ones as written (which NaN an operation of
                // two NaNs gives is the hardware's choice by operand).
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && self.int_bits(inst.ty).is_some();
                let (a, b) = if commutes && b < a {
                    (*b, *a)
                } else {
                    (*a, *b)
                };
                Key::Bin(*op as u8, a, b)
            }
            Op::BinStrict(op, a, b) => Key::Bin(0x40 | *op as u8, *a, *b),
            Op::FDivArcp(a, b) => Key::Bin(0x80 | Bin::SDiv as u8, *a, *b),
            Op::Cast(op, v) => Key::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => Key::Cmp(*p, *a, *b),
            Op::Select(c, t, f) => Key::Select(*c, *t, *f),
            Op::Extract(a, n) => Key::Extract(*a, *n),
            Op::Call(f, args) => {
                let name = self.funcs[*f as usize].name.as_str();
                if name == "dx.op.binary.i32"
                    && args.len() == 3
                    && self
                        .int_k(args[0])
                        .is_some_and(|(_, opc)| (37..=40).contains(&opc))
                    && args[2] < args[1]
                {
                    Key::Call(*f, vec![args[0], args[2], args[1]])
                } else if name == "dx.op.binary.f32"
                    && args.len() == 3
                    && self
                        .int_k(args[0])
                        .is_some_and(|(_, opc)| matches!(opc, 35 | 36))
                    && args[2] < args[1]
                    && (self.is_non_nan_f32(args[1], 4) || self.is_non_nan_f32(args[2], 4))
                {
                    Key::Call(*f, vec![args[0], args[2], args[1]])
                } else if name == "dx.op.tertiary.f32"
                    && args.len() == 4
                    && self.int_k(args[0]) == Some((32, 46))
                    && args[2] < args[1]
                    && (self.is_non_nan_f32(args[1], 4) || self.is_non_nan_f32(args[2], 4))
                {
                    Key::Call(*f, vec![args[0], args[2], args[1], args[3]])
                } else {
                    Key::Call(*f, args.clone())
                }
            }
            Op::Gep(ty, p, idx) => Key::Gep(*ty, *p, idx.clone()),
            Op::Load(p) => Key::Load(*p),
            _ => return None,
        })
    }

    /// [`FOLD`], [`REUSE`], [`FACTS`] and [`LOADS`]: one walk over the
    /// dominator tree. Returns whether anything changed.
    fn merge(&mut self, passes: u32) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let effects = self.effects();
        let tree = self.dominator_tree();
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut changed = false;
        // Joins of one value: until none is left (one gone can leave
        // another with one value).
        if passes & FOLD != 0 {
            let mut again = true;
            while again {
                again = false;
                for &b in &tree.order {
                    for &p in &self.blocks[b].phis {
                        if repl[p as usize].is_some() {
                            continue;
                        }
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            continue;
                        };
                        let mut one = None;
                        let mut same = true;
                        for &(v, _) in incoming {
                            let v = resolve(&repl, v);
                            if v == V::Inst(p) {
                                continue;
                            }
                            match one {
                                None => one = Some(v),
                                Some(o) if o == v => {}
                                Some(_) => same = false,
                            }
                        }
                        if let (true, Some(v)) = (same, one) {
                            repl[p as usize] = Some(v);
                            again = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        // The values every path to the block being walked has computed
        // (those of the blocks above it in the tree, and its own so far).
        let mut known: HashMap<Key, V> = HashMap::new();
        // The reads of the block being walked since its last store.
        let mut read: HashMap<Key, V> = HashMap::new();
        // Same-block wave operations (active lane mask is invariant across
        // memory writes/barriers; cleared only on pixel-shader `discard`).
        let mut wave_seen: HashMap<Key, V> = HashMap::new();
        let mut rfl_in_block: HashSet<u32> = HashSet::new();
        // Instructions defined in the non-loop entry block before any `discard`
        // execute once with all wave lanes active, so their wave-broadcast
        // results are wave-uniform across the entire shader.
        let mut entry_wave_ok = vec![false; self.insts.len()];
        if tree.preds[0].is_empty() {
            for &id in &self.blocks[0].body {
                if let Op::Call(f, _) = self.insts[id as usize].op
                    && self.funcs[f as usize].name == "dx.op.discard"
                {
                    break;
                }
                entry_wave_ok[id as usize] = true;
            }
        }
        // On Wave32, compute a full-depth O(N) wave-uniformity table so long
        // uniform scalar chains (e.g. `CS_ScreenProbes_ActivateRays`, 460+
        // redundant `waveReadLaneFirst.i32` calls beyond depth 6) fold cleanly
        // without changing Wave64 output.
        let wave32_uniform_inst = if crate::emit::host_max_wave() < 64 {
            self.compute_wave32_uniform_table(&tree)
        } else {
            Vec::new()
        };
        // Protect `OI-005`/`OI-006`/`OI-008` `waveReadLaneFirst.i32` barriers
        // that intentionally isolate `getDimensions` or `nonUniformIndex = true`
        // heap handles from uniform `rawBufferLoad` / `sample` handles so
        // `amdxc64.dll` never merges their descriptors.
        let mut rfl_protected = vec![false; self.insts.len()];
        {
            let mut mark_work: Vec<(V, u8)> = Vec::new();
            for blk in &self.blocks {
                for &id in &blk.body {
                    let Op::Call(f, args) = &self.insts[id as usize].op else {
                        continue;
                    };
                    let name = self.funcs[*f as usize].name.as_str();
                    if name == "dx.op.getDimensions" && args.len() >= 2 {
                        mark_work.push((args[1], 8));
                    } else if name == "dx.op.createHandleFromHeap"
                        && args.len() >= 4
                        && self.int_k(args[3]).is_some_and(|(_, k)| k != 0)
                    {
                        mark_work.push((args[1], 6));
                    }
                }
            }
            while let Some((v, depth)) = mark_work.pop() {
                let V::Inst(id) = v else { continue };
                if rfl_protected[id as usize] {
                    continue;
                }
                if let Op::Call(f, _) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32"
                {
                    rfl_protected[id as usize] = true;
                    continue;
                }
                if depth == 0 {
                    continue;
                }
                for_each_operand(&self.insts[id as usize].op, |op_v| {
                    mark_work.push((op_v, depth - 1));
                });
            }
        }
        // Protect `dx.op.legacyF16ToF32` widenings that directly feed typed
        // `d16` UAV stores (`dx.op.bufferStore.f32` / `dx.op.textureStore.f32`).
        // `amdxc64.dll` pattern-matches `bufferStore.f32(legacyF16ToF32(...))`
        // back to `buffer_store_d16_format_*`; eliminating that final widening
        // lowers to 32-bit `buffer_store_format_*` which corrupts
        // `R16G16B16A16_UINT`/`SINT` typed UAVs (saturating f32 bit patterns to
        // `0xFFFF`/`0x7FFF`, e.g. `compute_graph_ops:CS_ClampOperation` facial
        // deformer tensors). Intermediate f16 roundtrips remain eligible to fold.
        let mut d16_store_widen = vec![false; self.insts.len()];
        for blk in &self.blocks {
            for &id in &blk.body {
                let Op::Call(f, args) = &self.insts[id as usize].op else {
                    continue;
                };
                let name = self.funcs[*f as usize].name.as_str();
                let val_range = if name == "dx.op.bufferStore.f32" && args.len() >= 8 {
                    4..8
                } else if name == "dx.op.textureStore.f32" && args.len() >= 9 {
                    5..9
                } else {
                    continue;
                };
                for &val in &args[val_range] {
                    let mut cur = val;
                    for _ in 0..4 {
                        let V::Inst(ci) = cur else { break };
                        if let Op::Cast(Cast::Bitcast, inner) = self.insts[ci as usize].op {
                            cur = inner;
                        } else {
                            break;
                        }
                    }
                    if let V::Inst(wi) = cur
                        && let Op::Call(wf, wargs) = &self.insts[wi as usize].op
                        && self.funcs[*wf as usize].name == "dx.op.legacyF16ToF32"
                    {
                        d16_store_widen[wi as usize] = true;
                        if wargs.len() == 2
                            && let V::Inst(li) = wargs[1]
                            && let Op::Bin(Bin::LShr, _, sh) = self.insts[li as usize].op
                            && self.int_k(sh) == Some((32, 16))
                        {
                            d16_store_widen[li as usize] = true;
                        }
                    }
                }
            }
        }
        let mut facts = Facts::default();
        let (yes, no) = (self.bool(true), self.bool(false));
        enum Step {
            Enter(usize),
            Leave(Vec<Key>, Learned),
        }
        let mut steps = vec![Step::Enter(0)];
        while let Some(step) = steps.pop() {
            let b = match step {
                Step::Enter(b) => b,
                Step::Leave(keys, learned) => {
                    for k in keys {
                        known.remove(&k);
                    }
                    for v in learned.bits {
                        facts.bits.remove(&v);
                    }
                    for k in learned.compares {
                        facts.compares.remove(&k);
                    }
                    for (pair, prev) in learned.fcmp_undo.into_iter().rev() {
                        match prev {
                            Some(m) => {
                                facts.fcmp_masks.insert(pair, m);
                            }
                            None => {
                                facts.fcmp_masks.remove(&pair);
                            }
                        }
                    }
                    continue;
                }
            };
            let mut added = Vec::new();
            // Reached from one block alone, by one side of its branch: the
            // condition is that side's, here and in every block below.
            let mut learned = Learned::default();
            if passes & FACTS != 0
                && let [p] = tree.preds[b][..]
                && let Some(Term::CondBr(c, t, f)) = self.blocks[p].term
                && t != f
            {
                self.learn(resolve(&repl, c), b == t, &mut facts, &mut learned, 8);
            }
            let known_bit = |facts: &Facts, v: V| match facts.bits.get(&v) {
                Some(true) => yes,
                Some(false) => no,
                None => v,
            };
            read.clear();
            wave_seen.clear();
            rfl_in_block.clear();
            // Two joins of the same values from the same blocks are one.
            if passes & REUSE != 0 && self.blocks[b].phis.len() > 1 {
                let mut joins: HashMap<Vec<(usize, V)>, V> = HashMap::new();
                for &p in &self.blocks[b].phis {
                    if repl[p as usize].is_some() {
                        continue;
                    }
                    let ty = self.insts[p as usize].ty;
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        continue;
                    };
                    let mut key: Vec<(usize, V)> = incoming
                        .iter()
                        .map(|&(v, from)| (from, resolve(&repl, v)))
                        .collect();
                    key.sort();
                    // The type too: an undefined value of one type is not
                    // that of another.
                    key.push((ty.0 as usize, V::Global(u32::MAX)));
                    match joins.get(&key) {
                        Some(&first) => {
                            repl[p as usize] = Some(first);
                            changed = true;
                        }
                        None => {
                            joins.insert(key, V::Inst(p));
                        }
                    }
                }
            }
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = Vec::with_capacity(body.len());
            for i in body {
                map_operands(&mut self.insts[i as usize].op, |v| {
                    let v = resolve(&repl, v);
                    let bit = known_bit(&facts, v);
                    changed |= bit != v;
                    bit
                });
                if let Op::Cmp(p, x, y) = self.insts[i as usize].op {
                    if let Some(&holds) = facts.compares.get(&(p, x, y)) {
                        repl[i as usize] = Some(if holds { yes } else { no });
                        changed = true;
                        continue;
                    }
                    if p <= 15 {
                        let pair = (self.norm_fcmp_val(x), self.norm_fcmp_val(y));
                        if let Some(&allowed) = facts.fcmp_masks.get(&pair) {
                            if (allowed & p) == 0 {
                                repl[i as usize] = Some(no);
                                changed = true;
                                continue;
                            }
                            if (allowed & !p & 15) == 0 {
                                repl[i as usize] = Some(yes);
                                changed = true;
                                continue;
                            }
                        }
                    }
                }
                if passes & FOLD != 0
                    && let Some(v) = self.simplify(i, &mut changed, d16_store_widen[i as usize])
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                // `dx.op.waveReadLaneFirst.i32(118, x)` is a no-op when `x` is
                // provably wave-uniform across active lanes (or already the
                // result of a same-block `waveReadLaneFirst`), except on
                // `OI-005`/`OI-006`/`OI-008` protected handle barriers.
                if passes & FOLD != 0
                    && !rfl_protected[i as usize]
                    && let Op::Call(f, args) = &self.insts[i as usize].op
                    && self.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32"
                    && args.len() == 2
                    && self.int_k(args[0]) == Some((32, 118))
                {
                    let arg = args[1];
                    let same_block_rfl = matches!(arg, V::Inst(ai) if rfl_in_block.contains(&ai));
                    let arg_table_uniform = !wave32_uniform_inst.is_empty()
                        && (matches!(arg, V::Const(_))
                            || matches!(arg, V::Inst(ai) if wave32_uniform_inst[ai as usize]));
                    if same_block_rfl
                        || arg_table_uniform
                        || self.is_wave_uniform(arg, &entry_wave_ok, 6)
                    {
                        repl[i as usize] = Some(arg);
                        changed = true;
                        continue;
                    }
                }
                let class = self.class(&effects, i);
                if passes & REUSE != 0
                    && class == Effect::Pure
                    && let Some(key) = self.key(i)
                {
                    if let Some(&first) = known.get(&key) {
                        repl[i as usize] = Some(first);
                        changed = true;
                        continue;
                    }
                    known.insert(key.clone(), V::Inst(i));
                    added.push(key);
                }
                // Reads of memory (cleared on stores) and wave operations (same
                // active lane mask within the block unless a pixel `discard`
                // demotes lanes).
                if passes & LOADS != 0
                    && class == Effect::Reads
                    && let Some(key) = self.key(i)
                {
                    if let Some(&first) = read.get(&key) {
                        repl[i as usize] = Some(first);
                        changed = true;
                        continue;
                    }
                    read.insert(key, V::Inst(i));
                } else if passes & LOADS != 0
                    && class == Effect::Lanes
                    && !rfl_protected[i as usize]
                    && let Some(key) = self.key(i)
                {
                    if let Some(&first) = wave_seen.get(&key) {
                        repl[i as usize] = Some(first);
                        changed = true;
                        continue;
                    }
                    wave_seen.insert(key, V::Inst(i));
                }
                if !rfl_protected[i as usize]
                    && let Op::Call(f, args) = &self.insts[i as usize].op
                    && self.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32"
                    && args.len() == 2
                    && self.int_k(args[0]) == Some((32, 118))
                {
                    rfl_in_block.insert(i);
                }
                if class == Effect::Writes {
                    read.clear();
                    if let Op::Call(f, _) = self.insts[i as usize].op
                        && self.funcs[f as usize].name == "dx.op.discard"
                    {
                        wave_seen.clear();
                        rfl_in_block.clear();
                    }
                }
                kept.push(i);
            }
            self.blocks[b].body = kept;
            if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                let c = known_bit(&facts, resolve(&repl, c));
                self.blocks[b].term = Some(Term::CondBr(c, t, f));
            }
            steps.push(Step::Leave(added, learned));
            for &c in tree.children[b].iter().rev() {
                steps.push(Step::Enter(c));
            }
        }
        if !changed {
            return false;
        }
        // Everything that read a replaced value reads its replacement
        // (joins read values from blocks walked after them).
        for blk in &mut self.blocks {
            blk.phis.retain(|&p| repl[p as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// [`FOLD`]: a branch on a constant goes one way. The side not taken
    /// loses the branching block's values at its joins, and so do the joins
    /// of blocks that nothing reaches any more. Returns whether a branch
    /// changed.
    fn prune(&mut self) -> bool {
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                continue;
            };
            // Both sides one block: two edges into it, left as they are.
            if t == f {
                continue;
            }
            let Some((_, k)) = self.int_k(c) else {
                continue;
            };
            let (taken, not) = if k != 0 { (t, f) } else { (f, t) };
            self.blocks[b].term = Some(Term::Br(taken));
            changed = true;
            for n in 0..self.blocks[not].phis.len() {
                let p = self.blocks[not].phis[n];
                if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                    incoming.retain(|&(_, from)| from != b);
                }
            }
        }
        if !changed {
            return false;
        }
        let reached = self.reached();
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for (_, blk) in blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &p in &blk.phis {
                if let Op::Phi(incoming) = &mut insts[p as usize].op {
                    incoming.retain(|&(_, from)| reached[from]);
                }
            }
        }
        true
    }

    /// Whether instruction `i` must stay whatever reads it.
    fn has_effect(&self, effects: &[Effect], i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            Op::Call(f, _) => effects[*f as usize] == Effect::Writes,
            _ => false,
        }
    }

    /// [`DEAD`]: keeps the instructions with an effect, the branch
    /// conditions, and what they read, transitively; the rest leave their
    /// blocks. Blocks no branch reaches are emptied (they are not written).
    fn drop_dead(&mut self) {
        let effects = self.effects();
        let reached = self.reached();
        let mut live = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |live: &mut [bool], work: &mut Vec<u32>, v: V| {
            if let V::Inst(i) = v
                && !live[i as usize]
            {
                live[i as usize] = true;
                work.push(i);
            }
        };
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                if self.has_effect(&effects, i) {
                    mark(&mut live, &mut work, V::Inst(i));
                }
            }
            if let Some(Term::CondBr(c, ..)) = blk.term {
                mark(&mut live, &mut work, c);
            }
        }
        while let Some(i) = work.pop() {
            for_each_operand(&self.insts[i as usize].op, |v| {
                mark(&mut live, &mut work, v)
            });
        }
        for (b, blk) in self.blocks.iter_mut().enumerate() {
            if reached[b] {
                blk.body.retain(|&i| live[i as usize]);
                blk.phis.retain(|&i| live[i as usize]);
            } else {
                blk.body.clear();
                blk.phis.clear();
            }
        }
        self.drop_unused_functions();
        self.drop_unused_tables();
    }

    /// See [`Usage`]: over the blocks reached from the entry.
    pub(crate) fn usage(&self) -> Usage {
        let mut u = Usage::default();
        let reached = self.reached();
        let wide = |ty: Ty| self.types[ty.0 as usize] == TypeDef::Int(64);
        // The first field of a handle's annotation: its kind, with the UAV
        // bit; the second: the component type and count.
        let annotation = |h: V| -> Option<(i64, i64)> {
            let V::Inst(a) = h else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            if self.funcs[*f as usize].name != "dx.op.annotateHandle" {
                return None;
            }
            let V::Const(props) = *args.get(2)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return None;
            };
            match (
                &self.consts[fields[0] as usize].1,
                &self.consts[fields[1] as usize].1,
            ) {
                (Const::Int(kind), Const::Int(components)) => Some((*kind, *components)),
                _ => None,
            }
        };
        for (_, blk) in self.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &i in blk.phis.iter().chain(&blk.body) {
                let inst = &self.insts[i as usize];
                u.int64 |= wide(inst.ty);
                for_each_operand(&inst.op, |v| u.int64 |= wide(self.type_of(v)));
                let Op::Call(f, args) = &inst.op else {
                    continue;
                };
                let name = self.funcs[*f as usize].name.as_str();
                let name = name.strip_prefix("dx.op.").unwrap_or(name);
                if name.starts_with("wave") || name.starts_with("quad") {
                    u.wave_ops = true;
                } else if name == "createHandleFromHeap" {
                    match args.get(2).and_then(|&s| self.int_k(s)) {
                        Some((_, 0)) => u.heap_views = true,
                        _ => u.heap_samplers = true,
                    }
                } else if name.starts_with("atomic") && name.ends_with(".i64") {
                    u.atomic64 = true;
                } else if name.starts_with("textureLoad") || name.starts_with("bufferLoad") {
                    u.typed_uav_loads |= args.get(1).and_then(|&h| annotation(h)).is_none_or(
                        |(kind, components)| kind & 0x1000 != 0 && components >> 8 & 0xff > 1,
                    );
                }
            }
        }
        u
    }

    /// A constant table no remaining load reads leaves the module (the
    /// validator refuses an internal declaration nothing uses). Shared
    /// memory stays declared whether it is read or not.
    fn drop_unused_tables(&mut self) {
        let mut used: Vec<bool> = self.globals.iter().map(|g| g.init.is_none()).collect();
        if used.iter().all(|&u| u) {
            return;
        }
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Global(g) = v {
                        used[g as usize] = true;
                    }
                });
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Global(g)) = md {
                used[*g as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.globals.retain(|_| {
            old += 1;
            used[old - 1]
        });
        let renumber = |v: V| match v {
            V::Global(g) if used[g as usize] => V::Global(new[g as usize]),
            v => v,
        };
        for inst in &mut self.insts {
            map_operands(&mut inst.op, renumber);
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, v) = md {
                *v = renumber(*v);
            }
        }
    }

    /// Declarations no remaining call names leave the module (the validator
    /// refuses an external function nothing uses); the others keep their
    /// order, so `main` stays function 0.
    fn drop_unused_functions(&mut self) {
        let mut used: Vec<bool> = self.funcs.iter().map(|f| f.body).collect();
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                if let Op::Call(f, _) = self.insts[i as usize].op {
                    used[f as usize] = true;
                }
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                used[*f as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.funcs.retain(|_| {
            old += 1;
            used[old - 1]
        });
        self.func_ids = self
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i as u32))
            .collect();
        // Instructions that left their block keep a stale number: nothing
        // reads them again.
        for inst in &mut self.insts {
            if let Op::Call(f, _) = &mut inst.op
                && used[*f as usize]
            {
                *f = new[*f as usize];
            }
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                *f = new[*f as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `main` with one block and a function of each kind of effect.
    struct Kit {
        m: Module,
        b: usize,
        pure: V,
        reads: V,
        writes: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let pure = m.function("dx.op.binary.i32", fty, Some(Attr::ReadNone), false);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            pure,
            reads,
            writes,
        }
    }

    fn body(m: &Module, b: usize) -> usize {
        m.blocks[b].body.len()
    }

    #[test]
    fn unread_results_without_effect_are_dropped() {
        let Kit {
            mut m,
            b,
            pure,
            reads,
            writes,
        } = kit();
        let (one, two) = (m.i32(1), m.i32(2));
        let used = m.call(b, reads, vec![one, two]);
        let dead = m.call(b, reads, vec![two, one]);
        let chain = m.bin(b, Bin::Add, dead, one);
        let _unread = m.call(b, pure, vec![chain, two]);
        // A store's result is unread and stays, with what it reads.
        let kept = m.bin(b, Bin::Add, used, two);
        m.call(b, writes, vec![kept, one]);
        m.terminate(b, Term::Ret);
        m.optimise(DEAD);
        assert_eq!(body(&m, b), 3, "the load, the add and the store");
        m.write();
    }

    #[test]
    fn branch_conditions_and_phi_cycles() {
        let Kit {
            mut m,
            b,
            reads,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let (zero, one) = (m.i32(0), m.i32(1));
        let (head, exit) = (m.new_block(), m.new_block());
        m.terminate(b, Term::Br(head));
        // A counter that decides the branch, and a register that only
        // feeds itself round the loop.
        let count = m.phi(head, i32t);
        let idle = m.phi(head, i32t);
        let next = m.bin(head, Bin::Add, count, one);
        let idle_next = m.call(head, reads, vec![idle, one]);
        let more = m.cmp(head, pred::IULT, next, one);
        m.terminate(head, Term::CondBr(more, head, exit));
        m.set_phi(count, vec![(zero, b), (next, head)]);
        m.set_phi(idle, vec![(zero, b), (idle_next, head)]);
        m.call(exit, writes, vec![zero, one]);
        m.terminate(exit, Term::Ret);
        m.optimise(DEAD);
        assert_eq!(m.blocks[head].phis.len(), 1, "the counter");
        assert_eq!(body(&m, head), 2, "the step and the test");
        assert_eq!(body(&m, exit), 1);
        m.write();
    }

    #[test]
    fn wave_operations_have_no_effect_of_their_own() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let first = k.m.function(
            "dx.op.waveReadLaneFirst.i32",
            fty,
            Some(Attr::NoUnwind),
            false,
        );
        let barrier =
            k.m.function("dx.op.barrier", fty, Some(Attr::NoDuplicate), false);
        let one = k.m.i32(1);
        k.m.call(k.b, first, vec![one, one]);
        k.m.call(k.b, barrier, vec![one, one]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(DEAD);
        assert_eq!(body(&k.m, k.b), 1, "the barrier");
        // The declarations nothing calls any more are gone, and the call
        // that stayed names its function by the new number.
        let names: Vec<&str> = k.m.funcs.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["main", "dx.op.barrier"]);
        let Op::Call(f, _) = k.m.insts[k.m.blocks[k.b].body[0] as usize].op else {
            panic!("a call");
        };
        assert_eq!(k.m.funcs[f as usize].name, "dx.op.barrier");
        k.m.write();
    }

    /// The operands of each store left in block `b`.
    fn stores(m: &Module, b: usize) -> Vec<Vec<V>> {
        m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match &m.insts[i as usize].op {
                Op::Call(g, args) if m.funcs[*g as usize].name.contains("Store") => {
                    Some(args.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn constants_and_identities_fold() {
        let Kit {
            mut m,
            b,
            reads,
            writes,
            ..
        } = kit();
        let (i32t, f32t) = (m.int(32), m.float());
        let (zero, one, all) = (m.i32(0), m.i32(1), m.i32(u32::MAX));
        let x = m.call(b, reads, vec![one, one]);
        // x + 0, -1 & x, x >> 0, x * 1, x | x: all x.
        let a = m.bin(b, Bin::Add, x, zero);
        let a = m.bin(b, Bin::And, all, a);
        let a = m.bin(b, Bin::LShr, a, zero);
        let a = m.bin(b, Bin::Mul, a, one);
        let a = m.bin(b, Bin::Or, a, a);
        // There and back.
        let f = m.cast(b, Cast::Bitcast, a, f32t);
        let a = m.cast(b, Cast::Bitcast, f, i32t);
        // Constants: (262168 >> 16) & 127 = 4, 7 & 31 = 7, -8 >>s 1 = -4.
        let k = m.i32(262168);
        let sixteen = m.i32(16);
        let k = m.bin(b, Bin::LShr, k, sixteen);
        let k127 = m.i32(127);
        let k = m.bin(b, Bin::And, k, k127);
        let minus8 = m.i32(-8i32 as u32);
        let s = m.bin(b, Bin::AShr, minus8, one);
        // A shift by the width is left alone.
        let k32 = m.i32(32);
        let wide = m.bin(b, Bin::Shl, one, k32);
        // A select between a value and itself, and on a constant.
        let c = m.cmp(b, pred::IULT, zero, one);
        let sel = m.select(b, c, a, wide);
        let same = m.select(b, c, sel, sel);
        m.call(b, writes, vec![same, k]);
        m.call(b, writes, vec![s, wide]);
        m.terminate(b, Term::Ret);
        m.optimise(FOLD | DEAD);
        assert_eq!(body(&m, b), 4, "the read, the wide shift and two stores");
        let four = m.i32(4);
        let minus4 = m.i32(-4i32 as u32);
        let stores = stores(&m, b);
        assert_eq!(stores, [vec![x, four], vec![minus4, wide]]);
        m.write();
    }

    #[test]
    fn empty_edge_blocks_fold_into_their_predecessor() {
        let Kit { mut m, b, writes, .. } = kit();
        let i32t = m.int(32);
        let one = m.i32(1);
        let cond = m.cmp(b, pred::EQ, one, one);
        let (edge, other, join) = (m.new_block(), m.new_block(), m.new_block());
        let (v1, v2) = (m.i32(11), m.i32(22));
        m.terminate(b, Term::CondBr(cond, edge, other));
        m.terminate(edge, Term::Br(join));
        // Keep `other` non-empty so only the trampoline can fold.
        m.call(other, writes, vec![v2, one]);
        m.terminate(other, Term::Br(join));
        let phi = m.phi(join, i32t);
        m.set_phi(phi, vec![(v1, edge), (v2, other)]);
        m.call(join, writes, vec![phi, one]);
        m.terminate(join, Term::Ret);

        assert!(m.fold_empty_edges());
        match m.blocks[b].term {
            Some(Term::CondBr(_, x, y)) => {
                assert_eq!((x, y), (join, other));
            }
            _ => panic!("entry must branch straight to the join"),
        }
        match m.blocks[edge].term {
            Some(Term::Ret) => {}
            _ => panic!("the folded trampoline is unreachable"),
        }
        let V::Inst(phi_i) = phi else { panic!("phi"); };
        let Op::Phi(inc) = &m.insts[phi_i as usize].op else {
            panic!("phi");
        };
        let mut ps: Vec<usize> = inc.iter().map(|&(_, q)| q).collect();
        ps.sort();
        let mut want = vec![b, other];
        want.sort();
        assert_eq!(ps, want);
        assert_eq!(inc.iter().find(|&&(_, q)| q == other).unwrap().0, v2);
        assert_eq!(inc.iter().find(|&&(_, q)| q == b).unwrap().0, v1);
        m.write();
    }

    #[test]
    fn empty_edge_fold_keeps_a_predecessor_already_in_the_phi() {
        let Kit { mut m, b, writes, .. } = kit();
        let i32t = m.int(32);
        let one = m.i32(1);
        let cond = m.cmp(b, pred::EQ, one, one);
        let (edge, join) = (m.new_block(), m.new_block());
        let (v1, v2) = (m.i32(11), m.i32(22));
        // The entry has a direct edge to the join as well as through `edge`.
        m.terminate(b, Term::CondBr(cond, edge, join));
        m.terminate(edge, Term::Br(join));
        let phi = m.phi(join, i32t);
        m.set_phi(phi, vec![(v1, edge), (v2, b)]);
        m.call(join, writes, vec![phi, one]);
        m.terminate(join, Term::Ret);

        assert!(!m.fold_empty_edges());
        match m.blocks[b].term {
            Some(Term::CondBr(_, x, y)) => assert_eq!((x, y), (edge, join)),
            _ => panic!("entry branch must stay"),
        }
        match m.blocks[edge].term {
            Some(Term::Br(t)) => assert_eq!(t, join),
            _ => panic!("edge block must stay"),
        }
        m.write();
    }

    #[test]
    fn empty_edge_fold_ignores_unreachable_predecessors() {
        let Kit { mut m, b, writes, .. } = kit();
        let i32t = m.int(32);
        let (edge, dead, join) = (m.new_block(), m.new_block(), m.new_block());
        let (v, one) = (m.i32(7), m.i32(1));
        m.terminate(b, Term::Br(edge));
        m.terminate(dead, Term::Br(edge));
        m.terminate(edge, Term::Br(join));
        let phi = m.phi(join, i32t);
        m.set_phi(phi, vec![(v, edge)]);
        m.call(join, writes, vec![phi, one]);
        m.terminate(join, Term::Ret);

        assert!(m.fold_empty_edges());
        match m.blocks[b].term {
            Some(Term::Br(t)) => assert_eq!(t, join),
            _ => panic!("entry must branch to the join"),
        }
        let V::Inst(phi_i) = phi else { panic!("phi"); };
        let Op::Phi(inc) = &m.insts[phi_i as usize].op else {
            panic!("phi");
        };
        assert_eq!(inc.len(), 1);
        assert_eq!(inc[0].1, b, "the unreachable predecessor must not leak into the phi");
        m.write();
    }

    #[test]
    fn floats_travel_through_joins_without_bitcasts() {
        let Kit { mut m, b, reads, writes, .. } = kit();
        let i32t = m.int(32);
        let f32t = m.float();
        let one = m.i32(1);
        let unknown = m.call(b, reads, vec![one, one]);
        let zero = m.i32(0);
        let cond = m.cmp(b, pred::NE, unknown, zero);
        let (left, right, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, left, right));
        // The constants fold to i32 bit patterns before the join pass; it
        // still knows the phi is only ever read as a float.
        let fa = m.f32(0x3f80_0000);
        let fb = m.f32(0x4000_0000);
        let ia = m.cast(left, Cast::Bitcast, fa, i32t);
        let ib = m.cast(right, Cast::Bitcast, fb, i32t);
        m.terminate(left, Term::Br(join));
        m.terminate(right, Term::Br(join));
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(ia, left), (ib, right)]);
        let f = m.cast(join, Cast::Bitcast, p, f32t);
        let zero_f = m.f32(0);
        let sum = m.bin(join, Bin::Add, f, zero_f);
        let back = m.cast(join, Cast::Bitcast, sum, i32t);
        m.call(join, writes, vec![back, one]);
        m.terminate(join, Term::Ret);
        m.optimise(ALL);

        let V::Inst(pi) = p else { panic!("phi") };
        assert_eq!(m.insts[pi as usize].ty, f32t, "the join is a float now");
        let Op::Phi(inc) = &m.insts[pi as usize].op else {
            panic!("phi")
        };
        assert!(inc.iter().any(|&(v, _)| v == fa));
        assert!(inc.iter().any(|&(v, _)| v == fb));
        let live_bitcasts = m
            .blocks
            .iter()
            .flat_map(|blk| blk.phis.iter().chain(&blk.body))
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Cast(Cast::Bitcast, _)))
            .count();
        assert_eq!(live_bitcasts, 1, "only the final float-to-bits cast remains");
        m.write();
    }

    #[test]
    fn float_join_keeps_its_integer_form_when_an_integer_use_remains() {
        let Kit { mut m, b, reads, writes, .. } = kit();
        let i32t = m.int(32);
        let f32t = m.float();
        let one = m.i32(1);
        let unknown = m.call(b, reads, vec![one, one]);
        let zero = m.i32(0);
        let cond = m.cmp(b, pred::NE, unknown, zero);
        let (left, right, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, left, right));
        let (va, vb) = (m.i32(11), m.i32(22));
        let fa = m.cast(left, Cast::Bitcast, va, f32t);
        let fb = m.cast(right, Cast::Bitcast, vb, f32t);
        let ia = m.cast(left, Cast::Bitcast, fa, i32t);
        let ib = m.cast(right, Cast::Bitcast, fb, i32t);
        m.terminate(left, Term::Br(join));
        m.terminate(right, Term::Br(join));
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(ia, left), (ib, right)]);
        let f = m.cast(join, Cast::Bitcast, p, f32t);
        // `f` is kept live by a float compare; `p` is also read as an
        // integer. The join must stay an i32 and its float bitcast cannot go.
        let zero_f = m.f32(0);
        let fc = m.cmp(join, pred::OEQ, f, zero_f);
        let picked = m.select(join, fc, p, one);
        m.call(join, writes, vec![p, picked]);
        m.terminate(join, Term::Ret);
        m.optimise(ALL);

        let V::Inst(pi) = p else { panic!("phi") };
        assert_eq!(m.insts[pi as usize].ty, i32t);
        assert!(m
            .blocks
            .iter()
            .flat_map(|blk| blk.phis.iter().chain(&blk.body))
            .any(|&i| matches!(m.insts[i as usize].op, Op::Cast(Cast::Bitcast, V::Inst(x)) if x == pi)));
        m.write();
    }

    #[test]
    fn floats_travel_through_selects_without_bitcasts() {
        let Kit { mut m, b, reads, writes, .. } = kit();
        let i32t = m.int(32);
        let f32t = m.float();
        let one = m.i32(1);
        let unknown = m.call(b, reads, vec![one, one]);
        let zero = m.i32(0);
        let cond = m.cmp(b, pred::NE, unknown, zero);
        let fa = m.f32(0x3f80_0000);
        let fb = m.f32(0x4000_0000);
        let ia = m.cast(b, Cast::Bitcast, fa, i32t);
        let ib = m.cast(b, Cast::Bitcast, fb, i32t);
        let sel = m.select(b, cond, ia, ib);
        let f = m.cast(b, Cast::Bitcast, sel, f32t);
        let zero_f = m.f32(0);
        let sum = m.bin(b, Bin::Add, f, zero_f);
        let back = m.cast(b, Cast::Bitcast, sum, i32t);
        m.call(b, writes, vec![back, one]);
        m.terminate(b, Term::Ret);
        m.optimise(ALL);

        let V::Inst(si) = sel else { panic!("select") };
        assert_eq!(m.insts[si as usize].ty, f32t, "the select is a float now");
        match &m.insts[si as usize].op {
            Op::Select(_, t, f) => {
                assert_eq!(*t, fa);
                assert_eq!(*f, fb);
            }
            _ => panic!("select"),
        }
        let live_bitcasts = m
            .blocks
            .iter()
            .flat_map(|blk| blk.phis.iter().chain(&blk.body))
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Cast(Cast::Bitcast, _)))
            .count();
        assert_eq!(live_bitcasts, 1, "only the final float-to-bits cast remains");
        m.write();
    }

    #[test]
    fn bfrev_constants_fold_and_nonconstants_stay() {
        let Kit {
            mut m, b, writes, ..
        } = kit();
        let i32t = m.int(32);
        let fty = m.func_ty(i32t, vec![i32t]);
        let bfrev = m.function("dx.op.unary.i32", fty, Some(Attr::ReadNone), false);
        let (opcode, value) = (m.i32(30), m.i32(0x1234_5678));
        let folded = m.call(b, bfrev, vec![opcode, value]);
        let unknown = m.undef(i32t);
        let dynamic = m.call(b, bfrev, vec![opcode, unknown]);
        m.call(b, writes, vec![folded, value]);
        m.call(b, writes, vec![dynamic, value]);
        m.terminate(b, Term::Ret);
        m.optimise(ALL);
        // The constant call became the reversed constant; the undef one is
        // still an integer intrinsic (no fast-math flags are involved).
        let calls: Vec<_> = m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match &m.insts[i as usize].op {
                Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.unary.i32" => {
                    Some(args.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 1, "only the nonconstant Bfrev call remains");
        let stores = stores(&m, b);
        assert_eq!(stores.len(), 2);
        let folded_value = m.int_k(stores[0][0]).expect("folded store operand").1 as u32;
        assert_eq!(folded_value, 0x1234_5678u32.reverse_bits());
        m.write();
    }

    #[test]
    fn float_arithmetic_is_not_folded() {
        let Kit {
            mut m, b, writes, ..
        } = kit();
        let f32t = m.float();
        let fty = m.func_ty(f32t, vec![f32t, f32t]);
        let input = m.function("dx.op.loadInput.f32", fty, Some(Attr::ReadNone), false);
        let (zero, one, two) = (m.f32(0), m.f32(1.0f32.to_bits()), m.f32(2.0f32.to_bits()));
        let x = m.call(b, input, vec![zero, zero]);
        let y = m.call(b, input, vec![one, one]);
        let a = m.bin(b, Bin::Add, x, zero);
        let p = m.bin(b, Bin::Mul, a, one);
        // The same sum the other way round is another instruction.
        let xy = m.bin(b, Bin::Add, x, y);
        let yx = m.bin(b, Bin::Add, y, x);
        // Constants compare here: 1 < 2, and nothing equals a NaN.
        let nan = m.f32(f32::NAN.to_bits());
        let lt = m.cmp(b, pred::OLT, one, two);
        let eq = m.cmp(b, pred::OEQ, nan, nan);
        let une = m.cmp(b, pred::UNE, nan, one);
        let sel = m.select(b, lt, xy, yx);
        let sel = m.select(b, eq, p, sel);
        let sel = m.select(b, une, sel, p);
        m.call(b, writes, vec![sel, p]);
        m.terminate(b, Term::Ret);
        m.optimise(ALL);
        // Two inputs, x + 0.0, * 1.0, x + y and the store: y + x and the
        // selects are gone.
        assert_eq!(body(&m, b), 6);
        assert_eq!(stores(&m, b), [[xy, p]]);
        m.write();
    }

    /// entry: `c = x < y`, branch to `then` or `other`, which join.
    struct Diamond {
        k: Kit,
        x: V,
        y: V,
        c: V,
        then: usize,
        other: usize,
        join: usize,
    }

    fn diamond() -> Diamond {
        let mut k = kit();
        let (one, two) = (k.m.i32(1), k.m.i32(2));
        let x = k.m.call(k.b, k.reads, vec![one, one]);
        let y = k.m.call(k.b, k.reads, vec![two, two]);
        let c = k.m.cmp(k.b, pred::IULT, x, y);
        let (then, other, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::CondBr(c, then, other));
        k.m.terminate(then, Term::Br(join));
        k.m.terminate(other, Term::Br(join));
        k.m.terminate(join, Term::Ret);
        Diamond {
            k,
            x,
            y,
            c,
            then,
            other,
            join,
        }
    }

    #[test]
    fn a_value_is_reused_below_its_block_and_not_beside_it() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    pure,
                    writes,
                    ..
                },
            x,
            y,
            then,
            other,
            join,
            ..
        } = diamond();
        // The entry's value again in a branch; a branch's value again in
        // the other branch and in the join (neither is on every path).
        let top = m.call(b, pure, vec![x, y]);
        m.call(b, writes, vec![top, top]);
        let again = m.call(then, pure, vec![x, y]);
        let side = m.bin(then, Bin::Add, y, x);
        m.call(then, writes, vec![again, side]);
        let beside = m.bin(other, Bin::Add, x, y);
        m.call(other, writes, vec![beside, beside]);
        let after = m.bin(join, Bin::Add, x, y);
        m.call(join, writes, vec![after, after]);
        m.optimise(REUSE);
        assert_eq!(stores(&m, then), [[top, side]]);
        assert_eq!(body(&m, then), 2);
        assert_eq!(body(&m, other), 2);
        assert_eq!(body(&m, join), 2);
        m.write();
    }

    #[test]
    fn a_branch_taken_says_what_its_condition_is() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            c,
            then,
            other,
            join,
        } = diamond();
        let three = m.i32(3);
        let d = m.call(b, reads, vec![three, three]);
        let d = m.cmp(b, pred::NE, d, three);
        let both = m.bin(b, Bin::And, c, d);
        // Behind the branch: the condition again (a guard), its opposite
        // comparison, and a guarded write.
        let guard = m.bin(then, Bin::And, c, d);
        let old = m.select(then, guard, x, y);
        let not = m.cmp(then, pred::IUGE, x, y);
        let new = m.select(then, not, y, old);
        m.call(then, writes, vec![new, new]);
        let kept = m.select(other, c, x, y);
        m.call(other, writes, vec![kept, kept]);
        // After the join nothing is known.
        let open = m.select(join, c, x, y);
        m.call(join, writes, vec![open, open]);
        m.optimise(FOLD | FACTS);
        // then: select(d, x, y) and the store; other: y is stored.
        assert_eq!(body(&m, then), 2);
        let V::Inst(sel) = stores(&m, then)[0][0] else {
            panic!()
        };
        assert!(matches!(m.insts[sel as usize].op, Op::Select(g, a, z) if (g, a, z) == (d, x, y)));
        assert_eq!(stores(&m, other), [[y, y]]);
        assert_eq!(body(&m, join), 2);
        let _ = both;
        m.write();

        // Both terms of an `and` that held hold behind it.
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            c,
            ..
        } = diamond();
        let three = m.i32(3);
        let d = m.call(b, reads, vec![three, three]);
        let d = m.cmp(b, pred::NE, d, three);
        let both = m.bin(b, Bin::And, c, d);
        let (inner, out) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(both, inner, out));
        let a = m.select(inner, c, x, y);
        let z = m.select(inner, d, a, y);
        m.call(inner, writes, vec![z, z]);
        m.terminate(inner, Term::Br(out));
        // Where the `and` did not hold either term may.
        let w = m.select(out, d, x, y);
        m.call(out, writes, vec![w, w]);
        m.terminate(out, Term::Ret);
        m.optimise(FOLD | FACTS);
        assert_eq!(stores(&m, inner), [[x, x]]);
        assert_eq!(body(&m, out), 2);
        m.write();
    }

    #[test]
    fn a_branch_on_a_constant_goes_one_way() {
        let Diamond {
            k: Kit {
                mut m, b, writes, ..
            },
            x,
            y,
            c,
            then,
            other,
            join,
        } = diamond();
        let i32t = m.int(32);
        // Behind the branch the same test again: its other side is never
        // run, and the join behind it has one value.
        let (deep, never, meet) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(then, Term::CondBr(c, deep, never));
        m.terminate(deep, Term::Br(meet));
        m.call(never, writes, vec![y, y]);
        m.terminate(never, Term::Br(meet));
        let p = m.phi(meet, i32t);
        m.set_phi(p, vec![(x, deep), (y, never)]);
        m.call(meet, writes, vec![p, p]);
        m.terminate(meet, Term::Br(join));
        let q = m.phi(join, i32t);
        m.set_phi(q, vec![(p, meet), (y, other)]);
        m.call(join, writes, vec![q, q]);
        m.optimise(ALL);
        assert!(matches!(m.blocks[b].term, Some(Term::CondBr(_, t, f)) if t == meet && f == join));
        // The empty forward-edge blocks are folded away entirely.
        for gone in [then, deep, other] {
            assert!(matches!(m.blocks[gone].term, Some(Term::Ret)), "block {gone}");
        }
        assert_eq!(stores(&m, meet), [[x, x]]);
        assert!(m.blocks[meet].phis.is_empty());
        assert_eq!(body(&m, never), 0, "emptied: nothing reaches it");
        let Op::Phi(incoming) = &m.insts[m.blocks[join].phis[0] as usize].op else {
            panic!()
        };
        // `other` folded into the entry, so its value now arrives from `b`.
        assert_eq!(incoming, &vec![(x, meet), (y, b)]);
        m.write();
    }

    #[test]
    fn a_read_is_reused_within_its_block_until_a_store() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            then,
            ..
        } = diamond();
        let i32t = m.int(32);
        // The entry reads (1, 1) for x: again in the entry it is x; in the
        // next block it is read again.
        let one = m.i32(1);
        let again = m.call(b, reads, vec![one, one]);
        m.call(b, writes, vec![again, y]);
        let after = m.call(b, reads, vec![one, one]);
        let twice = m.call(b, reads, vec![one, one]);
        let sum = m.bin(b, Bin::Add, after, twice);
        m.call(b, writes, vec![sum, sum]);
        let below = m.call(then, reads, vec![one, one]);
        m.call(then, writes, vec![below, below]);
        // A constant buffer cannot change: one load for the function.
        let cfty = m.func_ty(i32t, vec![i32t, i32t]);
        let cb = m.function(
            "dx.op.cbufferLoadLegacy.i32",
            cfty,
            Some(Attr::ReadOnly),
            false,
        );
        let top = m.call(b, cb, vec![one, one]);
        m.call(b, writes, vec![top, top]);
        let under = m.call(then, cb, vec![one, one]);
        m.call(then, writes, vec![under, under]);
        m.optimise(REUSE | LOADS);
        let stores = stores(&m, b);
        assert_eq!(stores[0], [x, y], "the second read is the first");
        let V::Inst(sum) = stores[1][0] else { panic!() };
        assert!(
            matches!(m.insts[sum as usize].op, Op::Bin(Bin::Add, a, z) if a == after && z == after),
            "read again after the store, once"
        );
        assert_eq!(stores[2], [top, top]);
        assert_eq!(
            super::tests::stores(&m, then),
            [vec![below, below], vec![top, top]]
        );
        m.write();
    }

    #[test]
    fn a_join_of_one_value_and_two_equal_joins() {
        let Diamond {
            k: Kit { mut m, writes, .. },
            x,
            y,
            then,
            other,
            join,
            ..
        } = diamond();
        let i32t = m.int(32);
        let one = m.phi(join, i32t);
        m.set_phi(one, vec![(x, then), (x, other)]);
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(x, then), (y, other)]);
        let q = m.phi(join, i32t);
        m.set_phi(q, vec![(y, other), (x, then)]);
        m.call(join, writes, vec![one, p]);
        let sum = m.bin(join, Bin::Add, p, q);
        m.call(join, writes, vec![sum, q]);
        m.optimise(FOLD | REUSE);
        assert_eq!(
            m.blocks[join].phis,
            [match p {
                V::Inst(i) => i,
                _ => unreachable!(),
            }]
        );
        let stores = stores(&m, join);
        assert_eq!(stores[0], [x, p]);
        assert_eq!(stores[1][1], p);
        m.write();
    }

    // ---- the passes against an interpreter, on random programs ----

    /// Runs `m` on `inputs`: the stores it makes, in order (and how it
    /// ended). Reads a value before its definition ran: a panic.
    fn run(m: &Module, inputs: &[u32]) -> Vec<(String, Vec<u64>)> {
        let mut vals: Vec<Option<u64>> = vec![None; m.insts.len()];
        let mut memory = [0u64; 16];
        let mut trace = Vec::new();
        let eval = |vals: &[Option<u64>], v: V| -> u64 {
            match v {
                V::Inst(i) => vals[i as usize].expect("a value defined before its use"),
                V::Const(c) => {
                    match (&m.consts[c as usize].1, m.int_bits(m.consts[c as usize].0)) {
                        (Const::Int(x), Some(bits)) => *x as u64 & mask(bits),
                        (Const::Float(bits), _) => u64::from(*bits),
                        _ => 0,
                    }
                }
                _ => panic!("a global or function as a value"),
            }
        };
        let (mut b, mut from) = (0usize, usize::MAX);
        for _ in 0..4000 {
            let blk = &m.blocks[b];
            // Joins take their values together, before any is assigned.
            let joined: Vec<(u32, u64)> = blk
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(incoming) = &m.insts[p as usize].op else {
                        panic!("a join")
                    };
                    let v = incoming
                        .iter()
                        .find(|x| x.1 == from)
                        .expect("a value for the edge taken");
                    (p, eval(&vals, v.0))
                })
                .collect();
            for (p, x) in joined {
                vals[p as usize] = Some(x);
            }
            for &i in &blk.body {
                let inst = &m.insts[i as usize];
                let bits = m.int_bits(inst.ty);
                let float = |x: u64| f32::from_bits(x as u32);
                let r = match &inst.op {
                    Op::Bin(op, x, y) | Op::BinStrict(op, x, y) => {
                        let (x, y) = (eval(&vals, *x), eval(&vals, *y));
                        match bits {
                            Some(bits) => {
                                let r = match op {
                                    Bin::Add => x.wrapping_add(y),
                                    Bin::Sub => x.wrapping_sub(y),
                                    Bin::Mul => x.wrapping_mul(y),
                                    Bin::And => x & y,
                                    Bin::Or => x | y,
                                    Bin::Xor => x ^ y,
                                    Bin::Shl => x << y,
                                    Bin::LShr => x >> y,
                                    Bin::AShr => (signed(bits, x) >> y) as u64,
                                    _ => panic!("no divisions here"),
                                };
                                r & mask(bits)
                            }
                            None => {
                                let (x, y) = (float(x), float(y));
                                let r = match op {
                                    Bin::Add => x + y,
                                    Bin::Sub => x - y,
                                    _ => x * y,
                                };
                                u64::from(r.to_bits())
                            }
                        }
                    }
                    Op::Cmp(p, x, y) => {
                        let wide = m.int_bits(m.type_of(*x));
                        let (x, y) = (eval(&vals, *x), eval(&vals, *y));
                        let holds = match wide {
                            Some(bits) => {
                                let (sx, sy) = (signed(bits, x), signed(bits, y));
                                match *p {
                                    pred::EQ => x == y,
                                    pred::NE => x != y,
                                    pred::IUGT => x > y,
                                    pred::IUGE => x >= y,
                                    pred::IULT => x < y,
                                    pred::IULE => x <= y,
                                    pred::SGT => sx > sy,
                                    pred::SGE => sx >= sy,
                                    pred::SLT => sx < sy,
                                    _ => sx <= sy,
                                }
                            }
                            None => {
                                let (x, y) = (float(x), float(y));
                                if x.is_nan() || y.is_nan() {
                                    p & 8 != 0
                                } else {
                                    (p & 1 != 0 && x == y)
                                        || (p & 2 != 0 && x > y)
                                        || (p & 4 != 0 && x < y)
                                }
                            }
                        };
                        u64::from(holds)
                    }
                    Op::Select(c, t, f) => {
                        if eval(&vals, *c) != 0 {
                            eval(&vals, *t)
                        } else {
                            eval(&vals, *f)
                        }
                    }
                    Op::Cast(op, x) => {
                        let from_bits = m.int_bits(m.type_of(*x));
                        let x = eval(&vals, *x);
                        match (op, from_bits, bits) {
                            (Cast::Bitcast, _, _) => x,
                            (Cast::ZExt, _, _) => x,
                            (Cast::SExt, Some(f), Some(t)) => signed(f, x) as u64 & mask(t),
                            (Cast::Trunc, _, Some(t)) => x & mask(t),
                            _ => panic!("a cast the generator does not make"),
                        }
                    }
                    Op::Call(f, args) => {
                        let a: Vec<u64> = args.iter().map(|&v| eval(&vals, v)).collect();
                        let name = m.funcs[*f as usize].name.as_str();
                        match name {
                            "dx.op.loadInput.i32" => {
                                u64::from(inputs[(a[0] ^ a[1]) as usize % inputs.len()])
                            }
                            "dx.op.binary.i32" => a[0].min(a[1]),
                            "dx.op.cbufferLoadLegacy.i32" => u64::from(
                                inputs[a[0] as usize % inputs.len()].rotate_left(a[1] as u32 & 31),
                            ),
                            "dx.op.bufferLoad.i32" => memory[(a[0] ^ a[1]) as usize % 16],
                            "dx.op.waveReadLaneFirst.i32" => a[0] ^ a[1],
                            _ => {
                                memory[a[0] as usize % 16] = a[1];
                                trace.push((name.to_owned(), a));
                                0
                            }
                        }
                    }
                    _ => panic!("an instruction the generator does not make"),
                };
                vals[i as usize] = Some(r);
            }
            from = b;
            b = match blk.term.expect("a terminator") {
                Term::Ret => {
                    trace.push(("ret".into(), Vec::new()));
                    return trace;
                }
                Term::Br(t) => t,
                Term::CondBr(c, t, f) => {
                    if eval(&vals, c) != 0 {
                        t
                    } else {
                        f
                    }
                }
            };
        }
        trace.push(("still running".into(), Vec::new()));
        trace
    }

    /// A random structured program over a few registers, as the lowering
    /// makes them: every register joined at every join, conditions tested
    /// again behind their branch, values computed again.
    struct Gen {
        k: Kit,
        rng: u64,
        regs: Vec<V>,
        conds: Vec<V>,
        cur: usize,
        input: V,
        table: V,
        wave: V,
        /// The operands of the block's last read (to read the place again,
        /// and to store to it).
        last: Option<(V, V)>,
    }

    impl Gen {
        fn next(&mut self, n: u64) -> u64 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            (self.rng >> 11) % n
        }

        fn reg(&mut self) -> V {
            let n = self.next(self.regs.len() as u64) as usize;
            self.regs[n]
        }

        /// A register or a small constant.
        fn value(&mut self) -> V {
            match self.next(4) {
                0 => {
                    let k = [0u32, 1, 2, 31, u32::MAX, 0x8000_0000, 7][self.next(7) as usize];
                    self.k.m.i32(k)
                }
                _ => self.reg(),
            }
        }

        fn cond(&mut self) -> V {
            let c = self.cur;
            let made = match self.next(6) {
                0 if !self.conds.is_empty() => {
                    let n = self.next(self.conds.len() as u64) as usize;
                    return self.conds[n];
                }
                1 if self.conds.len() > 1 => {
                    let (a, b) = (
                        self.next(self.conds.len() as u64),
                        self.next(self.conds.len() as u64),
                    );
                    let op = [Bin::And, Bin::Or, Bin::Xor][self.next(3) as usize];
                    self.k
                        .m
                        .bin(c, op, self.conds[a as usize], self.conds[b as usize])
                }
                2 if !self.conds.is_empty() => {
                    let n = self.next(self.conds.len() as u64) as usize;
                    let t = self.k.m.bool(true);
                    self.k.m.bin(c, Bin::Xor, self.conds[n], t)
                }
                _ => {
                    let p = pred::EQ + self.next(10) as u8;
                    let (x, y) = (self.reg(), self.value());
                    self.k.m.cmp(c, p, x, y)
                }
            };
            self.conds.push(made);
            made
        }

        fn statement(&mut self) {
            let c = self.cur;
            let d = self.next(self.regs.len() as u64) as usize;
            let i32t = self.k.m.int(32);
            let f32t = self.k.m.float();
            let r = match self.next(14) {
                0..=3 => {
                    let op = [Bin::Add, Bin::Sub, Bin::Mul, Bin::And, Bin::Or, Bin::Xor]
                        [self.next(6) as usize];
                    let (x, y) = (self.value(), self.value());
                    self.k.m.bin(c, op, x, y)
                }
                4 => {
                    let op = [Bin::Shl, Bin::LShr, Bin::AShr][self.next(3) as usize];
                    let x = self.value();
                    let by = self.next(32) as u32;
                    let by = self.k.m.i32(by);
                    self.k.m.bin(c, op, x, by)
                }
                5 | 6 => {
                    // A guarded write: the old value where the guard fails.
                    let g = self.cond();
                    let x = self.value();
                    self.k.m.select(self.cur, g, x, self.regs[d])
                }
                7 => {
                    let (x, y) = (self.value(), self.value());
                    let f = [self.k.pure, self.input, self.table, self.wave][self.next(4) as usize];
                    self.k.m.call(c, f, vec![x, y])
                }
                8 | 9 => {
                    let again = self.next(2) == 0;
                    let (x, y) = match self.last {
                        Some(last) if again => last,
                        _ => (self.value(), self.value()),
                    };
                    self.last = Some((x, y));
                    self.k.m.call(c, self.k.reads, vec![x, y])
                }
                10 => {
                    // A store, half the time to the place read last.
                    let (mut x, y) = (self.value(), self.value());
                    let there = self.next(2) == 0;
                    if let Some((a, b)) = self.last
                        && there
                    {
                        x = self.k.m.bin(c, Bin::Xor, a, b);
                    }
                    self.k.m.call(c, self.k.writes, vec![x, y]);
                    return;
                }
                11 => {
                    // Float arithmetic, read back as bits.
                    let (x, y) = (self.value(), self.value());
                    let (x, y) = (
                        self.k.m.cast(c, Cast::Bitcast, x, f32t),
                        self.k.m.cast(c, Cast::Bitcast, y, f32t),
                    );
                    let op = [Bin::Add, Bin::Sub, Bin::Mul][self.next(3) as usize];
                    let f = self.k.m.bin(c, op, x, y);
                    if self.next(2) == 0 {
                        let p = self.next(16) as u8;
                        let t = self.k.m.cmp(c, p, f, y);
                        self.conds.push(t);
                    }
                    self.k.m.cast(c, Cast::Bitcast, f, i32t)
                }
                12 => {
                    let g = self.cond();
                    self.k.m.cast(self.cur, Cast::ZExt, g, i32t)
                }
                _ => {
                    let x = self.value();
                    let f = self.k.m.cast(c, Cast::Bitcast, x, f32t);
                    self.k.m.cast(c, Cast::Bitcast, f, i32t)
                }
            };
            self.regs[d] = r;
        }

        fn code(&mut self, depth: u32) {
            for _ in 0..1 + self.next(6) {
                match self.next(8) {
                    0 | 1 if depth > 0 => self.branch(depth - 1),
                    2 if depth > 0 => self.repeat(depth - 1),
                    _ => self.statement(),
                }
            }
        }

        /// if / else, every register joined.
        fn branch(&mut self, depth: u32) {
            let c = self.cond();
            let i32t = self.k.m.int(32);
            let (then, other, join) = (
                self.k.m.new_block(),
                self.k.m.new_block(),
                self.k.m.new_block(),
            );
            self.k.m.terminate(self.cur, Term::CondBr(c, then, other));
            let (before, known) = (self.regs.clone(), self.conds.len());
            self.cur = then;
            self.last = None;
            self.code(depth);
            let (then_regs, then_end) = (std::mem::replace(&mut self.regs, before), self.cur);
            self.k.m.terminate(then_end, Term::Br(join));
            self.conds.truncate(known);
            self.cur = other;
            self.last = None;
            if self.next(3) != 0 {
                self.code(depth);
            }
            let other_end = self.cur;
            self.k.m.terminate(other_end, Term::Br(join));
            self.conds.truncate(known);
            for (r, &t) in then_regs.iter().enumerate() {
                let p = self.k.m.phi(join, i32t);
                self.k
                    .m
                    .set_phi(p, vec![(t, then_end), (self.regs[r], other_end)]);
                self.regs[r] = p;
            }
            self.cur = join;
            self.last = None;
        }

        /// A loop that runs at most a few times, every register joined at
        /// its head.
        fn repeat(&mut self, depth: u32) {
            let i32t = self.k.m.int(32);
            let (head, exit) = (self.k.m.new_block(), self.k.m.new_block());
            let before = self.cur;
            self.k.m.terminate(before, Term::Br(head));
            let entering = self.regs.clone();
            let joins: Vec<V> = (0..self.regs.len())
                .map(|_| self.k.m.phi(head, i32t))
                .collect();
            let count = self.k.m.phi(head, i32t);
            self.regs = joins.clone();
            let known = self.conds.len();
            self.cur = head;
            self.last = None;
            self.code(depth);
            let one = self.k.m.i32(1);
            let next = self.k.m.bin(self.cur, Bin::Add, count, one);
            let limit = 1 + self.next(3) as u32;
            let limit = self.k.m.i32(limit);
            let mut more = self.k.m.cmp(self.cur, pred::IULT, next, limit);
            if self.next(2) == 0 {
                let c = self.cond();
                more = self.k.m.bin(self.cur, Bin::And, more, c);
            }
            let latch = self.cur;
            self.k.m.terminate(latch, Term::CondBr(more, head, exit));
            for (r, &p) in joins.iter().enumerate() {
                self.k
                    .m
                    .set_phi(p, vec![(entering[r], before), (self.regs[r], latch)]);
            }
            let zero = self.k.m.i32(0);
            self.k.m.set_phi(count, vec![(zero, before), (next, latch)]);
            self.conds.truncate(known);
            self.cur = exit;
            self.last = None;
        }
    }

    fn random_program(seed: u64) -> Module {
        let mut k = kit();
        let i32t = k.m.int(32);
        let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let input =
            k.m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
        let table = k.m.function(
            "dx.op.cbufferLoadLegacy.i32",
            fty,
            Some(Attr::ReadOnly),
            false,
        );
        let wave = k.m.function(
            "dx.op.waveReadLaneFirst.i32",
            fty,
            Some(Attr::NoUnwind),
            false,
        );
        let b = k.b;
        let mut g = Gen {
            k,
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            regs: Vec::new(),
            conds: Vec::new(),
            cur: b,
            input,
            table,
            wave,
            last: None,
        };
        for r in 0..5 {
            let (x, y) = (g.k.m.i32(r), g.k.m.i32(r * 3));
            let v = g.k.m.call(b, input, vec![x, y]);
            g.regs.push(v);
        }
        g.code(3);
        g.code(2);
        // Every register is read at the end.
        for r in 0..g.regs.len() {
            let at = g.k.m.i32(r as u32);
            g.k.m.call(g.cur, g.k.writes, vec![at, g.regs[r]]);
        }
        g.k.m.terminate(g.cur, Term::Ret);
        g.k.m
    }

    #[test]
    fn every_pass_leaves_what_random_programs_store() {
        let mut removed = 0;
        for seed in 1..=400u64 {
            let plain = random_program(seed);
            let inputs: Vec<Vec<u32>> = (0..6u32)
                .map(|n| {
                    (0..7u32)
                        .map(|i| match n {
                            0 => 0,
                            1 => i,
                            2 => u32::MAX - i,
                            _ => {
                                (seed as u32 ^ n)
                                    .wrapping_mul(0x9E37_79B9)
                                    .rotate_left(i * 5)
                                    ^ (i << 28)
                            }
                        })
                        .collect()
                })
                .collect();
            let expected: Vec<_> = inputs.iter().map(|i| run(&plain, i)).collect();
            let written: usize = plain
                .blocks
                .iter()
                .map(|b| b.body.len() + b.phis.len())
                .sum();
            for passes in [
                DEAD,
                FOLD,
                REUSE,
                FACTS,
                LOADS,
                FOLD | FACTS,
                FOLD | REUSE | DEAD,
                ALL,
            ] {
                let mut m = random_program(seed);
                m.optimise(passes);
                for (i, want) in inputs.iter().zip(&expected) {
                    assert_eq!(&run(&m, i), want, "seed {seed}, passes {passes}");
                }
                if passes == ALL {
                    let left: usize = m.blocks.iter().map(|b| b.body.len() + b.phis.len()).sum();
                    removed += written - left;
                }
                m.write();
            }
        }
        // The programs are of the wasteful kind: the passes find work.
        assert!(removed > 4000, "{removed} instructions removed");
    }

    #[test]
    fn wave_read_lane_first_uniform_fold_and_same_block_reuse() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let u2ty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let wf = k.m.function("dx.op.waveReadLaneFirst.i32", u2ty, Some(Attr::NoUnwind), false);
        let gid_f = k.m.function("dx.op.groupId.i32", u2ty, Some(Attr::ReadNone), false);
        let (zero, one, two, k7, k94, k118) = (
            k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(7), k.m.i32(94), k.m.i32(118),
        );

        // 1) Constant and groupId-derived values are provably wave-uniform -> RFL folded away.
        let rfl_const = k.m.call(k.b, wf, vec![k118, one]);
        let gid = k.m.call(k.b, gid_f, vec![k94, zero]);
        let shifted = k.m.bin(k.b, Bin::Shl, gid, k7);
        let rfl_gid = k.m.call(k.b, wf, vec![k118, shifted]);

        // 1b) OI-005 barrier: `waveReadLaneFirst.i32` feeding a `nonUniformIndex = true`
        // `createHandleFromHeap` -> `getDimensions` must be preserved even on a uniform input.
        let i1t = k.m.int(1);
        let hty = k.m.named_struct("dx.types.Handle", vec![i32t]);
        let chh_ty = k.m.func_ty(hty, vec![i32t, i32t, i1t, i1t]);
        let chh_f = k.m.function("dx.op.createHandleFromHeap", chh_ty, Some(Attr::ReadNone), false);
        let gdim_ty = k.m.func_ty(i32t, vec![i32t, hty, i32t]);
        let gdim_f = k.m.function("dx.op.getDimensions", gdim_ty, Some(Attr::ReadOnly), false);
        let (k218, k72, b_false, b_true) = (k.m.i32(218), k.m.i32(72), k.m.bool(false), k.m.bool(true));
        let rfl_oi005 = k.m.call(k.b, wf, vec![k118, shifted]);
        let h_dims = k.m.call(k.b, chh_f, vec![k218, rfl_oi005, b_false, b_true]);
        let dims = k.m.call(k.b, gdim_f, vec![k72, h_dims, zero]);
        k.m.call(k.b, k.writes, vec![dims, zero]);

        // 2) Same-block divergent RFL across a memory store -> second RFL reuses first!
        let div = k.m.call(k.b, k.reads, vec![one, one]);
        let rfl_div1 = k.m.call(k.b, wf, vec![k118, div]);
        k.m.call(k.b, k.writes, vec![rfl_const, rfl_gid]);
        let rfl_div2 = k.m.call(k.b, wf, vec![k118, div]);
        let rfl_nested = k.m.call(k.b, wf, vec![k118, rfl_div2]);
        k.m.call(k.b, k.writes, vec![rfl_div1, rfl_nested]);

        // 3) Divergent branch into child block: divergent RFL on a fresh value
        // must NOT cross a divergent branch; entry-block RFL result IS uniform!
        let cond = k.m.cmp(k.b, pred::NE, div, zero);
        let then_b = k.m.new_block();
        let exit_b = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, then_b, exit_b));

        // In then_b: RFL(rfl_div1) folds away (rfl_div1 was broadcast in non-loop entry block);
        // RFL(div2) does NOT fold and stays distinct from entry block.
        let rfl_entry_bcast = k.m.call(then_b, wf, vec![k118, rfl_div1]);
        let div2 = k.m.call(then_b, k.reads, vec![two, two]);
        let rfl_child = k.m.call(then_b, wf, vec![k118, div2]);
        k.m.call(then_b, k.writes, vec![rfl_entry_bcast, rfl_child]);
        k.m.terminate(then_b, Term::Br(exit_b));
        k.m.terminate(exit_b, Term::Ret);

        k.m.optimise(ALL);

        let wf_count = |b: usize| {
            k.m.blocks[b]
                .body
                .iter()
                .filter(|&&id| {
                    matches!(&k.m.insts[id as usize].op, Op::Call(f, _)
                        if k.m.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32")
                })
                .count()
        };
        assert_eq!(wf_count(k.b), 2, "only rfl_oi005 and rfl_div1 should remain in entry block");
        assert_eq!(wf_count(then_b), 1, "rfl_entry_bcast folds, rfl_child stays");
        k.m.write();
    }

    #[test]
    fn trig_turns_range_proofs_and_standalone_cos_guard_cleanup() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let ufty = k.m.func_ty(f32t, vec![i32t, f32t]);
        let unary = k.m.function("dx.op.unary.f32", ufty, Some(Attr::ReadNone), false);
        let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
        let (k6, k7, k12, k13, k26) = (k.m.i32(6), k.m.i32(7), k.m.i32(12), k.m.i32(13), k.m.i32(26));
        let zero = k.m.f32(0);
        let two_pi = k.m.f32(std::f32::consts::TAU.to_bits());
        let qtr = k.m.f32(0.25f32.to_bits());
        let half = k.m.f32(0.5f32.to_bits());
        let f_024 = k.m.f32(0.24f32.to_bits());
        let f_0005 = k.m.f32(0.0005f32.to_bits());

        // 1) Bounded input x1 in [0.0005, 0.2405]: Round_ne(x1), zero guard, and FAbs==0.25 guard all fold away.
        let raw1 = k.m.call(k.b, k.reads, vec![k0, k0]);
        let f1 = k.m.cast(k.b, Cast::Bitcast, raw1, f32t);
        let sat1 = k.m.call(k.b, unary, vec![k7, f1]);
        let scaled = k.m.bin(k.b, Bin::Mul, sat1, f_024);
        let x1 = k.m.bin(k.b, Bin::Add, scaled, f_0005);
        let w1 = k.m.call(k.b, unary, vec![k26, x1]);
        let rp1 = k.m.bin_strict(k.b, Bin::Sub, x1, w1);
        let z1 = k.m.cmp(k.b, pred::OEQ, x1, zero);
        let p1 = k.m.select(k.b, z1, x1, rp1);
        let ang1 = k.m.bin(k.b, Bin::Mul, p1, two_pi);
        let cos1 = k.m.call(k.b, unary, vec![k12, ang1]);
        let sz1 = k.m.call(k.b, unary, vec![k6, p1]);
        let ex1 = k.m.cmp(k.b, pred::OEQ, sz1, qtr);
        let out1 = k.m.select(k.b, ex1, zero, cos1);

        // 2) Standalone Cos on unbounded x2: trim_standalone_cos_zero_guard rewrites BOTH
        // `ang2` and `sz2 = FAbs(p2)` to `rp2` so `p2` and `z2` die completely.
        let raw2 = k.m.call(k.b, k.reads, vec![k1, k1]);
        let x2 = k.m.cast(k.b, Cast::Bitcast, raw2, f32t);
        let w2 = k.m.call(k.b, unary, vec![k26, x2]);
        let rp2 = k.m.bin_strict(k.b, Bin::Sub, x2, w2);
        let z2 = k.m.cmp(k.b, pred::OEQ, x2, zero);
        let p2 = k.m.select(k.b, z2, x2, rp2);
        let ang2 = k.m.bin(k.b, Bin::Mul, p2, two_pi);
        let cos2 = k.m.call(k.b, unary, vec![k12, ang2]);
        let sz2 = k.m.call(k.b, unary, vec![k6, p2]);
        let ex2 = k.m.cmp(k.b, pred::OEQ, sz2, qtr);
        let out2 = k.m.select(k.b, ex2, zero, cos2);

        // 3) Paired Sin+Cos on unbounded x3: `p3` and `FAbs(p3)` MUST stay intact (not rewritten to `rp3`).
        let raw3 = k.m.call(k.b, k.reads, vec![k2, k2]);
        let x3 = k.m.cast(k.b, Cast::Bitcast, raw3, f32t);
        let w3 = k.m.call(k.b, unary, vec![k26, x3]);
        let rp3 = k.m.bin_strict(k.b, Bin::Sub, x3, w3);
        let z3 = k.m.cmp(k.b, pred::OEQ, x3, zero);
        let p3 = k.m.select(k.b, z3, x3, rp3);
        let ang3 = k.m.bin(k.b, Bin::Mul, p3, two_pi);
        let sin3 = k.m.call(k.b, unary, vec![k13, ang3]);
        let cos3 = k.m.call(k.b, unary, vec![k12, ang3]);
        let sz3 = k.m.call(k.b, unary, vec![k6, p3]);
        let ex3s = k.m.cmp(k.b, pred::OEQ, sz3, half);
        let ex3c = k.m.cmp(k.b, pred::OEQ, sz3, qtr);
        let out3s = k.m.select(k.b, ex3s, zero, sin3);
        let out3c = k.m.select(k.b, ex3c, zero, cos3);

        let b1 = k.m.cast(k.b, Cast::Bitcast, out1, i32t);
        let b2 = k.m.cast(k.b, Cast::Bitcast, out2, i32t);
        let b3s = k.m.cast(k.b, Cast::Bitcast, out3s, i32t);
        let b3c = k.m.cast(k.b, Cast::Bitcast, out3c, i32t);
        k.m.call(k.b, k.writes, vec![b1, b2]);
        k.m.call(k.b, k.writes, vec![b3s, b3c]);
        k.m.terminate(k.b, Term::Ret);

        k.m.optimise(ALL);

        let body = &k.m.blocks[k.b].body;
        let round_ne_cnt = body
            .iter()
            .filter(|&&id| {
                matches!(&k.m.insts[id as usize].op, Op::Call(f, a)
                    if k.m.funcs[*f as usize].name == "dx.op.unary.f32"
                        && a.len() == 2 && k.m.int_k(a[0]) == Some((32, 26)))
            })
            .count();
        let select_cnt = body
            .iter()
            .filter(|&&id| matches!(k.m.insts[id as usize].op, Op::Select(..)))
            .count();
        let fabs_cnt = body
            .iter()
            .filter(|&&id| {
                matches!(&k.m.insts[id as usize].op, Op::Call(f, a)
                    if k.m.funcs[*f as usize].name == "dx.op.unary.f32"
                        && a.len() == 2 && k.m.int_k(a[0]) == Some((32, 6)))
            })
            .count();
        assert_eq!(round_ne_cnt, 2, "x1 Round_ne folds; x2 and x3 keep Round_ne");
        assert_eq!(fabs_cnt, 2, "x1 FAbs folds; x2 uses FAbs(rp2), x3 keeps FAbs(p3)");
        assert_eq!(select_cnt, 4, "x1 drops both selects, x2 drops zero guard (1 left), x3 keeps 3 selects");
        // Verify paired Sin+Cos FAbs still consumes `p3` (the select), NOT `rp3`.
        let V::Inst(p3_id) = p3 else { unreachable!() };
        let V::Inst(sz3_id) = sz3 else { unreachable!() };
        assert!(body.contains(&p3_id), "paired Sin+Cos must keep p3");
        let Op::Call(_, ref sz3_args) = k.m.insts[sz3_id as usize].op else {
            panic!("expected FAbs call");
        };
        assert_eq!(sz3_args[1], p3, "paired Sin+Cos FAbs must stay on p3, not rp3");
        k.m.write();
    }

    #[test]
    fn legacy_f32_to_f16_exact_const_roundtrip_and_select_fold() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let f2h_ty = k.m.func_ty(i32t, vec![i32t, f32t]);
        let h2f_ty = k.m.func_ty(f32t, vec![i32t, i32t]);
        let f2h = k.m.function("dx.op.legacyF32ToF16", f2h_ty, Some(Attr::ReadNone), false);
        let h2f = k.m.function("dx.op.legacyF16ToF32", h2f_ty, Some(Attr::ReadNone), false);
        let (k0, k1, k2, k130, k131) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(130), k.m.i32(131));
        let f_half = k.m.f32(0.5f32.to_bits());
        let f_inexact = k.m.f32(0.1f32.to_bits());
        let f_one = k.m.f32(1.0f32.to_bits());
        let m_non_nan = k.m.i32(0x3BFF); // bit 14 == 0 -> exponent < 0x1F (provably non-NaN)

        // 1) Exact f16 const 0.5 -> folds to 0x3800; inexact 0.1 -> MUST stay (RNE vs RTZ).
        let h_const_exact = k.m.call(k.b, f2h, vec![k130, f_half]);
        let h_const_inexact = k.m.call(k.b, f2h, vec![k130, f_inexact]);

        // 2) Non-NaN roundtrip `f2h(h2f(x & 0x3BFF))` -> folds to `x & 0x3BFF`;
        // arbitrary `f2h(h2f(y))` (may be sNaN!) -> MUST stay.
        let r0 = k.m.call(k.b, k.reads, vec![k0, k0]);
        let masked = k.m.bin(k.b, Bin::And, r0, m_non_nan);
        let w_safe = k.m.call(k.b, h2f, vec![k131, masked]);
        let rt_safe = k.m.call(k.b, f2h, vec![k130, w_safe]);

        let r1 = k.m.call(k.b, k.reads, vec![k1, k1]);
        let w_unsafe = k.m.call(k.b, h2f, vec![k131, r1]);
        let rt_unsafe = k.m.call(k.b, f2h, vec![k130, w_unsafe]);

        // 3) Select promotion: `f2h(select(c, 1.0, h2f(masked)))` -> `select(c, 0x3C00, masked)`.
        let r2 = k.m.call(k.b, k.reads, vec![k2, k2]);
        let cond = k.m.cmp(k.b, pred::NE, r2, k0);
        let sel_f = k.m.select(k.b, cond, f_one, w_safe);
        let sel_h = k.m.call(k.b, f2h, vec![k130, sel_f]);

        k.m.call(k.b, k.writes, vec![h_const_exact, h_const_inexact]);
        k.m.call(k.b, k.writes, vec![rt_safe, rt_unsafe]);
        k.m.call(k.b, k.writes, vec![sel_h, k0]);
        k.m.terminate(k.b, Term::Ret);

        k.m.optimise(ALL);

        let f2h_cnt = k.m.blocks[k.b]
            .body
            .iter()
            .filter(|&&id| {
                matches!(&k.m.insts[id as usize].op, Op::Call(f, _)
                    if k.m.funcs[*f as usize].name == "dx.op.legacyF32ToF16")
            })
            .count();
        assert_eq!(f2h_cnt, 2, "only inexact 0.1 and potentially-NaN rt_unsafe should keep legacyF32ToF16");
        let stores = stores(&k.m, k.b);
        assert_eq!(k.m.int_k(stores[0][0]), Some((32, 0x3800)), "0.5 -> 0x3800");
        assert_eq!(stores[1][0], masked, "non-NaN roundtrip folds to masked");
        k.m.write();
    }

    #[test]
    fn empty_edge_fold_enables_second_merge_round() {
        let mut k = kit();
        let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::NE, x, k0);
        let edge_b = k.m.new_block();
        let body_b = k.m.new_block();
        let exit_b = k.m.new_block();
        // `edge_b` is an empty trampoline between `CondBr(cond, edge_b, exit_b)`
        // and `body_b`. Round 1 folds `edge_b` away; round 2's `FACTS` learns
        // `cond == true` inside `body_b` and collapses `select(cond, x, y) -> x`.
        k.m.terminate(k.b, Term::CondBr(cond, edge_b, exit_b));
        k.m.terminate(edge_b, Term::Br(body_b));
        let sel = k.m.select(body_b, cond, x, y);
        k.m.call(body_b, k.writes, vec![sel, k2]);
        k.m.terminate(body_b, Term::Br(exit_b));
        k.m.terminate(exit_b, Term::Ret);

        k.m.optimise(ALL);

        assert!(
            matches!(
                k.m.blocks[k.b].term,
                Some(Term::CondBr(c, t, f)) if c == cond && t == body_b && f == exit_b
            ),
            "empty trampoline edge_b should be folded"
        );
        let sel_cnt = k.m.blocks[body_b]
            .body
            .iter()
            .filter(|&&id| matches!(k.m.insts[id as usize].op, Op::Select(..)))
            .count();
        assert_eq!(sel_cnt, 0, "second merge round after fold_empty_edges should eliminate select");
        let st = stores(&k.m, body_b);
        assert_eq!(st[0][0], x, "select(cond, x, y) under cond==true should fold to x");
        k.m.write();
    }

    #[test]
    fn tags_apply_even_when_census_disabled() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
        let r0 = k.m.call(k.b, k.reads, vec![k0, k0]);
        let r1 = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::NE, r0, k0);
        let f0 = k.m.cast(k.b, Cast::Bitcast, r0, f32t);
        let f1 = k.m.cast(k.b, Cast::Bitcast, r1, f32t);
        let b0 = k.m.cast(k.b, Cast::Bitcast, f0, i32t);
        let b1 = k.m.cast(k.b, Cast::Bitcast, f1, i32t);
        let guard_sel = k.m.select(k.b, cond, b0, b1);
        k.m.tag(guard_sel, super::super::Tag::Guard);
        let out_f = k.m.cast(k.b, Cast::Bitcast, guard_sel, f32t);
        let out_i = k.m.cast(k.b, Cast::Bitcast, out_f, i32t);
        k.m.call(k.b, k.writes, vec![out_i, k2]);
        k.m.terminate(k.b, Term::Ret);

        let V::Inst(gid) = guard_sel else { unreachable!() };
        assert_eq!(
            k.m.tags.get(&gid),
            Some(&super::super::Tag::Guard),
            "Module::tag must record Tag::Guard even when census is disabled"
        );
        assert!(
            !k.m.float_join_candidate(gid),
            "Tag::Guard select must stay ineligible for float_through_phi_select"
        );
        k.m.optimise(ALL);
        assert_eq!(
            k.m.int_bits(k.m.insts[gid as usize].ty),
            Some(32),
            "Tag::Guard select must remain i32 regardless of census::enabled()"
        );
        k.m.write();
    }

    #[test]
    fn pure_dx_op_math_cse_and_fminmax_identities() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let ufty = k.m.func_ty(f32t, vec![i32t, f32t]);
        let bfty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        let tfty = k.m.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
        let unary = k.m.function("dx.op.unary.f32", ufty, Some(Attr::ReadNone), false);
        let binary = k.m.function("dx.op.binary.f32", bfty, Some(Attr::ReadNone), false);
        let ternary = k.m.function("dx.op.tertiary.f32", tfty, Some(Attr::ReadNone), false);
        let (one, two, k6, k7, k35, k36, k46) = (
            k.m.i32(1), k.m.i32(2), k.m.i32(6), k.m.i32(7), k.m.i32(35), k.m.i32(36), k.m.i32(46),
        );
        let raw_a = k.m.call(k.b, k.reads, vec![one, one]);
        let raw_b = k.m.call(k.b, k.reads, vec![two, two]);
        let fa = k.m.cast(k.b, Cast::Bitcast, raw_a, f32t);
        let fb = k.m.cast(k.b, Cast::Bitcast, raw_b, f32t);
        let (zero_f, nzero_f, one_f, two_f) = (
            k.m.f32(0),
            k.m.f32(0x8000_0000),
            k.m.f32(1.0f32.to_bits()),
            k.m.f32(2.0f32.to_bits()),
        );
        // 1) FMax(x, x) -> x, FAbs(-x) -> FAbs(x), Sat(Sat(x)) -> Sat(x), FMax(Sat(x), 0.0) -> Sat(x)
        let neg_a = k.m.bin(k.b, Bin::Sub, nzero_f, fa);
        let self_max = k.m.call(k.b, binary, vec![k35, neg_a, neg_a]);
        let abs_neg = k.m.call(k.b, unary, vec![k6, self_max]);
        let sat1 = k.m.call(k.b, unary, vec![k7, abs_neg]);
        let sat2 = k.m.call(k.b, unary, vec![k7, sat1]);
        let sat_max0 = k.m.call(k.b, binary, vec![k35, sat2, zero_f]);
        // 2) Nested constant FMin(FMin(fb, 2.0), 1.0) -> FMin(fb, 1.0), and commutative CSE with FMin(1.0, fb)
        let m1 = k.m.call(k.b, binary, vec![k36, fb, two_f]);
        let m2 = k.m.call(k.b, binary, vec![k36, m1, one_f]);
        let m_comm = k.m.call(k.b, binary, vec![k36, one_f, fb]);
        // 3) Commutative FMad CSE (sat1 is non-NaN): FMad(sat1, fb, one_f) == FMad(fb, sat1, one_f)
        let fma1 = k.m.call(k.b, ternary, vec![k46, sat1, fb, one_f]);
        let fma2 = k.m.call(k.b, ternary, vec![k46, fb, sat1, one_f]);
        // 4) Canonical swapped Cmp CSE: (fa < fb) == (fb > fa)
        let c1 = k.m.cmp(k.b, pred::OLT, fa, fb);
        let c2 = k.m.cmp(k.b, pred::OGT, fb, fa);
        let pick = k.m.select(k.b, c1, fma1, fma2);
        let pick2 = k.m.select(k.b, c2, m2, m_comm);

        let o1 = k.m.cast(k.b, Cast::Bitcast, sat_max0, i32t);
        let o2 = k.m.cast(k.b, Cast::Bitcast, pick, i32t);
        let o3 = k.m.cast(k.b, Cast::Bitcast, pick2, i32t);
        k.m.call(k.b, k.writes, vec![o1, o2]);
        k.m.call(k.b, k.writes, vec![o3, o3]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        // Both selects collapsed because their arms became identical via CSE!
        assert!(
            !k.m.blocks[k.b]
                .body
                .iter()
                .any(|&id| matches!(k.m.insts[id as usize].op, Op::Select(..))),
            "commutative FMad and FMin CSE should collapse both selects"
        );
        // Only ONE dx.op.binary.f32 (FMin(fb, 1.0)) should remain.
        let bin_calls = k.m.blocks[k.b]
            .body
            .iter()
            .filter(|&&id| matches!(&k.m.insts[id as usize].op, Op::Call(f, _) if k.m.funcs[*f as usize].name == "dx.op.binary.f32"))
            .count();
        assert_eq!(bin_calls, 1, "expected only FMin(fb, 1.0) to remain");
        k.m.write();
    }

    #[test]
    fn f16_widen_pack_chain_and_exact_roundtrip_simplify() {
        // Exhaustively verify f16_to_f32_bits_non_nan <-> f32_bits_as_exact_f16
        // across all 65,536 half bit patterns.
        for h in 0u32..=0xFFFF {
            let exp = (h >> 10) & 0x1F;
            let mant = h & 0x03FF;
            if exp == 31 && mant != 0 {
                assert_eq!(f16_to_f32_bits_non_nan(h), None);
                continue;
            }
            let fb = f16_to_f32_bits_non_nan(h).unwrap();
            assert_eq!(f32_bits_as_exact_f16(fb), Some(h), "roundtrip mismatch for {h:#06x}");
            let s = if h & 0x8000 != 0 { -1.0f32 } else { 1.0f32 };
            let want = match exp {
                0 => s * (mant as f32) * 2.0f32.powi(-24),
                31 => s * f32::INFINITY,
                _ => s * (1.0 + (mant as f32) / 1024.0) * 2.0f32.powi(exp as i32 - 15),
            };
            assert_eq!(fb, want.to_bits(), "bit mismatch for {h:#06x}");
        }

        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let f16_to_32_ty = k.m.func_ty(f32t, vec![i32t, i32t]);
        let f32_to_16_ty = k.m.func_ty(i32t, vec![i32t, f32t]);
        let ufty = k.m.func_ty(f32t, vec![i32t, f32t]);
        let widen = k.m.function("dx.op.legacyF16ToF32", f16_to_32_ty, Some(Attr::ReadNone), false);
        let narrow = k.m.function("dx.op.legacyF32ToF16", f32_to_16_ty, Some(Attr::ReadNone), false);
        let unary = k.m.function("dx.op.unary.f32", ufty, Some(Attr::ReadNone), false);
        let (one, two, k16, k130, k131, k6) = (
            k.m.i32(1), k.m.i32(2), k.m.i32(16), k.m.i32(130), k.m.i32(131), k.m.i32(6),
        );
        let (kffff, khi) = (k.m.i32(0xFFFF), k.m.i32(0xFFFF_0000));
        let raw = k.m.call(k.b, k.reads, vec![one, one]);
        let old = k.m.call(k.b, k.reads, vec![two, two]);

        // 1) Packed high/low half write -> widen: `legacyF16ToF32(or(and(old, 0xFFFF0000), narrow(fabs(widen(raw)))))`
        //    must collapse straight to `fabs(widen(raw))`!
        let f0 = k.m.call(k.b, widen, vec![k131, raw]);
        let fa = k.m.call(k.b, unary, vec![k6, f0]);
        let n0 = k.m.call(k.b, narrow, vec![k130, fa]);
        let old_hi = k.m.bin(k.b, Bin::And, old, khi);
        let packed_lo = k.m.bin(k.b, Bin::Or, old_hi, n0);
        let roundtrip_lo = k.m.call(k.b, widen, vec![k131, packed_lo]);

        // 2) Packed high half write -> lshr 16 -> widen: collapses straight to `fa`!
        let old_lo = k.m.bin(k.b, Bin::And, old, kffff);
        let n0_hi = k.m.bin(k.b, Bin::Shl, n0, k16);
        let packed_hi = k.m.bin(k.b, Bin::Or, old_lo, n0_hi);
        let extracted_hi = k.m.bin(k.b, Bin::LShr, packed_hi, k16);
        let roundtrip_hi = k.m.call(k.b, widen, vec![k131, extracted_hi]);

        // 3) Constant f16 `0xBC00` (-1.0) folds directly to `-1.0f32`.
        let kbc00 = k.m.i32(0xBC00);
        let c_neg1 = k.m.call(k.b, widen, vec![k131, kbc00]);

        // 4) Non-f16 arbitrary f32 rounded through `narrow` then `widen` MUST stay!
        let arb_f = k.m.cast(k.b, Cast::Bitcast, old, f32t);
        let arb_h = k.m.call(k.b, narrow, vec![k130, arb_f]);
        let arb_back = k.m.call(k.b, widen, vec![k131, arb_h]);

        let out1 = k.m.cast(k.b, Cast::Bitcast, roundtrip_lo, i32t);
        let out2 = k.m.cast(k.b, Cast::Bitcast, roundtrip_hi, i32t);
        let out3 = k.m.cast(k.b, Cast::Bitcast, c_neg1, i32t);
        let out4 = k.m.cast(k.b, Cast::Bitcast, arb_back, i32t);
        k.m.call(k.b, k.writes, vec![out1, out2]);
        k.m.call(k.b, k.writes, vec![out3, out4]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        let st = stores(&k.m, k.b);
        assert_eq!(st[0][0], st[0][1], "low and high exact roundtrips both collapse to fabs(widen(raw))");
        assert_eq!(k.m.int_k(st[1][0]), Some((32, u64::from((-1.0f32).to_bits()))));
        let narrow_left = k.m.blocks[k.b]
            .body
            .iter()
            .filter(|&&id| matches!(&k.m.insts[id as usize].op, Op::Call(f, _) if k.m.funcs[*f as usize].name == "dx.op.legacyF32ToF16"))
            .count();
        assert_eq!(narrow_left, 1, "only arbitrary f32->f16->f32 roundtrip stays");
        k.m.write();
    }

    #[test]
    fn d16_typed_store_preserves_legacy_f16_to_f32_widen() {
        // Mirror `compute_graph_ops:CS_ClampOperation`: intermediate
        // `FMax -> legacyF32ToF16 -> legacyF16ToF32 -> FMin` MUST still fold
        // so `FMax -> FMin` fuses into `v_maxmin_num_f32`, while the final
        // `legacyF16ToF32` feeding `dx.op.bufferStore.f32` / `textureStore.f32`
        // (through lower.rs's float->i32->float bitcasts and packed-half shifts)
        // MUST stay so `amdxc64.dll` emits `buffer_store_d16_format_*`.
        let mut k = kit();
        let (i32t, i8t, f32t, void) = (k.m.int(32), k.m.int(8), k.m.float(), k.m.void());
        let i8p = k.m.ptr(i8t);
        let hty = k.m.named_struct("dx.types.Handle", vec![i8p]);
        let f16_to_32_ty = k.m.func_ty(f32t, vec![i32t, i32t]);
        let f32_to_16_ty = k.m.func_ty(i32t, vec![i32t, f32t]);
        let bfty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        let buf_store_ty = k.m.func_ty(
            void,
            vec![i32t, hty, i32t, i32t, f32t, f32t, f32t, f32t, i8t],
        );
        let tex_store_ty = k.m.func_ty(
            void,
            vec![i32t, hty, i32t, i32t, i32t, f32t, f32t, f32t, f32t, i8t],
        );
        let widen = k.m.function("dx.op.legacyF16ToF32", f16_to_32_ty, Some(Attr::ReadNone), false);
        let narrow = k.m.function("dx.op.legacyF32ToF16", f32_to_16_ty, Some(Attr::ReadNone), false);
        let binf = k.m.function("dx.op.binary.f32", bfty, Some(Attr::ReadNone), false);
        let buf_store = k.m.function("dx.op.bufferStore.f32", buf_store_ty, Some(Attr::NoUnwind), false);
        let tex_store = k.m.function("dx.op.textureStore.f32", tex_store_ty, Some(Attr::NoUnwind), false);

        let (k0, k1, k16, k35, k36, k67, k69, k130, k131) = (
            k.m.i32(0), k.m.i32(1), k.m.i32(16), k.m.i32(35), k.m.i32(36),
            k.m.i32(67), k.m.i32(69), k.m.i32(130), k.m.i32(131),
        );
        let (k_lo, k_hi, k_one_h, mask15) = (
            k.m.f32((-1.0f32).to_bits()),
            k.m.f32(1.0f32.to_bits()),
            k.m.i32(0x3C00),
            k.m.i8(15),
        );
        let h_undef = k.m.undef(hty);
        let i_undef = k.m.undef(i32t);
        let raw = k.m.call(k.b, k.reads, vec![k1, k1]);

        // Load f16 -> FMax -> narrow -> intermediate widen -> FMin -> narrow.
        let x0 = k.m.call(k.b, widen, vec![k131, raw]);
        let mx = k.m.call(k.b, binf, vec![k35, x0, k_lo]);
        let mx_h = k.m.call(k.b, narrow, vec![k130, mx]);
        let mx_mid = k.m.call(k.b, widen, vec![k131, mx_h]);
        let cl = k.m.call(k.b, binf, vec![k36, mx_mid, k_hi]);
        let cl_h = k.m.call(k.b, narrow, vec![k130, cl]);

        // Pack into low + high half like `v_pack_b32_f16`, unpack & widen like `lower.rs:12913`.
        let hi_sh = k.m.bin(k.b, Bin::Shl, cl_h, k16);
        let packed = k.m.bin(k.b, Bin::Or, cl_h, hi_sh);
        let ch0_w = k.m.call(k.b, widen, vec![k131, packed]);
        let hi_un = k.m.bin(k.b, Bin::LShr, packed, k16);
        let ch1_w = k.m.call(k.b, widen, vec![k131, hi_un]);
        let ch2_w = k.m.call(k.b, widen, vec![k131, k_one_h]);
        let ch3_w = k.m.call(k.b, widen, vec![k131, cl_h]);
        let ch0_i = k.m.cast(k.b, Cast::Bitcast, ch0_w, i32t);
        let ch0_f = k.m.cast(k.b, Cast::Bitcast, ch0_i, f32t);
        let ch1_i = k.m.cast(k.b, Cast::Bitcast, ch1_w, i32t);
        let ch1_f = k.m.cast(k.b, Cast::Bitcast, ch1_i, f32t);
        let ch2_i = k.m.cast(k.b, Cast::Bitcast, ch2_w, i32t);
        let ch2_f = k.m.cast(k.b, Cast::Bitcast, ch2_i, f32t);
        let ch3_i = k.m.cast(k.b, Cast::Bitcast, ch3_w, i32t);
        let ch3_f = k.m.cast(k.b, Cast::Bitcast, ch3_i, f32t);
        k.m.call(k.b, buf_store, vec![k69, h_undef, k0, i_undef, ch0_f, ch1_f, ch2_f, ch3_f, mask15]);

        let tx_w = k.m.call(k.b, widen, vec![k131, cl_h]);
        k.m.call(k.b, tex_store, vec![k67, h_undef, k0, k0, i_undef, tx_w, tx_w, tx_w, tx_w, mask15]);

        // Non-store exact roundtrip MUST still collapse away.
        let non_store_w = k.m.call(k.b, widen, vec![k131, cl_h]);
        let non_store_i = k.m.cast(k.b, Cast::Bitcast, non_store_w, i32t);
        k.m.call(k.b, k.writes, vec![non_store_i, non_store_i]);

        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        let is_widen = |m: &Module, v: V| -> bool {
            matches!(v, V::Inst(id) if matches!(&m.insts[id as usize].op, Op::Call(f, _) if m.funcs[*f as usize].name == "dx.op.legacyF16ToF32"))
        };
        let mut saw_buf = false;
        let mut saw_tex = false;
        let mut saw_fmin_direct_fmax = false;
        for &id in &k.m.blocks[k.b].body {
            if let Op::Call(f, args) = &k.m.insts[id as usize].op {
                match k.m.funcs[*f as usize].name.as_str() {
                    "dx.op.bufferStore.f32" => {
                        saw_buf = true;
                        for (c, &v) in args[4..8].iter().enumerate() {
                            assert!(is_widen(&k.m, v), "bufferStore.f32 ch{c} lost legacyF16ToF32");
                        }
                    }
                    "dx.op.textureStore.f32" => {
                        saw_tex = true;
                        for (c, &v) in args[5..9].iter().enumerate() {
                            assert!(is_widen(&k.m, v), "textureStore.f32 ch{c} lost legacyF16ToF32");
                        }
                    }
                    "dx.op.binary.f32" if k.m.int_k(args[0]) == Some((32, 36)) => {
                        if let V::Inst(ai) = args[1]
                            && let Op::Call(af, aargs) = &k.m.insts[ai as usize].op
                            && k.m.funcs[*af as usize].name == "dx.op.binary.f32"
                            && k.m.int_k(aargs[0]) == Some((32, 35))
                        {
                            saw_fmin_direct_fmax = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_buf && saw_tex, "both typed stores must survive");
        assert!(saw_fmin_direct_fmax, "intermediate FMax->FMin roundtrip must still fold");
        // Verify non-store `writes` (last call in `stores`) received `FMin` directly, not `legacyF16ToF32`.
        let st = stores(&k.m, k.b);
        assert_eq!(st.len(), 3);
        assert!(
            matches!(st[2][0], V::Inst(id) if matches!(&k.m.insts[id as usize].op, Op::Cast(Cast::Bitcast, inner) if !is_widen(&k.m, *inner))),
            "non-store exact roundtrip should still fold"
        );
        k.m.write();
    }

    #[test]
    fn d16_typed_store_preserves_packed_f16_sign_bit_twiddle() {
        // Mirror `compute_graph_ops:CS_FormulaOperation` opcodes 7 (ABS: `and 0x7FFF`)
        // and 8 (NEG: `xor 0x8000` + `and 0xFFFF`): when packed into `or(x, shl(x, 16))`
        // feeding `dx.op.bufferStore.f32`, neither `legacyF16ToF32` nor its direct
        // `lshr(_, 16)` high-half extract may strip down to the bare sign-bit twiddle,
        // otherwise RDNA4 `amdxc64.dll` folds into `v_cvt_f32_f16 |x|` / `-x` and
        // degrades `buffer_store_d16_format_xyzw` to 32-bit `buffer_store_format_x`.
        let mut k = kit();
        let (i32t, i8t, f32t, void) = (k.m.int(32), k.m.int(8), k.m.float(), k.m.void());
        let i8p = k.m.ptr(i8t);
        let hty = k.m.named_struct("dx.types.Handle", vec![i8p]);
        let f16_to_32_ty = k.m.func_ty(f32t, vec![i32t, i32t]);
        let buf_store_ty = k.m.func_ty(
            void,
            vec![i32t, hty, i32t, i32t, f32t, f32t, f32t, f32t, i8t],
        );
        let widen = k.m.function("dx.op.legacyF16ToF32", f16_to_32_ty, Some(Attr::ReadNone), false);
        let buf_store = k.m.function("dx.op.bufferStore.f32", buf_store_ty, Some(Attr::NoUnwind), false);

        let (k0, k1, k16, k69, k131) = (
            k.m.i32(0), k.m.i32(1), k.m.i32(16), k.m.i32(69), k.m.i32(131),
        );
        let (k7fff, k8000, kffff, mask15) = (
            k.m.i32(0x7FFF), k.m.i32(0x8000), k.m.i32(0xFFFF), k.m.i8(15),
        );
        let h_undef = k.m.undef(hty);
        let i_undef = k.m.undef(i32t);
        let raw = k.m.call(k.b, k.reads, vec![k1, k1]);

        // ABS path: `and(0x7FFF, raw)` packed into `or(t, shl(t, 16))`
        let abs_t = k.m.bin(k.b, Bin::And, k7fff, raw);
        let abs_hi = k.m.bin(k.b, Bin::Shl, abs_t, k16);
        let abs_p = k.m.bin(k.b, Bin::Or, abs_t, abs_hi);
        let abs_w0 = k.m.call(k.b, widen, vec![k131, abs_p]);
        let abs_s1 = k.m.bin(k.b, Bin::LShr, abs_p, k16);
        let abs_w1 = k.m.call(k.b, widen, vec![k131, abs_s1]);
        k.m.call(k.b, buf_store, vec![k69, h_undef, k0, i_undef, abs_w0, abs_w1, abs_w0, abs_w1, mask15]);

        // NEG path: `and(xor(0x8000, raw), 0xFFFF)` packed into `or(m, shl(m, 16))`
        let neg_t = k.m.bin(k.b, Bin::Xor, k8000, raw);
        let neg_m = k.m.bin(k.b, Bin::And, neg_t, kffff);
        let neg_hi = k.m.bin(k.b, Bin::Shl, neg_m, k16);
        let neg_p = k.m.bin(k.b, Bin::Or, neg_m, neg_hi);
        let neg_w0 = k.m.call(k.b, widen, vec![k131, neg_p]);
        let neg_s1 = k.m.bin(k.b, Bin::LShr, neg_p, k16);
        let neg_w1 = k.m.call(k.b, widen, vec![k131, neg_s1]);
        k.m.call(k.b, buf_store, vec![k69, h_undef, k1, i_undef, neg_w0, neg_w1, neg_w0, neg_w1, mask15]);

        // Non-store widen MUST still strip `or(..., shl(..., 16))` cleanly.
        let ns_w = k.m.call(k.b, widen, vec![k131, abs_p]);
        let ns_i = k.m.cast(k.b, Cast::Bitcast, ns_w, i32t);
        k.m.call(k.b, k.writes, vec![ns_i, ns_i]);

        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        let mut checked_stores = 0usize;
        for &id in &k.m.blocks[k.b].body {
            if let Op::Call(f, args) = &k.m.insts[id as usize].op
                && k.m.funcs[*f as usize].name == "dx.op.bufferStore.f32"
            {
                checked_stores += 1;
                // ch0 and ch1 must stay distinct (`or` vs `lshr`), and neither may take the bare sign twiddle.
                assert_ne!(args[4], args[5], "packed d16 store ch0/ch1 must not collapse onto bare sign twiddle");
                for &ch in &args[4..8] {
                    let V::Inst(wi) = ch else { panic!("expected legacyF16ToF32") };
                    let Op::Call(wf, wargs) = &k.m.insts[wi as usize].op else { panic!("expected call") };
                    assert_eq!(k.m.funcs[*wf as usize].name, "dx.op.legacyF16ToF32");
                    assert!(
                        !k.m.is_f16_sign_bit_twiddle(wargs[1]),
                        "d16 store widen must not unwrap directly onto sign-bit twiddle"
                    );
                }
            }
        }
        assert_eq!(checked_stores, 2);
        // Non-store widen should have unwrapped directly to `abs_t`.
        let st = stores(&k.m, k.b);
        let V::Inst(bi) = st[2][0] else { panic!("expected bitcast") };
        let Op::Cast(Cast::Bitcast, V::Inst(nwi)) = k.m.insts[bi as usize].op else { panic!("expected widen") };
        let Op::Call(nwf, nwargs) = &k.m.insts[nwi as usize].op else { panic!("expected call") };
        assert_eq!(k.m.funcs[*nwf as usize].name, "dx.op.legacyF16ToF32");
        assert!(k.m.is_f16_sign_bit_twiddle(nwargs[1]), "non-store widen should still unwrap");
        k.m.write();
    }

    #[test]
    fn guard_dominated_intermediate_selects_and_boolean_select_collapse() {
        let Kit {
            mut m,
            b,
            reads,
            writes,
            ..
        } = kit();
        let (i32t, f32t) = (m.int(32), m.float());
        let (one, two, three) = (m.i32(1), m.i32(2), m.i32(3));
        let a = m.call(b, reads, vec![one, one]);
        let old1 = m.call(b, reads, vec![two, two]);
        let old2 = m.call(b, reads, vec![three, three]);
        let c1 = m.cmp(b, pred::NE, a, one);
        let c2 = m.cmp(b, pred::NE, old1, two);
        // Boolean select pattern from lowered EXEC masks: `select(c1, c2, and(c1, c2))` -> `and(c1, c2)`.
        let g_and = m.bin(b, Bin::And, c1, c2);
        let g = m.select(b, c1, c2, g_and);

        // Intermediate guarded float write: `s1 = select(g, bitcast(f1), old1)` only
        // feeds `f2 = f1 + 1.0` -> `s2 = select(g, bitcast(f2), old2)` -> Store.
        let fa = m.cast(b, Cast::Bitcast, a, f32t);
        let one_f = m.f32(1.0f32.to_bits());
        let f1 = m.bin(b, Bin::Add, fa, one_f);
        let f1_i = m.cast(b, Cast::Bitcast, f1, i32t);
        let s1 = m.select(b, g, f1_i, old1);
        m.tag(s1, super::super::Tag::Guard);
        let s1_f = m.cast(b, Cast::Bitcast, s1, f32t);
        let f2 = m.bin(b, Bin::Add, s1_f, one_f);
        let f2_i = m.cast(b, Cast::Bitcast, f2, i32t);
        let s2 = m.select(b, g, f2_i, old2);
        m.tag(s2, super::super::Tag::Guard);

        // Guarded value feeding a memory load MUST keep its guard!
        let s_addr = m.select(b, g, a, old1);
        m.tag(s_addr, super::super::Tag::Guard);
        let loaded = m.call(b, reads, vec![s_addr, one]);
        let s_keep = m.select(b, g, loaded, old2);

        m.call(b, writes, vec![s2, s_keep]);
        m.terminate(b, Term::Ret);
        m.optimise(ALL);

        let live_selects: Vec<u32> = m.blocks[b]
            .body
            .iter()
            .copied()
            .filter(|&id| matches!(m.insts[id as usize].op, Op::Select(..)))
            .collect();
        // `g` folded into `g_and`, `s1` vanished (along with its paired bitcasts!),
        // while `s2`, `s_addr` (protects a load!), and `s_keep` stay.
        assert_eq!(live_selects.len(), 3, "expected s2, s_addr, s_keep only: {live_selects:?}");
        let V::Inst(s1_id) = s1 else { panic!() };
        assert!(!live_selects.contains(&s1_id), "intermediate guard select s1 must vanish");
        let V::Inst(s_addr_id) = s_addr else { panic!() };
        assert!(live_selects.contains(&s_addr_id), "load-protecting guard select must stay");
        m.write();
    }

    #[test]
    fn non_nan_f32_folds_bit_pattern_nan_check_and_keeps_unknown() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let ufty = k.m.func_ty(f32t, vec![i32t, f32t]);
        let bfty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        let unary = k.m.function("dx.op.unary.f32", ufty, Some(Attr::ReadNone), false);
        let binary = k.m.function("dx.op.binary.f32", bfty, Some(Attr::ReadNone), false);
        let one = k.m.i32(1);
        let raw = k.m.call(k.b, k.reads, vec![one, one]);
        let raw_f = k.m.cast(k.b, Cast::Bitcast, raw, f32t);
        let sat_op = k.m.i32(7);
        let fmax_op = k.m.i32(35);
        let zero_f = k.m.f32(0);
        let sat = k.m.call(k.b, unary, vec![sat_op, raw_f]);
        let clamped = k.m.call(k.b, binary, vec![fmax_op, raw_f, zero_f]);
        let mask_abs = k.m.i32(0x7FFF_FFFF);
        let inf = k.m.i32(0x7F80_0000);
        let k10 = k.m.i32(10);
        let k20 = k.m.i32(20);
        let check_nan = |m: &mut Module, b: usize, f: V| {
            let bits = m.cast(b, Cast::Bitcast, f, i32t);
            let abs = m.bin(b, Bin::And, bits, mask_abs);
            let is_nan = m.cmp(b, pred::IUGT, abs, inf);
            m.select(b, is_nan, k10, k20)
        };
        let r_sat = check_nan(&mut k.m, k.b, sat);
        let r_clamped = check_nan(&mut k.m, k.b, clamped);
        let r_raw = check_nan(&mut k.m, k.b, raw_f);
        k.m.call(k.b, k.writes, vec![r_sat, r_clamped]);
        k.m.call(k.b, k.writes, vec![r_raw, r_raw]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        let st = stores(&k.m, k.b);
        assert_eq!(st[0], vec![k20, k20], "Saturate and FMax(_, 0.0) are provably non-NaN");
        assert_ne!(st[1][0], k20, "arbitrary memory load may be NaN and must keep its check");
        k.m.write();
    }

    #[test]
    fn unsigned_range_proofs_eliminate_in_bounds_heap_clamps_and_keep_unsafe() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let wf_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let wf = k
            .m
            .function("dx.op.waveReadLaneFirst.i32", wf_ty, Some(Attr::NoUnwind), false);
        let one = k.m.i32(1);
        let raw = k.m.call(k.b, k.reads, vec![one, one]);
        let limit = k.m.i32(997_920);
        let limit_m1 = k.m.i32(997_919);
        let null_idx = k.m.i32(997_931);
        let mask16 = k.m.i32(0xFFFF);
        let k16 = k.m.i32(16);
        let k118 = k.m.i32(118);

        // 1) Bounded via mask + add + waveReadLaneFirst: <= 65551 < 997920 -> clamp disappears.
        let masked = k.m.bin(k.b, Bin::And, raw, mask16);
        let shifted = k.m.bin(k.b, Bin::Add, masked, k16);
        let bcast = k.m.call(k.b, wf, vec![k118, shifted]);
        let oob1 = k.m.cmp(k.b, pred::IUGE, bcast, limit);
        let cl1 = k.m.select(k.b, oob1, null_idx, bcast);

        // 2) guard_zero on bounded non-zero (`masked + 16` in [16, 65551]): disappears completely.
        let dec2 = k.m.bin(k.b, Bin::Sub, shifted, one);
        let oob2 = k.m.cmp(k.b, pred::IUGE, dec2, limit_m1);
        let cl2 = k.m.select(k.b, oob2, null_idx, shifted);

        // 3) guard_zero on bounded possibly-zero (`masked` in [0, 65535]): `sub 1` drops -> `eq 0`.
        let dec3 = k.m.bin(k.b, Bin::Sub, masked, one);
        let oob3 = k.m.cmp(k.b, pred::IUGE, dec3, limit_m1);
        let cl3 = k.m.select(k.b, oob3, null_idx, masked);

        // 4) Unbounded (`raw >> 5` up to 134M >= 997920): clamp MUST stay!
        let k5 = k.m.i32(5);
        let unb = k.m.bin(k.b, Bin::LShr, raw, k5);
        let oob4 = k.m.cmp(k.b, pred::IUGE, unb, limit);
        let cl4 = k.m.select(k.b, oob4, null_idx, unb);

        k.m.call(k.b, k.writes, vec![cl1, cl2]);
        k.m.call(k.b, k.writes, vec![cl3, cl4]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);

        let st = stores(&k.m, k.b);
        assert_eq!(st[0], vec![bcast, shifted], "in-bounds clamps must fold away");
        assert_ne!(st[1][0], masked, "possibly-zero guard_zero select must stay");
        assert_ne!(st[1][1], unb, "unbounded safety clamp select must stay");
        assert!(
            !k.m.blocks[k.b]
                .body
                .iter()
                .any(|&id| matches!(k.m.insts[id as usize].op, Op::Bin(Bin::Sub, ..))),
            "bounded guard_zero must rewrite (x - 1) >=u limit-1 to x == 0 without sub"
        );
        k.m.write();
    }

    #[test]
    fn fcmp_facts_imply_zero_guard_false_under_ordered_branch() {
        let Kit {
            mut m, b, writes, ..
        } = kit();
        let (f32t, i32t) = (m.float(), m.int(32));
        let fty = m.func_ty(f32t, vec![f32t, f32t]);
        let input = m.function("dx.op.loadInput.f32", fty, Some(Attr::ReadNone), false);
        let (zero, one) = (m.f32(0), m.f32(1.0f32.to_bits()));
        let x = m.call(b, input, vec![zero, zero]);
        let y = m.call(b, input, vec![one, one]);
        let gt = m.cmp(b, pred::OGT, x, zero);
        let (then_b, else_b, join_b) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(gt, then_b, else_b));
        // Inside `x > 0.0`, `x == 0.0` is provably false, so the legacy_mul
        // zero guard folds away; in `else`, `x <= 0.0 || NaN` may still be 0.0.
        let prod_t = m.bin_strict(then_b, Bin::Mul, x, y);
        let z_t = m.cmp(then_b, pred::OEQ, x, zero);
        let sel_t = m.select(then_b, z_t, zero, prod_t);
        let out_t = m.cast(then_b, Cast::Bitcast, sel_t, i32t);
        m.call(then_b, writes, vec![out_t, out_t]);
        m.terminate(then_b, Term::Br(join_b));

        let prod_e = m.bin_strict(else_b, Bin::Mul, x, y);
        let z_e = m.cmp(else_b, pred::OEQ, x, zero);
        let sel_e = m.select(else_b, z_e, zero, prod_e);
        let out_e = m.cast(else_b, Cast::Bitcast, sel_e, i32t);
        m.call(else_b, writes, vec![out_e, out_e]);
        m.terminate(else_b, Term::Br(join_b));
        m.terminate(join_b, Term::Ret);

        m.optimise(ALL);
        assert!(
            !m.blocks[then_b]
                .body
                .iter()
                .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
            "select guard under x > 0.0 must fold away"
        );
        assert!(
            m.blocks[else_b]
                .body
                .iter()
                .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
            "select guard in else branch (x may be 0.0) must stay"
        );
        m.write();
    }

    #[test]
    fn redundant_and_and_legacy_f16_mask() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([1, 1, 1]);
        s.user_data = 4;
        let b = s.entry;
        let ud = s.user_data_handle();
        let row0 = s.m.i32(0);
        let cb = s.op(b, "cbufferLoadLegacy.i32", super::Attr::ReadOnly, s.t.cbuf_ret, 59, &[ud, row0]);
        let x = s.m.extract(b, cb, 0);
        let k16 = s.m.i32(16);
        let kffff = s.m.i32(0xFFFF);
        let khi = s.m.i32(0xFFFF_0000);
        let lo_masked = s.m.bin(b, super::Bin::And, x, kffff);
        let hi_shr = s.m.bin(b, super::Bin::LShr, x, k16);
        let hi_masked = s.m.bin(b, super::Bin::And, hi_shr, kffff);
        let hi_zero = s.m.bin(b, super::Bin::And, hi_shr, khi);
        let f_lo = s.op(b, "legacyF16ToF32", super::Attr::ReadNone, s.t.f32, 131, &[lo_masked]);
        let f_hi = s.op(b, "legacyF16ToF32", super::Attr::ReadNone, s.t.f32, 131, &[hi_masked]);
        let f_lo_i = s.m.cast(b, super::Cast::Bitcast, f_lo, s.t.i32);
        let f_hi_i = s.m.cast(b, super::Cast::Bitcast, f_hi, s.t.i32);
        let sum = s.m.bin(b, super::Bin::Add, f_lo_i, f_hi_i);
        let sum2 = s.m.bin(b, super::Bin::Add, sum, hi_zero);
        let uav = s.root_uav_handle(0);
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(1);
        let align = s.m.i32(4);
        let void = s.t.void;
        s.op(
            b,
            "rawBufferStore.i32",
            super::Attr::NoUnwind,
            void,
            140,
            &[uav, row0, undef, sum2, undef, undef, undef, mask, align],
        );
        s.m.terminate(b, super::Term::Ret);
        s.m.optimise(ALL);

        let live: Vec<_> = s.m.blocks[0]
            .body
            .iter()
            .map(|&idx| &s.m.insts[idx as usize].op)
            .collect();
        // Neither `and(x, 0xFFFF)` nor `and(lshr(x, 16), 0xFFFF)` nor `and(lshr(x, 16), 0xFFFF0000)`
        // should remain in the optimised module.
        assert!(
            !live.iter().any(|op| matches!(op, super::Op::Bin(super::Bin::And, _, _))),
            "expected all redundant masks to fold away, remaining ops: {live:?}"
        );
        let mut f16_calls = 0usize;
        for op in &live {
            if let super::Op::Call(f, args) = op
                && s.m.funcs[*f as usize].name == "dx.op.legacyF16ToF32"
            {
                f16_calls += 1;
                assert!(args[1] == x || args[1] == hi_shr, "unexpected f16 arg: {:?}", args[1]);
            }
        }
        assert_eq!(f16_calls, 2);
    }

    #[cfg(windows)]
    #[test]
    fn divergent_get_dimensions_promotes_heap_handle_to_nonuniform_and_compiles_pso() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        s.user_data = 4;
        let entry = s.entry;
        let ud = s.user_data_handle();
        let row0 = s.m.i32(0);
        let cbuf = s.op(entry, "cbufferLoadLegacy.i32", super::Attr::ReadOnly, s.t.cbuf_ret, 59, &[ud, row0]);
        let idx = s.m.extract(entry, cbuf, 0);
        let cond_val = s.m.extract(entry, cbuf, 1);
        let zero = s.m.i32(0);
        let cond = s.m.cmp(entry, super::pred::NE, cond_val, zero);
        let then_b = s.m.new_block();
        let exit_b = s.m.new_block();
        s.m.terminate(entry, super::Term::CondBr(cond, then_b, exit_b));
        let h_tex = s.heap_handle(then_b, idx, false, false, (2, 1033));
        let dims_ty = s.m.named_struct("dx.types.Dimensions", vec![s.t.i32; 4]);
        let d = s.op(then_b, "getDimensions", super::Attr::ReadOnly, dims_ty, 72, &[h_tex, zero]);
        let w = s.m.extract(then_b, d, 0);
        let uav = s.root_uav_handle(0);
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(1);
        let align = s.m.i32(4);
        let void = s.t.void;
        s.op(then_b, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, zero, undef, w, undef, undef, undef, mask, align]);
        s.m.terminate(then_b, super::Term::Br(exit_b));
        s.m.terminate(exit_b, super::Term::Ret);

        let mut dxil = s.finish();
        if let Some(mut v) = crate::emit::validator::Validator::default_path()
            .and_then(|p| crate::emit::validator::Validator::load(Some(&p)).ok())
        {
            v.validate(&mut dxil).expect("valid dxil");
        }
        if let Ok(host) = crate::emit::host::Host::new(false) {
            let shader = crate::emit::HostShader {
                stage: crate::HwStage::Cs,
                dxil,
                user_data: vec![],
                static_samplers: vec![],
                samplers: vec![],
                root_cbvs: vec![],
                root_srvs: vec![],
                root_uavs: vec![0],
                root_indexed_views: vec![],
            };
            host.compute_pipeline(&shader).expect("compute PSO must compile on RDNA4");
        }
    }

    #[test]
    fn wave32_uniform_table_folds_deep_srv_chain_and_preserves_uav_and_divergent() {
        let prev = crate::emit::host_max_wave();
        crate::emit::set_host_max_wave(32);

        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        s.user_data = 4;
        let b = s.entry;
        let (i32t, f32t, i8t) = (s.t.i32, s.t.f32, s.m.int(8));
        let (k0, k1, k4, k118, k139) = (
            s.m.i32(0),
            s.m.i32(1),
            s.m.i32(4),
            s.m.i32(118),
            s.m.i32(139),
        );
        let mask1 = s.m.i8(1);
        let iu = s.m.undef(i32t);
        let _ = (f32t, i8t, k118, k139);

        // Read-only SRV (props0 = 11, UAV bit 0x1000 clear) at uniform offset 0.
        let h_srv = s.heap_handle(b, k0, false, false, (11, 0));
        let srv_ret = s.op(
            b,
            "rawBufferLoad.f32",
            super::Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[h_srv, k0, iu, mask1, k4],
        );
        let srv_f = s.m.extract(b, srv_ret, 0);
        let mut x = s.m.cast(b, super::Cast::Bitcast, srv_f, i32t);
        // 10-deep chain (> old depth=6 limit!)
        for _ in 0..10 {
            x = s.m.bin(b, super::Bin::Add, x, k1);
        }
        // Must fold away on Wave32!
        let rfl_deep = s.op(b, "waveReadLaneFirst.i32", super::Attr::NoUnwind, i32t, 118, &[x]);

        // Lane-varying threadIdInGroup -> must NOT fold!
        let tid = s.op(b, "threadIdInGroup.i32", super::Attr::ReadNone, i32t, 95, &[k0]);
        let rfl_div = s.op(b, "waveReadLaneFirst.i32", super::Attr::NoUnwind, i32t, 118, &[tid]);

        // UAV load (props0 = 0x100b, UAV bit set) -> must NOT assume uniform!
        let h_uav = s.heap_handle(b, k1, false, false, (11 | 0x1000, 0));
        let uav_ret = s.op(
            b,
            "rawBufferLoad.f32",
            super::Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[h_uav, k0, iu, mask1, k4],
        );
        let uav_f = s.m.extract(b, uav_ret, 0);
        let uav_i = s.m.cast(b, super::Cast::Bitcast, uav_f, i32t);
        let rfl_uav = s.op(b, "waveReadLaneFirst.i32", super::Attr::NoUnwind, i32t, 118, &[uav_i]);

        // Sink all three into a rawBufferStore so DCE keeps them alive.
        let sum1 = s.m.bin(b, super::Bin::Add, rfl_deep, rfl_div);
        let sum2 = s.m.bin(b, super::Bin::Add, sum1, rfl_uav);
        let void = s.t.void;
        s.op(
            b,
            "rawBufferStore.i32",
            super::Attr::NoUnwind,
            void,
            140,
            &[h_uav, k0, iu, sum2, iu, iu, iu, mask1, k4],
        );
        s.m.terminate(b, super::Term::Ret);
        s.m.optimise(ALL);

        let rfl_left = s.m.blocks[b]
            .body
            .iter()
            .filter(|&&id| {
                matches!(&s.m.insts[id as usize].op, super::Op::Call(f, _)
                    if s.m.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32")
            })
            .count();
        crate::emit::set_host_max_wave(prev);
        assert_eq!(rfl_left, 2, "deep SRV chain must fold while tid and UAV readFirst must remain");
    }

    #[test]
    fn trim_max_min_zero_guard_elides_safe_sinks_and_preserves_sensitive_users() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        let b = s.entry;
        let (i32t, f32t) = (s.t.i32, s.t.f32);
        let (k0, k4, k8, k12, k16, k20) = (
            s.m.i32(0),
            s.m.i32(4),
            s.m.i32(8),
            s.m.i32(12),
            s.m.i32(16),
            s.m.i32(20),
        );
        let mask1 = s.m.i8(1);
        let iu = s.m.undef(i32t);
        let uav = s.root_uav_handle(0);

        // Load distinct runtime floats so CSE does not merge independent test cases.
        let load_f = |s: &mut crate::emit::shader::Shader, off: u32| -> V {
            let ko = s.m.i32(off);
            let l = s.op(b, "rawBufferLoad.f32", super::Attr::ReadOnly, s.t.res_ret, 139, &[uav, ko, iu, mask1, k4]);
            s.m.extract(b, l, 0)
        };
        let x1 = load_f(&mut s, 0);
        let x2 = load_f(&mut s, 4);
        let y2 = load_f(&mut s, 8);
        let x3 = load_f(&mut s, 12);
        let x4 = load_f(&mut s, 16);
        let y4 = load_f(&mut s, 20);
        let x5 = load_f(&mut s, 24);

        let emit_max_guard = |s: &mut crate::emit::shader::Shader, a: V, bv: V| -> V {
            let r = s.op(b, "binary.f32", super::Attr::ReadNone, f32t, 35, &[a, bv]);
            let ia = s.m.cast(b, super::Cast::Bitcast, a, i32t);
            let ib = s.m.cast(b, super::Cast::Bitcast, bv, i32t);
            let either = s.m.bin(b, super::Bin::Or, ia, ib);
            let mag = s.m.i32(0x7FFF_FFFF);
            let m = s.m.bin(b, super::Bin::And, either, mag);
            let zeros = s.m.cmp(b, super::pred::EQ, m, k0);
            let sign = s.m.bin(b, super::Bin::And, ia, ib);
            let signed = s.m.cast(b, super::Cast::Bitcast, sign, f32t);
            s.m.select(b, zeros, signed, r)
        };

        let fzero = s.m.f32(0.0f32.to_bits());
        let fone = s.m.f32(1.0f32.to_bits());

        // Case 1 (ELIDE): max(x1, 0.0) -> + 1.0 -> store (finite non-zero Add makes sign of zero unobservable).
        let g1 = emit_max_guard(&mut s, x1, fzero);
        let o1 = s.m.bin(b, super::Bin::Add, g1, fone);
        let o1i = s.m.cast(b, super::Cast::Bitcast, o1, i32t);

        // Case 2 (ELIDE): max(x2, y2) -> * y2 -> FCmp OGT 0.5 -> select(4, 0) (FCmp is sign-of-zero-insensitive).
        let g2 = emit_max_guard(&mut s, x2, y2);
        let p2 = s.m.bin(b, super::Bin::Mul, g2, y2);
        let fhalf = s.m.f32(0.5f32.to_bits());
        let c2 = s.m.cmp(b, super::pred::OGT, p2, fhalf);
        let o2i = s.m.select(b, c2, k4, k0);

        // Case 3 (KEEP): max(x3, 0.0) -> raw Bitcast -> store (sign bit directly observed!).
        let g3 = emit_max_guard(&mut s, x3, fzero);
        let o3i = s.m.cast(b, super::Cast::Bitcast, g3, i32t);

        // Case 4 (KEEP): max(x4, y4) -> Rcp (1/+0 = +Inf vs 1/-0 = -Inf!).
        let g4 = emit_max_guard(&mut s, x4, y4);
        let rcp4 = s.op(b, "unary.f32", super::Attr::ReadNone, f32t, 15, &[g4]);
        let o4i = s.m.cast(b, super::Cast::Bitcast, rcp4, i32t);

        // Case 5 (KEEP): max(x5, 0.0) -> legacyF32ToF16 (preserves -0.0 into f16 sign bit!).
        let g5 = emit_max_guard(&mut s, x5, fzero);
        let o5i = s.op(b, "legacyF32ToF16", super::Attr::ReadNone, i32t, 130, &[g5]);

        let void = s.t.void;
        for (off, val) in [(k8, o1i), (k12, o2i), (k16, o3i), (k20, o4i)] {
            s.op(b, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, off, iu, val, iu, iu, iu, mask1, k4]);
        }
        let k28 = s.m.i32(28);
        s.op(b, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, k28, iu, o5i, iu, iu, iu, mask1, k4]);
        s.m.terminate(b, super::Term::Ret);
        s.m.optimise(ALL);

        // Count remaining float selects (the 3 sensitive guards g3/g4/g5 must remain, g1/g2 must vanish).
        let f_selects = s.m.blocks[b]
            .body
            .iter()
            .filter(|&&id| {
                matches!(s.m.insts[id as usize].op, super::Op::Select(_, _, _))
                    && matches!(s.m.types[s.m.insts[id as usize].ty.0 as usize], super::TypeDef::Float)
            })
            .count();
        assert_eq!(f_selects, 3, "g1 and g2 must be elided; g3 (bitcast), g4 (rcp), g5 (f16) must remain");
    }

    #[test]
    fn sink_guarded_selects_dominator_phi_and_partial_use() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        let entry = s.entry;
        let then_b = s.m.new_block();
        let else_b = s.m.new_block();
        let merge_b = s.m.new_block();
        let (i32t, void) = (s.t.i32, s.t.void);
        let (k0, k4, k8, k1) = (s.m.i32(0), s.m.i32(4), s.m.i32(8), s.m.i32(1));
        let mask1 = s.m.i8(1);
        let iu = s.m.undef(i32t);
        let uav = s.root_uav_handle(0);

        let load_i = |s: &mut crate::emit::shader::Shader, blk: usize, off: V| -> V {
            let l = s.op(blk, "rawBufferLoad.i32", super::Attr::ReadOnly, s.t.res_ret, 139, &[uav, off, iu, mask1, k4]);
            s.m.extract(blk, l, 0)
        };
        let a = load_i(&mut s, entry, k0);
        let b_val = load_i(&mut s, entry, k4);
        let c_val = load_i(&mut s, entry, k8);
        let g = s.m.cmp(entry, super::pred::NE, a, k0);
        let cond = s.m.cmp(entry, super::pred::NE, b_val, k0);

        // Guarded select whose value is used BOTH under `g` (in a guarded select after a
        // diamond phi) AND outside `g` (forcing partial per-use sinking).
        let x_plus = s.m.bin(entry, super::Bin::Add, b_val, k1);
        let sel = s.m.select(entry, g, x_plus, c_val);
        s.m.tag(sel, crate::emit::bitcode::Tag::Guard);
        // Unguarded use keeps `sel` alive at offset 12.
        let k12 = s.m.i32(12);
        s.op(entry, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, k12, iu, sel, iu, iu, iu, mask1, k4]);
        s.m.terminate(entry, super::Term::CondBr(cond, then_b, else_b));

        let t_val = s.m.bin(then_b, super::Bin::Add, sel, k1);
        s.m.terminate(then_b, super::Term::Br(merge_b));
        let e_val = s.m.bin(else_b, super::Bin::Xor, sel, k4);
        s.m.terminate(else_b, super::Term::Br(merge_b));

        // Merge phi fed by both arms (each reading `sel`), consumed by a select guarded by `g`
        // (which strictly dominates `merge_b`): partial sinking must bypass `sel` -> `x_plus`
        // inside `t_val` / `e_val` OR fold the merge use without breaking SSA dominance.
        let phi = s.m.phi(merge_b, i32t);
        s.m.set_phi(phi, vec![(t_val, then_b), (e_val, else_b)]);
        let final_sel = s.m.select(merge_b, g, phi, k0);
        s.m.tag(final_sel, crate::emit::bitcode::Tag::Guard);
        let k16 = s.m.i32(16);
        s.op(merge_b, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, k16, iu, final_sel, iu, iu, iu, mask1, k4]);
        s.m.terminate(merge_b, super::Term::Ret);

        s.m.optimise(ALL);

        // Verify `t_val` and `e_val` bypassed `sel` directly to `x_plus` while `sel` remained
        // for the unguarded store at offset 12.
        let still_uses_sel_in_branches = [then_b, else_b].iter().any(|&blk| {
            s.m.blocks[blk].body.iter().any(|&id| match s.m.insts[id as usize].op {
                super::Op::Bin(_, x, y) => x == sel || y == sel,
                _ => false,
            })
        });
        assert!(!still_uses_sel_in_branches, "partial sinking must bypass `sel` inside branches feeding a `g`-guarded merge phi");
    }

    #[test]
    fn localize_heap_handles_preserves_uniform_get_dimensions_inside_waterfall_loop() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([64, 1, 1]);
        let entry = s.entry;
        let wf_blk = s.m.new_block();
        let non_wf_blk = s.m.new_block();
        let exit_blk = s.m.new_block();
        let (i32t, void) = (s.t.i32, s.t.void);
        let (k0, k4, k5, k8) = (s.m.i32(0), s.m.i32(4), s.m.i32(5), s.m.i32(8));
        let mask1 = s.m.i8(1);
        let iu = s.m.undef(i32t);
        let uav = s.root_uav_handle(0);
        let dims_ty = s.m.named_struct("dx.types.Dimensions", vec![i32t; 4]);

        // Load a per-lane dynamic index in entry.
        let tid = s.op(entry, "threadIdInGroup.i32", super::Attr::ReadNone, i32t, 95, &[k0]);
        let byte_off = s.m.bin(entry, super::Bin::Shl, tid, k5);
        s.m.terminate(entry, super::Term::Br(wf_blk));

        // 1) Explicit waterfall self-loop (`preds = %wf_blk, %entry`):
        //    waveReadLaneFirst(byte_off) -> icmp eq -> lshr 5 -> Texture1D getDimensions (uniform=false).
        let wf = s.op(wf_blk, "waveReadLaneFirst.i32", super::Attr::NoUnwind, i32t, 118, &[byte_off]);
        let done = s.m.cmp(wf_blk, super::pred::EQ, wf, byte_off);
        let slot_wf = s.m.bin(wf_blk, super::Bin::LShr, wf, k5);
        let h_wf = s.heap_handle_ex(wf_blk, slot_wf, false, false, (1, 0x409), true, true);
        let d_wf = s.op(wf_blk, "getDimensions", super::Attr::ReadOnly, dims_ty, 72, &[h_wf, k0]);
        let w_wf = s.m.extract(wf_blk, d_wf, 0);
        s.m.terminate(wf_blk, super::Term::CondBr(done, non_wf_blk, wf_blk));

        // 2) Non-waterfall divergent block (`b != 0`):
        //    uniform getDimensions MUST still be promoted to `nonUniformIndex = true` (RDNA4 guard).
        let slot_div = s.m.bin(non_wf_blk, super::Bin::LShr, byte_off, k5);
        let h_div = s.heap_handle_ex(non_wf_blk, slot_div, false, false, (4, 0x409), true, true);
        let d_div = s.op(non_wf_blk, "getDimensions", super::Attr::ReadOnly, dims_ty, 72, &[h_div, k0]);
        let w_div = s.m.extract(non_wf_blk, d_div, 0);
        s.m.terminate(non_wf_blk, super::Term::Br(exit_blk));

        s.op(exit_blk, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, k0, iu, w_wf, iu, iu, iu, mask1, k4]);
        s.op(exit_blk, "rawBufferStore.i32", super::Attr::NoUnwind, void, 140, &[uav, k8, iu, w_div, iu, iu, iu, mask1, k4]);
        s.m.terminate(exit_blk, super::Term::Ret);

        s.m.optimise(ALL);

        let heap_fn = s.m.func_ids["dx.op.createHandleFromHeap"];
        let ann_fn = s.m.func_ids["dx.op.annotateHandle"];
        let gdim_fn = s.m.func_ids["dx.op.getDimensions"];
        let t_bool = s.m.bool(true);
        let f_bool = s.m.bool(false);

        let mut wf_nu = None;
        let mut div_nu = None;
        for (bi, blk) in s.m.blocks.iter().enumerate() {
            for &id in &blk.body {
                if let super::Op::Call(f, ref args) = s.m.insts[id as usize].op
                    && f == gdim_fn
                    && let super::V::Inst(ai) = args[1]
                    && let super::Op::Call(af, ref aargs) = s.m.insts[ai as usize].op
                    && af == ann_fn
                    && let super::V::Inst(hi) = aargs[1]
                    && let super::Op::Call(hf, ref hargs) = s.m.insts[hi as usize].op
                    && hf == heap_fn
                {
                    if bi == wf_blk {
                        wf_nu = Some(hargs[3]);
                    } else if bi == non_wf_blk {
                        div_nu = Some(hargs[3]);
                    }
                }
            }
        }
        assert_eq!(wf_nu, Some(f_bool), "waterfall-loop getDimensions must keep nonUniformIndex = false (RDNA2 PBQP guard)");
        assert_eq!(div_nu, Some(t_bool), "non-waterfall divergent getDimensions must still promote to nonUniformIndex = true (RDNA4 guard)");
    }

    #[test]
    fn guard_sunk_input_sample_coords_decouples_non_entry_only_ps_inputs() {
        let mut s = crate::emit::shader::Shader::new(true);
        let entry = s.entry;
        let blk1 = s.m.new_block();
        let blk2 = s.m.new_block();
        let (i32t, f32t, void) = (s.t.i32, s.t.f32, s.t.void);
        let (k0, k1) = (s.m.i32(0), s.m.i32(1));
        let (c0, c1, c2) = (s.m.i8(0), s.m.i8(1), s.m.i8(2));
        let iu = s.m.undef(i32t);
        let fu = s.m.undef(f32t);
        let res_ret = s.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);

        // Three BB-0 loadInput.f32 values:
        // - `u_entry`: also used in BB 0 (LCA == BB 0 -> must NOT be guarded).
        // - `v_sunk`:  only used in non-entry blocks (sinkable -> MUST be guarded in sample.f32, NOT in sampleLevel.f32).
        // - `cond_f`:  branch condition input.
        let f0 = s.m.f32(0);
        let f1 = s.m.f32(0x3f80_0000);
        let u_entry = s.op(entry, "loadInput.f32", super::Attr::ReadNone, f32t, 4, &[k1, k0, c0, iu]);
        let v_sunk = s.op(entry, "loadInput.f32", super::Attr::ReadNone, f32t, 4, &[k1, k0, c1, iu]);
        let cond_f = s.op(entry, "loadInput.f32", super::Attr::ReadNone, f32t, 4, &[k1, k0, c2, iu]);
        let u_used_in_entry = s.m.bin(entry, super::Bin::Add, u_entry, f1);
        let cond = s.m.cmp(entry, super::pred::OGT, cond_f, f0);
        s.m.terminate(entry, super::Term::CondBr(cond, blk1, blk2));

        let tex_h = s.heap_handle_ex(blk1, k1, false, false, (2, 0x409), true, true);
        let samp_h = s.heap_handle_ex(blk1, k1, true, false, (14, 0), true, true);
        let samp = s.op(blk1, "sample.f32", super::Attr::ReadOnly, res_ret, 60, &[tex_h, samp_h, u_entry, v_sunk, fu, fu, k0, k0, iu, fu]);
        let samp_lv = s.op(blk1, "sampleLevel.f32", super::Attr::ReadOnly, res_ret, 62, &[tex_h, samp_h, u_entry, v_sunk, fu, fu, k0, k0, iu, f0]);
        let r0 = s.m.extract(blk1, samp, 0);
        let r1 = s.m.extract(blk1, samp_lv, 0);
        let sum = s.m.bin(blk1, super::Bin::Add, r0, r1);
        let out = s.m.bin(blk1, super::Bin::Add, sum, u_used_in_entry);
        s.op(blk1, "storeOutput.f32", super::Attr::NoUnwind, void, 5, &[k0, k0, c0, out]);
        s.m.terminate(blk1, super::Term::Ret);

        s.op(blk2, "storeOutput.f32", super::Attr::NoUnwind, void, 5, &[k0, k0, c0, v_sunk]);
        s.m.terminate(blk2, super::Term::Ret);

        s.m.optimise(ALL);

        let sample_fn = s.m.func_ids["dx.op.sample.f32"];
        let sample_lv_fn = s.m.func_ids["dx.op.sampleLevel.f32"];
        let neg_zero = s.m.f32(0x8000_0000);

        let mut checked_sample = false;
        let mut checked_level = false;
        for &id in &s.m.blocks[blk1].body {
            if let super::Op::Call(f, ref args) = s.m.insts[id as usize].op {
                if f == sample_fn {
                    // coord0 (u_entry) was used in BB 0 -> left directly as loadInput.f32
                    assert!(matches!(args[3], super::V::Inst(u) if matches!(s.m.insts[u as usize].op, super::Op::Call(..))),
                        "entry-used loadInput coord0 must remain unguarded");
                    // coord1 (v_sunk) had no BB-0 uses -> wrapped in strict `fadd %v_sunk, -0.0`
                    let super::V::Inst(g) = args[4] else { panic!("expected guarded inst") };
                    assert!(matches!(s.m.insts[g as usize].op, super::Op::BinStrict(super::Bin::Add, _, nz) if nz == neg_zero),
                        "sinkable BB-0 loadInput coord1 in sample.f32 must be guarded by strict fadd -0.0");
                    checked_sample = true;
                } else if f == sample_lv_fn {
                    // sampleLevel has explicit LOD (no implicit derivatives) -> must remain unguarded
                    assert!(matches!(args[4], super::V::Inst(u) if matches!(s.m.insts[u as usize].op, super::Op::Call(..))),
                        "sampleLevel.f32 must not be modified");
                    checked_level = true;
                }
            }
        }
        assert!(checked_sample && checked_level);
    }
}
