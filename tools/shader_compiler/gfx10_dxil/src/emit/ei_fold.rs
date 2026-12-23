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
    /// Dual-role compute shader (`2b53ca68` `sr_denoising:CS_TemporalResolve2_Opaque_FrameStatistics`):
    /// 1) Consumes folded indirect args (`SR_buf_B_0 +0x00`, `ConsumerFoldTailGuard`), AND
    /// 2) Atomically produces `SR_buf_A` (`expected_atomics = 1` at `off = 0`), appending
    ///    `AtomicUMax(uav[off+16], (old + delta + 3) >> 2)` for `BilateralBlur` & `UpdateHistory`.
    ConsumerFoldAndProducerModeAAtomic { n_byte_off: u32, expected_atomics: usize },
    /// Exact-multiple-of-4 direct 1D -> 2D folded compute shader (`GroupId.x = (GroupId.x << 2) | GroupId.y`)
    /// for 4K `> 65,535` direct `Dispatch(X/4, 4, 1)` where `X = 4 * (probe_w * probe_h * layers)`
    /// has 0 tail groups (`33ee1143`, `97a2f12b`, `8f8078d6`, `ee754d94`). Needs no `t244` tail guard.
    ConsumerDirectFoldX4,
    /// Mode A Clear filtered by `MAT + mat_off` (`8bbe6eba` `CS_ResetRayTileArgs`, `mat_off = 32`
    /// = 2-slot Reconstruct args buffer, strictly isolating the two 32-slot Gather buffers at
    /// `mat_off = 0` & `64`): append `rawBufferStore(h, off + 16, 0, 4, 1, mask=7)` for every slot.
    ProducerModeAClearMatAll { mat_off: u32 },
    /// `89b325ec` (`scattering_transmittance_system:CS_ClassifyRayTiles`): widen packed `tileY`
    /// from 8 bits (`0..255`, overflowing at `y >= 2048` in 4K) to 9 bits (`0..511`, covering up
    /// to `4096 px` height) by shifting positive `f16` depth (bit 15 sign == 0) to bits `17..31`:
    /// `((f16(max(0, depth)) & 0x7FFF) << 17) | ((tileY & 0x1FF) << 8) | (tileX & 0xFF)`.
    ScatClassifyRayTiles9BitY,
    /// `fdb7312e` (`scattering_transmittance_system:CS_SortRayTiles`): shift 2-pass descending
    /// radix sort extract shifts from `16`/`22` to `17`/`23` to match the 15-bit positive `f16`
    /// depth key at bits `17..31` with zero `tileY` bit-16 leakage.
    ScatSortRayTiles15BitKey,
    /// All 64 `scattering_transmittance_system:CS_Gather*_Classified*` consumers: widen `tileY`
    /// unpack mask from `and (lshr packed, 8), 255` to `511` (`0x1FF`), matching `ScatClassifyRayTiles9BitY`.
    ScatGatherUnpack9BitY,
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
    matches!(
        ACTIVE_RULE.get(),
        EiFoldRule::ConsumerFoldTailGuard { .. }
            | EiFoldRule::ConsumerFoldAndProducerModeAAtomic { .. }
            | EiFoldRule::ConsumerDirectFoldX4
    )
}

/// Applies the active R2-04 IR rewrite right after `lower_ir` / `lower_lane_pairs_ir` and before
/// `Shader::finish`.
///
/// In 2-to-1 console Wave64 -> host Wave32 lane-pair lowering (`lane_pair == true`), every
/// per-lane instruction is lowered once for half 0 (lanes 0..31) and once for half 1 (lanes 32..63),
/// so exact per-lane site counts scale by `2` while threadgroup-uniform entry guards remain `1`.
pub(crate) fn apply_ei_fold(
    s: &mut Shader,
    root_srvs: &mut Vec<u8>,
    rule: EiFoldRule,
    lane_pair: bool,
) -> Result<(), ShaderError> {
    let scale = if lane_pair { 2 } else { 1 };
    match rule {
        EiFoldRule::None | EiFoldRule::ConsumerDirectFoldX4 => Ok(()),
        EiFoldRule::ConsumerFoldTailGuard { n_byte_off } => {
            inject_consumer_tail_guard(s, root_srvs, n_byte_off);
            Ok(())
        }
        EiFoldRule::ConsumerFoldAndProducerModeAAtomic {
            n_byte_off,
            expected_atomics,
        } => {
            rewrite_mode_a_atomic_all(s, expected_atomics * scale)?;
            inject_consumer_tail_guard(s, root_srvs, n_byte_off);
            Ok(())
        }
        EiFoldRule::ProducerShadowmaskModeB => rewrite_shadowmask_mode_b(s, scale),
        EiFoldRule::ProducerModeAClearAll { expected_stores } => {
            rewrite_mode_a_clear_all(s, expected_stores * scale)
        }
        EiFoldRule::ProducerModeAClearMatSlot0 { mat_off } => {
            rewrite_mode_a_clear_mat_slot0(s, mat_off, scale)
        }
        EiFoldRule::ProducerModeAClearMatAll { mat_off } => {
            rewrite_mode_a_clear_mat_all(s, mat_off, scale)
        }
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics } => {
            rewrite_mode_a_atomic_all(s, expected_atomics * scale)
        }
        EiFoldRule::ProducerModeAAtomicMatOff0 { mat_off } => {
            rewrite_mode_a_atomic_mat_off0(s, mat_off, scale)
        }
        EiFoldRule::ProducerMeshTessCalcChunkOffsets => {
            rewrite_mesh_tess_calc_chunk_offsets(s, scale)
        }
        EiFoldRule::ScatClassifyRayTiles9BitY => {
            let passes = super::shader_opt() & super::bitcode::opt::MODULE;
            if passes != 0 {
                s.m.optimise(passes);
            }
            rewrite_scat_classify_9bit_y(s, scale)
        }
        EiFoldRule::ScatSortRayTiles15BitKey => {
            let passes = super::shader_opt() & super::bitcode::opt::MODULE;
            if passes != 0 {
                s.m.optimise(passes);
            }
            rewrite_scat_sort_15bit_key(s, scale)
        }
        EiFoldRule::ScatGatherUnpack9BitY => {
            let passes = super::shader_opt() & super::bitcode::opt::MODULE;
            if passes != 0 {
                s.m.optimise(passes);
            }
            rewrite_scat_gather_9bit_y(s, scale)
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
fn rewrite_shadowmask_mode_b(s: &mut Shader, scale: usize) -> Result<(), ShaderError> {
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
    if targets.len() != 2 * scale {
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
fn rewrite_mode_a_clear_mat_slot0(
    s: &mut Shader,
    mat_off: u32,
    scale: usize,
) -> Result<(), ShaderError> {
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
    if targets.len() != scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 108c1287 Mode A Clear expected exactly 1 store on SR_buf_B (MAT+0x40)",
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
        let store16_blk = s.m.new_block();
        let cont_blk = s.m.new_block();

        let after_insts = s.m.blocks_mut()[blk_idx].body.split_off(pos + 1);
        let orig_term = s.m.blocks_mut()[blk_idx].term.take();
        s.m.blocks_mut()[cont_blk].body = after_insts;
        s.m.blocks_mut()[cont_blk].term = orig_term;
        remap_phi_block(&mut s.m, blk_idx, cont_blk);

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
    }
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
fn rewrite_mode_a_atomic_mat_off0(
    s: &mut Shader,
    mat_off: u32,
    scale: usize,
) -> Result<(), ShaderError> {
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
    if targets.len() != scale {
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
fn rewrite_mesh_tess_calc_chunk_offsets(s: &mut Shader, scale: usize) -> Result<(), ShaderError> {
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
    if targets.len() != scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "meshlet_tessellation CS_CalcChunkOffsets expected exactly 1 rawBufferStore(X,0,0,0,mask=15)",
        });
    }
    let c1 = s.m.i32(1);
    for inst_id in targets {
        if let Op::Call(_, ref mut args) = s.m.insts_mut()[inst_id as usize].op {
            args[5] = c1;
            args[6] = c1;
        }
    }
    Ok(())
}

/// Mode A Clear filtered by `MAT + mat_off` (`8bbe6eba` `CS_ResetRayTileArgs`, `mat_off = 32` =
/// 2-slot Reconstruct args buffer): append `rawBufferStore(h, off + 16, 0, 4, 1, mask=7)` after
/// the single matching store while leaving other descriptor-table offsets completely untouched.
fn rewrite_mode_a_clear_mat_all(
    s: &mut Shader,
    mat_off: u32,
    scale: usize,
) -> Result<(), ShaderError> {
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
    if targets.len() != scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "R2-04 Mode A ClearMatAll expected exactly 1 store at target MAT+mat_off",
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

fn find_inst_pos(m: &Module, inst_id: u32) -> Option<(usize, usize)> {
    for (b, blk) in m.blocks().iter().enumerate() {
        if let Some(pos) = blk.body.iter().position(|&id| id == inst_id) {
            return Some((b, pos));
        }
    }
    None
}

/// `89b325ec` (`scattering_transmittance_system:CS_ClassifyRayTiles`):
/// Rewrite both `(legacyF32ToF16(depth) << 16) | ((tileY << 8) | tileX)` pack sites to
/// `((legacyF32ToF16(FMax(0.0, depth)) & 0x7FFF) << 17) | (((tileY & 0x1FF) << 8) | (tileX & 0xFF))`.
fn rewrite_scat_classify_9bit_y(s: &mut Shader, scale: usize) -> Result<(), ShaderError> {
    let mut shl_targets: Vec<(u32, u32, V)> = Vec::new();
    for blk in s.m.blocks() {
        for &inst_id in &blk.body {
            if let Op::Bin(Bin::Shl, V::Inst(f16_id), k16) = s.m.insts()[inst_id as usize].op
                && s.m.int_value(k16) == Some(16)
                && let Some((130, args)) = call_dxop_code(&s.m, f16_id)
                && args.len() == 2
            {
                shl_targets.push((inst_id, f16_id, args[1]));
            }
        }
    }
    if shl_targets.len() != 2 * scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY expected exactly 2 (legacyF32ToF16 << 16) sites",
        });
    }

    // Locate the `(tileY << 8) | tileX` operand combined with each `(f16 << 16)`.
    let mut xy_targets: Vec<(u32, u32, V, V, bool)> = Vec::new(); // (xy_or_id, shl_y_id, tile_y, tile_x, x_is_rhs)
    let mut matched_shls: Vec<u32> = Vec::new();
    for blk in s.m.blocks() {
        for &or_id in &blk.body {
            if let Op::Bin(Bin::Or, a, b) = s.m.insts()[or_id as usize].op {
                let pair = if let V::Inst(id) = b
                    && shl_targets.iter().any(|&(sid, _, _)| sid == id)
                {
                    Some((id, a))
                } else if let V::Inst(id) = a
                    && shl_targets.iter().any(|&(sid, _, _)| sid == id)
                {
                    Some((id, b))
                } else {
                    None
                };
                if let Some((shl_id, V::Inst(xy_id))) = pair
                    && let Op::Bin(Bin::Or, xa, xb) = s.m.insts()[xy_id as usize].op
                {
                    let xy_match = if let V::Inst(sy) = xa
                        && let Op::Bin(Bin::Shl, ty, k8) = s.m.insts()[sy as usize].op
                        && s.m.int_value(k8) == Some(8)
                    {
                        Some((sy, ty, xb, true))
                    } else if let V::Inst(sy) = xb
                        && let Op::Bin(Bin::Shl, ty, k8) = s.m.insts()[sy as usize].op
                        && s.m.int_value(k8) == Some(8)
                    {
                        Some((sy, ty, xa, false))
                    } else {
                        None
                    };
                    if let Some((sy, ty, tx, x_is_rhs)) = xy_match {
                        if !matched_shls.contains(&shl_id) {
                            matched_shls.push(shl_id);
                        }
                        if !xy_targets.iter().any(|&(id, _, _, _, _)| id == xy_id) {
                            xy_targets.push((xy_id, sy, ty, tx, x_is_rhs));
                        }
                    }
                }
            }
        }
    }
    if matched_shls.len() != 2 * scale || xy_targets.is_empty() {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY expected both (f16<<16) sites ORed with ((tileY<<8)|tileX)",
        });
    }

    let f32t = s.t.f32;
    let c_f0 = s.m.f32(0);
    let c_511 = s.m.i32(511);
    let c_255 = s.m.i32(255);
    let c_7fff = s.m.i32(0x7FFF);
    let c_17 = s.m.i32(17);

    // Mask tileY (& 0x1FF) and tileX (& 0xFF) so neither coordinate can spill across fields.
    for (xy_id, shl_y_id, tile_y, tile_x, x_is_rhs) in xy_targets {
        let (yb, ypos) = find_inst_pos(&s.m, shl_y_id).ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY missing shl_y_id block",
        })?;
        let rest_y = s.m.blocks_mut()[yb].body.split_off(ypos);
        let y9 = s.m.bin(yb, Bin::And, tile_y, c_511);
        s.m.blocks_mut()[yb].body.extend(rest_y);
        if let Op::Bin(Bin::Shl, ref mut lhs, _) = s.m.insts_mut()[shl_y_id as usize].op {
            *lhs = y9;
        }

        let (xb, xpos) = find_inst_pos(&s.m, xy_id).ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY missing xy_id block",
        })?;
        let rest_x = s.m.blocks_mut()[xb].body.split_off(xpos);
        let x8 = s.m.bin(xb, Bin::And, tile_x, c_255);
        s.m.blocks_mut()[xb].body.extend(rest_x);
        if let Op::Bin(Bin::Or, ref mut lhs, ref mut rhs) = s.m.insts_mut()[xy_id as usize].op {
            if x_is_rhs {
                *rhs = x8;
            } else {
                *lhs = x8;
            }
        }
    }

    // Clamp depth >= +0.0 before f32->f16, mask f16 & 0x7FFF, and shift by 17 instead of 16.
    for (shl_id, f16_id, depth_v) in shl_targets {
        let (fb, fpos) = find_inst_pos(&s.m, f16_id).ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY missing f16_id block",
        })?;
        let rest_f = s.m.blocks_mut()[fb].body.split_off(fpos);
        let pos_depth = s.op(fb, "binary.f32", Attr::ReadNone, f32t, 35, &[c_f0, depth_v]);
        s.m.blocks_mut()[fb].body.extend(rest_f);
        if let Op::Call(_, ref mut args) = s.m.insts_mut()[f16_id as usize].op {
            args[1] = pos_depth;
        }

        let (sb, spos) = find_inst_pos(&s.m, shl_id).ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "ScatClassifyRayTiles9BitY missing shl_id block",
        })?;
        let rest_s = s.m.blocks_mut()[sb].body.split_off(spos);
        let f15 = s.m.bin(sb, Bin::And, V::Inst(f16_id), c_7fff);
        s.m.blocks_mut()[sb].body.extend(rest_s);
        s.m.insts_mut()[shl_id as usize].op = Op::Bin(Bin::Shl, f15, c_17);
    }
    Ok(())
}

/// `fdb7312e` (`scattering_transmittance_system:CS_SortRayTiles`):
/// Shift 2-pass descending radix sort key extraction from `lshr 16` -> `17` (Pass 1, 2*scale sites)
/// and `lshr 22` -> `23` (Pass 2, 2*scale sites) to match 15-bit positive `f16` depth in bits `17..31`.
fn rewrite_scat_sort_15bit_key(s: &mut Shader, scale: usize) -> Result<(), ShaderError> {
    let mut pass1: Vec<u32> = Vec::new();
    let mut pass2: Vec<u32> = Vec::new();
    let is_all_ones = |v: V| matches!(s.m.int_value(v), Some(-1) | Some(0xffff_ffff));
    for blk in s.m.blocks() {
        for &inst_id in &blk.body {
            if let Op::Bin(Bin::Xor, a, b) = s.m.insts()[inst_id as usize].op {
                let src = if is_all_ones(b) {
                    Some(a)
                } else if is_all_ones(a) {
                    Some(b)
                } else {
                    None
                };
                if let Some(V::Inst(shr_id)) = src
                    && let Op::Bin(Bin::LShr, _, k) = s.m.insts()[shr_id as usize].op
                {
                    match s.m.int_value(k) {
                        Some(16) => pass1.push(shr_id),
                        Some(22) => pass2.push(shr_id),
                        _ => {}
                    }
                }
            }
        }
    }
    if pass1.len() != 2 * scale || pass2.len() != 2 * scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "ScatSortRayTiles15BitKey expected 2 Pass1 (lshr 16) + 2 Pass2 (lshr 22) radix sites",
        });
    }
    let c17 = s.m.i32(17);
    let c23 = s.m.i32(23);
    for id in pass1 {
        if let Op::Bin(Bin::LShr, _, ref mut rhs) = s.m.insts_mut()[id as usize].op {
            *rhs = c17;
        }
    }
    for id in pass2 {
        if let Op::Bin(Bin::LShr, _, ref mut rhs) = s.m.insts_mut()[id as usize].op {
            *rhs = c23;
        }
    }
    Ok(())
}

/// All 64 `scattering_transmittance_system:CS_Gather*_Classified*` consumers:
/// Widen `tileY = (packed >> 8) & 255` to `(packed >> 8) & 511` (`0x1FF`) after verifying the
/// same `packed` value is also unpacked as `(packed << 3) & 2040` for `tileX`.
fn rewrite_scat_gather_9bit_y(s: &mut Shader, scale: usize) -> Result<(), ShaderError> {
    let mut shl3_2040_bases: Vec<V> = Vec::new();
    for blk in s.m.blocks() {
        for &inst_id in &blk.body {
            if let Op::Bin(Bin::And, a, b) = s.m.insts()[inst_id as usize].op {
                let other = if s.m.int_value(b) == Some(2040) {
                    Some(a)
                } else if s.m.int_value(a) == Some(2040) {
                    Some(b)
                } else {
                    None
                };
                if let Some(V::Inst(shl_id)) = other
                    && let Op::Bin(Bin::Shl, base, k3) = s.m.insts()[shl_id as usize].op
                    && s.m.int_value(k3) == Some(3)
                {
                    shl3_2040_bases.push(base);
                }
            }
        }
    }

    let mut targets: Vec<(u32, bool)> = Vec::new(); // (and_id, mask_is_rhs)
    for blk in s.m.blocks() {
        for &inst_id in &blk.body {
            if let Op::Bin(Bin::And, a, b) = s.m.insts()[inst_id as usize].op {
                let candidate = if s.m.int_value(b) == Some(255) {
                    Some((a, true))
                } else if s.m.int_value(a) == Some(255) {
                    Some((b, false))
                } else {
                    None
                };
                if let Some((V::Inst(shr_id), mask_is_rhs)) = candidate
                    && let Op::Bin(Bin::LShr, base, k8) = s.m.insts()[shr_id as usize].op
                    && s.m.int_value(k8) == Some(8)
                    && shl3_2040_bases.contains(&base)
                {
                    targets.push((inst_id, mask_is_rhs));
                }
            }
        }
    }
    if targets.len() != scale {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "ScatGatherUnpack9BitY expected exactly 1 ((packed>>8)&255) paired with ((packed<<3)&2040)",
        });
    }
    let c511 = s.m.i32(511);
    for (and_id, mask_is_rhs) in targets {
        if let Op::Bin(Bin::And, ref mut lhs, ref mut rhs) = s.m.insts_mut()[and_id as usize].op {
            if mask_is_rhs {
                *rhs = c511;
            } else {
                *lhs = c511;
            }
        }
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
        rewrite_mesh_tess_calc_chunk_offsets(&mut s, 1).expect("rewrite must match single store");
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
        assert!(rewrite_mesh_tess_calc_chunk_offsets(&mut s, 1).is_err());
    }

    #[test]
    fn scat_classify_widens_tile_y_to_9bit_and_clamps_depth() {
        let mut s = Shader::new(false);
        let i32t = s.t.i32;
        let f32t = s.t.f32;
        let c0 = s.m.i32(0);
        let c1 = s.m.i32(1);
        let c8 = s.m.i32(8);
        let c16 = s.m.i32(16);
        let tx = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
        let ty = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c1]);
        let d1 = s.m.f32(1.5f32.to_bits());
        let d2 = s.m.f32(10.0f32.to_bits());
        let sh_y = s.m.bin(0, Bin::Shl, ty, c8);
        let xy = s.m.bin(0, Bin::Or, sh_y, tx);
        let f16_1 = s.op(0, "legacyF32ToF16", Attr::ReadNone, i32t, 130, &[d1]);
        let sh1 = s.m.bin(0, Bin::Shl, f16_1, c16);
        let _p1 = s.m.bin(0, Bin::Or, xy, sh1);
        let f16_2 = s.op(0, "legacyF32ToF16", Attr::ReadNone, i32t, 130, &[d2]);
        let sh2 = s.m.bin(0, Bin::Shl, f16_2, c16);
        let _p2 = s.m.bin(0, Bin::Or, xy, sh2);
        let _ = f32t;

        rewrite_scat_classify_9bit_y(&mut s, 1).expect("must rewrite both pack sites");
        let V::Inst(sh1_id) = sh1 else { unreachable!() };
        let V::Inst(sh2_id) = sh2 else { unreachable!() };
        for id in [sh1_id, sh2_id] {
            let Op::Bin(Bin::Shl, V::Inst(and_id), k) = s.m.insts()[id as usize].op else {
                panic!("expected shl of masked f16");
            };
            assert_eq!(s.m.int_value(k), Some(17));
            let Op::Bin(Bin::And, V::Inst(f16_id), m) = s.m.insts()[and_id as usize].op else {
                panic!("expected f16 & 0x7FFF");
            };
            assert_eq!(s.m.int_value(m), Some(0x7FFF));
            let (130, args) = call_dxop_code(&s.m, f16_id).expect("legacyF32ToF16") else {
                panic!("expected legacyF32ToF16");
            };
            let V::Inst(fmax_id) = args[1] else { panic!("expected FMax inst") };
            let (35, _) = call_dxop_code(&s.m, fmax_id).expect("FMax") else {
                panic!("expected FMax(0, depth)");
            };
        }
        // Negative fail-closed test: empty shader must error.
        let mut empty = Shader::new(false);
        assert!(rewrite_scat_classify_9bit_y(&mut empty, 1).is_err());
    }

    #[test]
    fn scat_sort_shifts_16_22_to_17_23_and_fails_closed() {
        let mut s = Shader::new(false);
        let i32t = s.t.i32;
        let c0 = s.m.i32(0);
        let c16 = s.m.i32(16);
        let c22 = s.m.i32(22);
        let cm1 = s.m.i32(u32::MAX);
        let v = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
        let s1a = s.m.bin(0, Bin::LShr, v, c16);
        let _x1a = s.m.bin(0, Bin::Xor, s1a, cm1);
        let s1b = s.m.bin(0, Bin::LShr, v, c16);
        let _x1b = s.m.bin(0, Bin::Xor, s1b, cm1);
        let s2a = s.m.bin(0, Bin::LShr, v, c22);
        let _x2a = s.m.bin(0, Bin::Xor, s2a, cm1);
        let s2b = s.m.bin(0, Bin::LShr, v, c22);
        let _x2b = s.m.bin(0, Bin::Xor, s2b, cm1);

        rewrite_scat_sort_15bit_key(&mut s, 1).expect("must rewrite 4 radix shifts");
        for (sv, want) in [(s1a, 17), (s1b, 17), (s2a, 23), (s2b, 23)] {
            let V::Inst(id) = sv else { unreachable!() };
            let Op::Bin(Bin::LShr, _, k) = s.m.insts()[id as usize].op else {
                panic!("expected lshr");
            };
            assert_eq!(s.m.int_value(k), Some(want));
        }
        // Fail closed when count != 2+2.
        assert!(rewrite_scat_sort_15bit_key(&mut s, 1).is_err());

        // Lane-pair (scale=2) must require and rewrite exactly 4 Pass1 + 4 Pass2 sites.
        let mut lp = Shader::new(false);
        let i32t = lp.t.i32;
        let c0 = lp.m.i32(0);
        let c16 = lp.m.i32(16);
        let c22 = lp.m.i32(22);
        let cm1 = lp.m.i32(u32::MAX);
        let v = lp.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
        let mut s1s = Vec::new();
        let mut s2s = Vec::new();
        for _ in 0..4 {
            let a = lp.m.bin(0, Bin::LShr, v, c16);
            let _ = lp.m.bin(0, Bin::Xor, a, cm1);
            s1s.push(a);
            let b = lp.m.bin(0, Bin::LShr, v, c22);
            let _ = lp.m.bin(0, Bin::Xor, b, cm1);
            s2s.push(b);
        }
        assert!(rewrite_scat_sort_15bit_key(&mut lp, 1).is_err());
        rewrite_scat_sort_15bit_key(&mut lp, 2).expect("lane-pair scale=2 must rewrite 4+4 sites");
        for sv in s1s {
            let V::Inst(id) = sv else { unreachable!() };
            let Op::Bin(Bin::LShr, _, k) = lp.m.insts()[id as usize].op else { unreachable!() };
            assert_eq!(lp.m.int_value(k), Some(17));
        }
        for sv in s2s {
            let V::Inst(id) = sv else { unreachable!() };
            let Op::Bin(Bin::LShr, _, k) = lp.m.insts()[id as usize].op else { unreachable!() };
            assert_eq!(lp.m.int_value(k), Some(23));
        }
    }

    #[test]
    fn scat_gather_widens_255_to_511_and_ignores_unpaired() {
        let mut s = Shader::new(false);
        let i32t = s.t.i32;
        let c0 = s.m.i32(0);
        let c3 = s.m.i32(3);
        let c8 = s.m.i32(8);
        let c255 = s.m.i32(255);
        let c2040 = s.m.i32(2040);
        let p = s.op(0, "groupId.i32", Attr::ReadNone, i32t, 94, &[c0]);
        let sh3 = s.m.bin(0, Bin::Shl, p, c3);
        let _tx = s.m.bin(0, Bin::And, sh3, c2040);
        let shr8 = s.m.bin(0, Bin::LShr, p, c8);
        let ty = s.m.bin(0, Bin::And, shr8, c255);

        rewrite_scat_gather_9bit_y(&mut s, 1).expect("must rewrite paired 255 -> 511");
        let V::Inst(ty_id) = ty else { unreachable!() };
        let Op::Bin(Bin::And, _, m) = s.m.insts()[ty_id as usize].op else {
            panic!("expected and");
        };
        assert_eq!(s.m.int_value(m), Some(511));
        // Second call must fail closed (no 255 remaining).
        assert!(rewrite_scat_gather_9bit_y(&mut s, 1).is_err());
    }
}
