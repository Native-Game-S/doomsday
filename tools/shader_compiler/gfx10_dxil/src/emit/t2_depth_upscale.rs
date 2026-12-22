//! Offline SM 6.6 Pixel Shader conversion for R2-07 / OI-009 T2
//! (`postfx:CS_DepthUpscale_ba568097_Wrapped`, key `8785ab1537cc04cc83b8a66b1f90de1a`).
//!
//! Verified via `dxc.exe -dumpbin` on original CS `8785ab1537cc04cc83b8a66b1f90de1a` and
//! disassembly of `0x025f3da0..0x025f454e` (Round 39 Item 3 audit):
//! - Original CS binds strictly 1 CBV (`0x319c667f`), 1 SRV (`0xd06be418`), 1 UAV (`0xc22275c3`,
//!   `[0x07b97618]`) and emits strictly ONE `dx.op.textureStore.f32` (zero 2nd output target/UAV).
//! - Sample coords `((x+0.5)*inv_w, (y+0.5)*inv_h)` match `SV_Position.xy * (inv_w, inv_h)` identically.
//! - Static sampler `s0` (`MIN_MAG_MIP_POINT`, `CLAMP×3`, `bias=0`, `aniso=1`, `lod=[0,12]`),
//!   `dx.op.textureGather.f32(offset=(0,0), channel=0)`, and 3× `FMax` (no clamp/mask) are bit-identical.
//! - On native PC D3D12, `D32_FLOAT` cannot simultaneously be `DSV | UAV`, so this offline pass
//!   emits an equivalent SM 6.6 Pixel Shader exporting `SV_Depth` directly into the pure native
//!   `D32_FLOAT` DSV (`DepthFunc=ALWAYS`, `DepthWriteMask=ALL`, `DepthClipEnable=FALSE`) with zero
//!   `DepthCompanion` and zero extra writeback pass.
//!
//! Root ABI (`b0, space0`, 4×32-bit root constants; `s0, space0` static sampler copied from `8785ab15`):
//! - `b0[0]`: shader-visible `HEAP0` descriptor index of `src` depth SRV (`Texture2D<float4>`).
//! - `b0[1]`: `asuint(1.0f / dst_width)`
//! - `b0[2]`: `asuint(1.0f / dst_height)`
//! - `b0[3]`: reserved (`0`)

use super::bitcode::{Attr, Bin, Cast, Term};
use super::container::SigElement;
use super::sampler::StaticSampler;
use super::shader::Shader;
use super::{HostShader, UserData};
use crate::native::{HwStage, RootType};

/// Source Xbox compute shader key (`postfx:CS_DepthUpscale_ba568097_Wrapped`).
pub const T2_CS_DEPTH_UPSCALE_KEY: [u8; 16] = [
    0x87, 0x85, 0xab, 0x15, 0x37, 0xcc, 0x04, 0xcc, 0x83, 0xb8, 0xa6, 0x6b, 0x1f, 0x90, 0xde, 0x1a,
];

/// Deterministic G6DX pack key for the offline-converted native PC Pixel Shader (`PS_DepthUpscale`).
/// Matches `runtime/native/src/cmdlist.rs::T2_PS_DEPTH_UPSCALE_KEY`.
pub const T2_PS_DEPTH_UPSCALE_KEY: [u8; 16] = [
    0x74, 0x32, 0x70, 0x73, 0x87, 0x85, 0xab, 0x15, 0x37, 0xcc, 0x04, 0xcc, 0x83, 0xb8, 0xa6, 0x6b,
];

/// Builds the SM 6.6 `PS_DepthUpscale` container (outputting `SV_Depth`) preserving the exact
/// `TextureGather` static sampler `s0` from `8785ab1537cc04cc83b8a66b1f90de1a`.
pub fn build_t2_depth_upscale_ps(
    samplers: &[[u32; 4]],
    static_samplers: &[StaticSampler],
) -> HostShader {
    let mut s = Shader::new(true);
    s.user_data = 4;
    s.samplers = 1;
    s.cmp_samplers = 0;

    // Input: SV_Position (row 0, xy used: pixel center = (x + 0.5, y + 0.5)).
    s.inputs.push(SigElement {
        name: "SV_Position".into(),
        index: 0,
        kind: 3,  // Position
        comp: 9,  // f32
        interp: 4, // NoPerspective
        row: Some(0),
        col: 0,
        cols: 4,
        usage: 0x3, // .xy
        half: false,
    });

    // Output: SV_Depth (no row, single f32 scalar).
    s.outputs.push(SigElement {
        name: "SV_Depth".into(),
        index: 0,
        kind: 17, // Depth
        comp: 9,  // f32
        interp: 0,
        row: None,
        col: 0,
        cols: 1,
        usage: 0x1,
        half: false,
    });

    let b = s.entry;
    let ud = s.user_data_handle();
    let zero_i32 = s.m.i32(0);
    let cb = s.op(
        b,
        "cbufferLoadLegacy.i32",
        Attr::ReadOnly,
        s.t.cbuf_ret,
        59,
        &[ud, zero_i32],
    );
    let src_slot = s.m.extract(b, cb, 0);
    let inv_w_u = s.m.extract(b, cb, 1);
    let inv_h_u = s.m.extract(b, cb, 2);
    let inv_w = s.m.cast(b, Cast::Bitcast, inv_w_u, s.t.f32);
    let inv_h = s.m.cast(b, Cast::Bitcast, inv_h_u, s.t.f32);

    let undef_i32 = s.m.undef(s.t.i32);
    let zero_i8 = s.m.i8(0);
    let one_i8 = s.m.i8(1);
    let pos_x = s.op(
        b,
        "loadInput.f32",
        Attr::ReadNone,
        s.t.f32,
        4,
        &[zero_i32, zero_i32, zero_i8, undef_i32],
    );
    let pos_y = s.op(
        b,
        "loadInput.f32",
        Attr::ReadNone,
        s.t.f32,
        4,
        &[zero_i32, zero_i32, one_i8, undef_i32],
    );
    let u = s.m.bin(b, Bin::Mul, pos_x, inv_w);
    let v = s.m.bin(b, Bin::Mul, pos_y, inv_h);

    // Texture2D<4xF32> from ResourceDescriptorHeap[src_slot], clamped via VIEW_LIMIT.
    let tex = s.heap_handle(b, src_slot, false, false, (2, 1033));
    let samp = s.sampler_handle(b, 0);
    let undef_f32 = s.m.undef(s.t.f32);
    let g = s.op(
        b,
        "textureGather.f32",
        Attr::ReadOnly,
        s.t.res_ret,
        73,
        &[tex, samp, u, v, undef_f32, undef_f32, zero_i32, zero_i32, zero_i32],
    );
    let g0 = s.m.extract(b, g, 0);
    let g1 = s.m.extract(b, g, 1);
    let g2 = s.m.extract(b, g, 2);
    let g3 = s.m.extract(b, g, 3);
    let m01 = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[g0, g1]);
    let m23 = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[g2, g3]);
    let out_z = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[m01, m23]);

    // Export SV_Depth (output id 0, row 0, col 0).
    s.op(
        b,
        "storeOutput.f32",
        Attr::NoUnwind,
        s.t.void,
        5,
        &[zero_i32, zero_i32, zero_i8, out_z],
    );
    s.m.terminate(b, Term::Ret);

    let dxil = s.finish();
    let user_data = (0..4)
        .map(|i| UserData {
            index: i,
            slot: 0,
            root: RootType::Constants,
            dword: i,
        })
        .collect();

    HostShader {
        stage: HwStage::Ps,
        dxil,
        user_data,
        samplers: samplers.iter().take(1).copied().collect(),
        static_samplers: static_samplers.iter().take(1).cloned().collect(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
    }
}
