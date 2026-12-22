//! Offline R2-04 / OI-011 indirect-dispatch 2D folding & tail-group guard IR passes.
//!
//! Eliminates the runtime `CS_GUARD_EI` / `run_cs211_guard` bridge completely by rewriting:
//! 1. **9 Producer Compute Shaders** (authoritative mapping: `docs/native/OI_011_D3_AUDIT.md`):
//!    - Mode B (`7334bda1` `CS_SetShadowMaskIndirectArgs`): writes `+0 = (ceil(X/4), 4, 1)` and
//!      `+12 = X` in-place (0 EXE patches).
//!    - Mode A (`+16` dual-slot) for GI (`70e2fecb`, `6086e106`), SR+Water (`108c1287` strictly
//!      `SR_buf_B` `MAT+0x40` only, `581dab2c`, `0d981141`, `1226dd44` strictly `SR_buf_B`
//!      `MAT+0x80` `off=0` only), and ProjDecal (`5cc27812`, `d67829d2`): preserves `+0` untouched
//!      for atomic tile-list indexing and non-folded consumers, initializes `+16 = (0, 4, 1)` in
//!      Clear/Reset shaders, and appends `AtomicUMax(uav[off+16], (old + delta + 3) >> 2)` after
//!      each target `AtomicAdd`.
//! 2. **11 Folded Consumer Compute Shaders** (7 existing `fold_1d_4x` + 4 former `over_65k_content`):
//!    - Lowers 1D `GroupId.x` as `linear_gid = (GroupId.x << 2) | GroupId.y`.
//!    - Injects a threadgroup-uniform entry guard reading exact `N` from native PC Root SRV
//!      `t244, space1` (`SLOT_EI_ARGS`, bound to the 32B-aligned indirect-arg slot base):
//!      Mode A reads `byte_off = 0`; Mode B reads `byte_off = 12`. If `linear_gid >= N`, returns
//!      immediately before touching any buffer, LDS, or barrier.

use std::cell::Cell;

use super::bitcode::{Attr, Bin, Cast, Module, Op, Term, V, pred};
use super::shader::{SLOT_EI_ARGS, Shader};
use crate::ShaderError;

/// Offline R2-04 indirect-dispatch folding / dual-slot rewrite rule for a single compute shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EiFoldRule {
    #[default]
    None,
    /// Fold `GroupId.x = (GroupId.x << 2) | GroupId.y` and inject entry tail-group guard:
    /// `if (linear_gid >= RawBufferLoad(t244, n_byte_off)) return;`.
    ConsumerFoldTailGuard { n_byte_off: u32 },
    /// `7334bda1` (`CS_SetShadowMaskIndirectArgs`): rewrite both `RawBufferStore(h, 0, X)`
    /// in-place to `RawBufferStore(h, 0, (X + 3) >> 2, 4, 1, X, mask=15)`.
    ProducerShadowmaskModeB,
    /// Mode A Clear/Reset (`70e2fecb` GI Clear, `5cc27812` ProjDecal Reset): keep all existing
    /// `RawBufferStore(h, off, 0, 1, 1)` untouched and append `RawBufferStore(h, off+16, 0, 4, 1)`.
    ProducerModeAClearAll { expected_stores: usize },
    /// Mode A Clear filtered by `MAT + mat_off` (`108c1287` SR Tiling Clear, `mat_off = 64` =
    /// `SR_buf_B`, strictly isolating `SR_buf_C` at `MAT + 96`): keep existing store untouched and
    /// when `off == 0`, store `(0, 4, 1)` at `off = 16`.
    ProducerModeAClearMatSlot0 { mat_off: u32 },
    /// Mode A Atomic (`6086e106` GI MaterialTilesInitial, `d67829d2` ProjDecalClassify): keep
    /// every `AtomicAdd(h, off, delta)` untouched and append
    /// `AtomicUMax(h, off + 16, (old + delta + 3) >> 2)`.
    ProducerModeAAtomicAll { expected_atomics: usize },
    /// Mode A Atomic filtered by `MAT + mat_off` and constant `off == 0` (`581dab2c` SR Opaque,
    /// `0d981141` SR Alpha, `1226dd44` SR Water, `mat_off = 128` = `SR_buf_B`, strictly isolating
    /// `SR_buf_C` at `MAT + 320` and non-folded slots `32/64/96`): keep existing `AtomicAdd`
    /// untouched and append `AtomicUMax(h, 16, (old + delta + 3) >> 2)`.
    ProducerModeAAtomicMatOff0 { mat_off: u32 },
    /// `361772dc` (`meshlet_tessellation:CS_CalcChunkOffsets_bef0f0d3_Wrapped`):
    /// Console indirect `DispatchMesh` is 1D and ignores `ThreadGroupCountY`/`Z`, so the original
    /// compute shader writes `(groups_x, 0, 0, 0, mask=15)` into the indirect mesh dispatch args
    /// UAV (`u8`). Standard PC D3D12 executes `X * Y * Z` groups (`X * 0 * 0 = 0`), dropping every
    /// tessellated meshlet draw (`MST_DS_*`). Rewrite in-place to `(groups_x, 1, 1, 0, mask=15)`.
    ProducerMeshTessCalcChunkOffsets,
}

thread_local! {
    static ACTIVE_RULE: Cell<EiFoldRule> = const { Cell::new(EiFoldRule::None) };
}

/// Runs `f` with `rule` active on the current thread (restores previous rule on return).
pub fn with_ei_fold_rule<R>(rule: EiFoldRule, f: impl FnOnce() -> R) -> R {
    let prev = ACTIVE_RULE.replace(rule);
    let out = f();
    ACTIVE_RULE.set(prev);
    out
}

pub(crate) fn current_ei_fold_rule() -> EiFoldRule {
    ACTIVE_RULE.get()
}

pub(crate) fn consumer_fold_active() -> bool {
    matches!(ACTIVE_RULE.get(), EiFoldRule::ConsumerFoldTailGuard { .. })
}

/// Applies the active R2-04 IR rewrite right after `lower_ir` and before `Shader::finish`.
pub(crate) fn apply_ei_fold(
    s: &mut Shader,
    root_srvs: &mut Vec<u8>,
    rule: EiFoldRule,
) -> Result<(), ShaderError> {
    match rule {
        EiFoldRule::None => Ok(()),
        EiFoldRule::ConsumerFoldTailGuard { n_byte_off } => {
            inject_consumer_tail_guard(s, root_srvs, n_byte_off);
            Ok(())
        }
        EiFoldRule::ProducerShadowmaskModeB => rewrite_shadowmask_mode_b(s),
        EiFoldRule::ProducerModeAClearAll { expected_stores } => {
            rewrite_mode_a_clear_all(s, expected_stores)
        }
        EiFoldRule::ProducerModeAClearMatSlot0 { mat_off } => {
            rewrite_mode_a_clear_mat_slot0(s, mat_off)
        }
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics } => {
            rewrite_mode_a_atomic_all(s, expected_atomics)
        }
        EiFoldRule::ProducerModeAAtomicMatOff0 { mat_off } => {
            rewrite_mode_a_atomic_mat_off0(s, mat_off)
        }
        EiFoldRule::ProducerMeshTessCalcChunkOffsets => {
            rewrite_mesh_tess_calc_chunk_offsets(s)
        }
    }
}

fn call_dxop_code(m: &Module, inst_id: u32) -> Option<(u32, &[V])> {
    let Op::Call(fn_id, ref args) = m.insts()[inst_id as usize].op else {
        return None;
    };
    let name = &m.funcs()[fn_id as usize].name;
    if !name.starts_with("dx.op.") {
        return None;
    }
    let code = m.int_value(*args.first()?)? as u32;
    Some((code, args.as_slice()))
}

fn remap_phi_block(m: &mut Module, from_blk: usize, to_blk: usize) {
    let n_insts = m.insts().len();
    for id in 0..n_insts {
        if let Op::Phi(ref mut inc) = m.insts_mut()[id].op {
            for (_, blk) in inc.iter_mut() {
                if *blk == from_blk {
                    *blk = to_blk;
                }
            }
        }
    }
}

/// Traces a heap-derived UAV handle back to its constant byte offset from a descriptor table base
/// (`add %mat, off` -> `lshr ..., 5` -> `select` clamp -> `createHandleFromHeap` -> `annotateHandle`).
fn trace_mat_byte_offset(m: &Module, mut v: V) -> Option<u32> {
    let mut in_slots = true;
    for _ in 0..16 {
        let V::Inst(id) = v else { return None };
        match &m.insts()[id as usize].op {
            Op::Call(fn_id, args) => {
                let name = m.funcs()[*fn_id as usize].name.as_str();
                if name == "dx.op.annotateHandle" || name == "dx.op.createHandleFromHeap" {
                    v = *args.get(1)?;
                } else {
                    return None;
                }
            }
            Op::Select(_, t, f) => {
                // Clamp select is `select oob, null_slot, real_slot`; follow non-constant branch.
                v = if m.int_value(*t).is_some() { *f } else { *t };
            }
            Op::Bin(Bin::LShr, a, b) if m.int_value(*b) == Some(5) => {
                in_slots = false;
                v = *a;
            }
            Op::Bin(Bin::Add, a, b) => {
                if let Some(k) = m.int_value(*b) {
                    let k = k as u32;
                    return Some(if in_slots { k.wrapping_mul(32) } else { k });
                }
                if let Some(k) = m.int_value(*a) {
                    let k = k as u32;
                    return Some(if in_slots { k.wrapping_mul(32) } else { k });
                }
                return None;
            }
            Op::Extract(_, _) => return Some(0),
            _ => return None,
        }
    }
    None
}

/// Injects entry guard `if (((GroupId.x << 2) | GroupId.y) >= RawBufferLoad(t244, n_byte_off)) return;`.
fn inject_consumer_tail_guard(s: &mut Shader, root_srvs: &mut Vec<u8>, n_byte_off: u32) {
    let orig_blk = s.m.new_block();
    let early_ret_blk = s.m.new_block();

    // Move original block 0 body + terminator into `orig_blk`.
    let orig_body = std::mem::take(&mut s.m.blocks_mut()[0].body);
    let orig_term = s.m.blocks_mut()[0].term.take();
    s.m.blocks_mut()[orig_blk].body = orig_body;
    s.m.blocks_mut()[orig_blk].term = orig_term;
    remap_phi_block(&mut s.m, 0, orig_blk);

    // Hoist zero-side-effect entry declarations (`allocateRayQuery`, `createHandleFromBinding`,
    // and `annotateHandle` directly annotating a hoisted binding handle) back to block 0 so DXIL
    // validation sees all ray-query allocations and binding handles in the entry block.
    let mut hoisted: Vec<u32> = Vec::new();
    let mut kept: Vec<u32> = Vec::new();
    let mut hoisted_ids: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let body_snapshot = std::mem::take(&mut s.m.blocks_mut()[orig_blk].body);
    for id in body_snapshot {
        let should_hoist = match call_dxop_code(&s.m, id) {
            Some((178, _)) | Some((217, _)) => true, // allocateRayQuery / createHandleFromBinding
            Some((216, args)) => matches!(args.get(1), Some(V::Inst(src)) if hoisted_ids.contains(src)),
            _ => false,
        };
        if should_hoist {
            hoisted_ids.insert(id);
            hoisted.push(id);
        } else {
            kept.push(id);
        }
    }
    s.m.blocks_mut()[0].body = hoisted;
    s.m.blocks_mut()[orig_blk].body = kept;

    // Emit threadgroup-uniform tail-group early exit in block 0.
    let i32t = s.t.i32;
    let res_ret = s.t.res_ret;
    let c0 = s.m.i32(0);
    let c1 = s.m.i32(1);
    let c2 = s.m.i32(2);
    let gx = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
    let gy = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c1]);
    let sh = s.m.bin(0, Bin::Shl, gx, c2);
    let lin = s.m.bin(0, Bin::Or, sh, gy);

    let ei_h = s.root_srv_handle(SLOT_EI_ARGS);
    if !root_srvs.contains(&SLOT_EI_ARGS) {
        root_srvs.push(SLOT_EI_ARGS);
    }
    let off = s.m.i32(n_byte_off);
    let iu = s.m.undef(i32t);
    let mask1 = s.m.i8(1);
    let align4 = s.m.i32(4);
    let loaded = s.op(
        0,
        "rawBufferLoad.f32",
        Attr::ReadOnly,
        res_ret,
        139,
        &[ei_h, off, iu, mask1, align4],
    );
    let rf = s.m.extract(0, loaded, 0);
    let n_val = s.m.cast(0, Cast::Bitcast, rf, i32t);
    let oob = s.m.cmp(0, pred::IUGE, lin, n_val);
    s.m.terminate(0, Term::CondBr(oob, early_ret_blk, orig_blk));
    s.m.terminate(early_ret_blk, Term::Ret);
}

/// `7334bda1` (`CS_SetShadowMaskIndirectArgs`): Mode B in-place rewrite of both `rawBufferStore`
/// calls from `(X, undef, undef, undef, mask=1)` to `((X + 3) >> 2, 4, 1, X, mask=15)`.
fn rewrite_shadowmask_mode_b(s: &mut Shader) -> Result<(), ShaderError> {
    let mut targets: Vec<(usize, usize, u32, V)> = Vec::new();
    for (blk_idx, blk) in s.m.blocks().iter().enumerate() {
        for (pos, &inst_id) in blk.body.iter().enumerate() {
            if let Some((140, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 10
                && s.m.int_value(args[2]) == Some(0)
                && s.m.int_value(args[8]) == Some(1)
            {
                targets.push((blk_idx, pos, inst_id, args[4]));
            }
        }
    }
    if targets.len() != 2 {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 7334bda1 Mode B expected exactly 2 rawBufferStore(off=0, mask=1)",
        });
    }
    let c3 = s.m.i32(3);
    let c2 = s.m.i32(2);
    let c4 = s.m.i32(4);
    let c1 = s.m.i32(1);
    let mask15 = s.m.i8(15);
    // Process in reverse order per block so earlier indices stay valid.
    for (blk_idx, pos, inst_id, x_val) in targets.into_iter().rev() {
        let rest = s.m.blocks_mut()[blk_idx].body.split_off(pos);
        let x_plus_3 = s.m.bin(blk_idx, Bin::Add, x_val, c3);
        let gx = s.m.bin(blk_idx, Bin::LShr, x_plus_3, c2);
        s.m.blocks_mut()[blk_idx].body.extend(rest);
        if let Op::Call(_, ref mut args) = s.m.insts_mut()[inst_id as usize].op {
            args[4] = gx;
            args[5] = c4;
            args[6] = c1;
            args[7] = x_val;
            args[8] = mask15;
        }
    }
    Ok(())
}

/// Mode A Clear/Reset (`70e2fecb`, `5cc27812`): append `rawBufferStore(h, off + 16, 0, 4, 1, mask=7)`
/// right after every existing `rawBufferStore(h, off, 0, 1, 1, mask=7)`.
fn rewrite_mode_a_clear_all(s: &mut Shader, expected_stores: usize) -> Result<(), ShaderError> {
    let mut targets: Vec<(usize, usize, V, V)> = Vec::new();
    for (blk_idx, blk) in s.m.blocks().iter().enumerate() {
        for (pos, &inst_id) in blk.body.iter().enumerate() {
            if let Some((140, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 10
                && s.m.int_value(args[4]) == Some(0)
                && s.m.int_value(args[5]) == Some(1)
                && s.m.int_value(args[6]) == Some(1)
                && s.m.int_value(args[8]) == Some(7)
            {
                targets.push((blk_idx, pos, args[1], args[2]));
            }
        }
    }
    if targets.len() != expected_stores {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 Mode A Clear unexpected rawBufferStore(0,1,1,mask=7) count",
        });
    }
    let void = s.t.void;
    let i32t = s.t.i32;
    let iu = s.m.undef(i32t);
    let c0 = s.m.i32(0);
    let c4 = s.m.i32(4);
    let c1 = s.m.i32(1);
    let c16 = s.m.i32(16);
    let mask7 = s.m.i8(7);
    let align4 = s.m.i32(4);
    for (blk_idx, pos, handle, off) in targets.into_iter().rev() {
        let rest = s.m.blocks_mut()[blk_idx].body.split_off(pos + 1);
        let off16 = match s.m.int_value(off) {
            Some(k) => s.m.i32((k as u32).wrapping_add(16)),
            None => s.m.bin(blk_idx, Bin::Add, off, c16),
        };
        s.op(
            blk_idx,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            void,
            140,
            &[handle, off16, iu, c0, c4, c1, iu, mask7, align4],
        );
        s.m.blocks_mut()[blk_idx].body.extend(rest);
    }
    Ok(())
}

/// `108c1287` (`SR_Tiling_Clear`): ONLY for the `rawBufferStore(h, off, 0, 1, 1, mask=7)` whose
/// UAV handle comes from `MAT + mat_off` (`64 = SR_buf_B`, NEVER `96 = SR_buf_C`!), keep the
/// original store untouched and when `off == 0`, store `(0, 4, 1)` at `off = 16`.
fn rewrite_mode_a_clear_mat_slot0(s: &mut Shader, mat_off: u32) -> Result<(), ShaderError> {
    let mut targets: Vec<(usize, usize, V, V)> = Vec::new();
    for (blk_idx, blk) in s.m.blocks().iter().enumerate() {
        for (pos, &inst_id) in blk.body.iter().enumerate() {
            if let Some((140, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 10
                && s.m.int_value(args[4]) == Some(0)
                && s.m.int_value(args[5]) == Some(1)
                && s.m.int_value(args[6]) == Some(1)
                && s.m.int_value(args[8]) == Some(7)
                && trace_mat_byte_offset(&s.m, args[1]) == Some(mat_off)
            {
                targets.push((blk_idx, pos, args[1], args[2]));
            }
        }
    }
    if targets.len() != 1 {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 108c1287 Mode A Clear expected exactly 1 store on SR_buf_B (MAT+0x40)",
        });
    }
    let (blk_idx, pos, handle, off) = targets[0];
    let store16_blk = s.m.new_block();
    let cont_blk = s.m.new_block();

    let after_insts = s.m.blocks_mut()[blk_idx].body.split_off(pos + 1);
    let orig_term = s.m.blocks_mut()[blk_idx].term.take();
    s.m.blocks_mut()[cont_blk].body = after_insts;
    s.m.blocks_mut()[cont_blk].term = orig_term;
    remap_phi_block(&mut s.m, blk_idx, cont_blk);

    let void = s.t.void;
    let i32t = s.t.i32;
    let iu = s.m.undef(i32t);
    let c0 = s.m.i32(0);
    let c4 = s.m.i32(4);
    let c1 = s.m.i32(1);
    let c16 = s.m.i32(16);
    let mask7 = s.m.i8(7);
    let align4 = s.m.i32(4);

    let is_slot0 = s.m.cmp(blk_idx, pred::EQ, off, c0);
    s.m.terminate(blk_idx, Term::CondBr(is_slot0, store16_blk, cont_blk));
    s.op(
        store16_blk,
        "rawBufferStore.i32",
        Attr::NoUnwind,
        void,
        140,
        &[handle, c16, iu, c0, c4, c1, iu, mask7, align4],
    );
    s.m.terminate(store16_blk, Term::Br(cont_blk));
    Ok(())
}

/// Appends `AtomicUMax(handle, off + 16, (old + delta + 3) >> 2)` right after each target `AtomicAdd`.
fn append_atomic_umax_fold(s: &mut Shader, targets: Vec<(usize, usize, u32, V, V, V)>) {
    let i32t = s.t.i32;
    let iu = s.m.undef(i32t);
    let c2 = s.m.i32(2);
    let c3 = s.m.i32(3);
    let c16 = s.m.i32(16);
    let op_umax = s.m.i32(7);
    for (blk_idx, pos, inst_id, handle, off, delta) in targets.into_iter().rev() {
        let rest = s.m.blocks_mut()[blk_idx].body.split_off(pos + 1);
        let old = V::Inst(inst_id);
        let sum = s.m.bin(blk_idx, Bin::Add, old, delta);
        let sum3 = s.m.bin(blk_idx, Bin::Add, sum, c3);
        let gx = s.m.bin(blk_idx, Bin::LShr, sum3, c2);
        let off16 = match s.m.int_value(off) {
            Some(k) => s.m.i32((k as u32).wrapping_add(16)),
            None => s.m.bin(blk_idx, Bin::Add, off, c16),
        };
        s.op(
            blk_idx,
            "atomicBinOp.i32",
            Attr::NoUnwind,
            i32t,
            78,
            &[handle, op_umax, off16, iu, iu, gx],
        );
        s.m.blocks_mut()[blk_idx].body.extend(rest);
    }
}

/// Mode A Atomic (`6086e106`, `d67829d2`): append `AtomicUMax` after all `expected_atomics` `AtomicAdd`s.
fn rewrite_mode_a_atomic_all(s: &mut Shader, expected_atomics: usize) -> Result<(), ShaderError> {
    let mut targets: Vec<(usize, usize, u32, V, V, V)> = Vec::new();
    for (blk_idx, blk) in s.m.blocks().iter().enumerate() {
        for (pos, &inst_id) in blk.body.iter().enumerate() {
            if let Some((78, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 7
                && s.m.int_value(args[2]) == Some(0) // atomicOp == Add
            {
                targets.push((blk_idx, pos, inst_id, args[1], args[3], args[6]));
            }
        }
    }
    if targets.len() != expected_atomics {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 Mode A Atomic unexpected AtomicAdd count",
        });
    }
    append_atomic_umax_fold(s, targets);
    Ok(())
}

/// Mode A Atomic filtered by `MAT + mat_off` and constant `off == 0` (`581dab2c`, `0d981141`,
/// `1226dd44`): strictly matches ONLY the `SR_buf_B` `off=0` `AtomicAdd`, leaving `SR_buf_C`
/// (`MAT+0x140`) and non-folded slots (`off=32/64/96`) completely untouched.
fn rewrite_mode_a_atomic_mat_off0(s: &mut Shader, mat_off: u32) -> Result<(), ShaderError> {
    let mut targets: Vec<(usize, usize, u32, V, V, V)> = Vec::new();
    for (blk_idx, blk) in s.m.blocks().iter().enumerate() {
        for (pos, &inst_id) in blk.body.iter().enumerate() {
            if let Some((78, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 7
                && s.m.int_value(args[2]) == Some(0) // atomicOp == Add
                && s.m.int_value(args[3]) == Some(0) // const byte_off == 0
                && trace_mat_byte_offset(&s.m, args[1]) == Some(mat_off)
            {
                targets.push((blk_idx, pos, inst_id, args[1], args[3], args[6]));
            }
        }
    }
    if targets.len() != 1 {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 SR Generate expected exactly 1 AtomicAdd(MAT+0x80, off=0)",
        });
    }
    append_atomic_umax_fold(s, targets);
    Ok(())
}

/// `361772dc` (`meshlet_tessellation:CS_CalcChunkOffsets_bef0f0d3_Wrapped`):
/// Rewrite the single indirect `DispatchMesh` argument store `rawBufferStore(uav, off, X, 0, 0, 0, mask=15)`
/// in-place to `rawBufferStore(uav, off, X, 1, 1, 0, mask=15)` so PC D3D12 dispatches `(X, 1, 1)` groups
/// instead of `X * 0 * 0 = 0`.
fn rewrite_mesh_tess_calc_chunk_offsets(s: &mut Shader) -> Result<(), ShaderError> {
    let mut targets: Vec<u32> = Vec::new();
    for blk in s.m.blocks() {
        for &inst_id in &blk.body {
            if let Some((140, args)) = call_dxop_code(&s.m, inst_id)
                && args.len() == 10
                && s.m.int_value(args[4]).is_none()
                && s.m.int_value(args[5]) == Some(0)
                && s.m.int_value(args[6]) == Some(0)
                && s.m.int_value(args[7]) == Some(0)
                && s.m.int_value(args[8]) == Some(15)
            {
                targets.push(inst_id);
            }
        }
    }
    if targets.len() != 1 {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "meshlet_tessellation CS_CalcChunkOffsets expected exactly 1 rawBufferStore(X,0,0,0,mask=15)",
        });
    }
    let c1 = s.m.i32(1);
    if let Op::Call(_, ref mut args) = s.m.insts_mut()[targets[0] as usize].op {
        args[5] = c1;
        args[6] = c1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::shader::Shader;

    #[test]
    fn calc_chunk_offsets_rewrites_zero_yz_to_one() {
        let mut s = Shader::new(false);
        let void = s.t.void;
        let i32t = s.t.i32;
        let iu = s.m.undef(i32t);
        let c0 = s.m.i32(0);
        let mask15 = s.m.i8(15);
        let align4 = s.m.i32(4);
        let gid = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
        let h_raw = s.m.undef(s.t.handle);
        // Original console store: (groups_x, 0, 0, 0, mask=15)
        let store = s.op(
            0,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            void,
            140,
            &[h_raw, c0, iu, gid, c0, c0, c0, mask15, align4],
        );
        let V::Inst(store_id) = store else {
            panic!("expected store inst");
        };
        rewrite_mesh_tess_calc_chunk_offsets(&mut s).expect("rewrite must match single store");
        let (code, args) = call_dxop_code(&s.m, store_id).expect("store dxop");
        assert_eq!(code, 140);
        assert_eq!(args[4], gid, "ThreadGroupCountX must be preserved");
        assert_eq!(s.m.int_value(args[5]), Some(1), "ThreadGroupCountY must become 1");
        assert_eq!(s.m.int_value(args[6]), Some(1), "ThreadGroupCountZ must become 1");
        assert_eq!(s.m.int_value(args[7]), Some(0), "4th dword must stay 0");
        assert_eq!(s.m.int_value(args[8]), Some(15), "mask must stay 15");
    }

    #[test]
    fn calc_chunk_offsets_fails_closed_when_missing_target() {
        let mut s = Shader::new(false);
        assert!(rewrite_mesh_tess_calc_chunk_offsets(&mut s).is_err());
    }
}
