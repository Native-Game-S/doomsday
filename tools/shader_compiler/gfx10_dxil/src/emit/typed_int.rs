//! Static classification of typed buffer accesses that transfer raw 16-bit
//! lanes (`R16_UINT` / `R16G16B16A16_UINT`) rather than converted 32-bit floats.
//!
//! RAGE stores facial blendshape / compute-graph bytecode headers, opcodes, and
//! packed f16 weights in `R16G16B16A16_UINT` / `R16_UINT` typed buffers
//! (`compute_graph_ops:*` + consumers such as
//! `CS_BlendshapeTranslationsHSSGraphOutputExtract`). On GFX10,
//! `buffer_{load,store}_format_d16_*` transfers raw 16-bit channels verbatim
//! through integer views without float conversion. Emitting
//! `TypedBuffer<4xU32>` (`0x405`) + `dx.op.bufferLoad.i32` /
//! `dx.op.bufferStore.i32` preserves all 16 bits losslessly on every PC GPU
//! (including NVIDIA Wave32, where `legacyF32ToF16(bufferLoad.f32)` would flush
//! raw `uint16` bit patterns to `0` and `bufferStore.f32(legacyF16ToF32)` would
//! saturate writes to `0xFFFF`).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::gfx10::{Fields, Operand};
use crate::ir::{Inst, Program, Reg, Value};
use crate::native::{NativeProgram, RootType};
use crate::resource::{Address, Resources, Role, Site, Source};

/// Reverse SSA use index for an IR [`Program`]: maps every defined [`Value`] to
/// the phis and instruction sites that reference it.
pub(crate) struct ValueUseIndex {
    pub(crate) phis: HashMap<Value, Vec<Value>>,
    pub(crate) insts: HashMap<Value, Vec<Site>>,
}

impl ValueUseIndex {
    pub(crate) fn build(p: &Program) -> Self {
        let mut phis: HashMap<Value, Vec<Value>> = HashMap::new();
        let mut insts: HashMap<Value, Vec<Site>> = HashMap::new();
        for (b, blk) in p.blocks.iter().enumerate() {
            for phi in &blk.phis {
                for &arg in &phi.args {
                    phis.entry(arg).or_default().push(phi.value);
                }
            }
            for (i, inst) in blk.insts.iter().enumerate() {
                for &(_, v) in &inst.reads {
                    let list = insts.entry(v).or_default();
                    if list.last().copied() != Some((b, i)) {
                        list.push((b, i));
                    }
                }
            }
        }
        Self { phis, insts }
    }
}

/// Returns `true` iff `root` has at least one operand read (ignoring EXEC
/// preservation reads of overwritten destination VGPRs) and EVERY operand read
/// transitively through phis interprets the value purely as 16-bit half-float
/// bits (`v_cvt_f32_f16`, or `v_fma_mix*` with `opsel_hi` set on that operand).
pub(crate) fn is_read_only_as_half16(p: &Program, uses: &ValueUseIndex, root: Value) -> bool {
    let mut saw_use = false;
    let mut visited = HashSet::from([root]);
    let mut work = vec![root];
    while let Some(val) = work.pop() {
        if let Some(phi_vals) = uses.phis.get(&val) {
            for &pv in phi_vals {
                if visited.insert(pv) {
                    work.push(pv);
                }
            }
        }
        let Some(sites) = uses.insts.get(&val) else {
            continue;
        };
        for &(b, i) in sites {
            let inst = &p.blocks[b].insts[i];
            let op_regs = crate::ir::operand_reads(p, inst);
            let mut read_vregs = Vec::new();
            for &(reg, v) in &inst.reads {
                if v == val && op_regs.contains(&reg) {
                    read_vregs.push(reg);
                }
            }
            if read_vregs.is_empty() {
                continue;
            }
            saw_use = true;
            let Fields::Valu(v) = &inst.fields else {
                return false;
            };
            match inst.name() {
                "v_cvt_f32_f16" => {}
                "v_fma_mix_f32" | "v_fma_mixlo_f16" | "v_fma_mixhi_f16" => {
                    for (k, op) in v.src.iter().enumerate() {
                        if let Operand::Vector { reg, .. } = *op
                            && read_vregs.contains(&Reg::V(reg))
                            && ((v.opsel_hi >> k) & 1) == 0
                        {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
    }
    saw_use
}

/// Returns `true` for non-`d16` `buffer_load_format_{x,xy,xyz,xyzw}` whose
/// every loaded channel is consumed solely as 16-bit half-float bits.
pub(crate) fn is_half_only_format_load(p: &Program, uses: &ValueUseIndex, inst: &Inst) -> bool {
    let Fields::Buffer {
        data: Some(Operand::Vector { reg, .. }),
        ..
    } = inst.fields
    else {
        return false;
    };
    let channels = match inst.name() {
        "buffer_load_format_x" => 1u8,
        "buffer_load_format_xy" => 2,
        "buffer_load_format_xyz" => 3,
        "buffer_load_format_xyzw" => 4,
        _ => return false,
    };
    (0..channels).all(|k| {
        inst.write(Reg::V(reg + k))
            .is_some_and(|w| is_read_only_as_half16(p, uses, w))
    })
}

/// Returns `true` when `inst` accesses a typed buffer exclusively as raw 16-bit
/// lanes (`buffer_{load,store}_format_d16_*` or a format load consumed solely
/// as 16-bit halves).
pub(crate) fn is_half16_typed_op(p: &Program, uses: &ValueUseIndex, inst: &Inst) -> bool {
    let name = inst.name();
    (name.starts_with("buffer_") && name.contains("_format_d16_"))
        || is_half_only_format_load(p, uses, inst)
}

/// Resolves a fixed descriptor-table slot `(root_param_slot, table_dword)` for
/// a non-dynamic `Source::Loaded` descriptor. Returns `None` for dynamic,
/// resource-heap, built, or control-flow-selected descriptors.
pub(crate) fn fixed_table_slot(
    native: &NativeProgram,
    scalar: &HashMap<Site, Address>,
    src: &Source,
) -> Option<(u8, u32)> {
    let Source::Loaded { load, first } = src else {
        return None;
    };
    let addr = scalar.get(load)?;
    if addr.dynamic.is_some() {
        return None;
    }
    let rp = native.layout.get(addr.param)?;
    if rp.root != RootType::Table {
        return None;
    }
    Some((rp.slot, addr.offset / 4 + u32::from(*first)))
}

/// Collects every fixed descriptor-table slot `(root_param_slot, table_dword)`
/// for which ALL accesses in the program are half16 typed buffer operations
/// (fail-closed: excludes any slot also touched by non-half accesses or any
/// table that is indexed dynamically at runtime).
pub(crate) fn collect_half16_table_places(
    native: &NativeProgram,
    p: &Program,
    res: &Resources,
    scalar: &HashMap<Site, Address>,
    uses: &ValueUseIndex,
) -> BTreeSet<(u8, u32)> {
    let mut half_slots = BTreeSet::new();
    let mut non_half_slots = BTreeSet::new();
    let mut dynamic_tables = HashSet::new();

    for desc in &res.descriptors {
        if desc.role == Role::Sampler {
            continue;
        }
        let inst = p
            .blocks
            .get(desc.site.0)
            .and_then(|blk| blk.insts.get(desc.site.1));
        let op_is_half = matches!(desc.source, Source::Loaded { .. })
            && inst.is_some_and(|ii| is_half16_typed_op(p, uses, ii));

        for leaf in desc.source.leaves() {
            let Source::Loaded { load, .. } = leaf else {
                continue;
            };
            let Some(addr) = scalar.get(load) else {
                continue;
            };
            if addr.dynamic.is_some() {
                if let Some(rp) = native.layout.get(addr.param)
                    && rp.root == RootType::Table
                {
                    dynamic_tables.insert(rp.slot);
                }
            } else if let Some(slot) = fixed_table_slot(native, scalar, leaf) {
                if op_is_half {
                    half_slots.insert(slot);
                } else {
                    non_half_slots.insert(slot);
                }
            }
        }
    }

    half_slots.retain(|slot| !non_half_slots.contains(slot) && !dynamic_tables.contains(&slot.0));
    half_slots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ir(words: &[u32]) -> Program {
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        crate::ir::build(&code, false, 64).expect("build test IR")
    }

    #[test]
    fn half16_use_detection_distinguishes_cvt_and_float_uses() {
        // v0 = s0; v1 = v_cvt_f32_f16(v0)   -> v0 read ONLY as half16
        // v2 = s1; v3 = v_add_f32(v2, v2)   -> v2 NOT half16
        // v4 = s2; v5 = v_cvt_f32_f16(v4); v6 = v_add_f32(v4, v4) -> mixed, NOT half16
        // v7 = s3 (unused)                  -> false (fail-closed)
        let p = build_ir(&[
            (0x3F << 25) | (0 << 17) | (0x01 << 9),            // v_mov_b32 v0, s0
            (0x3F << 25) | (1 << 17) | (0x0B << 9) | 256,      // v_cvt_f32_f16 v1, v0
            (0x3F << 25) | (2 << 17) | (0x01 << 9) | 1,        // v_mov_b32 v2, s1
            (0x03 << 25) | (3 << 17) | (2 << 9) | (256 + 2),   // v_add_f32 v3, v2, v2
            (0x3F << 25) | (4 << 17) | (0x01 << 9) | 2,        // v_mov_b32 v4, s2
            (0x3F << 25) | (5 << 17) | (0x0B << 9) | (256 + 4),// v_cvt_f32_f16 v5, v4
            (0x03 << 25) | (6 << 17) | (4 << 9) | (256 + 4),   // v_add_f32 v6, v4, v4
            (0x3F << 25) | (7 << 17) | (0x01 << 9) | 3,        // v_mov_b32 v7, s3
            0xBF81_0000,                                       // s_endpgm
        ]);
        let uses = ValueUseIndex::build(&p);
        let insts = &p.blocks[0].insts;
        let v0 = insts[0].write(Reg::V(0)).expect("v0");
        let v2 = insts[2].write(Reg::V(2)).expect("v2");
        let v4 = insts[4].write(Reg::V(4)).expect("v4");
        let v7 = insts[7].write(Reg::V(7)).expect("v7");

        assert!(is_read_only_as_half16(&p, &uses, v0));
        assert!(!is_read_only_as_half16(&p, &uses, v2));
        assert!(!is_read_only_as_half16(&p, &uses, v4));
        assert!(!is_read_only_as_half16(&p, &uses, v7));
    }
}
