//! GTA VI Offline 100% DXIL Shader Compiler (`tools/shader_compiler`).
//!
//! Extracts ALL shaders from `shaders.rpf` (`SGD5` streams) + embedded DXBC shaders
//! inside `game_scarlett_master.exe.bak`, compiles every single one OFFLINE to native
//! SM 6.6 PC DXIL, validates & signs every container with Windows SDK `dxil.dll`,
//! and writes a target-specific G6DX pack.
//!
//! Result: ZERO runtime shader translation, ZERO runtime DXIL validation, O(log N) mmap lookup.

use anyhow::{Context, Result, bail};
use clap::Parser;
use gfx10_dxil::emit::census::KINDS;
use gfx10_dxil::emit::validator::Validator;
use gfx10_dxil::emit::{
    EiFoldRule, HostShader, SLOT_FAULTS, SLOT_MEMORY, T2_CS_DEPTH_UPSCALE_KEY,
    T2_PS_DEPTH_UPSCALE_KEY, build_t2_depth_upscale_ps, set_fold_1d_x4, set_host_max_wave,
    set_loop_limit, set_view_heap_limit, with_ei_fold_rule,
};
use gfx10_dxil::native::HwStage;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const SGD5_MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
const MAX_UNPACKED: usize = 64 << 20;
const G6DX_MAGIC: &[u8; 4] = b"G6DX";

/// Deterministic git-tracked list of R2-04 / OI-011 1D >65535 compute consumers compiled with
/// 2D folding (`GroupId.x = (GroupId.x << 2) | GroupId.y`, G6DX flag bit `0x08`) + threadgroup-
/// uniform tail-group early exit reading exact `N` from native Root SRV `t244, space1`:
/// - Mode A (`n_byte_off = 0`): 16 pure consumers (GI `GI_buf_C` ×2, GI `GI_buf_A` ×4,
///   SR+Water `SR_buf_B` ×2 [note `2b53ca68` is dual-role in `BUILTIN_EI_PRODUCER_RULES`],
///   SR `SR_buf_A` ×2, Scattering Reconstruct ×2, ProjDecal ×4)
/// - Mode B (`n_byte_off = 12`): 2 consumers (Shadowmask Denoise + Trace)
/// Authoritative mapping: `docs/native/OI_011_D3_AUDIT.md` §2.1 & 4K >65535 audit.
const BUILTIN_FOLD_1D_X4_KEYS: [([u8; 16], u32); 18] = [
    // water_shading:CS_Transmission_ce7846c1_Wrapped (Mode A: SR_buf_B_1 +0x00)
    ([0x1f, 0x20, 0xc5, 0xa4, 0x0e, 0x91, 0xfb, 0xfb, 0x28, 0xca, 0x47, 0x78, 0x8e, 0x2d, 0x0e, 0x57], 0),
    // vfx_proj_decal_vbuffer:CS_ProjDecalResolve_Vectorized_466256e5_Wrapped (Mode A: ProjDecal Resolve +0x20)
    ([0x40, 0xb3, 0x53, 0xb4, 0xa7, 0x49, 0x11, 0x95, 0x69, 0xf7, 0xad, 0x67, 0xd6, 0x7f, 0x29, 0x32], 0),
    // vfx_proj_decal_vbuffer:CS_ProjDecalResolve_Scalarized_466256e5_Wrapped (Mode A: ProjDecal Resolve +0x00)
    ([0x48, 0x9f, 0xa6, 0x03, 0x2f, 0x23, 0x5d, 0x7f, 0xa7, 0xa2, 0x4a, 0xe5, 0x63, 0x21, 0xed, 0x52], 0),
    // vfx_proj_decal_vbuffer:CS_ProjDecalReduceClassification_Scalarized_98508564_Wrapped (Mode A: ProjDecal Reduce +0x00)
    ([0x49, 0x98, 0xaa, 0xd0, 0x74, 0x54, 0x01, 0x59, 0x85, 0x96, 0x0a, 0x4e, 0x1f, 0x56, 0x67, 0x85], 0),
    // vfx_proj_decal_vbuffer:CS_ProjDecalReduceClassification_Vectorized_98508564_Wrapped (Mode A: ProjDecal Reduce +0x20)
    ([0x4e, 0x13, 0xaa, 0x94, 0x3c, 0x37, 0x49, 0x18, 0x56, 0x47, 0xd5, 0x13, 0x5b, 0x88, 0x06, 0xad], 0),
    // shadowmask:CS_TraceShadowRays_Checkerboard_c568be8a_Wrapped (Mode B: Shadowmask Trace +12)
    ([0x64, 0x97, 0xe1, 0x58, 0x1c, 0xe5, 0x01, 0x23, 0xb8, 0x60, 0xaa, 0xe7, 0xc8, 0xba, 0x3a, 0xfd], 12),
    // shadowmask:CS_DenoiseShadowMaskLDSPacked_113e2add_Wrapped (Mode B: Shadowmask Denoise +12)
    ([0x6d, 0x23, 0x36, 0x46, 0x22, 0x41, 0x88, 0x69, 0xda, 0xc8, 0xda, 0xe9, 0x19, 0x20, 0x6f, 0xde], 12),
    // sr_denoising:CS_TemporalResolve1_Alpha_68979fba_Wrapped (Mode A: SR_buf_B_alpha +0x00)
    ([0x75, 0x14, 0x92, 0xca, 0xb0, 0x0e, 0x6b, 0xa0, 0x87, 0xd7, 0x37, 0x09, 0x06, 0xed, 0xf2, 0x0a], 0),
    // indirect_diffuse_lighting:CS_FinalGather_1_1_1_0_a1d0fa7d_Wrapped (Mode A: GI_buf_C +0x20)
    ([0xf7, 0x5c, 0x3d, 0x45, 0x4a, 0x44, 0xe1, 0xf9, 0x4d, 0xeb, 0xb9, 0xa7, 0x0c, 0xa6, 0x25, 0x27], 0),
    // indirect_diffuse_lighting:CS_FinalGather_0_1_1_0_a1d0fa7d_Wrapped (Mode A: GI_buf_C +0x00)
    ([0xff, 0x32, 0x59, 0x58, 0xa4, 0x13, 0x5c, 0x86, 0x45, 0xde, 0xdc, 0x53, 0x4e, 0x1c, 0x2f, 0x3c], 0),
    // --- 4K >65535 indirect consumers (Mode A +0x00 / +0x20) ---
    // indirect_diffuse_lighting:CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar_43a82a92 (GI_buf_A +0x00)
    ([0xce, 0xdd, 0x47, 0x18, 0xc7, 0x2e, 0x75, 0x7e, 0xf9, 0xc1, 0x82, 0x37, 0xd4, 0xfc, 0x6d, 0xad], 0),
    // indirect_diffuse_lighting:CS_ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning_ff46f98f (GI_buf_A +0x00)
    ([0x1d, 0xfa, 0x27, 0x66, 0x34, 0x20, 0x7a, 0xc4, 0xec, 0xe4, 0x4b, 0x6e, 0x75, 0xe6, 0xfa, 0x59], 0),
    // indirect_diffuse_lighting:CS_ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning_WithFar_ff46f98f (GI_buf_A +0x00)
    ([0x3d, 0xcb, 0xb3, 0x53, 0xb8, 0x1e, 0xbd, 0xda, 0xa8, 0xdf, 0xad, 0xfe, 0x69, 0x64, 0x2b, 0x7a], 0),
    // indirect_diffuse_lighting:CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_43a82a92 (GI_buf_A +0x00)
    ([0x58, 0xb5, 0xb1, 0x09, 0xaf, 0xd3, 0x95, 0x2c, 0x09, 0xe2, 0x21, 0x50, 0xf4, 0xf8, 0x32, 0x8d], 0),
    // scattering_transmittance_system:CS_ReconstructRaymarchClassifiedFull_2d384eab (Scat Reconstruct +0x00)
    ([0xe6, 0x49, 0x45, 0x54, 0x8a, 0xf6, 0x84, 0xd9, 0xbb, 0xc8, 0x19, 0x47, 0x22, 0x71, 0xd5, 0xf7], 0),
    // scattering_transmittance_system:CS_ReconstructRaymarchClassifiedNoAlpha_2d384eab (Scat Reconstruct +0x20)
    ([0x39, 0xf4, 0xc2, 0xa2, 0x1a, 0x30, 0x53, 0xfd, 0x81, 0x14, 0x8d, 0x27, 0xc1, 0xd3, 0xe9, 0x5d], 0),
    // sr_denoising:CS_BilateralBlur_e877ef6e (SR_buf_A +0x00)
    ([0x79, 0xc4, 0xfc, 0x6d, 0x8f, 0x0b, 0x7f, 0xb4, 0x27, 0x20, 0xaa, 0x4a, 0xe9, 0xdc, 0x59, 0x48], 0),
    // sr_denoising:CS_UpdateHistory_e877ef6e (SR_buf_A +0x00)
    ([0xcf, 0x64, 0x1f, 0x46, 0x8c, 0xe0, 0xff, 0x76, 0x11, 0xbd, 0x01, 0xaa, 0xc2, 0xc2, 0xc1, 0xef], 0),
];

/// Deterministic git-tracked list of offline indirect-dispatch producer / dual-role / direct-fold /
/// 4K scattering `tileY` 9-bit rewrite rules.
const BUILTIN_EI_PRODUCER_RULES: [([u8; 16], EiFoldRule); 22] = [
    // shadowmask:CS_SetShadowMaskIndirectArgs_c915f185_Wrapped (Mode B in-place: +0=(ceil(X/4),4,1), +12=X)
    (
        [0x73, 0x34, 0xbd, 0xa1, 0x51, 0xab, 0xb1, 0x13, 0xe8, 0x0b, 0x8b, 0xe9, 0x63, 0x67, 0x55, 0x04],
        EiFoldRule::ProducerShadowmaskModeB,
    ),
    // indirect_diffuse_lighting:CS_ClearScreenTilesArgs_b55b1ccf_Wrapped (GI Mode A Clear: +16=(0,4,1))
    (
        [0x70, 0xe2, 0xfe, 0xcb, 0x83, 0xda, 0xeb, 0x63, 0x32, 0x2c, 0x22, 0x6a, 0xef, 0xf9, 0xd0, 0xf4],
        EiFoldRule::ProducerModeAClearAll { expected_stores: 1 },
    ),
    // tiled_lighting:CS_MaterialTilesInitial_62659891_Wrapped (GI Mode A Atomic: +16 AtomicUMax)
    (
        [0x60, 0x86, 0xe1, 0x06, 0x75, 0x97, 0xff, 0x98, 0x67, 0x89, 0xdc, 0xc0, 0xd2, 0xb7, 0x3a, 0x0c],
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics: 1 },
    ),
    // sr_tracing:CS_Tiling_Clear_0fd13247_Wrapped (SR+Water Mode A Clear: ONLY SR_buf_B MAT+0x40 slot 0; isolates SR_buf_C MAT+0x60!)
    (
        [0x10, 0x8c, 0x12, 0x87, 0xb5, 0x0d, 0x13, 0x63, 0x55, 0x1e, 0x2b, 0xe5, 0xf9, 0x69, 0x79, 0x9a],
        EiFoldRule::ProducerModeAClearMatSlot0 { mat_off: 64 },
    ),
    // sr_tracing:CS_Tiling_Generate_Opaque_fe0149af_Wrapped (SR Opaque Mode A Atomic: ONLY SR_buf_B MAT+0x80 off=0; isolates SR_buf_C MAT+0x140!)
    (
        [0x58, 0x1d, 0xab, 0x2c, 0xd8, 0xbc, 0xf2, 0x2e, 0x5c, 0x96, 0x4b, 0x98, 0xe9, 0x03, 0x48, 0xd1],
        EiFoldRule::ProducerModeAAtomicMatOff0 { mat_off: 128 },
    ),
    // sr_tracing:CS_Tiling_Generate_Alpha_fe0149af_Wrapped (SR Alpha Mode A Atomic: ONLY SR_buf_B MAT+0x80 off=0)
    (
        [0x0d, 0x98, 0x11, 0x41, 0x8e, 0xa6, 0x6c, 0x88, 0xaf, 0x87, 0x29, 0xd1, 0x04, 0x15, 0x04, 0xf8],
        EiFoldRule::ProducerModeAAtomicMatOff0 { mat_off: 128 },
    ),
    // sr_tracing:CS_Tiling_Generate_Water_4daa67a3_Wrapped (SR Water Mode A Atomic: ONLY SR_buf_B MAT+0x80 off=0)
    (
        [0x12, 0x26, 0xdd, 0x44, 0x5b, 0x5f, 0x52, 0xdd, 0xc2, 0xad, 0x87, 0x69, 0x27, 0x8c, 0x31, 0x84],
        EiFoldRule::ProducerModeAAtomicMatOff0 { mat_off: 128 },
    ),
    // vfx_proj_decal_vbuffer:CS_ResetIndirectArgs_ca2e1bb6_Wrapped (ProjDecal Mode A Reset: 4 stores -> +16=(0,4,1))
    (
        [0x5c, 0xc2, 0x78, 0x12, 0x4f, 0xfa, 0xde, 0x39, 0xc5, 0xa7, 0x0f, 0x8f, 0xd0, 0x9c, 0x7b, 0xe1],
        EiFoldRule::ProducerModeAClearAll { expected_stores: 4 },
    ),
    // vfx_proj_decal_vbuffer:CS_ProjDecalClassify_29b8afa1_Wrapped (ProjDecal Mode A Classify: 2 atomics -> +16 AtomicUMax)
    (
        [0xd6, 0x78, 0x29, 0xd2, 0x96, 0xf5, 0xf6, 0x52, 0x84, 0x4a, 0x35, 0xfc, 0xee, 0xce, 0xaf, 0x97],
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics: 2 },
    ),
    // meshlet_tessellation:CS_CalcChunkOffsets_bef0f0d3_Wrapped: rewrite DispatchMesh indirect args (X,0,0,0) -> (X,1,1,0)
    (
        [0x36, 0x17, 0x72, 0xdc, 0xd2, 0xda, 0x74, 0xd8, 0x51, 0xa2, 0x22, 0xfc, 0xa8, 0x54, 0x92, 0xf5],
        EiFoldRule::ProducerMeshTessCalcChunkOffsets,
    ),
    // --- 4K >65535 producers / dual-role / direct folded consumers ---
    // sr_denoising:CS_TemporalResolve2_Opaque_FrameStatistics_357e0818 (Consumer SR_buf_B_0 +0x00 AND Producer SR_buf_A +16)
    (
        [0x2b, 0x53, 0xca, 0x68, 0x7f, 0xa9, 0xa5, 0xe8, 0x68, 0xfc, 0x60, 0x03, 0x62, 0x7b, 0xc6, 0x0e],
        EiFoldRule::ConsumerFoldAndProducerModeAAtomic { n_byte_off: 0, expected_atomics: 1 },
    ),
    // sr_denoising:CS_BilateralBlurTilingClear_6ecbf883 (SR_buf_A Clear: +16=(0,4,1))
    (
        [0x48, 0x02, 0xb3, 0x93, 0x65, 0x91, 0x56, 0xb5, 0x89, 0x35, 0x18, 0x9e, 0x5f, 0x6e, 0xe7, 0x4a],
        EiFoldRule::ProducerModeAClearAll { expected_stores: 1 },
    ),
    // indirect_diffuse_lighting:CS_ClearRayBins_3eb23950 (GI_buf_A Clear: +16=(0,4,1))
    (
        [0xe5, 0x4f, 0xe6, 0x8e, 0x2e, 0x6e, 0xa2, 0xac, 0xa0, 0x7e, 0x6e, 0x03, 0xf5, 0xfa, 0x4e, 0xcf],
        EiFoldRule::ProducerModeAClearAll { expected_stores: 1 },
    ),
    // indirect_diffuse_lighting:CS_GenerateRayBinOffsets_d9de1a55 (GI_buf_A Atomic: 4 atomics -> +16 AtomicUMax)
    (
        [0x1f, 0x8a, 0xa4, 0xfa, 0x99, 0xb9, 0xf5, 0xa4, 0x6b, 0xcf, 0xa9, 0x2c, 0x05, 0x47, 0x0f, 0x38],
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics: 4 },
    ),
    // scattering_transmittance_system:CS_ResetRayTileArgs_8bf84da7 (Reconstruct MAT+32 ONLY -> +16=(0,4,1); isolates Gather MAT+0/+64!)
    (
        [0x8b, 0xbe, 0x6e, 0xba, 0x16, 0xb3, 0xdd, 0xaf, 0xe7, 0x46, 0xdb, 0x9f, 0xea, 0x37, 0xea, 0x30],
        EiFoldRule::ProducerModeAClearMatAll { mat_off: 32 },
    ),
    // scattering_transmittance_system:CS_GenerateRayCoords_ae79bcff (Reconstruct Atomic: 1 atomic -> +16 AtomicUMax)
    (
        [0x82, 0x21, 0x1d, 0xca, 0x23, 0x31, 0x07, 0x40, 0xe7, 0x86, 0x28, 0xc3, 0x88, 0xca, 0x0a, 0x5c],
        EiFoldRule::ProducerModeAAtomicAll { expected_atomics: 1 },
    ),
    // indirect_diffuse_lighting:CS_ScreenProbes_EvaluateRayRequests (GI direct @0x0356a607: X = 4*probes -> (probes, 4, 1))
    (
        [0x33, 0xee, 0x11, 0x43, 0x42, 0x22, 0xb2, 0xd8, 0x7a, 0xb1, 0x8f, 0x9b, 0xd6, 0xfe, 0xcc, 0xb6],
        EiFoldRule::ConsumerDirectFoldX4,
    ),
    // indirect_diffuse_lighting:CS_ScreenProbes_EvaluateRayRequests_RayBinning (GI direct @0x0356a607: X = 4*probes -> (probes, 4, 1))
    (
        [0x97, 0xa2, 0xf1, 0x2b, 0x45, 0x83, 0x05, 0x78, 0xfe, 0x99, 0x02, 0x88, 0x69, 0xee, 0x60, 0xde],
        EiFoldRule::ConsumerDirectFoldX4,
    ),
    // indirect_diffuse_lighting:CS_ScreenProbes_GenerateRayBins (GI direct @0x0356b014: X = 4*probes -> (probes, 4, 1))
    (
        [0x8f, 0x80, 0x78, 0xd6, 0x20, 0x4b, 0x45, 0xd5, 0x2d, 0x4b, 0x93, 0xa9, 0x98, 0xd5, 0x62, 0x1b],
        EiFoldRule::ConsumerDirectFoldX4,
    ),
    // indirect_diffuse_lighting:CS_ScreenProbes_GenerateShaderBins (GI direct @0x035726b3: X = 4*probes*layers -> (X/4, 4, 1))
    (
        [0xee, 0x75, 0x4d, 0x94, 0x63, 0x21, 0x12, 0xfd, 0x2a, 0x47, 0xfb, 0x2b, 0xe9, 0x7d, 0xda, 0x79],
        EiFoldRule::ConsumerDirectFoldX4,
    ),
    // --- 4K scattering_transmittance_system 9-bit tileY (fixes y >= 2048 colored light spots) ---
    // scattering_transmittance_system:CS_ClassifyRayTiles_b9fc98e5
    (
        [0x89, 0xb3, 0x25, 0xec, 0x22, 0x73, 0x3a, 0x66, 0x44, 0x0b, 0x89, 0x30, 0xb2, 0x18, 0x12, 0x8c],
        EiFoldRule::ScatClassifyRayTiles9BitY,
    ),
    // scattering_transmittance_system:CS_SortRayTiles_663796eb
    (
        [0xfd, 0xb7, 0x31, 0x2e, 0x9c, 0xb7, 0xae, 0x10, 0xea, 0x5a, 0x9e, 0xff, 0x98, 0x9b, 0x34, 0x85],
        EiFoldRule::ScatSortRayTiles15BitKey,
    ),
];

/// All 64 `scattering_transmittance_system:CS_Gather*_Classified*` consumers (`32` main + `32`
/// local lights): widen `tileY` unpack mask from `255` to `511` (`0x1FF`) to match
/// `ScatClassifyRayTiles9BitY` and support up to `4096 px` render height.
const BUILTIN_SCAT_GATHER_9BIT_Y_KEYS: [[u8; 16]; 64] = [
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified0_0f05597d_Wrapped
    [0x2f, 0xe1, 0x5c, 0x6e, 0xbf, 0xcd, 0xd2, 0x2c, 0x79, 0x8f, 0x65, 0xb6, 0xa0, 0x0f, 0x37, 0x89],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified10_0f05597d_Wrapped
    [0xd7, 0x74, 0xfb, 0xd1, 0xb4, 0x2f, 0x62, 0x3d, 0x6c, 0x1b, 0xd3, 0xef, 0x25, 0xf0, 0xb8, 0x75],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified11_0f05597d_Wrapped
    [0x35, 0x6c, 0x30, 0x63, 0x6c, 0xd0, 0x01, 0xd0, 0xc7, 0x2c, 0x54, 0x61, 0x84, 0xaa, 0x03, 0x55],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified12_0f05597d_Wrapped
    [0xe6, 0xdd, 0xf4, 0x3c, 0x22, 0xef, 0x7c, 0xfa, 0xda, 0xcf, 0xe2, 0x02, 0x5f, 0xaa, 0x40, 0x60],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified13_0f05597d_Wrapped
    [0x10, 0x4f, 0x89, 0x04, 0x0d, 0x0e, 0xea, 0x10, 0xeb, 0xbb, 0x24, 0x15, 0x0a, 0xea, 0x82, 0x59],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified14_0f05597d_Wrapped
    [0x7c, 0x9a, 0x75, 0xa7, 0x49, 0xb6, 0x39, 0xf0, 0x9b, 0x8e, 0xe2, 0xb6, 0x3a, 0xee, 0xee, 0xb6],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified15_0f05597d_Wrapped
    [0xb9, 0x88, 0xb1, 0xc6, 0x40, 0xf5, 0x6a, 0xf5, 0x58, 0x56, 0xba, 0x9d, 0x25, 0xf2, 0x81, 0xe8],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified16_0f05597d_Wrapped
    [0x73, 0xf1, 0x21, 0xbd, 0x3f, 0x80, 0x50, 0x79, 0xe5, 0x02, 0x12, 0x36, 0x74, 0x91, 0x46, 0x87],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified17_0f05597d_Wrapped
    [0x6c, 0xad, 0x01, 0x08, 0x13, 0x68, 0xf9, 0x24, 0x24, 0x94, 0x7f, 0xff, 0x3f, 0xca, 0x10, 0x3b],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified18_0f05597d_Wrapped
    [0xc0, 0x19, 0xe6, 0x57, 0xbf, 0x9f, 0x25, 0x45, 0xd9, 0xde, 0xa2, 0xfb, 0xbe, 0x5b, 0xc6, 0x1c],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified19_0f05597d_Wrapped
    [0x0c, 0x9c, 0xfd, 0x1d, 0x75, 0x19, 0xcd, 0x52, 0x89, 0xbc, 0x67, 0x11, 0x5a, 0x49, 0x1b, 0x57],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified1_0f05597d_Wrapped
    [0xe0, 0xdc, 0x5b, 0x7f, 0xd5, 0x98, 0x8a, 0x67, 0x1c, 0x38, 0x76, 0x6e, 0xa0, 0xa7, 0x9c, 0x74],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified20_0f05597d_Wrapped
    [0x6e, 0x18, 0x1c, 0x56, 0x2c, 0x48, 0xc0, 0x71, 0x59, 0xfd, 0x23, 0x84, 0xba, 0xf0, 0x25, 0x50],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified21_0f05597d_Wrapped
    [0x6e, 0x3a, 0x2b, 0x78, 0x3b, 0xc3, 0xe6, 0xbd, 0x02, 0x8d, 0x5f, 0x10, 0xab, 0xc4, 0x59, 0xf4],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified22_0f05597d_Wrapped
    [0xa2, 0x8c, 0xfd, 0xc1, 0xed, 0x6f, 0x11, 0x60, 0xd2, 0xfc, 0xa6, 0x92, 0x82, 0x58, 0x3d, 0xec],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified23_0f05597d_Wrapped
    [0xd5, 0x69, 0x2c, 0x1e, 0xb3, 0x1a, 0xbb, 0xfe, 0x15, 0x2f, 0xae, 0xab, 0x73, 0x01, 0x36, 0x24],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified24_0f05597d_Wrapped
    [0xf3, 0x6d, 0x62, 0x04, 0xd2, 0xe7, 0x17, 0xde, 0x06, 0x14, 0xf3, 0x60, 0x9e, 0x7e, 0x25, 0xbe],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified25_0f05597d_Wrapped
    [0x8a, 0x43, 0x94, 0x21, 0xa4, 0x96, 0xf8, 0x42, 0xd8, 0xab, 0x53, 0x9c, 0xf7, 0x43, 0x85, 0x28],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified26_0f05597d_Wrapped
    [0xd6, 0xd5, 0x47, 0x94, 0x28, 0x0a, 0x5b, 0xe3, 0x68, 0xbc, 0x1e, 0x89, 0xa9, 0xaf, 0x71, 0x78],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified27_0f05597d_Wrapped
    [0xf8, 0x3d, 0x7a, 0x83, 0x3b, 0x0d, 0x47, 0x3d, 0x0d, 0x8d, 0xa7, 0x51, 0x92, 0x0f, 0x82, 0x73],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified28_0f05597d_Wrapped
    [0xfd, 0x55, 0x13, 0xa6, 0x69, 0x9b, 0xd4, 0xcc, 0x96, 0x8f, 0x1a, 0x9a, 0xa3, 0xcb, 0x0d, 0x97],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified29_0f05597d_Wrapped
    [0x1b, 0xf8, 0xd2, 0x15, 0xa3, 0x44, 0xa7, 0xe9, 0x9d, 0x38, 0xbe, 0xcc, 0x06, 0x09, 0x84, 0xe6],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified2_0f05597d_Wrapped
    [0x5b, 0x01, 0x5d, 0x93, 0x1c, 0x19, 0x91, 0x62, 0xf8, 0x5b, 0xf2, 0xdf, 0xf2, 0x26, 0x97, 0x2c],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified30_0f05597d_Wrapped
    [0xc1, 0xb2, 0x64, 0xb2, 0xa3, 0x19, 0xf1, 0xa9, 0x70, 0xca, 0xb1, 0xdf, 0x34, 0xd3, 0x0d, 0x81],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified31_0f05597d_Wrapped
    [0x45, 0x71, 0x7c, 0x3f, 0x14, 0x93, 0x77, 0x3d, 0x16, 0xa8, 0xa4, 0x49, 0xd8, 0xe6, 0xf3, 0x2f],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified3_0f05597d_Wrapped
    [0xf4, 0xe1, 0x38, 0x2c, 0xae, 0x6b, 0x87, 0xd3, 0xf2, 0xf8, 0xfb, 0xdd, 0xfb, 0x3e, 0x9d, 0x9b],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified4_0f05597d_Wrapped
    [0xd4, 0xc8, 0xa5, 0x4d, 0xdf, 0xac, 0x55, 0x70, 0x3b, 0xc4, 0x48, 0x09, 0xfd, 0xf3, 0xeb, 0x25],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified5_0f05597d_Wrapped
    [0x6b, 0xf5, 0x56, 0x5f, 0xab, 0x25, 0x1c, 0xeb, 0x80, 0x40, 0xee, 0x0d, 0x31, 0xe0, 0xa4, 0x65],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified6_0f05597d_Wrapped
    [0xa4, 0xc4, 0x6c, 0xf4, 0x00, 0x2b, 0x6f, 0x88, 0x07, 0x3a, 0x9c, 0xc3, 0xc8, 0x63, 0x11, 0x87],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified7_0f05597d_Wrapped
    [0x1d, 0x00, 0x74, 0x9f, 0xa2, 0xd1, 0x88, 0x33, 0x47, 0xc4, 0xa4, 0xd0, 0x56, 0xa4, 0xf8, 0x64],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified8_0f05597d_Wrapped
    [0x5c, 0xb5, 0x3c, 0xb8, 0x0f, 0xec, 0x4a, 0xe6, 0x63, 0xcd, 0xa4, 0xbd, 0x72, 0x3b, 0x26, 0x44],
    // scattering_transmittance_system:CS_GatherRaymarchedLocalLightsClassified9_0f05597d_Wrapped
    [0x88, 0xa1, 0x5e, 0xf8, 0x25, 0xaa, 0x30, 0xf5, 0x90, 0x0d, 0xaf, 0xdb, 0xe7, 0xcc, 0xc6, 0x33],
    // scattering_transmittance_system:CS_Gather_Classified_0_255b235d_Wrapped
    [0xb5, 0xc2, 0x44, 0x6f, 0x9c, 0xb3, 0x13, 0x5c, 0x1f, 0x04, 0xc4, 0x2a, 0xc6, 0xce, 0x8a, 0x36],
    // scattering_transmittance_system:CS_Gather_Classified_10_255b235d_Wrapped
    [0x3c, 0x08, 0x25, 0xe6, 0x09, 0x62, 0x04, 0xc5, 0xa6, 0x17, 0x66, 0x57, 0xe4, 0x56, 0x97, 0xe9],
    // scattering_transmittance_system:CS_Gather_Classified_11_255b235d_Wrapped
    [0x76, 0x92, 0xdc, 0x0d, 0x54, 0xee, 0x2f, 0xa1, 0xd9, 0x3a, 0xda, 0x59, 0xd9, 0x14, 0x8a, 0x58],
    // scattering_transmittance_system:CS_Gather_Classified_12_255b235d_Wrapped
    [0xf8, 0x7f, 0xa2, 0x6d, 0x04, 0x4b, 0x4f, 0x82, 0xb0, 0x5d, 0x3a, 0x8c, 0xe7, 0x4f, 0x91, 0x40],
    // scattering_transmittance_system:CS_Gather_Classified_13_255b235d_Wrapped
    [0xf1, 0xdf, 0x49, 0xda, 0xc9, 0x2c, 0x1f, 0xf3, 0xef, 0x12, 0xed, 0xcd, 0x6b, 0x6e, 0xfb, 0xf5],
    // scattering_transmittance_system:CS_Gather_Classified_14_255b235d_Wrapped
    [0x80, 0x85, 0xe2, 0x0c, 0x15, 0x5b, 0xeb, 0xa9, 0x90, 0x6b, 0xa6, 0xab, 0x64, 0x29, 0x3e, 0x48],
    // scattering_transmittance_system:CS_Gather_Classified_15_255b235d_Wrapped
    [0xdc, 0x6f, 0x23, 0xab, 0x19, 0xf9, 0x17, 0xdf, 0x18, 0xb2, 0xb0, 0x90, 0xc5, 0xf2, 0xb0, 0x3f],
    // scattering_transmittance_system:CS_Gather_Classified_16_255b235d_Wrapped
    [0x74, 0xb5, 0x31, 0x64, 0xbe, 0xf9, 0xe6, 0x5f, 0xe0, 0x30, 0xea, 0x0e, 0xa1, 0x05, 0xbd, 0xba],
    // scattering_transmittance_system:CS_Gather_Classified_17_255b235d_Wrapped
    [0x28, 0x07, 0x6f, 0x32, 0xb5, 0xa9, 0xff, 0x40, 0x6a, 0x65, 0xc4, 0x64, 0xbc, 0xc7, 0x87, 0x96],
    // scattering_transmittance_system:CS_Gather_Classified_18_255b235d_Wrapped
    [0xa7, 0xf1, 0xdf, 0xbc, 0xb6, 0xda, 0x56, 0x9d, 0xea, 0xb3, 0x64, 0x34, 0x17, 0xf2, 0x2c, 0x27],
    // scattering_transmittance_system:CS_Gather_Classified_19_255b235d_Wrapped
    [0x60, 0x1b, 0xf4, 0x97, 0x77, 0xb5, 0xf7, 0xe4, 0x8b, 0x0a, 0x31, 0xd8, 0xeb, 0x09, 0x6b, 0xdf],
    // scattering_transmittance_system:CS_Gather_Classified_1_255b235d_Wrapped
    [0xa1, 0x3f, 0x45, 0xa5, 0x99, 0x10, 0x0f, 0xf8, 0xa0, 0x99, 0xed, 0x45, 0xe3, 0x00, 0x80, 0x08],
    // scattering_transmittance_system:CS_Gather_Classified_20_255b235d_Wrapped
    [0xd8, 0x8b, 0xe1, 0x70, 0x3e, 0x8d, 0xfc, 0xf7, 0xb6, 0x85, 0x9a, 0x6d, 0x53, 0xe7, 0xd1, 0xcb],
    // scattering_transmittance_system:CS_Gather_Classified_21_255b235d_Wrapped
    [0xb2, 0x8c, 0xa7, 0xa6, 0xd2, 0xe8, 0xe7, 0xa6, 0xfe, 0xa6, 0x99, 0x91, 0x8a, 0x9d, 0xf9, 0x8b],
    // scattering_transmittance_system:CS_Gather_Classified_22_255b235d_Wrapped
    [0x55, 0x5a, 0xd4, 0x80, 0x82, 0x96, 0xff, 0x03, 0xfb, 0xc1, 0xe7, 0xb9, 0x22, 0x4f, 0xb2, 0x66],
    // scattering_transmittance_system:CS_Gather_Classified_23_255b235d_Wrapped
    [0x63, 0x16, 0x15, 0xe1, 0xe6, 0x83, 0xf0, 0x66, 0x5a, 0x11, 0xc6, 0x18, 0x88, 0x58, 0x06, 0x84],
    // scattering_transmittance_system:CS_Gather_Classified_24_255b235d_Wrapped
    [0x2c, 0xac, 0x8e, 0xc5, 0x33, 0xd9, 0x0a, 0x48, 0x4c, 0xdd, 0x92, 0xbd, 0xfa, 0x4e, 0xed, 0x86],
    // scattering_transmittance_system:CS_Gather_Classified_25_255b235d_Wrapped
    [0xc9, 0x80, 0x32, 0xed, 0x41, 0x03, 0x0a, 0xb4, 0x68, 0x5a, 0x28, 0x29, 0x6d, 0x44, 0xb4, 0xb7],
    // scattering_transmittance_system:CS_Gather_Classified_26_255b235d_Wrapped
    [0x0c, 0x11, 0xcb, 0x44, 0xfc, 0x4c, 0xd2, 0x15, 0x6e, 0x1f, 0x94, 0xa8, 0x39, 0x69, 0x9d, 0x65],
    // scattering_transmittance_system:CS_Gather_Classified_27_255b235d_Wrapped
    [0x98, 0x9e, 0xab, 0xf2, 0x7f, 0xea, 0x03, 0x1d, 0xbd, 0xa4, 0xdf, 0xf6, 0x7f, 0xd6, 0xb1, 0x19],
    // scattering_transmittance_system:CS_Gather_Classified_28_255b235d_Wrapped
    [0xad, 0xa8, 0x0b, 0xde, 0xbf, 0x4d, 0x7c, 0x2f, 0x54, 0x2f, 0x66, 0xf7, 0x69, 0x60, 0x5e, 0x2f],
    // scattering_transmittance_system:CS_Gather_Classified_29_255b235d_Wrapped
    [0x9a, 0xa2, 0x0d, 0x21, 0xd3, 0xc1, 0xdc, 0xbd, 0xa6, 0xca, 0x32, 0x72, 0x26, 0x9e, 0xe5, 0xf5],
    // scattering_transmittance_system:CS_Gather_Classified_2_255b235d_Wrapped
    [0xd9, 0xc4, 0x38, 0x4c, 0x7b, 0x90, 0xa0, 0x16, 0x9e, 0x02, 0xc3, 0x03, 0xd0, 0xa6, 0xbd, 0x90],
    // scattering_transmittance_system:CS_Gather_Classified_30_255b235d_Wrapped
    [0xb7, 0x2e, 0x58, 0xbd, 0x60, 0x9c, 0x00, 0xec, 0x47, 0x85, 0x90, 0x70, 0x81, 0xae, 0x41, 0x4a],
    // scattering_transmittance_system:CS_Gather_Classified_31_255b235d_Wrapped
    [0x09, 0xb5, 0x6d, 0x91, 0x37, 0xb9, 0x47, 0x59, 0x61, 0x01, 0xf3, 0xbb, 0xf5, 0x85, 0x62, 0x19],
    // scattering_transmittance_system:CS_Gather_Classified_3_255b235d_Wrapped
    [0xa2, 0xf4, 0x6f, 0x58, 0x9a, 0x59, 0xa3, 0x57, 0xc0, 0xd6, 0x11, 0x59, 0xbb, 0xb9, 0x73, 0xe0],
    // scattering_transmittance_system:CS_Gather_Classified_4_255b235d_Wrapped
    [0x2b, 0x08, 0x72, 0xcd, 0x6e, 0x2a, 0x3b, 0x0f, 0xdc, 0x00, 0xe4, 0x89, 0x75, 0x75, 0xf3, 0x86],
    // scattering_transmittance_system:CS_Gather_Classified_5_255b235d_Wrapped
    [0x5b, 0x21, 0x0e, 0xe7, 0x5f, 0x93, 0x23, 0x03, 0x1b, 0xca, 0x99, 0x26, 0xfa, 0x7f, 0xe6, 0x27],
    // scattering_transmittance_system:CS_Gather_Classified_6_255b235d_Wrapped
    [0x75, 0x08, 0xd9, 0xd6, 0x55, 0xae, 0x33, 0xfe, 0x08, 0x28, 0x66, 0x32, 0xe8, 0x24, 0x18, 0xe8],
    // scattering_transmittance_system:CS_Gather_Classified_7_255b235d_Wrapped
    [0x54, 0x33, 0xf2, 0x26, 0xdf, 0x10, 0x98, 0x99, 0xb8, 0xde, 0xd4, 0xc2, 0x33, 0xc8, 0xd6, 0x9a],
    // scattering_transmittance_system:CS_Gather_Classified_8_255b235d_Wrapped
    [0x01, 0x0e, 0x8c, 0x9c, 0xdb, 0xf8, 0x64, 0x95, 0x95, 0xe0, 0x5c, 0x6c, 0xe1, 0xa0, 0xb0, 0xf2],
    // scattering_transmittance_system:CS_Gather_Classified_9_255b235d_Wrapped
    [0xd0, 0xfc, 0xdd, 0xed, 0x51, 0xe2, 0xa1, 0x0f, 0x94, 0xff, 0x46, 0xad, 0x86, 0x94, 0x6f, 0x9b],
];

fn ei_fold_rule_for_key(key: &[u8; 16], cli_fold_all: bool) -> EiFoldRule {
    if !cli_fold_all {
        if let Some(&(_, n_byte_off)) = BUILTIN_FOLD_1D_X4_KEYS.iter().find(|(k, _)| k == key) {
            return EiFoldRule::ConsumerFoldTailGuard { n_byte_off };
        }
    }
    if let Some(&(_, rule)) = BUILTIN_EI_PRODUCER_RULES.iter().find(|(k, _)| k == key) {
        return rule;
    }
    if BUILTIN_SCAT_GATHER_9BIT_Y_KEYS.iter().any(|k| k == key) {
        return EiFoldRule::ScatGatherUnpack9BitY;
    }
    EiFoldRule::None
}

#[derive(Parser)]
#[command(
    name = "shader_compiler",
    about = "Offline Xbox GFX10.3 -> PC SM 6.6 DXIL Shader Compiler & Packer"
)]
struct Cli {
    /// Path to original read-only shaders.rpf
    #[arg(long, default_value = "shaders.rpf")]
    shaders_rpf: PathBuf,

    /// Path to original read-only game_scarlett_master.exe.bak (for embedded DXBC shaders)
    #[arg(long, default_value = "game_scarlett_master.exe.bak")]
    exe: PathBuf,

    /// Output binary shader pack
    #[arg(long)]
    out: PathBuf,

    #[arg(long, default_value_t = 64)]
    host_max_wave: u32,

    /// Parallel worker threads (capped conservatively for responsive desktop)
    #[arg(long, default_value_t = 6)]
    threads: usize,

    /// Skip dxil.dll validation (not recommended; default validates every shader)
    #[arg(long, default_value_t = false)]
    no_validate: bool,

    /// Path to Windows SDK dxil.dll for offline DXIL validation & signing
    #[arg(long, default_value = "dxil.dll")]
    dxil_dll: PathBuf,

    /// Restrict an offline diagnostic run to these comma-separated DXBC digests.
    #[arg(long)]
    only_keys: Option<String>,

    /// Restrict an offline diagnostic run to these DXBC digests, one per line.
    #[arg(long)]
    only_keys_file: Option<PathBuf>,

    /// Fold 1D compute GroupId.x as (GroupId.x << 2) | GroupId.y and set G6DX flag bit 0x08
    #[arg(long, default_value_t = false)]
    fold_1d_x4: bool,

    /// Safe diagnostic build (default OFF; never for release artifacts):
    /// adds bounded loop counters (CFG + LDS CAS) and descriptor heap index bounds clamping.
    #[arg(long, default_value_t = false)]
    safe_diag: bool,

    /// Optional explicit loop iteration limit override (default 65536 when --safe-diag)
    #[arg(long)]
    loop_limit: Option<u32>,

    /// Optional view descriptor heap index clamp (typed NULL base)
    #[arg(long)]
    view_heap_limit: Option<u32>,

    /// TSV with every rejected source key, entry name and compiler diagnostic.
    #[arg(long)]
    failure_report: Option<PathBuf>,

    /// Release ceiling; rejected keys are never included in the package.
    #[arg(long, default_value_t = 0, requires = "failure_report")]
    max_failures: usize,

    /// Write a per-shader static regression manifest (hash, sizes, census counts).
    #[arg(long)]
    manifest_out: Option<PathBuf>,

    /// Offline wave32 static safety audit output TSV (skips writing pack).
    #[arg(long)]
    audit_wave32: Option<PathBuf>,
}

struct RawShader {
    key: [u8; 16],
    name: String,
    dxbc: Vec<u8>,
}

fn failure_source(bytes: &[u8]) -> Result<(String, String)> {
    let container = gfx10_dxil::Container::parse(bytes)?;
    let part = container.part(gfx10_dxil::FourCC::DXIL).context("no DXIL part")?;
    let programs = gfx10_dxil::native_programs(part.data)?;
    let stages = programs.iter().map(|p| format!("{:?}", p.stage)).collect::<Vec<_>>().join(",");
    let dxil = match gfx10_dxil::DxilProgram::parse(part.data) {
        Ok(p) => format!("{:?} sm={}.{} bitcode={} prefix={} trailer={}", p.kind,
            p.shader_model.0, p.shader_model.1, p.bitcode.len(), p.prefix.len(), p.trailer.len()),
        Err(e) => format!("parse error: {e}"),
    };
    Ok((stages, dxil))
}

fn inflate_raw_deflate(packed: &[u8], unpacked_size: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; unpacked_size];
    let config = zlib_rs::InflateConfig { window_bits: -15 };
    let (slice, rc) = zlib_rs::decompress_slice(&mut out, packed, config);
    if rc == zlib_rs::ReturnCode::Ok && slice.len() == unpacked_size {
        Some(out)
    } else {
        None
    }
}

fn extract_sgd5_region(data: &[u8], out: &mut FxHashMap<[u8; 16], RawShader>) {
    for at in memchr::memmem::find_iter(data, &SGD5_MARKER) {
        if at < 6 || at + 12 > data.len() {
            continue;
        }
        let n1 = u32::from_le_bytes(data[at - 4..at].try_into().unwrap()) as usize;
        let n2 = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
        let unpacked_size = u32::from_le_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
        if n1 != n2 || n1 < 12 || unpacked_size > MAX_UNPACKED || at + n1 > data.len() {
            continue;
        }
        let Some(dxbc) = inflate_raw_deflate(&data[at + 12..at + n1], unpacked_size) else {
            continue;
        };
        if dxbc.len() < 32 || &dxbc[0..4] != b"DXBC" {
            continue;
        }
        let key: [u8; 16] = dxbc[4..20].try_into().unwrap();
        if out.contains_key(&key) {
            continue;
        }
        let nul = at - 6;
        let name = if data[nul] == 0 {
            let run = data[..nul]
                .iter()
                .rposition(|b| !b.is_ascii_graphic())
                .map_or(0, |p| p + 1);
            (run.saturating_sub(1)..nul)
                .find(|&l| usize::from(data[l]) == nul - l)
                .and_then(|l| std::str::from_utf8(&data[l + 1..nul]).ok())
                .unwrap_or("unnamed")
                .to_string()
        } else {
            "unnamed".to_string()
        };
        out.insert(key, RawShader { key, name, dxbc });
    }
}

fn extract_embedded_dxbc(exe_path: &Path, out: &mut FxHashMap<[u8; 16], RawShader>) -> Result<usize> {
    let data = std::fs::read(exe_path)
        .with_context(|| format!("reading {}", exe_path.display()))?;
    let mut added = 0usize;
    for at in memchr::memmem::find_iter(&data, b"DXBC") {
        if at + 32 > data.len() {
            continue;
        }
        let ver = u32::from_le_bytes(data[at + 20..at + 24].try_into().unwrap());
        let sz = u32::from_le_bytes(data[at + 24..at + 28].try_into().unwrap()) as usize;
        if ver != 1 || sz < 32 || sz > 4 * 1024 * 1024 || at + sz > data.len() {
            continue;
        }
        let slice = &data[at..at + sz];
        // Verify valid DXBC container with DXIL part
        if gfx10_dxil::Container::parse(slice).is_err() {
            continue;
        }
        let key: [u8; 16] = slice[4..20].try_into().unwrap();
        if !out.contains_key(&key) {
            out.insert(
                key,
                RawShader {
                    key,
                    name: format!("exe_embedded_{at:#x}"),
                    dxbc: slice.to_vec(),
                },
            );
            added += 1;
        }
    }
    let before = out.len();
    extract_sgd5_region(&data, out);
    added += out.len() - before;
    Ok(added)
}

fn stage_code(s: HwStage) -> u8 {
    match s {
        HwStage::Vs => 0,
        HwStage::Ps => 1,
        HwStage::Cs => 2,
        HwStage::Ms => 3,
        HwStage::Gs => 4,
        HwStage::Ls => 5,
        HwStage::Hs => 6,
        HwStage::Es => 7,
    }
}

fn serialize_host_shader(hs: &HostShader) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 + hs.dxil.len());
    buf.extend_from_slice(&0u16.to_le_bytes()); // reserved; no per-stage register map
    buf.extend_from_slice(&(hs.static_samplers.len() as u16).to_le_bytes());
    buf.push(hs.root_cbvs.len() as u8);
    buf.push(hs.root_srvs.len() as u8);
    buf.push(hs.root_uavs.len() as u8);
    buf.push(0u8);
    buf.extend_from_slice(&(hs.dxil.len() as u32).to_le_bytes());

    for s in &hs.static_samplers {
        buf.extend_from_slice(&s.filter.to_le_bytes());
        for a in s.address {
            buf.extend_from_slice(&a.to_le_bytes());
        }
        buf.extend_from_slice(&s.mip_lod_bias.to_le_bytes());
        buf.extend_from_slice(&s.max_anisotropy.to_le_bytes());
        buf.extend_from_slice(&s.comparison.to_le_bytes());
        buf.extend_from_slice(&s.border.to_le_bytes());
        buf.extend_from_slice(&s.min_lod.to_le_bytes());
        buf.extend_from_slice(&s.max_lod.to_le_bytes());
    }
    buf.extend_from_slice(&hs.root_cbvs);
    buf.extend_from_slice(&hs.root_srvs);
    buf.extend_from_slice(&hs.root_uavs);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
    buf.extend_from_slice(&hs.dxil);
    buf
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let t0 = Instant::now();
    // Census only counts the instructions of the module that was already written;
    // it never changes the emitted bitcode. Enable it before any worker runs.
    if cli.manifest_out.is_some() {
        unsafe { std::env::set_var("VICTORY_SHADER_CENSUS", "1"); }
    }

    anyhow::ensure!(matches!(cli.host_max_wave, 32 | 64), "--host-max-wave must be 32 or 64");
    set_host_max_wave(cli.host_max_wave);
    let view_lim = cli.view_heap_limit.unwrap_or(997_920);
    set_view_heap_limit(view_lim);
    if let Some(ll) = cli.loop_limit {
        set_loop_limit(ll);
    } else if cli.safe_diag {
        set_loop_limit(65_536);
    } else {
        set_loop_limit(0);
    }
    set_fold_1d_x4(cli.fold_1d_x4);
    if cli.safe_diag {
        println!(
            "SAFE DIAGNOSTIC BUILD ENABLED: loop_limit={}, view_heap_limit={} (output: {})",
            gfx10_dxil::emit::loop_limit(),
            view_lim,
            cli.out.display()
        );
    }

    // 1. Extract all unique shaders from shaders.rpf + embedded in exe
    let mut raw_map: FxHashMap<[u8; 16], RawShader> = FxHashMap::default();
    {
        let mut f = File::open(&cli.shaders_rpf)
            .with_context(|| format!("opening {}", cli.shaders_rpf.display()))?;
        let mut sgd0 = vec![0u8; 0x1027_df13];
        f.seek(SeekFrom::Start(0x9000))?;
        f.read_exact(&mut sgd0)?;
        extract_sgd5_region(&sgd0, &mut raw_map);
        let c0 = raw_map.len();

        let mut sgd2 = vec![0u8; 0x2f_1a2b];
        f.seek(SeekFrom::Start(0x1028_7000))?;
        f.read_exact(&mut sgd2)?;
        extract_sgd5_region(&sgd2, &mut raw_map);
        let c2 = raw_map.len() - c0;
        println!(
            "Extracted {} unique shaders from shaders.rpf (sgd0={}, sgd2={}) in {:.2}s",
            raw_map.len(),
            c0,
            c2,
            t0.elapsed().as_secs_f64()
        );
    }
    let emb = extract_embedded_dxbc(&cli.exe, &mut raw_map)?;
    println!(
        "Extracted {} additional embedded DXBC shaders from exe (total unique: {})",
        emb,
        raw_map.len()
    );

    let mut shaders: Vec<RawShader> = raw_map.into_values().collect();
    if cli.only_keys.is_some() || cli.only_keys_file.is_some() {
        let mut want: FxHashSet<[u8; 16]> = FxHashSet::default();
        let mut add_tok = |tok: &str| -> Result<()> {
            let tok = tok.trim();
            if tok.is_empty() || tok.starts_with('#') {
                return Ok(());
            }
            if tok.len() != 32 {
                bail!("--only-keys entry must be 32 hex chars: {tok}");
            }
            let mut k = [0u8; 16];
            for b in 0..16 {
                k[b] = u8::from_str_radix(&tok[b * 2..b * 2 + 2], 16)?;
            }
            want.insert(k);
            Ok(())
        };
        if let Some(ref only) = cli.only_keys {
            for tok in only.split(',') {
                add_tok(tok)?;
            }
        }
        if let Some(ref path) = cli.only_keys_file {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading --only-keys-file {}", path.display()))?;
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                for tok in line.split(',') {
                    add_tok(tok)?;
                }
            }
        }
        shaders.retain(|s| want.contains(&s.key));
        println!("Filtered to {} shader(s) matching --only-keys/--only-keys-file ({} requested)", shaders.len(), want.len());
    }
    shaders.sort_by_key(|s| s.key);
    if let Some(ref audit_path) = cli.audit_wave32 {
        return run_wave32_audit(&shaders, cli.threads, audit_path);
    }
    if let Some(dir) = std::env::var_os("GTA6_SHADER_ISA_DIR") {
        use std::fmt::Write as _;
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)?;
        for sh in &shaders {
            let key: String = sh.key.iter().map(|b| format!("{b:02x}")).collect();
            let c = gfx10_dxil::Container::parse(&sh.dxbc)?;
            let dx = c.part(gfx10_dxil::FourCC::DXIL).context("no DXIL")?;
            let mut text = format!("{}\n", sh.name);
            for p in gfx10_dxil::native_programs(dx.data)? {
                writeln!(text, "{:?} wave64={} regs={} bytes={}\n{:?}\n{:?}\n{:?}", p.stage, p.wave64, p.vgprs, p.code.len(), p.io, p.layout, p.used)?;
                for i in gfx10_dxil::gfx10::decode(&p.patched_code())? {
                    writeln!(text, "{:04x} {} {:08x?}", i.offset, i.text(p.wave64), i.words)?;
                }
            }
            std::fs::write(dir.join(format!("{key}.txt")), text)?;
            std::fs::write(dir.join(format!("{key}.dxbc")), &sh.dxbc)?;
        }
    }
    let total = shaders.len();
    let normal_shaders = shaders;

    // 2. Compile & validate in parallel across `cli.threads` worker threads!
    struct CompiledEntry {
        key: [u8; 16],
        stage: u8,
        flags: u8,
        user_data_dwords: u16,
        payload: Vec<u8>,
        dxil_len: u32,
        dxil_blake3: String,
        payload_blake3: String,
        census: Option<[u32; KINDS.len()]>,
    }

    let next_idx = AtomicUsize::new(0);
    let done_count = AtomicUsize::new(0);
    let ok_count = AtomicUsize::new(0);
    let err_count = AtomicUsize::new(0);
    let val_err_count = AtomicUsize::new(0);
    let mem_rt_count = AtomicUsize::new(0);

    println!("@@PROGRESS step=shaders done=0 total={total}");
    let _ = std::io::stdout().flush();

    let t_compile = Instant::now();
    let validate_flag = !cli.no_validate;
    let fold_1d_x4_flag = cli.fold_1d_x4;
    let manifest_flag = cli.manifest_out.is_some();
    let dxil_path = cli.dxil_dll.clone();

    type Failure = ([u8; 16], String, String);
    let (compiled_vecs, error_logs): (Vec<Vec<CompiledEntry>>, Vec<Vec<Failure>>) =
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(cli.threads);
            for _ in 0..cli.threads.max(1) {
                let shaders_ref = &normal_shaders;
                let next_ref = &next_idx;
                let done_ref = &done_count;
                let ok_ref = &ok_count;
                let err_ref = &err_count;
                let verr_ref = &val_err_count;
                let mem_ref = &mem_rt_count;
                let dxil_ref = &dxil_path;
                let manifest_ref = manifest_flag;
                handles.push(s.spawn(move || {
                    let mut validator = if validate_flag {
                        Some(
                            Validator::load(Some(dxil_ref.as_path()))
                                .expect("failed to load dxil.dll IDxcValidator"),
                        )
                    } else {
                        None
                    };
                    let mut local_ok = Vec::new();
                    let mut local_err = Vec::new();
                    loop {
                        let i = next_ref.fetch_add(1, Ordering::Relaxed);
                        if i >= shaders_ref.len() {
                            break;
                        }
                        let sh = &shaders_ref[i];
                        let ei_rule = ei_fold_rule_for_key(&sh.key, fold_1d_x4_flag);
                        let is_folded_consumer = matches!(
                            ei_rule,
                            EiFoldRule::ConsumerFoldTailGuard { .. }
                                | EiFoldRule::ConsumerFoldAndProducerModeAAtomic { .. }
                                | EiFoldRule::ConsumerDirectFoldX4
                        );
                        match with_ei_fold_rule(ei_rule, || gfx10_dxil::emit::translate(&sh.dxbc)) {
                            Ok(mut hs) => {
                                let census = if manifest_ref {
                                    gfx10_dxil::emit::census::take(&hs.dxil).map(|c| c.counts)
                                } else {
                                    None
                                };
                                let uses_memory = hs.root_srvs.contains(&SLOT_MEMORY)
                                    || hs.root_uavs.contains(&SLOT_FAULTS);
                                if uses_memory {
                                    mem_ref.fetch_add(1, Ordering::Relaxed);
                                }
                                let mut validated = false;
                                if let Some(ref mut v) = validator {
                                    if let Err(msg) = v.validate(&mut hs.dxil) {
                                        verr_ref.fetch_add(1, Ordering::Relaxed);
                                        local_err.push((
                                            sh.key,
                                            sh.name.clone(),
                                            format!("DXIL_VALIDATE: {msg}"),
                                        ));
                                        let d = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                        if d == 1 || d % 100 == 0 || d == total {
                                            println!("@@PROGRESS step=shaders done={d} total={total}");
                                            let _ = std::io::stdout().flush();
                                        }
                                        continue;
                                    }
                                    validated = true;
                                }
                                let flags = (u8::from(uses_memory) << 1)
                                    | (u8::from(validated) << 2)
                                    | (u8::from((fold_1d_x4_flag || is_folded_consumer) && hs.stage == HwStage::Cs) << 3)
                                    | (u8::from(hs.stage == HwStage::Ps) << 4);
                                let ud = hs.user_data_dwords() as u16;
                                let st = stage_code(hs.stage);
                                let payload = serialize_host_shader(&hs);
                                let dxil_blake3 = blake3::hash(&hs.dxil).to_hex().to_string();
                                let payload_blake3 = blake3::hash(&payload).to_hex().to_string();
                                let dxil_len = hs.dxil.len() as u32;
                                local_ok.push(CompiledEntry {
                                    key: sh.key,
                                    stage: st,
                                    flags,
                                    user_data_dwords: ud,
                                    payload,
                                    dxil_len,
                                    dxil_blake3,
                                    payload_blake3,
                                    census,
                                });
                                ok_ref.fetch_add(1, Ordering::Relaxed);
                                // R38 / R2-07 T2: alongside original CS `8785ab15` (kept so startup
                                // PSO loading & `pso_prewarm` stay intact), emit the offline-validated
                                // SM 6.6 `PS_DepthUpscale` (`SV_Depth` output into pure `D32_FLOAT` DSV).
                                if sh.key == T2_CS_DEPTH_UPSCALE_KEY {
                                    let mut ps = build_t2_depth_upscale_ps(&hs.samplers, &hs.static_samplers);
                                    let mut ps_val = false;
                                    let mut ps_ok = true;
                                    if let Some(ref mut v) = validator {
                                        if let Err(msg) = v.validate(&mut ps.dxil) {
                                            verr_ref.fetch_add(1, Ordering::Relaxed);
                                            local_err.push((
                                                T2_PS_DEPTH_UPSCALE_KEY,
                                                "postfx:PS_DepthUpscale_R38".to_string(),
                                                format!("DXIL_VALIDATE: {msg}"),
                                            ));
                                            ps_ok = false;
                                        } else {
                                            ps_val = true;
                                        }
                                    }
                                    if ps_ok {
                                        let ps_flags = (u8::from(ps_val) << 2) | (1u8 << 4);
                                        let ps_payload = serialize_host_shader(&ps);
                                        let ps_dxil_b3 = blake3::hash(&ps.dxil).to_hex().to_string();
                                        let ps_pay_b3 = blake3::hash(&ps_payload).to_hex().to_string();
                                        let ps_dxil_len = ps.dxil.len() as u32;
                                        local_ok.push(CompiledEntry {
                                            key: T2_PS_DEPTH_UPSCALE_KEY,
                                            stage: stage_code(HwStage::Ps),
                                            flags: ps_flags,
                                            user_data_dwords: ps.user_data_dwords() as u16,
                                            payload: ps_payload,
                                            dxil_len: ps_dxil_len,
                                            dxil_blake3: ps_dxil_b3,
                                            payload_blake3: ps_pay_b3,
                                            census: None,
                                        });
                                        ok_ref.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                            Err(e) => {
                                err_ref.fetch_add(1, Ordering::Relaxed);
                                local_err.push((sh.key, sh.name.clone(), format!("TRANSLATE: {e}")));
                            }
                        }
                        let d = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                        if d == 1 || d % 100 == 0 || d == total {
                            println!("@@PROGRESS step=shaders done={d} total={total}");
                            let _ = std::io::stdout().flush();
                        }
                    }
                    (local_ok, local_err)
                }));
            }
            let mut oks = Vec::new();
            let mut errs = Vec::new();
            for h in handles {
                let (o, e) = h.join().unwrap();
                oks.push(o);
                errs.push(e);
            }
            (oks, errs)
        });

    let mut all_compiled: Vec<CompiledEntry> = compiled_vecs.into_iter().flatten().collect();
    let mut all_errors: Vec<Failure> = error_logs.into_iter().flatten().collect();

    println!("@@PROGRESS step=shaders done={total} total={total}");
    let _ = std::io::stdout().flush();

    all_compiled.sort_by_key(|e| e.key);
    let dt_c = t_compile.elapsed().as_secs_f64();

    // Stage breakdown
    let mut by_stage = [0usize; 8];
    for e in &all_compiled {
        by_stage[e.stage as usize] += 1;
    }

    println!(
        "\n=== OFFLINE SHADER COMPILATION COMPLETE in {:.2}s ({:.0} shaders/s) ===",
        dt_c,
        total as f64 / dt_c.max(0.001)
    );
    println!(
        "  Total: {} | Compiled+Validated: {} ({:.2}%) | TranslateErr: {} | ValidateErr: {}",
        total,
        all_compiled.len(),
        100.0 * all_compiled.len() as f64 / total.max(1) as f64,
        err_count.load(Ordering::Relaxed),
        val_err_count.load(Ordering::Relaxed),
    );
    println!(
        "  By stage: VS={} PS={} CS={} MS={} GS={} LS={} HS={} ES={}",
        by_stage[0], by_stage[1], by_stage[2], by_stage[3], by_stage[4], by_stage[5], by_stage[6], by_stage[7]
    );
    println!(
        "  Bind metadata: uses_strides=0 | uses_memory_rt={}",
        mem_rt_count.load(Ordering::Relaxed),
    );

    all_errors.sort_by_key(|e| e.0);
    if let Some(path) = &cli.failure_report {
        let mut out = BufWriter::new(File::create(path).with_context(|| format!("creating {}", path.display()))?);
        if !all_errors.is_empty() {
            writeln!(out, "digest\tname\terror\tnative_stages\tdxil_source")?;
        }
        for (key, name, error) in &all_errors {
            for b in key {
                write!(out, "{b:02x}")?;
            }
            let field = |s: &str| s.replace(['\t', '\r', '\n'], " ");
            let raw = normal_shaders
                .binary_search_by_key(key, |s| s.key)
                .ok()
                .map(|i| &normal_shaders[i])
                .context("failure without source shader")?;
            let (stages, source) = failure_source(&raw.dxbc)
                .unwrap_or_else(|e| (format!("parse error: {e}"), String::new()));
            writeln!(out, "\t{}\t{}\t{}\t{}", field(name), field(error), field(&stages), field(&source))?;
        }
        out.flush()?;
    }
    if !all_errors.is_empty() {
        // Summarize top error categories
        let mut reasons: FxHashMap<String, usize> = FxHashMap::default();
        for (_, _, msg) in &all_errors {
            let short = msg.lines().next().unwrap_or(msg).chars().take(90).collect::<String>();
            *reasons.entry(short).or_default() += 1;
        }
        let mut rlist: Vec<_> = reasons.into_iter().collect();
        rlist.sort_by(|a, b| b.1.cmp(&a.1));
        println!("  Top error categories:");
        for (msg, cnt) in rlist.iter().take(15) {
            println!("    [{cnt:4}] {msg}");
        }
        println!("  Sample failing shader names:");
        for (_, name, msg) in all_errors.iter().take(10) {
            println!("    - {name}: {}", msg.lines().next().unwrap_or(""));
        }
        if all_errors.len() > cli.max_failures.min(211) {
            bail!("{} shaders failed compilation/validation; pack not written", all_errors.len());
        }
        println!("Publishing without {} failed keys; see failure report", all_errors.len());
    }

    // 3. Pre-compile & validate deduplicated `rect_list_gs` for every unique VS `OSG1` signature!
    let mut rect_gs_map: FxHashMap<[u8; 16], Vec<u8>> = FxHashMap::default();
    let mut rect_gs_validator = if validate_flag {
        Some(Validator::load(Some(cli.dxil_dll.as_path())).map_err(|e| anyhow::anyhow!(e))?)
    } else {
        None
    };
    for e in &all_compiled {
        if e.stage != 0 {
            continue;
        }
        // Extract DXIL slice from serialized payload tail
        let n_samp = u16::from_le_bytes(e.payload[2..4].try_into().unwrap()) as usize;
        let n_cbv = e.payload[4] as usize;
        let n_srv = e.payload[5] as usize;
        let n_uav = e.payload[6] as usize;
        let dxil_len = u32::from_le_bytes(e.payload[8..12].try_into().unwrap()) as usize;
        let cur = (12 + n_samp * 40 + n_cbv + n_srv + n_uav + 3) & !3;
        let vs_dxil = &e.payload[cur..cur + dxil_len];
        let Ok(c) = gfx10_dxil::Container::parse(vs_dxil) else {
            continue;
        };
        let Some(osg1) = c.part(gfx10_dxil::FourCC::OSG1) else {
            continue;
        };
        let sig_hash: [u8; 16] = blake3::hash(osg1.data).as_bytes()[0..16].try_into().unwrap();
        if rect_gs_map.contains_key(&sig_hash) {
            continue;
        }
        if let Ok(mut gs) = gfx10_dxil::emit::rect_list_gs(vs_dxil, None) {
            if let Some(ref mut v) = rect_gs_validator {
                if v.validate(&mut gs).is_err() {
                    continue;
                }
            }
            rect_gs_map.insert(sig_hash, gs);
        }
    }
    let mut rect_gs_entries: Vec<([u8; 16], Vec<u8>)> = rect_gs_map.into_iter().collect();
    rect_gs_entries.sort_by_key(|(h, _)| *h);
    println!(
        "  Pre-compiled {} unique rect_list_gs geometry shaders offline",
        rect_gs_entries.len()
    );

    // Pack rect_gs table blob: [u32 count] + count * ([16B osg1_hash][u32 rel_off][u32 len]) + payloads
    let mut rect_gs_blob: Vec<u8> = Vec::new();
    rect_gs_blob.extend_from_slice(&(rect_gs_entries.len() as u32).to_le_bytes());
    let mut r_rel = 4u32 + (rect_gs_entries.len() as u32) * 24;
    for (h, gs) in &rect_gs_entries {
        rect_gs_blob.extend_from_slice(h);
        rect_gs_blob.extend_from_slice(&r_rel.to_le_bytes());
        rect_gs_blob.extend_from_slice(&(gs.len() as u32).to_le_bytes());
        r_rel += gs.len() as u32;
    }
    for (_, gs) in &rect_gs_entries {
        rect_gs_blob.extend_from_slice(gs);
    }

    // 3b. Optional static regression manifest (sorted by key, deterministic).
    if let Some(path) = &cli.manifest_out {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut mw = BufWriter::new(File::create(path)
            .with_context(|| format!("creating {}", path.display()))?);
        write!(mw, "key\tstage\tdxil_len\tpayload_len\tdxil_blake3\tpayload_blake3")?;
        for k in KINDS {
            write!(mw, "\t{k}")?;
        }
        writeln!(mw)?;
        for e in &all_compiled {
            write!(mw, "{}", e.key.iter().map(|b| format!("{b:02x}")).collect::<String>())?;
            write!(mw, "\t{}\t{}\t{}\t{}\t{}", e.stage, e.dxil_len, e.payload.len(),
                e.dxil_blake3, e.payload_blake3)?;
            let counts = e.census.unwrap_or([0; KINDS.len()]);
            for c in counts {
                write!(mw, "\t{c}")?;
            }
            writeln!(mw)?;
        }
        mw.flush()?;
        println!("Wrote per-shader static manifest {}", path.display());
    }

    // 4. Write G6DX v2 with a shared b0 ABI.
    if let Some(parent) = cli.out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let f = File::create(&cli.out)
        .with_context(|| format!("creating {}", cli.out.display()))?;
    let mut w = BufWriter::with_capacity(4 * 1024 * 1024, f);

    let count = all_compiled.len() as u32;
    let header_size = 32u64;
    let index_size = (all_compiled.len() as u64) * 32;
    let mut cur_off = (header_size + index_size + 15) & !15;
    let rect_gs_off = cur_off;
    let rect_gs_len = rect_gs_blob.len() as u32;
    cur_off = (cur_off + rect_gs_blob.len() as u64 + 15) & !15;

    let mut offsets = Vec::with_capacity(all_compiled.len());
    for e in &all_compiled {
        offsets.push(cur_off);
        cur_off = (cur_off + e.payload.len() as u64 + 15) & !15;
    }

    // Header (32 bytes)
    let flags: u32 = 1 | if validate_flag { 2 } else { 0 } | if cli.safe_diag { 4 } else { 0 };
    w.write_all(G6DX_MAGIC)?;
    w.write_all(&2u32.to_le_bytes())?;
    w.write_all(&count.to_le_bytes())?;
    w.write_all(&flags.to_le_bytes())?;
    w.write_all(&rect_gs_off.to_le_bytes())?;
    w.write_all(&rect_gs_len.to_le_bytes())?;
    w.write_all(&(view_lim | (cli.host_max_wave << 24)).to_le_bytes())?;

    // Index table (32 bytes each)
    for (e, &off) in all_compiled.iter().zip(&offsets) {
        w.write_all(&e.key)?;
        w.write_all(&off.to_le_bytes())?;
        w.write_all(&(e.payload.len() as u32).to_le_bytes())?;
        w.write_all(&[e.stage, e.flags])?;
        w.write_all(&e.user_data_dwords.to_le_bytes())?;
    }

    let mut written = header_size + index_size;
    let zeros16 = [0u8; 16];
    let pad_to = |w: &mut BufWriter<File>, written: &mut u64, target: u64| -> Result<()> {
        if target > *written {
            let p = (target - *written) as usize;
            w.write_all(&zeros16[..p])?;
            *written = target;
        }
        Ok(())
    };

    pad_to(&mut w, &mut written, rect_gs_off)?;
    w.write_all(&rect_gs_blob)?;
    written += rect_gs_blob.len() as u64;

    for (e, &off) in all_compiled.iter().zip(&offsets) {
        pad_to(&mut w, &mut written, off)?;
        w.write_all(&e.payload)?;
        written += e.payload.len() as u64;
    }
    w.flush()?;

    println!(
        "Wrote {} ({:.1} MB, {} precompiled PC DXIL shaders + rect_list_gs)",
        cli.out.display(),
        written as f64 / (1024.0 * 1024.0),
        all_compiled.len()
    );

    Ok(())
}

fn run_wave32_audit(shaders: &[RawShader], threads: usize, out_path: &Path) -> Result<()> {
    use gfx10_dxil::emit::wave32_audit::{Wave32Audit, audit_container};
    use std::collections::BTreeMap;

    let t0 = Instant::now();
    // Filter to CS shaders first? No, check stage from container so we audit ALL 2,682 CS
    // and verify non-CS count too.
    let next_idx = AtomicUsize::new(0);
    let results: Vec<Vec<(String, String, Result<Wave32Audit, String>)>> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for _ in 0..threads.max(1) {
            let next_ref = &next_idx;
            handles.push(s.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = next_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= shaders.len() {
                        break;
                    }
                    let sh = &shaders[i];
                    // Quick check: only audit compute shaders (non-CS don't emit WaveSize/group barriers)
                    let is_cs = gfx10_dxil::Container::parse(&sh.dxbc)
                        .ok()
                        .and_then(|c| c.part(gfx10_dxil::FourCC::DXIL).map(|p| p.data.to_vec()))
                        .and_then(|dx| gfx10_dxil::native_programs(&dx).ok())
                        .is_some_and(|ps| ps.iter().any(|p| p.stage == HwStage::Cs));
                    if !is_cs {
                        continue;
                    }
                    let key_hex: String = sh.key.iter().map(|b| format!("{b:02x}")).collect();
                    let r = audit_container(&sh.dxbc).map_err(|e| format!("{e}"));
                    local.push((key_hex, sh.name.clone(), r));
                }
                local
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut rows: Vec<(String, String, Result<Wave32Audit, String>)> =
        results.into_iter().flatten().collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut w = BufWriter::new(File::create(out_path)?);
    writeln!(
        w,
        "key\tname\tconsole_w64\tconsole_threads\tconsole_group\tconsole_lds\tlowered_threads\tlowered_wave\tlowered_lds\tpath\tconsole_lanes\tcrosses\ts_barrier\tlds_rw\trayquery\tsync_barriers\tfence_barriers\trisk_tags\trisk_details"
    )?;

    let mut path_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut err_cnt = 0usize;
    let mut w64_cs = 0usize;
    let mut risk_total = 0usize;
    let mut risk_a1 = 0usize;
    let mut risk_a2 = 0usize;
    let mut risk_a3 = 0usize;
    let mut risk_b = 0usize;
    let mut risk_c = 0usize;

    for (key, name, r) in &rows {
        match r {
            Ok(a) => {
                if a.console_wave64 {
                    w64_cs += 1;
                }
                *path_counts.entry(a.path.clone()).or_default() += 1;
                if a.has_any_risk() {
                    risk_total += 1;
                }
                if !a.risk_a1_barriers.is_empty() {
                    risk_a1 += 1;
                }
                if !a.risk_a2_loops.is_empty() {
                    risk_a2 += 1;
                }
                if a.risk_a3_idle_lds_reads > 0 {
                    risk_a3 += 1;
                }
                if !a.risk_b_spins.is_empty() {
                    risk_b += 1;
                }
                if !a.risk_c_width_loops.is_empty() {
                    risk_c += 1;
                }
                writeln!(
                    w,
                    "{}\t{}\t{}\t{}x{}x{}\t{}\t{}\t{}x{}x{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    key,
                    name,
                    u8::from(a.console_wave64),
                    a.console_threads[0],
                    a.console_threads[1],
                    a.console_threads[2],
                    a.console_group,
                    a.console_lds_dwords,
                    a.lowered_threads[0],
                    a.lowered_threads[1],
                    a.lowered_threads[2],
                    a.lowered_wave_size.map_or("-".to_string(), |v| v.to_string()),
                    a.lowered_lds_dwords,
                    a.path,
                    u8::from(a.console_lanes),
                    u8::from(a.crosses_halves),
                    u8::from(a.console_has_s_barrier),
                    u8::from(a.console_has_lds_rw),
                    u8::from(a.console_has_rayquery),
                    a.sync_barriers,
                    a.fence_barriers,
                    a.risk_tags(),
                    a.risk_details(),
                )?;
            }
            Err(e) => {
                err_cnt += 1;
                writeln!(w, "{key}\t{name}\tERR\t\t\t\t\t\t\tERR\t\t\t\t\t\t\t\tERR\t{e}")?;
            }
        }
    }
    w.flush()?;

    println!(
        "\n=== WAVE32 AUDIT COMPLETE in {:.2}s ===",
        t0.elapsed().as_secs_f64()
    );
    println!(
        "  CS audited: {} (console wave64: {}, errors: {})",
        rows.len(),
        w64_cs,
        err_cnt
    );
    println!(
        "  RISKS: total_risky_shaders={} | A1_non_group_uniform_barrier={} | A2_unsafe_loop_or_multiwave_exch={} | A3_idle_lds_reads={} | B_spin_wait={} | C_width_changed_loop={}",
        risk_total, risk_a1, risk_a2, risk_a3, risk_b, risk_c
    );
    println!("  Lowering path breakdown:");
    for (p, c) in &path_counts {
        println!("    {:40} {:5}", p, c);
    }
    println!("  Wrote TSV: {}", out_path.display());
    Ok(())
}
