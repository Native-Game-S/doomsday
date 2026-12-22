//! Offline verification of RDNA2 -> SM 6.6 / DXR 1.1 `RayQuery` GI shader translation:
//! 1. Compiles & validates all 21 real GTA VI GI raytracing shaders (`RT_NATIVE.md §5 #4..#24`)
//!    with Windows SDK `dxil.dll`, asserting zero `SLOT_MEMORY` (`t254`) / `SLOT_FAULTS` (`u253`),
//!    the fixed TLAS root SRVs and successful WARP `ID3D12PipelineState` compilation.
//! 2. Builds a synthetic multi-geometry native D3D12 BLAS + multi-instance TLAS + `R-03` empty TLAS
//!    on WARP (`ID3D12Device5`), translates an RDNA2 compute shader with a full SESE
//!    `image_bvh64_intersect_ray` loop, `[C..J)` non-opaque candidate material body, body-carried
//!    rejected-candidate `t` VGPR, and post-walk `MEMORY` hit metadata reads, dispatches it on WARP
//!    without launching the game, and verifies every output dword against CPU ground truth.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use rustc_hash::{FxHashMap, FxHashSet};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::host::Host;
use super::lower::rayquery::{BodyPlan, BvhField, OutMeaning, RayQueryPlan};
use super::lower::TEST_HOST_WAVE;
use super::{
    HostShader, SLOT_FAULTS, SLOT_MEMORY, SLOT_RTAS, lower, set_view_heap_limit,
    translate, validator,
};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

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

const GI_21: &[(&str, &str)] = &[
    ("04_DeferredGather_Mixed", "b3b8ff8d355285ee91d895e7af660f59"),
    (
        "05_DeferredGather_Mixed_Wave32",
        "1dbb152ba86a3f78202086ea16eead2a",
    ),
    (
        "06_DeferredGather_Shared",
        "e02eae8ec1dacc87164411c80857f8d8",
    ),
    (
        "07_DeferredGather_Shared_Wave32",
        "b4e5cd9e7821f8df006ad59288a3f3e8",
    ),
    ("08_PPR_Raytrace", "60bb362732bbff593c31453b25396a3c"),
    (
        "09_ScreenProbes_BVH_Mixed",
        "f26d9e88200b6acf606b041f7438e076",
    ),
    (
        "10_ScreenProbes_BVH_Mixed_WithFar",
        "932bce408feed6b93bd0eee5b51ab19f",
    ),
    (
        "11_ScreenProbes_BVH_Shared",
        "8fa0bcb64efb82f1cce475868770749c",
    ),
    (
        "12_ScreenProbes_BVH_Shared_WithFar",
        "253337388fcda0d976d4bcb56d59a0af",
    ),
    (
        "13_ScreenProbes_RayBin_BVH_Mixed",
        "58b5b109afd3952c09e22150f4f8328d",
    ),
    (
        "14_ScreenProbes_RayBin_BVH_Mixed_WithFar",
        "cedd4718c72e757ef9c18237d4fc6dad",
    ),
    (
        "15_ScreenProbes_RayBin_BVH_Shared_WithFar",
        "3dcbb353b81ebddaa8dfadfe69642b7a",
    ),
    (
        "16_ScreenProbes_RayBin_BVH_Shared",
        "1dfa276634207ac4ece44b6e75e6fa59",
    ),
    (
        "17_GatherAlphaVBuffer_WithFar",
        "aa46d0c16cb0027560f6bef0648d958c",
    ),
    ("18_GatherAlphaVBuffer", "5c60c1ebc3f4131b17af8733caffaf70"),
    (
        "19_IrradianceCache_GatherVBuffer_WithFar",
        "d80407519228b4a688852a8717682564",
    ),
    (
        "20_IrradianceCache_GatherVBuffer",
        "dc44fc05e6bb57b514798b605bfe90e8",
    ),
    (
        "21_IrradianceCache_ShadowTrace_WithFar",
        "b2839b857e4608f62561de412b766752",
    ),
    (
        "22_IrradianceCache_ShadowTrace",
        "0b0483830caef15c65a27d2d424143db",
    ),
    (
        "23_Primary_GatherVBuffer_WithFar",
        "28830a0114adcf5aeaf0133efc45bd9f",
    ),
    ("24_Primary_GatherVBuffer", "d4780c65d668b091ac21d24dcf979e25"),
];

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

#[test]
fn all_21_gi_shaders_translate_validate_and_create_warp_pso() {
    let Some(shaders_rpf_path) = resolve_shaders_rpf_path() else {
        eprintln!(
            "skipping all_21_gi_shaders_translate_validate_and_create_warp_pso: set GTA6_SHADERS_RPF or place build/shaders.rpf"
        );
        return;
    };
    TEST_HOST_WAVE.set(Some(64));
    set_view_heap_limit(997_920);

    let want: FxHashSet<[u8; 16]> = GI_21.iter().map(|(_, h)| hex16(h)).collect();
    let mut raw: FxHashMap<[u8; 16], Vec<u8>> = FxHashMap::default();
    let mut f = File::open(&shaders_rpf_path).expect("open shaders.rpf");
    let mut sgd0 = vec![0u8; 0x1027_df13];
    f.seek(SeekFrom::Start(0x9000)).unwrap();
    f.read_exact(&mut sgd0).unwrap();
    extract_sgd5(&sgd0, &want, &mut raw);
    let mut sgd2 = vec![0u8; 0x2f_1a2b];
    f.seek(SeekFrom::Start(0x1028_7000)).unwrap();
    f.read_exact(&mut sgd2).unwrap();
    extract_sgd5(&sgd2, &want, &mut raw);
    assert_eq!(raw.len(), 21, "expected all 21 GI shaders in shaders.rpf");

    let mut val = validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("Windows SDK dxil.dll must be present");
    let host = Host::new(true).expect("WARP D3D12 device");
    let warp_max_wave = unsafe {
        let mut opts1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        host.device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS1,
                (&raw mut opts1).cast(),
                size_of_val(&opts1) as u32,
            )
            .expect("WARP OPTIONS1");
        println!(
            "  WARP wave lane counts: min={} max={}",
            opts1.WaveLaneCountMin, opts1.WaveLaneCountMax
        );
        opts1.WaveLaneCountMax
    };

    for &(label, hash_hex) in GI_21 {
        let key = hex16(hash_hex);
        let dxbc = &raw[&key];

        // Verify structural `RayQueryPlan` invariants across every walk of all 21 GI shaders:
        let c_parsed = crate::dxbc::Container::parse(dxbc).expect("parse container");
        let dxil_part = c_parsed.part(crate::dxbc::FourCC::DXIL).expect("DXIL part");
        let np_parsed = crate::native_programs(dxil_part.data)
            .expect("native_programs")
            .into_iter()
            .find(|p| p.stage == HwStage::Cs)
            .expect("Cs program");
        let p_parsed = crate::spill::build(&np_parsed).expect("spill::build");
        let st_parsed = structure::structure(&p_parsed).expect("structure");
        let io_parsed = io::raise(&p_parsed, &np_parsed).expect("io::raise");
        let res_parsed = resource::track(&p_parsed, &np_parsed.layout, np_parsed.stage, Some(&st_parsed))
            .expect("resource::track");
        let rq_plan = RayQueryPlan::analyze(&lower::Parts {
            native: &np_parsed,
            p: &p_parsed,
            st: &st_parsed,
            io: &io_parsed,
            res: &res_parsed,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("RayQueryPlan::analyze ok")
        .expect("GI shader must produce Some(RayQueryPlan)");

        let is_shadow_trace = label.contains("ShadowTrace");
        for (wi, w) in rq_plan.walks.iter().enumerate() {
            let hit_regs: Vec<u8> = w
                .live_outs
                .iter()
                .filter(|x| x.3 == OutMeaning::Hit)
                .map(|x| x.0)
                .collect();
            let inst_regs: Vec<u8> = w
                .live_outs
                .iter()
                .filter(|x| x.3 == OutMeaning::Instance)
                .map(|x| x.0)
                .collect();
            assert!(
                hit_regs.len() <= 1,
                "{label} walk[{wi}]: expected at most 1 OutMeaning::Hit, got {hit_regs:?}"
            );
            assert!(
                inst_regs.len() <= 1,
                "{label} walk[{wi}]: expected at most 1 OutMeaning::Instance, got {inst_regs:?}"
            );
            if !is_shadow_trace {
                assert_eq!(
                    w.ray_flags & 0x04,
                    0,
                    "{label} walk[{wi}]: VBuffer gather/volume walk must NOT set ACCEPT_FIRST_HIT_AND_END_SEARCH (0x4), got {:#x}",
                    w.ray_flags
                );
            } else {
                assert_ne!(
                    w.ray_flags & 0x04,
                    0,
                    "{label} walk[{wi}]: pure occlusion ShadowTrace walk must set ACCEPT_FIRST_HIT_AND_END_SEARCH (0x4), got {:#x}",
                    w.ray_flags
                );
            }
        }
        if label == "07_DeferredGather_Shared_Wave32" {
            assert_eq!(rq_plan.walks[0].ray_flags, 0x211);
        }
        // Regression guards for Bugs 1A/1B (`CandidateInstanceID` inside candidate bodies):
        for (&site, &bf) in &rq_plan.body_mem_loads {
            assert_ne!(
                bf,
                BvhField::RootPtr,
                "{label} site {site:?}: candidate-body load must never classify as RootPtr"
            );
        }
        for (wi, w) in rq_plan.walks.iter().enumerate() {
            if let BodyPlan::MultiBlock { body_set, .. } = &w.body {
                let bl: Vec<BvhField> = rq_plan
                    .body_mem_loads
                    .iter()
                    .filter(|&(&(b, _), _)| body_set.contains(&b))
                    .map(|(_, &bf)| bf)
                    .collect();
                let inst_id_cnt = bl.iter().filter(|&&f| f == BvhField::InstanceId).count();
                let geom_cnt = bl.iter().filter(|&&f| f == BvhField::Geometry).count();
                match bl.len() {
                    3 => {
                        assert_eq!((inst_id_cnt, geom_cnt), (0, 1), "{label} walk[{wi}] 3-load body");
                    }
                    4 => {
                        assert_eq!((inst_id_cnt, geom_cnt), (1, 1), "{label} walk[{wi}] 4-load body");
                    }
                    7 => {
                        assert_eq!((inst_id_cnt, geom_cnt), (2, 1), "{label} walk[{wi}] 7-load body");
                    }
                    other => panic!("{label} walk[{wi}]: unexpected body_mem_loads count {other}"),
                }
            }
        }
        // Regression guard for Bug 2 (scalar-counted `v_mov_b32 v_cnt, s_cnt` pair walks -> `OutMeaning::Zero`):
        let expected_pair_zero_cnts: &[(usize, u8)] = match label {
            "08_PPR_Raytrace" => &[(1, 21), (2, 21)],
            "10_ScreenProbes_BVH_Mixed_WithFar" | "12_ScreenProbes_BVH_Shared_WithFar" => {
                &[(1, 22), (2, 22)]
            }
            "14_ScreenProbes_RayBin_BVH_Mixed_WithFar" | "17_GatherAlphaVBuffer_WithFar" => {
                &[(1, 25), (2, 25)]
            }
            "19_IrradianceCache_GatherVBuffer_WithFar" => &[(2, 28), (3, 28), (5, 33), (6, 33)],
            "23_Primary_GatherVBuffer_WithFar" => &[(2, 27), (3, 27), (5, 32), (6, 32)],
            _ => &[],
        };
        for &(wi, cnt_reg) in expected_pair_zero_cnts {
            assert!(
                rq_plan.walks[wi]
                    .live_outs
                    .iter()
                    .any(|&(r, _, _, m)| r == cnt_reg && m == OutMeaning::Zero),
                "{label} walk[{wi}] scalar pass counter v{cnt_reg} must be OutMeaning::Zero, got {:?}",
                rq_plan.walks[wi].live_outs
            );
        }
        // Regression guard for Bug 3 (`outside_mem_loads` `src_walks` leak):
        for (&site, om) in &rq_plan.outside_mem_loads {
            if om.field == BvhField::RootPtr {
                assert!(om.src_walks.is_empty(), "{label} {site:?}: RootPtr must have empty src_walks");
            } else {
                assert!(
                    (1..=2).contains(&om.src_walks.len()),
                    "{label} {site:?} {:?}: expected 1..=2 src_walks, got {:?}",
                    om.field,
                    om.src_walks
                );
            }
        }
        if label == "14_ScreenProbes_RayBin_BVH_Mixed_WithFar" {
            for wi in [1usize, 2usize] {
                assert!(
                    rq_plan.walks[wi]
                        .live_outs
                        .iter()
                        .any(|&(r, _, _, m)| r == 35 && m == OutMeaning::Hit),
                    "{label} walk[{wi}] must keep v35 as Hit"
                );
                assert!(
                    !rq_plan.walks[wi]
                        .live_outs
                        .iter()
                        .any(|&(r, _, _, m)| (r == 25 || r == 28) && m == OutMeaning::Hit),
                    "{label} walk[{wi}] iteration-cap/scratch v25/v28 must NOT be Hit"
                );
            }
        }

        let mut hs = translate(dxbc).unwrap_or_else(|e| panic!("{label} ({hash_hex}) translate failed: {e}"));

        assert!(
            !hs.root_srvs.contains(&SLOT_MEMORY),
            "{label}: must NOT reference SLOT_MEMORY (t254), got root_srvs={:?}",
            hs.root_srvs
        );
        assert!(
            !hs.root_uavs.contains(&SLOT_FAULTS),
            "{label}: must NOT reference SLOT_FAULTS (u253), got root_uavs={:?}",
            hs.root_uavs
        );
        let expected: FxHashSet<_> = rq_plan.tlas_views.iter().map(|&(slot, word)| {
            assert!(slot == 1 && word % 8 == 0 && word < 128, "{label}: {slot}:{word}");
            SLOT_RTAS + (word / 8) as u8
        }).collect();
        let actual: FxHashSet<_> = hs.root_srvs.iter().copied()
            .filter(|s| (SLOT_RTAS..SLOT_RTAS + 16).contains(s)).collect();
        assert!(!expected.is_empty(), "{label}: no TLAS");
        assert_eq!(actual, expected, "{label}: TLAS root registers");
        let rtas_count = actual.len();

        val.validate(&mut hs.dxil)
            .unwrap_or_else(|e| panic!("{label} ({hash_hex}) dxil.dll validation failed: {e}"));

        let rs = host
            .root_signature_for(&[(&hs, D3D12_SHADER_VISIBILITY_ALL)])
            .unwrap_or_else(|e| panic!("{label}: root_signature_for failed: {e}"));
        let pso_state = match host.compute_pipeline_with(&rs, &hs.dxil) {
            Ok(_pso) => "WARP_PSO_OK",
            Err(_) if warp_max_wave < 32 => "WARP_WAVE_SKIP",
            Err(e) => panic!("{label}: WARP compute_pipeline_with failed unexpectedly: {e}"),
        };

        println!(
            "  OK {label} ({hash_hex}): dxil={}B root_srvs={:?} rtas_views={rtas_count} [{pso_state}]",
            hs.dxil.len(),
            hs.root_srvs
        );
    }
}

// =============================================================================
// Synthetic RDNA2 -> DXIL RayQuery End-to-End Execution Test on WARP DXR 1.1
// =============================================================================

struct Gfx10Asm {
    w: Vec<u32>,
}

impl Gfx10Asm {
    fn new() -> Self {
        Self { w: Vec::new() }
    }
    fn pos(&self) -> usize {
        self.w.len()
    }
    fn sop1(&mut self, op: u32, sdst: u32, ssrc0: u32) {
        self.w.push(0xBE80_0000 | (sdst << 16) | (op << 8) | ssrc0);
    }
    fn sop2(&mut self, op: u32, sdst: u32, ssrc0: u32, ssrc1: u32) {
        self.w
            .push(0x8000_0000 | (op << 23) | (sdst << 16) | (ssrc1 << 8) | ssrc0);
    }
    fn sopp(&mut self, op: u32, imm16: i16) -> usize {
        let idx = self.w.len();
        self.w
            .push(0xBF80_0000 | (op << 16) | (imm16 as u16 as u32));
        idx
    }
    fn patch_branch(&mut self, branch_word_idx: usize, target_word_idx: usize) {
        let next = branch_word_idx as isize + 1;
        let delta = i16::try_from(target_word_idx as isize - next).expect("branch range");
        self.w[branch_word_idx] = (self.w[branch_word_idx] & 0xFFFF_0000) | (delta as u16 as u32);
    }
    fn smem(&mut self, op: u32, sdata: u32, sbase: u32, byte_off: u32) {
        self.w
            .push((0x3D << 26) | (op << 18) | (sdata << 6) | (sbase >> 1));
        self.w.push((125 << 25) | (byte_off & 0x1F_FFFF));
    }
    fn vop1(&mut self, op: u32, vdst: u32, src0: u32, lit: Option<u32>) {
        self.w.push(0x7E00_0000 | (vdst << 17) | (op << 9) | src0);
        if let Some(l) = lit {
            self.w.push(l);
        }
    }
    fn vop2(&mut self, op: u32, vdst: u32, src0: u32, vsrc1: u32, lit: Option<u32>) {
        self.w
            .push((op << 25) | (vdst << 17) | (vsrc1 << 9) | src0);
        if let Some(l) = lit {
            self.w.push(l);
        }
    }
    fn vopc(&mut self, op: u32, src0: u32, vsrc1: u32, lit: Option<u32>) {
        self.w.push(0x7C00_0000 | (op << 17) | (vsrc1 << 9) | src0);
        if let Some(l) = lit {
            self.w.push(l);
        }
    }
    fn vop3(&mut self, op: u32, vdst: u32, src0: u32, src1: u32, src2: u32, lit: Option<u32>) {
        self.w.push((0x35 << 26) | (op << 16) | vdst);
        self.w.push(src0 | (src1 << 9) | (src2 << 18));
        if let Some(l) = lit {
            self.w.push(l);
        }
    }
    fn mubuf_offen(&mut self, op: u32, vdata: u32, vaddr: u32, srsrc: u32, offset: u16) {
        self.w
            .push((0x38 << 26) | ((op & 0x7F) << 18) | (1 << 12) | u32::from(offset));
        self.w
            .push((128 << 24) | ((srsrc >> 2) << 16) | (vdata << 8) | vaddr);
    }
    fn global_load(&mut self, op: u32, vdst: u32, vaddr: u32, offset: i16) {
        self.w.push(
            (0x37 << 26) | (op << 18) | (2 << 14) | ((offset as u32) & 0x1FFF),
        );
        self.w.push((vdst << 24) | (125 << 16) | vaddr);
    }
}

/// Builds a synthetic RDNA2 Wave32 compute shader (`8` threads) implementing:
/// - Entry loads of per-thread ray `[tmax, ox, oy, oz, dx, dy, dz, active]` from SRV `t1` (`dword 8`)
/// - Scalar `[tlas + 48]` `RootPtr` load from TLAS SRV `t0` (`dword 0`)
/// - SESE `image_bvh64_intersect_ray` loop with `instance_mask = 0xFD`, double-sided (`cull = 0`)
/// - Multi-block `[C..J)` non-opaque candidate body reading `CandidateContribution`,
///   `CandidateGeometry << 8`, `CandidatePrimitive`, `CandidateRayT`, looking up material opacity
///   in SRV `t1` (`offset 256`), tracking body-carried `nearest_rejected_t` (`v27`), and committing
///   when `mat_flag == 0xFFFF_FFFF`
/// - Post-walk `MEMORY` loads of `CommittedInstanceID`, `CommittedContribution`,
///   `CommittedInstanceIndex`, `CommittedGeometry << 8`, `CommittedPrimitive`, writing 12 dwords
///   per thread to UAV `u0` (`dword 16`).
fn build_synthetic_rdna2_gi_shader(dynamic: bool) -> HostShader {
    const C_ZERO: u32 = 128;
    const C_ONE: u32 = 129;
    const C_TWO: u32 = 130;
    const C_FIVE: u32 = 133;
    const C_SIX: u32 = 134;
    const C_EIGHT: u32 = 136;
    const C_48: u32 = 176;
    const C_52: u32 = 180;
    const C_60: u32 = 188;
    const C_M1: u32 = 193;
    const LIT: u32 = 255;
    const VCC_LO: u32 = 106;
    const EXEC_LO: u32 = 126;
    const fn vgpr(r: u32) -> u32 {
        256 + r
    }

    let mut a = Gfx10Asm::new();

    // --- Block 0 (`ext_pred`) ---
    a.sop1(0x03, 5, C_ZERO); // s_mov_b32 s5, 0
    if dynamic {
        a.sop1(0x03, 7, C_ZERO);
        a.sop2(0x1e, 1, 0, C_FIVE); // descriptor index to byte offset
        a.smem(0x02, 8, 6, 0);
        *a.w.last_mut().unwrap() = 1 << 25;
    } else {
        a.smem(0x02, 8, 4, 0x00);
    }
    a.smem(0x02, 12, 4, 0x20); // s_load_dwordx4 s[12:15], s[4:5], 0x20 (Ray+Mat SRV at table dword 8)
    a.smem(0x02, 16, 4, 0x40); // s_load_dwordx4 s[16:19], s[4:5], 0x40 (Out UAV at table dword 16)
    a.smem(0x00, 6, 8, 0x30); // s_load_dword s6, s[8:9], 0x30         (Outside scalar RootPtr!)

    a.vop2(0x1a, 20, C_FIVE, 0, None); // v_lshlrev_b32 v20, 5, v0 (tid * 32)
    a.mubuf_offen(0x0e, 3, 20, 12, 0); // buffer_load_dwordx4 v[3:6], v20, s[12:15], 0 offen
    a.mubuf_offen(0x0e, 7, 20, 12, 16); // buffer_load_dwordx4 v[7:10], v20, s[12:15], 0 offen offset:16
    a.vop1(0x01, 21, vgpr(10), None); // v_mov_b32 v21, v10 (active_flag)

    a.vop1(0x01, 1, 8, None); // v_mov_b32 v1, s8
    a.vop1(0x01, 2, 9, None); // v_mov_b32 v2, s9
    a.vop1(0x2a, 10, vgpr(7), None); // v_rcp_f32 v10, v7
    a.vop1(0x2a, 11, vgpr(8), None); // v_rcp_f32 v11, v8
    a.vop1(0x2a, 12, vgpr(9), None); // v_rcp_f32 v12, v9

    a.vop1(0x01, 22, C_ZERO, None); // v22 = 0 (hit_tri_ptr)
    a.vop1(0x01, 23, C_ZERO, None); // v23 = 0 (hit_inst_ptr)
    a.vop1(0x01, 24, LIT, Some(0xFF)); // v24 = 0xFF (hit_kind init)
    a.vop1(0x01, 25, C_ZERO, None); // v25 = 0.0 (bary_i init)
    a.vop1(0x01, 26, C_ZERO, None); // v26 = 0.0 (bary_j init)
    a.vop1(0x01, 27, LIT, Some(1000.0f32.to_bits())); // v27 = 1000.0 (body-carried nearest_rejected_t)
    a.vop1(0x01, 28, C_ONE, None); // v28 = 1 (loop counter)
    a.vop1(0x01, 60, C_ZERO, None); // v60 = 0 (iteration-cap overflow abort flag)
    a.sop1(0x03, 22, C_ZERO); // s22 = 0 (scalar pass counter)
    a.vop1(0x01, 61, LIT, Some(0x7FFF_0000)); // v61 = stale >= 0xFFFF bits (must become OutMeaning::Zero!)

    a.sop1(0x03, 20, EXEC_LO); // s_mov_b32 s20, exec_lo
    a.vopc(0xd5, C_ZERO, 21, None); // v_cmpx_ne_u32 exec_lo, 0, v21

    // --- Block 1 (`head`) ---
    let bb_head = a.pos();
    a.sop2(0x02, 22, 22, C_ONE); // s_add_i32 s22, s22, 1
    a.vop1(0x01, 61, 22, None); // v_mov_b32 v61, s22 (scalar pass counter copied to VGPR)
    a.sop1(0x03, 24, C_ZERO); // s_mov_b32 s24, 0
    a.sop1(0x0b, 25, C_ONE); // s_brev_b32 s25, 1
    a.sop1(0x03, 26, C_M1); // s_mov_b32 s26, -1
    a.w.extend([0xBE9B_03FF, 0x8900_03FF]); // s_mov_b32 s27, 0x890003ff

    // image_bvh64_intersect_ray v[13:16], [v1..v12], s[24:27]
    let first = 0x0000_0D01 | (24 >> 2) << 16;
    a.w.extend([0xF19C_9F07, first, 0x0504_0302, 0x0908_0706, 0x000C_0B0A]);

    // Instance mask `0xFD` & double-sided `cull = 0`
    a.global_load(0x0e, 30, 1, 48); // global_load_dwordx4 v[30:33], v[1:2], off offset:48
    a.vop2(0x1b, 30, LIT, 30, Some(0xFD00_0000)); // v_and_b32 v30, 0xFD000000, v30
    a.vop2(0x09, 31, C_ZERO, 14, None); // v_mul_i32_i24 v31, 0, v14

    // Leaf `rcp_den`, `cand_t`, `cand_bary_i`, `cand_bary_j`, `tmin == 0`, `cand_hk`
    a.vop1(0x2a, 17, vgpr(14), None); // v_rcp_f32 v17, v14
    a.vop2(0x08, 18, vgpr(13), 17, None); // v_mul_f32 v18, v13, v17 (cand_t)
    a.vop2(0x08, 19, vgpr(15), 17, None); // v_mul_f32 v19, v15, v17 (cand_bary_i)
    a.vop2(0x08, 29, vgpr(16), 17, None); // v_mul_f32 v29, v16, v17 (cand_bary_j)
    a.vopc(0x04, C_ZERO, 18, None); // v_cmp_gt_f32 vcc_lo, 0.0, v18 (tmin == 0.0 check!)
    a.vopc(0x01, C_ZERO, 17, None); // v_cmp_lt_f32 vcc_lo, 0.0, v17
    a.vop1(0x01, 32, LIT, Some(0xFE));
    a.vop3(0x101, 32, LIT, vgpr(32), VCC_LO, Some(0xFF)); // v_cndmask_b32 v32, 0xFF, v32(0xFE), vcc_lo
    a.vop2(0x1d, 32, C_ZERO, 32, None); // v_xor_b32 v32, 0, v32 (cand_hk)

    // Candidate non-opaque gate `C` (`v_and_or_b32` + `v_cmpx_ne_u32 exec_lo, 1, v33` + `s_cbranch_execz`):
    a.sop1(0x03, 21, EXEC_LO); // s_mov_b32 s21, exec_lo
    a.vop3(0x371, 33, vgpr(31), C_TWO, C_ZERO, None); // v_and_or_b32 v33, v31, 2, 0
    a.vopc(0xd5, C_ONE, 33, None); // v_cmpx_ne_u32 exec_lo, 1, v33
    let br_skip_cand = a.sopp(0x08, 0); // s_cbranch_execz bb_merge

    // --- Block 2 (`cand_entry` = `jb`, MultiBlock `[C..J)` candidate body) ---
    // Read `CandidateContribution` (`[inst + 52]`), `CandidateGeometry << 8` (`[blas + 48]`),
    // `CandidatePrimitive` (`[blas + 52]`)
    a.vop2(0x1c, 34, C_52, 23, None); // v_or_b32 v34, 52, v23
    a.vop1(0x01, 35, C_ZERO, None);
    a.global_load(0x0c, 35, 34, 0); // global_load_dword v35, v[34:35], off (CandidateContribution)

    a.vop2(0x1c, 36, C_60, 23, None); // v_or_b32 v36, 60, v23
    a.vop1(0x01, 37, C_ZERO, None);
    a.global_load(0x0c, 37, 36, 0); // global_load_dword v37, v[36:37], off (blas_base -> depends_on_blas_base)

    a.vop2(0x25, 38, vgpr(37), 22, None); // v_add_nc_u32 v38, v37, v22
    a.vop2(0x1c, 38, C_48, 38, None); // v_or_b32 v38, 48, v38
    a.vop1(0x01, 39, C_ZERO, None);
    a.global_load(0x0c, 39, 38, 0); // global_load_dword v39, v[38:39], off (CandidateGeometry << 8)

    a.vop2(0x25, 42, vgpr(37), 22, None); // v_add_nc_u32 v42, v37, v22
    a.vop2(0x1c, 42, C_52, 42, None); // v_or_b32 v42, 52, v42
    a.vop1(0x01, 43, C_ZERO, None);
    a.global_load(0x0c, 43, 42, 0); // global_load_dword v43, v[42:43], off (CandidatePrimitive)

    // Read in-body `[inst + 48]` (`CandidateInstanceID`, without `<< 6` shift -> regression guard
    // for Bugs 1A & 1B: `0` from `Geometry << 8` or `1` from `RootPtr` fails `2 <= v54` below!):
    a.vop2(0x1c, 54, C_48, 23, None); // v_or_b32 v54, 48, v23
    a.vop1(0x01, 55, C_ZERO, None);
    a.global_load(0x0c, 54, 54, 0); // global_load_dword v54, v[54:55], off (CandidateInstanceID)

    // Material lookup index = `contrib + (geom_shl8 >> 8) * 4 + prim`
    a.vop2(0x16, 39, C_EIGHT, 39, None); // v_lshrrev_b32 v39, 8, v39
    a.vop2(0x1a, 39, C_TWO, 39, None); // v_lshlrev_b32 v39, 2, v39
    a.vop2(0x25, 35, vgpr(35), 39, None); // v_add_nc_u32 v35, v35, v39
    a.vop2(0x25, 35, vgpr(35), 43, None); // v_add_nc_u32 v35, v35, v43
    a.vop2(0x1a, 35, C_TWO, 35, None); // v_lshlrev_b32 v35, 2, v35 (byte offset)
    a.mubuf_offen(0x0c, 40, 35, 12, 256); // buffer_load_dword v40, v35, s[12:15], 0 offen offset:256

    // If `CandidateInstanceID < 2` (i.e. misclassified as `Geometry = 0` or `RootPtr = 1`), poison `v40 = 0`:
    a.vopc(0xc4, C_TWO, 54, None); // v_cmp_gt_u32 vcc_lo, 2, v54
    a.vop3(0x101, 40, vgpr(40), C_ZERO, VCC_LO, None); // v_cndmask_b32 v40, v40, 0, vcc_lo

    // Rejected candidate (`v40 == 0`): update body-carried `v27 = min(v27, v18 /*cand_t*/)`
    a.vopc(0xc2, C_ZERO, 40, None); // v_cmp_eq_u32 vcc_lo, 0, v40
    a.vop2(0x0f, 41, vgpr(27), 18, None); // v_min_f32 v41, v27, v18
    a.vop2(0x01, 27, vgpr(27), 41, None); // v_cndmask_b32 v27, v27, v41, vcc_lo

    // Commit test (`j_start`): `v_cmp_eq_u32 vcc_lo, -1, v40`
    a.vopc(0xc2, C_M1, 40, None); // v_cmp_eq_u32 vcc_lo, -1, v40
    a.vop2(0x01, 3, vgpr(3), 18, None); // v_cndmask_b32 v3, v3, v18, vcc_lo

    // --- Block 3 (`bb_merge` = `latch_exit_pred`) ---
    let bb_merge = a.pos();
    a.patch_branch(br_skip_cand, bb_merge);
    a.sop1(0x03, EXEC_LO, 21); // s_mov_b32 exec_lo, s21
    a.vop1(0x01, 25, vgpr(19), None); // v25 = cand_bary_i
    a.vop1(0x01, 26, vgpr(29), None); // v26 = cand_bary_j
    a.vop1(0x01, 24, vgpr(32), None); // v24 = cand_hk
    a.vop1(0x01, 22, vgpr(1), None); // v22 = hit_tri_ptr
    a.vop1(0x01, 23, vgpr(1), None); // v23 = hit_inst_ptr
    a.vop3(0x101, 60, vgpr(60), C_M1, VCC_LO, None); // v_cndmask_b32 v60, v60, -1, vcc_lo (iter-cap overflow flag)
    a.vop2(0x25, 28, C_M1, 28, None); // v_add_nc_u32 v28, -1, v28
    a.vopc(0xd5, C_ZERO, 28, None); // v_cmpx_ne_u32 exec_lo, 0, v28
    let br_back = a.sopp(0x09, 0); // s_cbranch_execnz bb_head
    a.patch_branch(br_back, bb_head);

    // --- Block 4 (`exit`) ---
    a.sop1(0x03, EXEC_LO, 20); // s_mov_b32 exec_lo, s20
    // Abort hit (`v22 = 0`) if iteration-cap overflow flag `v60 != 0` OR scalar pass counter `0xFFFF <= v61`:
    a.vopc(0xc5, C_ZERO, 60, None); // v_cmp_ne_u32 vcc_lo, 0, v60
    a.vop3(0x101, 22, vgpr(22), C_ZERO, VCC_LO, None); // v_cndmask_b32 v22, v22, 0, vcc_lo
    a.vopc(0xc3, LIT, 61, Some(0xFFFF)); // v_cmp_le_u32 vcc_lo, 0xFFFF, v61
    a.vop3(0x101, 22, vgpr(22), C_ZERO, VCC_LO, None); // v_cndmask_b32 v22, v22, 0, vcc_lo

    // Outside-walk `MEMORY` loads (`Committed*`):
    // Note: Xbox node pointers shift `node_idx << 6` into 64-bit byte address; for `InstanceID` (`+48`)
    // we include a `v_lshlrev_b64` (`0x12f` in VOP3) or use `offset` after shift so `has_node_shift == true`!
    // In `classify_bvh_load`, `v_lshlrev_b64` with shift `6` distinguishes `InstanceId` (`+48`) from `RootPtr` (`+48`).
    a.vop1(0x01, 43, C_ZERO, None);
    a.vop3(0x2ff, 42, C_SIX, vgpr(23), C_ZERO, None); // v_lshlrev_b64 v[42:43], 6, v[23:24]
    a.vop2(0x1c, 44, C_48, 42, None); // [inst + 48] -> InstanceId
    a.vop1(0x01, 45, vgpr(43), None);
    a.global_load(0x0c, 44, 44, 0); // v44 = CommittedInstanceID

    a.vop2(0x1c, 46, C_52, 42, None); // [inst + 52] -> Contribution
    a.vop1(0x01, 47, vgpr(43), None);
    a.global_load(0x0c, 45, 46, 0); // v45 = CommittedContribution

    a.vop2(0x1c, 46, C_60, 42, None); // [inst + 60] -> Base
    a.vop1(0x01, 47, vgpr(43), None);
    a.global_load(0x0c, 46, 46, 0); // v46 = blas_base (0)

    a.vop2(0x1c, 48, LIT, 42, Some(112)); // [inst + 112] -> InstanceIndex
    a.vop1(0x01, 49, vgpr(43), None);
    a.global_load(0x0c, 47, 48, 0); // v47 = CommittedInstanceIndex

    a.vop2(0x25, 48, vgpr(46), 22, None); // blas_base + hit_tri_ptr
    a.vop2(0x1c, 48, C_48, 48, None); // [blas + 48] -> Geometry << 8
    a.vop1(0x01, 49, C_ZERO, None);
    a.global_load(0x0c, 50, 48, 0); // v50 = CommittedGeometry << 8

    a.vop2(0x25, 48, vgpr(46), 22, None);
    a.vop2(0x1c, 48, C_52, 48, None); // [blas + 52] -> Primitive
    a.vop1(0x01, 49, C_ZERO, None);
    a.global_load(0x0c, 51, 48, 0); // v51 = CommittedPrimitive

    // Write 12 dwords per thread at `tid * 64` into UAV `s[16:19]`
    a.vop2(0x1a, 52, C_SIX, 0, None); // v52 = tid * 64
    // Pack `[v22(hit), v3(t), v25(bi), v26(bj)]` -> v[56:59]
    a.vop1(0x01, 56, vgpr(22), None);
    a.vop1(0x01, 57, vgpr(3), None);
    a.vop1(0x01, 58, vgpr(25), None);
    a.vop1(0x01, 59, vgpr(26), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 0); // buffer_store_dwordx4 v[56:59], v52, s[16:19], 0 offen

    // Pack `[v24(hk), v44(inst_id), v45(contrib), v47(inst_idx)]` -> v[56:59]
    a.vop1(0x01, 56, vgpr(24), None);
    a.vop1(0x01, 57, vgpr(44), None);
    a.vop1(0x01, 58, vgpr(45), None);
    a.vop1(0x01, 59, vgpr(47), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 16); // offset:16

    // Pack `[v50(geom_shl8), v51(prim), v27(nearest_rejected_t), s6(root_ptr)]` -> v[56:59]
    a.vop1(0x01, 56, vgpr(50), None);
    a.vop1(0x01, 57, vgpr(51), None);
    a.vop1(0x01, 58, vgpr(27), None);
    a.vop1(0x01, 59, 6, None);
    a.mubuf_offen(0x1e, 56, 52, 16, 32); // offset:32

    a.sopp(0x01, 0); // s_endpgm

    let table = |kind, at| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 4,
        dwords: 4,
        user_data: 4,
        slot: 1,
    };
    let mut np = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 62,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 2,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![
            table(ResourceType::Srv, 0),
            table(ResourceType::Srv, 8),
            table(ResourceType::Uav, 16),
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [8, 1, 1],
        }),
        code: a.w.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };

    if dynamic {
        np.layout.push(RootParam { root: RootType::ResourceHeap, table_offset_dwords: 0,
            sgprs: 1, base_register: 0, user_data: 6, slot: 0 });
        np.used.remove(0);
        if let StageIo::Cs(ref mut cs) = np.io { cs.rsrc2 = 7 << 1; }
    }
    let p = ir::build(&np.code, np.wave64, np.vgprs).expect("synthetic ir::build");
    let st = structure::structure(&p).expect("synthetic structure");
    let res = resource::track(&p, &np.layout, np.stage, Some(&st)).expect("synthetic resource::track");
    let io_res = io::raise(&p, &np).expect("synthetic io::raise");
    let lowered = lower::lower(&lower::Parts {
        native: &np,
        p: &p,
        st: &st,
        io: &io_res,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("synthetic lower::lower");

    let mut hs = HostShader {
        stage: HwStage::Cs,
        dxil: lowered.dxil,
        user_data: lowered.user_data,
        samplers: lowered.samplers,
        static_samplers: Vec::new(),
        root_cbvs: lowered.root_cbvs,
        root_srvs: lowered.root_srvs,
        root_uavs: lowered.root_uavs,
        root_indexed_views: res.root_indexed_views,
    };

    assert!(!hs.root_srvs.contains(&SLOT_MEMORY));
    assert!(!hs.root_uavs.contains(&SLOT_FAULTS));
    assert_eq!(hs.root_srvs, if dynamic { vec![] } else { vec![SLOT_RTAS] });

    let mut val = validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll");
    val.validate(&mut hs.dxil)
        .expect("synthetic RayQuery DXIL validation failed");
    hs
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DxrInstanceDesc {
    transform: [[f32; 4]; 3],
    id_and_mask: u32,
    contrib_and_flags: u32,
    blas_va: u64,
}
const _: () = assert!(std::mem::size_of::<DxrInstanceDesc>() == 64);

unsafe fn make_buffer(
    dev: &ID3D12Device,
    heap_type: D3D12_HEAP_TYPE,
    size: u64,
    flags: D3D12_RESOURCE_FLAGS,
    initial_state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES {
        Type: heap_type,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    unsafe {
        dev.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, initial_state, None, &mut out)
            .expect("CreateCommittedResource");
    }
    out.unwrap()
}

unsafe fn upload_bytes(res: &ID3D12Resource, bytes: &[u8]) {
    let mut ptr = std::ptr::null_mut();
    unsafe {
        res.Map(0, None, Some(&mut ptr)).expect("Map");
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        res.Unmap(0, None);
    }
}

#[test]
fn offline_warp_synthetic_blas_tlas_and_r03_empty_tlas() {
    TEST_HOST_WAVE.set(Some(64));
    check_tlas(false);
}

#[test]
fn r9_warp_dynamic_heap_tlas() {
    check_tlas(true);
}

fn check_tlas(dynamic: bool) {
    set_view_heap_limit(1_024);

    let hs = build_synthetic_rdna2_gi_shader(dynamic);
    let host = Host::new(true).expect("WARP device");
    let dev5: ID3D12Device5 = host.device.cast().expect("WARP ID3D12Device5");

    unsafe {
        let mut opts5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        host.device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut opts5).cast(),
                size_of_val(&opts5) as u32,
            )
            .expect("OPTIONS5");
        assert!(
            opts5.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0,
            "WARP must support DXR Tier 1.1, got {:?}",
            opts5.RaytracingTier
        );

        let rs = host
            .root_signature_for(&[(&hs, D3D12_SHADER_VISIBILITY_ALL)])
            .expect("root sig");
        let pso_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(rs.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: hs.dxil.as_ptr().cast(),
                BytecodeLength: hs.dxil.len(),
            },
            ..Default::default()
        };
        let pso: ID3D12PipelineState = host
            .device
            .CreateComputePipelineState(&pso_desc)
            .expect("WARP RayQuery PSO");

        // Geometry buffers in UPLOAD heap (R32G32B32_FLOAT positions + R16_UINT indices, matching Option A sidecars!)
        // Quad covering [-4, 4] x [-4, 4] at local z = 0:
        // Tri 0: (-4,-4,0), (4,-4,0), (-4,4,0) -> normal (0, 0, +1) -> ray along +Z hits BACK face (0xFF),
        //                                          ray along -Z hits FRONT face (0xFE)!
        // Wait: in DXR left-handed / counter-clockwise front-face convention when looking along ray dir:
        // For ray dir = (0, 0, +1) from z = -1: v0=(-4,-4,0), v1=(-4,4,0), v2=(4,-4,0):
        // (v1-v0) x (v2-v0) = (0,8,0) x (8,0,0) = (0, 0, -64), dot(dir, N) < 0 -> FRONT FACE!
        let verts: [[f32; 3]; 4] = [
            [-4.0, -4.0, 0.0],
            [-4.0, 4.0, 0.0],
            [4.0, -4.0, 0.0],
            [4.0, 4.0, 0.0],
        ];
        // Tri 0: (0, 1, 2); Tri 1: (2, 1, 3) -> both face -Z (so +Z rays hit FRONT face 0xFE, -Z rays hit BACK face 0xFF!)
        let indices: [u16; 6] = [0, 1, 2, 2, 1, 3];

        let vb = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        upload_bytes(
            &vb,
            std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), size_of_val(&verts)),
        );
        let ib = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        upload_bytes(
            &ib,
            std::slice::from_raw_parts(indices.as_ptr().cast::<u8>(), size_of_val(&indices)),
        );

        let tri_geom = |opaque: bool| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: if opaque {
                D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE
            } else {
                D3D12_RAYTRACING_GEOMETRY_FLAG_NONE
            },
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: 6,
                    VertexCount: 4,
                    IndexBuffer: ib.GetGPUVirtualAddress(),
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: vb.GetGPUVirtualAddress(),
                        StrideInBytes: 12,
                    },
                },
            },
        };

        // BLAS A: 2 non-opaque geometries!
        // - Geom 0: local z = 0 (we'll also place a second quad at local z = +3.0 in `vb` for Geom 1!)
        let verts2: [[f32; 3]; 8] = [
            [-4.0, -4.0, 0.0],
            [-4.0, 4.0, 0.0],
            [4.0, -4.0, 0.0],
            [4.0, 4.0, 0.0],
            [-4.0, -4.0, 3.0],
            [-4.0, 4.0, 3.0],
            [4.0, -4.0, 3.0],
            [4.0, 4.0, 3.0],
        ];
        upload_bytes(
            &vb,
            std::slice::from_raw_parts(verts2.as_ptr().cast::<u8>(), size_of_val(&verts2)),
        );
        let mut geom_a1 = tri_geom(false);
        geom_a1.Anonymous.Triangles.VertexBuffer.StartAddress = vb.GetGPUVirtualAddress() + 48;
        let geoms_a = [tri_geom(false), geom_a1];

        // BLAS B: 1 opaque geometry at local z = 0
        let geoms_b = [tri_geom(true)];

        let scratch = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            4 << 20,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COMMON,
        );

        let build_blas = |geoms: &[D3D12_RAYTRACING_GEOMETRY_DESC]| -> (D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS, ID3D12Resource) {
            let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
                NumDescs: geoms.len() as u32,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: geoms.as_ptr(),
                },
            };
            let mut pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            dev5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut pre);
            let res = make_buffer(
                &host.device,
                D3D12_HEAP_TYPE_DEFAULT,
                pre.ResultDataMaxSizeInBytes.max(65536),
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            );
            (inputs, res)
        };

        let (blas_a_in, blas_a) = build_blas(&geoms_a);
        let (blas_b_in, blas_b) = build_blas(&geoms_b);

        // 3 Instances in TLAS:
        // Inst 0 (masked-out `mask = 0x02`, at world z = 1.0): skipped by shader's `instance_mask = 0xFD`!
        // Inst 1 (`mask = 0x80`, `InstanceID = 0x12345`, `Contribution = 8`, BLAS A at world z = 2.0):
        //   - Geom 0 is at world z = 2.0 (materials `8 + 0*4 + prim`: Tri 0 = glass `0`, Tri 1 = solid `0xFFFFFFFF`!)
        //   - Geom 1 is at world z = 5.0 (materials `8 + 1*4 + prim`: Tri 0 & Tri 1 = solid `0xFFFFFFFF`!)
        // Inst 2 (`mask = 0x40`, `InstanceID = 0x54321`, `Contribution = 24`, BLAS B opaque at world z = 8.0)
        let inst_descs = [
            DxrInstanceDesc {
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 1.0],
                ],
                id_and_mask: 0x00_9999 | (0x02 << 24),
                contrib_and_flags: 0,
                blas_va: blas_b.GetGPUVirtualAddress(),
            },
            DxrInstanceDesc {
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 2.0],
                ],
                id_and_mask: 0x01_2345 | (0x80 << 24),
                contrib_and_flags: 8,
                blas_va: blas_a.GetGPUVirtualAddress(),
            },
            DxrInstanceDesc {
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 8.0],
                ],
                id_and_mask: 0x05_4321 | (0x40 << 24),
                contrib_and_flags: 24,
                blas_va: blas_b.GetGPUVirtualAddress(),
            },
        ];
        let inst_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            512,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        upload_bytes(
            &inst_buf,
            std::slice::from_raw_parts(inst_descs.as_ptr().cast::<u8>(), size_of_val(&inst_descs)),
        );

        let tlas_inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 3,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: inst_buf.GetGPUVirtualAddress(),
            },
        };
        let mut tlas_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&tlas_inputs, &mut tlas_pre);
        let tlas = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            tlas_pre.ResultDataMaxSizeInBytes.max(65536),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );

        // `R-03` Empty Native TLAS (`NumDescs = 0`)
        let empty_tlas_inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 0,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: 0 },
        };
        let mut empty_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&empty_tlas_inputs, &mut empty_pre);
        let empty_tlas = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            empty_pre.ResultDataMaxSizeInBytes.max(65536),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );

        // Build input SRV (`8 * 32 = 256` bytes of rays + `64 * 4 = 256` bytes of material flags)
        let mut srv_words = vec![0u32; 128];
        let set_ray = |words: &mut [u32], tid: usize, tmax: f32, o: [f32; 3], d: [f32; 3], active: u32| {
            let base = tid * 8;
            words[base] = tmax.to_bits();
            words[base + 1] = o[0].to_bits();
            words[base + 2] = o[1].to_bits();
            words[base + 3] = o[2].to_bits();
            words[base + 4] = d[0].to_bits();
            words[base + 5] = d[1].to_bits();
            words[base + 6] = d[2].to_bits();
            words[base + 7] = active;
        };
        // Thread 0: hits Tri 0 of Inst 1 Geom 0 (`(-2, -1, 0) -> +Z`):
        //   - Inst 0 at z=1.0 skipped by mask `0xFD & 0x02 == 0`!
        //   - Inst 1 Geom 0 Tri 0 at z=2.0 is REJECTED glass (`mat[8 + 0 + 0] = 0`) -> `nearest_rejected_t = 2.0`!
        //   - Inst 1 Geom 1 Tri 0 at z=5.0 is COMMITTED solid (`mat[8 + 4 + 0] = 0xFFFFFFFF`) -> `t = 5.0`, front `0xFE`,
        //     `InstanceID = 0x12345`, `Contribution = 8`, `InstanceIndex = 1`, `Geometry << 8 = 0x100`, `Primitive = 0`!
        set_ray(&mut srv_words, 0, 100.0, [-2.0, -1.0, 0.0], [0.0, 0.0, 1.0], 1);
        // Thread 1: hits Tri 1 of Inst 1 Geom 0 (`(2, 1, 0) -> +Z`):
        //   - Inst 1 Geom 0 Tri 1 at z=2.0 is COMMITTED solid (`mat[8 + 0 + 1] = 0xFFFFFFFF`) -> `t = 2.0`, front `0xFE`,
        //     `Geometry << 8 = 0`, `Primitive = 1`, `nearest_rejected_t = 1000.0` (untouched)!
        set_ray(&mut srv_words, 1, 100.0, [2.0, 1.0, 0.0], [0.0, 0.0, 1.0], 1);
        // Thread 2: shoots BACKWARD from z=6.0 (`(2, 1, 6.0) -> -Z`):
        //   - Hits BACK face (`0xFF`) of Inst 1 Geom 1 Tri 1 at z=5.0 (`t = 1.0`, `Geometry << 8 = 0x100`, `Primitive = 1`)!
        set_ray(&mut srv_words, 2, 100.0, [2.0, 1.0, 6.0], [0.0, 0.0, -1.0], 1);
        // Thread 3: starts at z=6.0 (`(-2, -1, 6.0) -> +Z`):
        //   - Hits opaque Inst 2 (`BLAS B`) at z=8.0 (`t = 2.0`, front `0xFE`, `InstanceID = 0x54321`,
        //     `Contribution = 24`, `InstanceIndex = 2`, `Geometry << 8 = 0`, `Primitive = 0`)!
        set_ray(&mut srv_words, 3, 100.0, [-2.0, -1.0, 6.0], [0.0, 0.0, 1.0], 1);
        // Thread 4: misses outside quad (`(20, 20, 0) -> +Z`) -> `hit == 0`, `t == 100.0`!
        set_ray(&mut srv_words, 4, 100.0, [20.0, 20.0, 0.0], [0.0, 0.0, 1.0], 1);
        // Thread 5: `tmax = 1.5` too short to reach z=2.0 -> `hit == 0`, `t == 1.5`!
        set_ray(&mut srv_words, 5, 1.5, [2.0, 1.0, 0.0], [0.0, 0.0, 1.0], 1);
        // Thread 6: passes through glass at z=2.0 (`nearest_rejected_t = 2.0`), `tmax = 3.5` stops before z=5.0 -> `hit == 0`, `nearest_rejected_t == 2.0`!
        set_ray(&mut srv_words, 6, 3.5, [-2.0, -1.0, 0.0], [0.0, 0.0, 1.0], 1);
        // Thread 7: inactive lane (`active = 0`) -> `hit == 0`, `t == 77.0`!
        set_ray(&mut srv_words, 7, 77.0, [2.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0);

        // Material flags at dword offset `64` (`byte offset 256`):
        // `mat[8 + 0*4 + 0] = 0` (glass reject!)
        // `mat[8 + 0*4 + 1] = 0xFFFFFFFF` (solid commit!)
        // `mat[8 + 1*4 + 0] = 0xFFFFFFFF` (solid commit!)
        // `mat[8 + 1*4 + 1] = 0xFFFFFFFF` (solid commit!)
        srv_words[64 + 8] = 0;
        srv_words[64 + 9] = 0xFFFF_FFFF;
        srv_words[64 + 12] = 0xFFFF_FFFF;
        srv_words[64 + 13] = 0xFFFF_FFFF;

        let in_srv_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            512,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        upload_bytes(
            &in_srv_buf,
            std::slice::from_raw_parts(srv_words.as_ptr().cast::<u8>(), srv_words.len() * 4),
        );

        let out_uav_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            512,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COMMON,
        );
        let readback_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_READBACK,
            512,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );

        // Descriptor heap:
        // Index 0 is unused: TLAS is a root SRV at t224.
        // Index 1 (`dword 8`): `in_srv_buf` raw SRV (`ByteAddressBuffer`)
        // Index 2 (`dword 16`): `out_uav_buf` raw UAV (`RWByteAddressBuffer`)
        let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 16,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&heap_desc).expect("heap");
        let inc = host
            .device
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            as usize;
        let cpu0 = heap.GetCPUDescriptorHandleForHeapStart();

        let raw_srv_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: 0,
                    NumElements: 128,
                    StructureByteStride: 0,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                },
            },
        };
        host.device.CreateShaderResourceView(
            &in_srv_buf,
            Some(&raw_srv_desc),
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu0.ptr + inc,
            },
        );
        let raw_uav_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: 0,
                    NumElements: 128,
                    StructureByteStride: 0,
                    CounterOffsetInBytes: 0,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                },
            },
        };
        host.device.CreateUnorderedAccessView(
            &out_uav_buf,
            None,
            Some(&raw_uav_desc),
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu0.ptr + 2 * inc,
            },
        );

        let queue: ID3D12CommandQueue = host
            .device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .expect("queue");
        let alloc: ID3D12CommandAllocator = host
            .device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .expect("alloc");
        let cl: ID3D12GraphicsCommandList4 = host
            .device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
            .expect("cmdlist");
        let fence: ID3D12Fence = host
            .device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .expect("fence");
        let mut fence_val = 0u64;

        // 1. Build BLAS A, BLAS B, TLAS, and `R-03` Empty TLAS on WARP!
        let uav_barrier = || D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: blas_a.GetGPUVirtualAddress(),
                Inputs: blas_a_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            },
            None,
        );
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: blas_b.GetGPUVirtualAddress(),
                Inputs: blas_b_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (1 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: tlas.GetGPUVirtualAddress(),
                Inputs: tlas_inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (2 << 20),
            },
            None,
        );
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: empty_tlas.GetGPUVirtualAddress(),
                Inputs: empty_tlas_inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (3 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
        fence_val += 1;
        queue.Signal(&fence, fence_val).unwrap();
        while fence.GetCompletedValue() < fence_val {
            std::thread::yield_now();
        }

        // Helper to dispatch our translated `RayQuery` compute shader with any `tlas_va` and read back 8 * 16 dwords
        let mut run_with_tlas = |tlas_va: u64| -> Vec<[u32; 16]> {
            alloc.Reset().unwrap();
            cl.Reset(&alloc, &pso).unwrap();
            cl.SetDescriptorHeaps(&[Some(heap.clone())]);
            cl.SetComputeRootSignature(&rs);

            let mut ud = vec![0u32; hs.user_data_dwords().max(1) as usize];
            for u in &hs.user_data {
                if u.root == RootType::Table && u.slot == 1 {
                    // Heap base byte offset = 0 (table starts at heap index 0: index 0 = 0B, index 1 = 32B, index 2 = 64B)
                    ud[u.index as usize] = 0;
                }
            }
            if dynamic {
                let slot = 4 + (fence_val % 4) as usize;
                let index = hs.user_data.iter().find(|u| u.root == RootType::Constants).unwrap().index;
                ud[index as usize] = slot as u32;
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: tlas_va },
                    }, ..Default::default()
                };
                host.device.CreateShaderResourceView(None, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0.ptr + inc * slot });
            } else {
                cl.SetComputeRootShaderResourceView(1, tlas_va);
            }
            cl.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
            cl.Dispatch(1, 1, 1);

            let to_copy = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(out_uav_buf.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            };
            let back_uav = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(out_uav_buf.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    }),
                },
            };
            cl.ResourceBarrier(&[to_copy]);
            cl.CopyResource(&readback_buf, &out_uav_buf);
            cl.ResourceBarrier(&[back_uav]);
            cl.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
            fence_val += 1;
            queue.Signal(&fence, fence_val).unwrap();
            while fence.GetCompletedValue() < fence_val {
                std::thread::yield_now();
            }

            let mut ptr = std::ptr::null_mut();
            readback_buf.Map(0, None, Some(&mut ptr)).unwrap();
            let slice = std::slice::from_raw_parts(ptr.cast::<[u32; 16]>(), 8).to_vec();
            readback_buf.Unmap(0, None);
            slice
        };

        // 2. Run against populated multi-instance native TLAS and compare with CPU ground truth!
        let rows = run_with_tlas(tlas.GetGPUVirtualAddress());
        let approx = |got_bits: u32, want: f32, label: &str| {
            let got = f32::from_bits(got_bits);
            assert!(
                (got - want).abs() < 1e-4,
                "{label}: expected {want}, got {got} ({got_bits:#010x})"
            );
        };

        // Thread 0: skipped Inst 0 (mask), rejected glass at z=2.0 (`nearest_rejected_t=2.0`),
        // committed Inst 1 Geom 1 Tri 0 at z=5.0!
        assert_ne!(rows[0][0], 0, "T0 must hit");
        approx(rows[0][1], 5.0, "T0 committed_t");
        approx(rows[0][2], 0.375, "T0 bary_i ((-2,-1) in (-4,-4)..(-4,4)..(4,-4))");
        approx(rows[0][3], 0.25, "T0 bary_j");
        assert_eq!(rows[0][4], 0xFE, "T0 front face 0xFE");
        assert_eq!(rows[0][5], 0x12345, "T0 InstanceID");
        assert_eq!(rows[0][6], 8, "T0 Contribution");
        assert_eq!(rows[0][7], 1, "T0 InstanceIndex");
        assert_eq!(rows[0][8], 0x100, "T0 GeometryIndex << 8");
        assert_eq!(rows[0][9], 0, "T0 PrimitiveIndex");
        approx(rows[0][10], 2.0, "T0 body-carried nearest_rejected_t");
        assert_eq!(rows[0][11], 1, "T0 RootPtr");

        // Thread 1: committed Inst 1 Geom 0 Tri 1 at z=2.0, `nearest_rejected_t` untouched (1000.0)
        assert_ne!(rows[1][0], 0, "T1 must hit");
        approx(rows[1][1], 2.0, "T1 committed_t");
        assert_eq!(rows[1][4], 0xFE, "T1 front face 0xFE");
        assert_eq!(rows[1][5], 0x12345, "T1 InstanceID");
        assert_eq!(rows[1][6], 8, "T1 Contribution");
        assert_eq!(rows[1][7], 1, "T1 InstanceIndex");
        assert_eq!(rows[1][8], 0x0, "T1 GeometryIndex << 8");
        assert_eq!(rows[1][9], 1, "T1 PrimitiveIndex");
        approx(rows[1][10], 1000.0, "T1 untouched nearest_rejected_t");

        // Thread 2: backward ray hitting BACK face (`0xFF`) of Inst 1 Geom 1 Tri 1 at z=5.0 (`t = 1.0`)
        assert_ne!(rows[2][0], 0, "T2 must hit back face");
        approx(rows[2][1], 1.0, "T2 committed_t");
        assert_eq!(rows[2][4], 0xFF, "T2 back face 0xFF");
        assert_eq!(rows[2][8], 0x100, "T2 GeometryIndex << 8");
        assert_eq!(rows[2][9], 1, "T2 PrimitiveIndex");

        // Thread 3: hits opaque Inst 2 (`BLAS B`) at z=8.0 from z=6.0 (`t = 2.0`)
        assert_ne!(rows[3][0], 0, "T3 must hit opaque Inst 2");
        approx(rows[3][1], 2.0, "T3 committed_t");
        assert_eq!(rows[3][4], 0xFE, "T3 front face 0xFE");
        assert_eq!(rows[3][5], 0x54321, "T3 InstanceID");
        assert_eq!(rows[3][6], 24, "T3 Contribution");
        assert_eq!(rows[3][7], 2, "T3 InstanceIndex");
        assert_eq!(rows[3][8], 0, "T3 GeometryIndex << 8");
        assert_eq!(rows[3][9], 0, "T3 PrimitiveIndex");

        // Thread 4: off-quad miss -> `hit == 0`, `t == 100.0`
        assert_eq!(rows[4][0], 0, "T4 must miss");
        approx(rows[4][1], 100.0, "T4 preserved tmax");

        // Thread 5: `tmax = 1.5` short miss -> `hit == 0`, `t == 1.5`
        assert_eq!(rows[5][0], 0, "T5 must miss");
        approx(rows[5][1], 1.5, "T5 preserved tmax");

        // Thread 6: rejected glass at z=2.0 (`nearest_rejected_t = 2.0`), `tmax = 3.5` miss!
        assert_eq!(rows[6][0], 0, "T6 must miss solid");
        approx(rows[6][1], 3.5, "T6 preserved tmax");
        approx(rows[6][10], 2.0, "T6 recorded glass nearest_rejected_t despite miss");

        // Thread 7: inactive lane -> `hit == 0`, `t == 77.0`
        assert_eq!(rows[7][0], 0, "T7 inactive must not hit");
        approx(rows[7][1], 77.0, "T7 preserved init tmax");

        // 3. `R-03` Verification: bind `empty_tlas` (`NumDescs = 0`) and re-run!
        let empty_rows = run_with_tlas(empty_tlas.GetGPUVirtualAddress());
        for (tid, r) in empty_rows.iter().enumerate() {
            assert_eq!(r[0], 0, "R-03 empty TLAS T{tid} must miss cleanly");
            assert_eq!(r[11], 1, "R-03 empty TLAS T{tid} RootPtr");
        }

        // 4. Native `Transform3x4` (`UPLOAD` 16B-aligned GPU VA) + scrubbed inactive `AccelerationStructure = 0`
        //    TLAS instance verification on WARP:
        //    Transpose a RAGE column-major `Mat34V` (`c0=(1,0,0,0), c1=(0,1,0,0), c2=(0,0,1,0), c3=(30,40,4,1)`)
        //    using `0x055ace30` / `gta6_native_bvh_write_transform3x4`'s exact `[0,4,8,12, 1,5,9,13, 2,6,10,14]` layout.
        let rage_mat34: [f32; 16] = [
            1.0, 0.0, 0.0, 0.0, // col 0
            0.0, 1.0, 0.0, 0.0, // col 1
            0.0, 0.0, 1.0, 0.0, // col 2
            30.0, 40.0, 4.0, 1.0, // col 3 (translation +30, +40, +4)
        ];
        let xform_3x4: [f32; 12] = [
            rage_mat34[0], rage_mat34[4], rage_mat34[8], rage_mat34[12],
            rage_mat34[1], rage_mat34[5], rage_mat34[9], rage_mat34[13],
            rage_mat34[2], rage_mat34[6], rage_mat34[10], rage_mat34[14],
        ];
        let xf_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        let xf_gpu_va = xf_buf.GetGPUVirtualAddress() + 64; // sub-allocated 16B-aligned offset
        assert_eq!(xf_gpu_va % 16, 0, "Transform3x4 GPU VA must be 16B-aligned");
        let mut xf_staged = [0u8; 128];
        xf_staged[64..64 + 48].copy_from_slice(std::slice::from_raw_parts(
            xform_3x4.as_ptr().cast::<u8>(),
            48,
        ));
        upload_bytes(&xf_buf, &xf_staged);

        let mut geom_xf = tri_geom(true);
        geom_xf.Anonymous.Triangles.Transform3x4 = xf_gpu_va;
        let geoms_xf = [geom_xf];
        let (blas_xf_in, blas_xf) = build_blas(&geoms_xf);

        // Permanent 0-geometry Empty Native BLAS (`NumDescs = 0`) for scrubbed/missing BLAS instances:
        let empty_blas_inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 0,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: std::ptr::null(),
            },
        };
        let mut empty_blas_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&empty_blas_inputs, &mut empty_blas_pre);
        let empty_blas = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            empty_blas_pre.ResultDataMaxSizeInBytes.max(65536),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );

        let xf_inst_descs = [
            // Slot 0: scrubbed/missing BLAS instance (`AccelerationStructure = empty_blas_va`, `InstanceMask = 0`)
            // Placed at index 0 to also prove `InstanceIndex = 1` of the valid instance at slot 1 is preserved!
            DxrInstanceDesc {
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                id_and_mask: 0,
                contrib_and_flags: 0,
                blas_va: empty_blas.GetGPUVirtualAddress(),
            },
            DxrInstanceDesc {
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                id_and_mask: 0x07_7777 | (0x80 << 24),
                contrib_and_flags: 28,
                blas_va: blas_xf.GetGPUVirtualAddress(),
            },
        ];
        let xf_inst_buf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        upload_bytes(
            &xf_inst_buf,
            std::slice::from_raw_parts(
                xf_inst_descs.as_ptr().cast::<u8>(),
                size_of_val(&xf_inst_descs),
            ),
        );
        let tlas_xf_inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 2,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: xf_inst_buf.GetGPUVirtualAddress(),
            },
        };
        let mut tlas_xf_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&tlas_xf_inputs, &mut tlas_xf_pre);
        let tlas_xf = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            tlas_xf_pre.ResultDataMaxSizeInBytes.max(65536),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );

        let fence_xf: ID3D12Fence = host
            .device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .expect("fence_xf");
        alloc.Reset().unwrap();
        cl.Reset(&alloc, None).unwrap();
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: empty_blas.GetGPUVirtualAddress(),
                Inputs: empty_blas_inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            },
            None,
        );
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: blas_xf.GetGPUVirtualAddress(),
                Inputs: blas_xf_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (1 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: tlas_xf.GetGPUVirtualAddress(),
                Inputs: tlas_xf_inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (2 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
        queue.Signal(&fence_xf, 1).unwrap();
        while fence_xf.GetCompletedValue() < 1 {
            std::thread::yield_now();
        }

        // Update rays in `in_srv_buf`: T0 shoots at untransformed `(0, 0, 0)` (must MISS),
        // T1 shoots at Transform3x4-shifted `(31, 41, 0)` (must HIT at `t = 4.0`, `InstanceID = 0x77777`, `InstanceIndex = 1`)!
        set_ray(&mut srv_words, 0, 100.0, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 1);
        set_ray(&mut srv_words, 1, 100.0, [31.0, 41.0, 0.0], [0.0, 0.0, 1.0], 1);
        upload_bytes(
            &in_srv_buf,
            std::slice::from_raw_parts(srv_words.as_ptr().cast::<u8>(), srv_words.len() * 4),
        );

        let xf_rows = run_with_tlas(tlas_xf.GetGPUVirtualAddress());
        assert_eq!(
            xf_rows[0][0], 0,
            "Transform3x4 BLAS must NOT remain at untransformed (0,0)"
        );
        assert_ne!(
            xf_rows[1][0], 0,
            "Transform3x4 BLAS must hit at shifted (31, 41, z=4)"
        );
        approx(xf_rows[1][1], 4.0, "Transform3x4 shifted hit t");
        assert_eq!(xf_rows[1][4], 0xFE, "Transform3x4 front face 0xFE");
        assert_eq!(xf_rows[1][5], 0x77777, "Transform3x4 InstanceID");
        assert_eq!(xf_rows[1][6], 28, "Transform3x4 Contribution");
        assert_eq!(
            xf_rows[1][7], 1,
            "Transform3x4 InstanceIndex=1 preserved across slot 0 empty_blas"
        );

        // -----------------------------------------------------------------
        // 7. Compacted `ALLOW_UPDATE | ALLOW_COMPACTION` BLAS + in-place `PERFORM_UPDATE`:
        //    Build BLAS with `ALLOW_UPDATE | ALLOW_COMPACTION`, query `COMPACTED_SIZE`,
        //    allocate exact compacted buffer (`<= ResultDataMaxSizeInBytes`), compact via
        //    `CopyRaytracingAccelerationStructure(COMPACT)`, then mutate VB z from `4.0 -> 6.5`
        //    and run in-place `PERFORM_UPDATE` (`Source == Dest == blas_compacted`) + trace!
        // -----------------------------------------------------------------
        let dyn_vb = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_UPLOAD,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        let verts_z4: [[f32; 3]; 3] = [[-1.0, -1.0, 4.0], [3.0, -1.0, 4.0], [-1.0, 3.0, 4.0]];
        upload_bytes(
            &dyn_vb,
            std::slice::from_raw_parts(verts_z4.as_ptr().cast::<u8>(), size_of_val(&verts_z4)),
        );
        let dyn_geom = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: 3,
                    VertexCount: 3,
                    IndexBuffer: ib.GetGPUVirtualAddress(),
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: dyn_vb.GetGPUVirtualAddress(),
                        StrideInBytes: 12,
                    },
                },
            },
        };
        let mut dyn_in = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE
                | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: &dyn_geom,
            },
        };
        let mut dyn_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&dyn_in, &mut dyn_pre);
        let dyn_uncompacted = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            (dyn_pre.ResultDataMaxSizeInBytes.max(256) + 255) & !255,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );
        let postbuild_uav = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            256,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let postbuild_rb = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_READBACK,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let pb_desc = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
            DestBuffer: postbuild_uav.GetGPUVirtualAddress(),
            InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
        };
        alloc.Reset().unwrap();
        cl.Reset(&alloc, None).unwrap();
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: dyn_uncompacted.GetGPUVirtualAddress(),
                Inputs: dyn_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            },
            Some(&[pb_desc]),
        );
        cl.ResourceBarrier(&[
            uav_barrier(),
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(postbuild_uav.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            },
        ]);
        cl.CopyBufferRegion(&postbuild_rb, 0, &postbuild_uav, 0, 8);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
        queue.Signal(&fence_xf, 2).unwrap();
        while fence_xf.GetCompletedValue() < 2 {
            std::thread::yield_now();
        }
        let mut pb_ptr = std::ptr::null_mut();
        postbuild_rb.Map(0, None, Some(&mut pb_ptr)).unwrap();
        let compacted_bytes = (*(pb_ptr as *const u64)).max(256);
        postbuild_rb.Unmap(0, None);
        let compacted_aligned = (compacted_bytes + 255) & !255;

        let dyn_compacted = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            compacted_aligned,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );
        alloc.Reset().unwrap();
        cl.Reset(&alloc, None).unwrap();
        cl.CopyRaytracingAccelerationStructure(
            dyn_compacted.GetGPUVirtualAddress(),
            dyn_uncompacted.GetGPUVirtualAddress(),
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
        queue.Signal(&fence_xf, 3).unwrap();
        while fence_xf.GetCompletedValue() < 3 {
            std::thread::yield_now();
        }

        // Animate VB `z: 4.0 -> 6.5`, perform in-place `PERFORM_UPDATE` on `dyn_compacted`,
        // rebuild TLAS pointing at `dyn_compacted`, and verify hit `t == 6.5`!
        let verts_z65: [[f32; 3]; 3] = [[-1.0, -1.0, 6.5], [3.0, -1.0, 6.5], [-1.0, 3.0, 6.5]];
        upload_bytes(
            &dyn_vb,
            std::slice::from_raw_parts(verts_z65.as_ptr().cast::<u8>(), size_of_val(&verts_z65)),
        );
        dyn_in.Flags |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE;

        let compact_inst_descs = [DxrInstanceDesc {
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            id_and_mask: 0x09_9999 | (0x80 << 24),
            contrib_and_flags: 40,
            blas_va: dyn_compacted.GetGPUVirtualAddress(),
        }];
        upload_bytes(
            &xf_inst_buf,
            std::slice::from_raw_parts(
                compact_inst_descs.as_ptr().cast::<u8>(),
                size_of_val(&compact_inst_descs),
            ),
        );
        let tlas_compact_inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: xf_inst_buf.GetGPUVirtualAddress(),
            },
        };
        alloc.Reset().unwrap();
        cl.Reset(&alloc, None).unwrap();
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: dyn_compacted.GetGPUVirtualAddress(),
                Inputs: dyn_in,
                SourceAccelerationStructureData: dyn_compacted.GetGPUVirtualAddress(),
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: tlas_xf.GetGPUVirtualAddress(),
                Inputs: tlas_compact_inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (1 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.clone().into())]);
        queue.Signal(&fence_xf, 4).unwrap();
        while fence_xf.GetCompletedValue() < 4 {
            std::thread::yield_now();
        }

        set_ray(&mut srv_words, 0, 100.0, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 1);
        upload_bytes(
            &in_srv_buf,
            std::slice::from_raw_parts(srv_words.as_ptr().cast::<u8>(), srv_words.len() * 4),
        );
        let compact_rows = run_with_tlas(tlas_xf.GetGPUVirtualAddress());
        assert_ne!(compact_rows[0][0], 0, "compacted PERFORM_UPDATE BLAS must hit");
        approx(compact_rows[0][1], 6.5, "compacted PERFORM_UPDATE animated z=6.5 hit t");
        assert_eq!(compact_rows[0][5], 0x99999, "compacted PERFORM_UPDATE InstanceID");
        println!(
            "  OK offline WARP BLAS/TLAS + candidate body + R-03 empty TLAS + Transform3x4 + empty_blas + compacted PERFORM_UPDATE (compacted={}B vs uncompacted={}B) verified!",
            compacted_bytes,
            dyn_pre.ResultDataMaxSizeInBytes
        );
    }
}

#[test]
fn verify_all_64_rt_shaders_lift_and_validate() {
    let Some(shaders_rpf_path) = resolve_shaders_rpf_path() else {
        eprintln!(
            "skipping verify_all_64_rt_shaders_lift_and_validate: set GTA6_SHADERS_RPF or place build/shaders.rpf"
        );
        return;
    };
    let mut f = File::open(&shaders_rpf_path).expect("open shaders.rpf");
    let mut sgd0 = vec![0u8; 0x1027_df13];
    f.seek(SeekFrom::Start(0x9000)).unwrap();
    f.read_exact(&mut sgd0).unwrap();
    let mut sgd2 = vec![0u8; 0x2f_1a2b];
    f.seek(SeekFrom::Start(0x1028_7000)).unwrap();
    f.read_exact(&mut sgd2).unwrap();

    let mut all: FxHashMap<[u8; 16], (String, Vec<u8>)> = FxHashMap::default();
    for data in [&sgd0, &sgd2] {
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
                let mut name = String::new();
                if at >= 200 {
                    let pre = &data[at - 200..at - 4];
                    if let Some(pos) = pre.iter().rposition(|&c| c == 0) {
                        let start = pre[..pos]
                            .iter()
                            .rposition(|&c| c == 0 || c < 0x20)
                            .map_or(0, |p| p + 1);
                        name = String::from_utf8_lossy(&pre[start..pos]).into_owned();
                    }
                }
                all.entry(key).or_insert((name, dxbc));
            }
        }
    }

    TEST_HOST_WAVE.set(Some(64));
    set_view_heap_limit(997_920);
    let mut val = validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("Windows SDK dxil.dll must be present");
    let mut total_bvh = 0usize;
    let mut lifted = 0usize;
    let mut vbuf_pos_count = 0usize;
    let mut failures = Vec::new();

    for (&key, (name, dxbc)) in &all {
        let Ok(c) = crate::dxbc::Container::parse(dxbc) else { continue };
        let Some(dxil_part) = c.part(crate::dxbc::FourCC::DXIL) else { continue };
        let Ok(nps) = crate::native_programs(dxil_part.data) else { continue };
        let mut has_bvh = false;
        for np in &nps {
            if np.stage != HwStage::Cs {
                continue;
            }
            if let Ok(p) = crate::spill::build(np) {
                if p.blocks
                    .iter()
                    .any(|b| b.insts.iter().any(|i| i.name().starts_with("image_bvh")))
                {
                    has_bvh = true;
                }
            }
        }
        if !has_bvh {
            continue;
        }
        total_bvh += 1;
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        match translate(dxbc) {
            Ok(mut hs) => {
                if hs.root_srvs.iter().any(|s| (SLOT_RTAS..SLOT_RTAS + 16).contains(s)) {
                    assert!(
                        !hs.root_srvs.contains(&SLOT_MEMORY)
                            && !hs.root_uavs.contains(&SLOT_FAULTS),
                        "{hex} ({name}) still bound t254/u253!"
                    );
                    if let Err(ve) = val.validate(&mut hs.dxil) {
                        failures.push(format!("{hex} ({name}): DXIL validate failed: {ve}"));
                    } else {
                        lifted += 1;
                        if hs.root_srvs.contains(&super::SLOT_RTAS_POS_POOL) {
                            vbuf_pos_count += 1;
                        }
                    }
                } else {
                    failures.push(format!("{hex} ({name}): translated without SLOT_RTAS"));
                }
            }
            Err(e) => {
                failures.push(format!("{hex} ({name}): translate failed: {e:?}"));
            }
        }
    }

    println!(
        "BVH shader summary: total={total_bvh}, lifted_and_validated={lifted}, vbuffer_r04={vbuf_pos_count}"
    );
    if !failures.is_empty() {
        for f in &failures {
            println!("  FAILURE: {f}");
        }
    }
    assert_eq!(total_bvh, 64);
    assert!(failures.is_empty(), "RT shader failures: {}", failures.len());
    assert_eq!(lifted, 64);
    assert_eq!(vbuf_pos_count, 6);
}

#[test]
fn offline_warp_r04_vbuffer_pos_o2w_and_dynamic_mask_tmin() {
    const C_ZERO: u32 = 128;
    const C_ONE: u32 = 129;
    const C_FIVE: u32 = 133;
    const C_SIX: u32 = 134;
    const C_16: u32 = 144;
    const C_24: u32 = 152;
    const C_32: u32 = 160;
    const C_60: u32 = 188;
    const C_M1: u32 = 193;
    const LIT: u32 = 255;
    const EXEC_LO: u32 = 126;
    const fn vgpr(r: u32) -> u32 {
        256 + r
    }

    TEST_HOST_WAVE.set(Some(64));
    set_view_heap_limit(1_024);

    let mut a = Gfx10Asm::new();
    // Root layout:
    // s[0:3] = RootConstants(slot=2, 4 dwords): s0 = dynamic 8-bit instance mask (`0x42`)
    // s4     = Table(slot=1): dword 0 = TLAS, dword 8 = Ray SRV, dword 16 = Out UAV
    a.sop1(0x03, 5, C_ZERO); // s5 = 0
    a.smem(0x02, 8, 4, 0x00); // s[8:11] = TLAS
    a.smem(0x02, 12, 4, 0x20); // s[12:15] = Ray SRV (heap idx 1)
    a.smem(0x02, 16, 4, 0x40); // s[16:19] = Out UAV (heap idx 2)
    a.sop2(0x1e, 23, 0, C_24); // s_lshl_b32 s23, s0, 24 (dynamic mask << 24!)

    // Per-lane ray at `tid * 32`: `[tmax, ox, oy, oz, dx, dy, dz, tmin]` -> v[3..10], v34 = tmin!
    a.vop2(0x1a, 20, C_FIVE, 0, None); // v20 = tid * 32
    a.mubuf_offen(0x0e, 3, 20, 12, 0); // v[3:6] = [tmax, ox, oy, oz]
    a.mubuf_offen(0x0e, 7, 20, 12, 16); // v[7:10] = [dx, dy, dz, tmin]
    a.vop1(0x01, 34, vgpr(10), None); // v34 = per-lane dynamic tmin!

    a.vop1(0x01, 1, 8, None);
    a.vop1(0x01, 2, 9, None);
    a.vop1(0x2a, 10, vgpr(7), None);
    a.vop1(0x2a, 11, vgpr(8), None);
    a.vop1(0x2a, 12, vgpr(9), None);

    a.vop1(0x01, 22, C_ZERO, None); // hit_tri_ptr
    a.vop1(0x01, 23, C_ZERO, None); // hit_inst_ptr
    a.vop1(0x01, 28, C_ONE, None); // loop counter
    a.sop1(0x03, 20, EXEC_LO); // save entry EXEC_LO in s20!

    let bb_head = a.pos();
    a.sop1(0x03, 24, C_ZERO);
    a.sop1(0x0b, 25, C_ONE);
    a.sop1(0x03, 26, C_M1);
    a.w.extend([0xBE9B_03FF, 0x8900_03FF]);
    let first = 0x0000_0D01 | (24 >> 2) << 16;
    a.w.extend([0xF19C_9F07, first, 0x0504_0302, 0x0908_0706, 0x000C_0B0A]);

    // Dynamic SGPR instance mask (`v_and_b32 v30, s23, v30`) & `cull = 0` & dynamic `tmin` (`v34 <= cand_t`)
    a.global_load(0x0e, 30, 1, 48);
    a.vop2(0x1b, 30, 23, 30, None); // v_and_b32 v30, s23, v30
    a.vop2(0x09, 31, C_ZERO, 14, None); // cull = 0
    a.vop1(0x2a, 17, vgpr(14), None); // rcp_den
    a.vop2(0x08, 18, vgpr(13), 17, None); // cand_t
    a.vopc(0x03, vgpr(34), 18, None); // v_cmp_le_f32 vcc_lo, v34 (dynamic tmin!), v18

    a.vop1(0x01, 3, vgpr(18), None); // committed t = cand_t
    a.vop1(0x01, 22, vgpr(1), None); // hit_tri_ptr
    a.vop1(0x01, 23, vgpr(1), None); // hit_inst_ptr
    a.vop2(0x25, 28, C_M1, 28, None);
    a.vopc(0xd5, C_ZERO, 28, None);
    let br_back = a.sopp(0x09, 0);
    a.patch_branch(br_back, bb_head);

    // Restore `EXEC_LO` at walk exit!
    a.sop1(0x03, EXEC_LO, 20);

    // Post-walk outside `MEMORY` loads:
    // 1. Instance address `v[42:43] = hit_inst_ptr << 6`
    a.vop1(0x01, 24, C_ZERO, None);
    a.vop3(0x2ff, 42, C_SIX, vgpr(23), C_ZERO, None); // v_lshlrev_b64 v[42:43], 6, v[23:24]

    // `[inst + 60]` -> `blas_base` (`v46`)
    a.vop2(0x1c, 44, C_60, 42, None);
    a.vop1(0x01, 45, vgpr(43), None);
    a.global_load(0x0c, 46, 44, 0);

    // `[inst + 0]`, `[inst + 16]`, `[inst + 32]` -> `ObjToWorldRow(0, 1, 2)` (`v[35:37]`, `v[38:40]`, `v[53:55]`)
    a.global_load(0x0f, 35, 42, 0);
    a.vop2(0x1c, 44, C_16, 42, None);
    a.vop1(0x01, 45, vgpr(43), None);
    a.global_load(0x0f, 38, 44, 0);
    a.vop2(0x1c, 44, C_32, 42, None);
    a.vop1(0x01, 45, vgpr(43), None);
    a.global_load(0x0f, 53, 44, 0);

    // `[blas_header + 60]` (depends_on_blas_base, NO node shift!) -> `v47` (`0x007F_7F7F`)
    a.vop2(0x1c, 44, C_60, 46, None);
    a.vop1(0x01, 45, C_ZERO, None);
    a.global_load(0x0c, 47, 44, 0);

    // Leaf address `v[48:49] = blas_base + (hit_tri_ptr << 6)` (`depends_on_blas_base && has_node_shift`!)
    a.vop1(0x01, 24, vgpr(22), None);
    a.vop1(0x01, 25, C_ZERO, None);
    a.vop3(0x2ff, 48, C_SIX, vgpr(24), C_ZERO, None);
    a.vop2(0x25, 48, vgpr(46), 48, None);
    a.vop1(0x01, 49, C_ZERO, None);

    // `[tri_leaf + 60]` -> `v50` (`0x0909_0909`)
    a.vop2(0x1c, 44, C_60, 48, None);
    a.vop1(0x01, 45, C_ZERO, None);
    a.global_load(0x0c, 50, 44, 0);

    // `[tri_leaf + 12]`, `[tri_leaf + 0]`, `[tri_leaf + 24]` -> `v1` (`v[25:27]`), `v0` (`v[29:31]`), `v2` (`v[32:34]`)
    a.vop2(0x25, 44, LIT, 48, Some(12));
    a.vop1(0x01, 45, C_ZERO, None);
    a.global_load(0x0f, 25, 44, 0); // v[25:27] = v1

    a.global_load(0x0f, 29, 48, 0); // v[29:31] = v0

    a.vop2(0x25, 44, C_24, 48, None);
    a.vop1(0x01, 45, C_ZERO, None);
    a.global_load(0x0f, 32, 44, 0); // v[32:34] = v2

    // Store 20 dwords per thread (`tid * 128`) into Out UAV `s[16:19]`:
    a.vop2(0x1a, 52, LIT, 0, Some(7)); // v52 = tid * 128
    // [0..4]: [hit_tri_ptr(v22), comm_t(v3), blas_hdr60(v47), tri_order(v50)]
    a.vop1(0x01, 56, vgpr(22), None);
    a.vop1(0x01, 57, vgpr(3), None);
    a.vop1(0x01, 58, vgpr(47), None);
    a.vop1(0x01, 59, vgpr(50), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 0);

    // [4..8]: [v0.x, v0.y, v0.z, v1.x]
    a.vop1(0x01, 56, vgpr(29), None);
    a.vop1(0x01, 57, vgpr(30), None);
    a.vop1(0x01, 58, vgpr(31), None);
    a.vop1(0x01, 59, vgpr(25), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 16);

    // [8..12]: [v1.y, v1.z, v2.x, v2.y]
    a.vop1(0x01, 56, vgpr(26), None);
    a.vop1(0x01, 57, vgpr(27), None);
    a.vop1(0x01, 58, vgpr(32), None);
    a.vop1(0x01, 59, vgpr(33), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 32);

    // [12..16]: [v2.z, o2w_r0.x, o2w_r1.y, o2w_r2.z]
    a.vop1(0x01, 56, vgpr(34), None);
    a.vop1(0x01, 57, vgpr(35), None);
    a.vop1(0x01, 58, vgpr(39), None);
    a.vop1(0x01, 59, vgpr(55), None);
    a.mubuf_offen(0x1e, 56, 52, 16, 48);

    let _ = EXEC_LO;
    a.sopp(0x01, 0);

    let table = |kind, at| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 4,
        dwords: 4,
        user_data: 4,
        slot: 1,
    };
    let np = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 62,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 2,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![
            table(ResourceType::Srv, 0),
            table(ResourceType::Srv, 8),
            table(ResourceType::Uav, 16),
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [4, 1, 1],
        }),
        code: a.w.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };

    let p = ir::build(&np.code, np.wave64, np.vgprs).expect("r04 ir::build");
    let st = structure::structure(&p).expect("r04 structure");
    let res = resource::track(&p, &np.layout, np.stage, Some(&st)).expect("r04 track");
    let io_res = io::raise(&p, &np).expect("r04 raise");
    let lowered = lower::lower(&lower::Parts {
        native: &np,
        p: &p,
        st: &st,
        io: &io_res,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("r04 lower");

    let mut hs = HostShader {
        stage: HwStage::Cs,
        dxil: lowered.dxil,
        user_data: lowered.user_data,
        samplers: lowered.samplers,
        static_samplers: Vec::new(),
        root_cbvs: lowered.root_cbvs,
        root_srvs: lowered.root_srvs,
        root_uavs: lowered.root_uavs,
        root_indexed_views: res.root_indexed_views,
    };

    assert!(!hs.root_srvs.contains(&SLOT_MEMORY));
    assert!(!hs.root_uavs.contains(&SLOT_FAULTS));
    let mut sorted_srvs = hs.root_srvs.clone();
    sorted_srvs.sort_unstable();
    assert_eq!(
        sorted_srvs,
        vec![super::SLOT_RTAS_INST_META, SLOT_RTAS, super::SLOT_RTAS_POS_POOL]
    );

    let mut val = validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll");
    val.validate(&mut hs.dxil).expect("r04 DXIL validation");

    let host = Host::new(true).expect("WARP device");
    let dev5: ID3D12Device5 = host.device.cast().expect("WARP Device5");
    unsafe {
        let rs = host
            .root_signature_for(&[(&hs, D3D12_SHADER_VISIBILITY_ALL)])
            .expect("r04 root sig");
        let pso: ID3D12PipelineState = host
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::ManuallyDrop::new(Some(rs.clone())),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: hs.dxil.as_ptr().cast(),
                    BytecodeLength: hs.dxil.len(),
                },
                ..Default::default()
            })
            .expect("WARP r04 PSO");

        // Raw VB (`R32G32B32_FLOAT`), IB (`R16_UINT`), and geometry `Transform3x4`:
        // Local vertices: v0=(-2,-2,0), v1=(-2,4,0), v2=(4,-2,0)
        // Geometry Transform3x4: x' = 2*x + 0.5, y' = 3*y - 1.0, z' = 1*z + 2.0
        // => BLAS-space vertices:
        //    v0' = (-3.5, -7.0, 2.0)
        //    v1' = (-3.5, 11.0, 2.0)
        //    v2' = ( 8.5, -7.0, 2.0)
        let verts: [[f32; 3]; 3] = [[-2.0, -2.0, 0.0], [-2.0, 4.0, 0.0], [4.0, -2.0, 0.0]];
        let indices: [u16; 3] = [0, 1, 2];
        let xform: [[f32; 4]; 3] = [
            [2.0, 0.0, 0.0, 0.5],
            [0.0, 3.0, 0.0, -1.0],
            [0.0, 0.0, 1.0, 2.0],
        ];
        let vb = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let ib = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let xf = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        upload_bytes(&vb, std::slice::from_raw_parts(verts.as_ptr().cast(), size_of_val(&verts)));
        upload_bytes(&ib, std::slice::from_raw_parts(indices.as_ptr().cast(), size_of_val(&indices)));
        upload_bytes(&xf, std::slice::from_raw_parts(xform.as_ptr().cast(), size_of_val(&xform)));

        let gdesc = [D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: xf.GetGPUVirtualAddress(),
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: 3,
                    VertexCount: 3,
                    IndexBuffer: ib.GetGPUVirtualAddress(),
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: vb.GetGPUVirtualAddress(),
                        StrideInBytes: 12,
                    },
                },
            },
        }];
        let blas_in = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: gdesc.as_ptr(),
            },
        };
        let mut blas_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&blas_in, &mut blas_pre);
        let blas = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            blas_pre.ResultDataMaxSizeInBytes.max(256),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );

        // 3 TLAS instances:
        // - Inst 0 (`mask = 0x02`, BLAS z'=2.0 + inst tz = -1.0 -> world z = 1.0, `inst_meta[0] = u32::MAX` missing pos)
        // - Inst 1 (`mask = 0x40`, BLAS z'=2.0, inst scale (1.5, 2.5, 1.0) + tz = +3.0 -> world z = 5.0, `inst_meta[1] = 0`)
        // - Inst 2 (`mask = 0x08`, world z = 0.5 -> excluded by dynamic `s0 = 0x42`!)
        let insts = [
            DxrInstanceDesc {
                transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0]],
                id_and_mask: 10 | (0x02 << 24),
                contrib_and_flags: 0,
                blas_va: blas.GetGPUVirtualAddress(),
            },
            DxrInstanceDesc {
                transform: [[1.5, 0.0, 0.0, 0.0], [0.0, 2.5, 0.0, 0.0], [0.0, 0.0, 1.0, 3.0]],
                id_and_mask: 20 | (0x40 << 24),
                contrib_and_flags: 0,
                blas_va: blas.GetGPUVirtualAddress(),
            },
            DxrInstanceDesc {
                transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.5]],
                id_and_mask: 30 | (0x08 << 24),
                contrib_and_flags: 0,
                blas_va: blas.GetGPUVirtualAddress(),
            },
        ];
        let inst_buf = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 512, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        upload_bytes(&inst_buf, std::slice::from_raw_parts(insts.as_ptr().cast(), size_of_val(&insts)));

        let tlas_in = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 3,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: inst_buf.GetGPUVirtualAddress(),
            },
        };
        let mut tlas_pre = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        dev5.GetRaytracingAccelerationStructurePrebuildInfo(&tlas_in, &mut tlas_pre);
        let tlas = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            tlas_pre.ResultDataMaxSizeInBytes.max(256),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );
        let scratch = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            2 << 20,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );

        // Heap layout (`set_view_heap_limit(1024)`):
        // - slot 1: Ray SRV
        // - slot 2: Out UAV
        // - slot 1060 (>= limit 1024, testing system-tail `clamp_view = false`!): VB raw SRV
        // - slot 1061: IB raw SRV
        // - slot 1062: XF raw SRV
        let heap: ID3D12DescriptorHeap = host
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1100,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .expect("r04 heap");
        let inc = host
            .device
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let cpu0 = heap.GetCPUDescriptorHandleForHeapStart();

        let in_srv_buf = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 512, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let out_uav_buf = make_buffer(&host.device, D3D12_HEAP_TYPE_DEFAULT, 512, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let readback = make_buffer(&host.device, D3D12_HEAP_TYPE_READBACK, 512, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);

        // Lane 0: tmin = 2.0 (skips Inst 0 at z=1.0, hits Inst 1 at z=5.0!)
        // Lane 1: tmin = 0.0 (skips Inst 2 at z=0.5 due to mask, hits Inst 0 at z=1.0!)
        let rays: [[f32; 8]; 4] = [
            [100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0],
            [100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0], // tmin = 10.0 -> misses everything!
            [5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 8.0],    // tmin > tmax -> invalid ray skipped!
        ];
        upload_bytes(&in_srv_buf, std::slice::from_raw_parts(rays.as_ptr().cast(), size_of_val(&rays)));

        let mk_raw_srv = |res: &ID3D12Resource, slot: usize| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: 0,
                        NumElements: 64,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    },
                },
            };
            host.device.CreateShaderResourceView(
                res,
                Some(&desc),
                D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0.ptr + slot * inc },
            );
        };
        mk_raw_srv(&in_srv_buf, 1);
        mk_raw_srv(&vb, 1060);
        mk_raw_srv(&ib, 1061);
        mk_raw_srv(&xf, 1062);

        host.device.CreateUnorderedAccessView(
            &out_uav_buf,
            None,
            Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: 128,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            }),
            D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0.ptr + 2 * inc },
        );

        // `BlasGeomMeta` (`t243`) at offset `0`: 1 geometry (`vb=1060, ib=1061, ifmt=57, tri_cnt=1, xf=1062`)
        let pos_pool_words: [u32; 16] = [
            1, 0, 0, 0,
            1060, 0, 12 | (6 << 24), 3,
            1061, 0, 57, 1,
            1062, 0, 0, 0,
        ];
        let pos_pool_buf = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        upload_bytes(&pos_pool_buf, std::slice::from_raw_parts(pos_pool_words.as_ptr().cast(), size_of_val(&pos_pool_words)));

        // `InstMeta` (`t208`): Inst 0 -> `u32::MAX` (no pos), Inst 1 -> `0` (offset 0 in `pos_pool`), Inst 2 -> `0`
        let inst_meta_words: [u32; 4] = [u32::MAX, 0, 0, u32::MAX];
        let inst_meta_buf = make_buffer(&host.device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        upload_bytes(&inst_meta_buf, std::slice::from_raw_parts(inst_meta_words.as_ptr().cast(), size_of_val(&inst_meta_words)));

        let queue: ID3D12CommandQueue = host
            .device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .unwrap();
        let alloc: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let cl: ID3D12GraphicsCommandList4 = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
        let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let uav_barrier = || D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };

        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: blas.GetGPUVirtualAddress(),
                Inputs: blas_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);
        cl.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: tlas.GetGPUVirtualAddress(),
                Inputs: tlas_in,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + (1 << 20),
            },
            None,
        );
        cl.ResourceBarrier(&[uav_barrier()]);

        cl.SetPipelineState(&pso);
        cl.SetDescriptorHeaps(&[Some(heap.clone())]);
        cl.SetComputeRootSignature(&rs);
        let mut ud = vec![0u32; hs.user_data_dwords().max(1) as usize];
        for u in &hs.user_data {
            if u.root == RootType::Constants && u.slot == 2 && u.dword == 0 {
                ud[u.index as usize] = 0x42; // dynamic mask matching Inst 0 (0x02) & Inst 1 (0x40), skipping Inst 2 (0x08)!
            } else if u.root == RootType::Table && u.slot == 1 {
                ud[u.index as usize] = 0;
            }
        }
        cl.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
        // Sorted root SRVs: t208 (instances), t224 (TLAS), t243 (geometry).
        cl.SetComputeRootShaderResourceView(1, inst_meta_buf.GetGPUVirtualAddress());
        cl.SetComputeRootShaderResourceView(2, tlas.GetGPUVirtualAddress());
        cl.SetComputeRootShaderResourceView(3, pos_pool_buf.GetGPUVirtualAddress());
        cl.Dispatch(1, 1, 1);

        cl.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(Some(out_uav_buf.clone())),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                }),
            },
        }]);
        cl.CopyBufferRegion(&readback, 0, &out_uav_buf, 0, 512);
        cl.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(cl.into())]);
        queue.Signal(&fence, 1).unwrap();
        while fence.GetCompletedValue() < 1 {
            std::thread::yield_now();
        }

        let mut rb_ptr = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut rb_ptr)).unwrap();
        let rows: [[u32; 32]; 4] = std::ptr::read(rb_ptr.cast());
        readback.Unmap(0, None);

        let f_eq = |bits: u32, want: f32, msg: &str| {
            let got = f32::from_bits(bits);
            assert!((got - want).abs() < 1e-4, "{msg}: got {got}, expected {want}");
        };

        // Lane 0: hit Inst 1 (`z = 5.0`), `inst_meta[1] = 0` -> valid R-04 pos -> `hit_tag & 7 == 0`!
        assert_eq!(rows[0][0], 16, "Lane 0 hit_tag must be (0+1)<<4 = 16 (has_pos=true)");
        f_eq(rows[0][1], 5.0, "Lane 0 hit t (tmin=2.0 skipped z=1.0)");
        assert_eq!(rows[0][2], 0x007F_7F7F, "Lane 0 BlasHeader60");
        assert_eq!(rows[0][3], 0x0909_0909, "Lane 0 TriOrderByte");
        f_eq(rows[0][4], -3.5, "v0.x");
        f_eq(rows[0][5], -7.0, "v0.y");
        f_eq(rows[0][6], 2.0, "v0.z");
        f_eq(rows[0][7], -3.5, "v1.x");
        f_eq(rows[0][8], 11.0, "v1.y");
        f_eq(rows[0][9], 2.0, "v1.z");
        f_eq(rows[0][10], 8.5, "v2.x");
        f_eq(rows[0][11], -7.0, "v2.y");
        f_eq(rows[0][12], 2.0, "v2.z");
        f_eq(rows[0][13], 1.5, "o2w[0][0]");
        f_eq(rows[0][14], 2.5, "o2w[1][1]");
        f_eq(rows[0][15], 1.0, "o2w[2][2]");

        // Lane 1: hit Inst 0 (`z = 1.0`, dynamic mask skipped Inst 2 at z=0.5), `inst_meta[0] = u32::MAX` -> `hit_tag == 16 | 4 = 20`!
        assert_eq!(rows[1][0], 20, "Lane 1 hit_tag must set bit 2 (20) when inst_meta == u32::MAX");
        f_eq(rows[1][1], 1.0, "Lane 1 hit t (mask=0x42 skipped z=0.5)");

        // Lane 2 (`tmin = 10.0`): miss!
        assert_eq!(rows[2][0], 0, "Lane 2 miss");
        // Lane 3 (`tmin = 8.0 > tmax = 5.0`): skipped as invalid ray!
        assert_eq!(rows[3][0], 0, "Lane 3 tmin > tmax skipped");
        println!("  OK offline WARP R-04 BlasGeomMeta + InstMeta + Transform3x4 + ObjectToWorld3x4 + dynamic mask & tmin verified!");
    }
}
