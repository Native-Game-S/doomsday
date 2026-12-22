//! Tiny executable ISA fixtures for the graphics paths. Compare actual WARP
//! rasterization and ordered writes, not only container validation.
use super::*;
use crate::emit::{container, emit, validator};
use crate::native::{HwStage, NativeProgram, ResourceType, RootParam, StageIo, UsedResource};
use crate::{Container, FourCC, dxbc, io, resource, spill, structure};

fn program(stage: HwStage, io: StageIo, words: &[u32]) -> NativeProgram {
    NativeProgram {
        stage,
        io,
        code: words.iter().flat_map(|x| x.to_le_bytes()).collect(),
        wave64: false,
        vgprs: 32,
        layout: vec![],
        used: vec![],
    }
}

fn translate_fixture(n: &NativeProgram) -> HostShader {
    let gs = n.stage == HwStage::Gs;
    let position = container::SigElement {
        name: "SV_Position".into(),
        index: 0,
        kind: 3,
        comp: 9,
        interp: 4,
        row: Some(0),
        col: 0,
        cols: 4,
        usage: 15,
        half: false,
    };
    let input = container::signature(
        if gs {
            std::slice::from_ref(&position)
        } else {
            &[]
        },
        true,
    );
    let out = if gs {
        position
    } else {
        container::SigElement {
            name: "SV_Target".into(),
            kind: 16,
            interp: 0,
            ..position
        }
    };
    let output = container::signature(&[out], false);
    let bytes = dxbc::build(&[(FourCC::ISG1, &input), (FourCC::OSG1, &output)]);
    let c = Container::parse(&bytes).unwrap();
    let p = spill::build(n).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &n.layout, n.stage, Some(&st)).unwrap();
    let io = io::raise(&p, n).unwrap();
    let mut shader = emit(&c, n, &p, &st, &io, &res).unwrap();
    validator::Validator::load(validator::Validator::default_path().as_deref())
        .unwrap()
        .validate(&mut shader.dxil)
        .unwrap();
    shader
}

fn draw(n: &NativeProgram, instances: u32, size: u32) -> Vec<[f32; 4]> {
    let shader = translate_fixture(n);
    let gs = n.stage == HwStage::Gs;
    let dir = std::env::temp_dir().join(format!(
        "gfx-diff-{}-{instances}-{size}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let dxc = validator::Validator::default_path()
        .unwrap()
        .with_file_name("dxc.exe");
    let src = dir.join("test.hlsl");
    std::fs::write(&src, "float4 vs(float4 pos:POSITION):SV_Position{return pos;} float4 ps():SV_Target{return float4(1,2,3,4);}").unwrap();
    let pc = |stage: &str| {
        let out = dir.join(stage);
        assert!(
            std::process::Command::new(&dxc)
                .args(["-E", stage, "-T", &format!("{stage}_6_6"), "-Fo"])
                .arg(&out)
                .arg(&src)
                .status()
                .unwrap()
                .success()
        );
        std::fs::read(out).unwrap()
    };
    let host = Host::new(true).unwrap();
    let rs = host
        .root_signature_for(&[(&shader, D3D12_SHADER_VISIBILITY_ALL)])
        .unwrap();
    let ps = if gs { pc("ps") } else { shader.dxil.clone() };
    let pso = host
        .pipeline_with_gs(&rs, &pc("vs"), gs.then_some(&shader.dxil), &ps)
        .unwrap();
    let vertices = [-1., -1., 0., 1., -1., 3., 0., 1., 3., -1., 0., 1.];
    let args = Draw {
        roots: vec![(
            0,
            Root::Constants(vec![0; shader.user_data_dwords().max(1) as usize]),
        )],
        textures: &[(1, 1, &[[2.; 4]])],
        samplers: &[],
        vertices: &vertices,
        stride: 16,
        size: (size, size),
        mesh_groups: 0,
    };
    host.draw_instances(&rs, &pso, &args, instances, instances > 1)
        .unwrap()
}

#[test]
fn geometry_triangle_projection() {
    // Three packed input offsets, one 48-byte output record. Scale X by 1/2.
    let mut words = vec![
        0x34060082, 0x34080282, 0xbe810382, 0x340a00f9, 0x05860601, 0xd543000c, 0x000204ff, 48,
        0x7e140280, 0x7e1602f2,
    ];
    for (k, addr) in [3, 5, 4].into_iter().enumerate() {
        let base = k as u32 * 4;
        words.extend([
            0xd8dc0100,
            0x06000000 | addr,
            0x100c0cf0,
            0xd8380000 | base | ((base + 1) << 8),
            0x0007060c,
            0xd8380000 | (base + 2) | ((base + 3) << 8),
            0x000b0a0c,
            0xbf900022,
        ]);
    }
    words.extend([0xbf900012, 0xbf900003, 0xbf810000]);
    let n = program(
        HwStage::Gs,
        StageIo::Gs {
            max_vertices: 3,
            stride: 4,
        },
        &words,
    );
    let image = draw(&n, 1, 8);
    for y in 0..8 {
        for x in 0..8 {
            // Screen triangle (2,8), (2,-8), (10,8), sampled at pixel centres.
            let inside = x >= 2 && 2 * x < 12 + y;
            assert_eq!(
                image[y * 8 + x],
                if inside { [1., 2., 3., 4.] } else { [0.; 4] },
                "{x},{y}"
            );
        }
    }
}

fn pixel(ordered: Option<std::ops::Range<usize>>) -> StageIo {
    StageIo::Ps {
        inputs: vec![],
        input_addr: 0,
        db_shader_control: 0,
        ordered,
        patches: vec![],
    }
}

#[test]
fn parked_mask_then_scalar() {
    let mut n = program(
        HwStage::Ps,
        pixel(None),
        &[
            0xbea2047e, 0xd7610010, 0x00010622, 0xd7610010, 0x00010823, 0xd7600022, 0x00010710,
            0xd7600023, 0x00010910, 0xbefe0422, 0xbebb03ff, 0x3f400000, 0xd7610010, 0x0001063b,
            0xbebb0380, 0xd760003b, 0x00010710, 0x7e00023b, 0xf800180f, 0, 0xbf810000,
        ],
    );
    n.wave64 = true;
    let p = spill::build(&n).unwrap();
    assert!(
        p.blocks[0]
            .insts
            .iter()
            .any(|i| i.machine.offset == 12 && i.name() == "s_mov_b64")
    );
    assert_eq!(draw(&n, 1, 2), vec![[0.75; 4]; 4]);
}

#[test]
fn ordered_pixel_overlap() {
    // Seven fragments on one pixel. Each sees and increments the preceding result.
    let mut n = program(
        HwStage::Ps,
        pixel(Some(0..64)),
        &[
            0xbf8effff, 0x810004ef, 0xbf0a0005, 0xbf84fffc, 0xbe810380, 0xf40c0100, 0xfa000000,
            0x7e000280, 0x7e020280, 0xf0003188, 0x00010200, 0x060404f2, 0xf0203f08, 0x00010200,
            0xbf800000, 0xbf800000, 0xbf900007, 0xf800180f, 0x02020202, 0xbf810000,
        ],
    );
    n.layout.push(RootParam {
        root: RootType::Table,
        table_offset_dwords: 0,
        sgprs: 1,
        base_register: 0,
        user_data: 0,
        slot: 0,
    });
    n.used.push(UsedResource {
        root: RootType::Table,
        kind: ResourceType::Uav,
        table_offset_dwords: 0,
        lower_bound: 0,
        stride: 4,
        dwords: 8,
        user_data: 0,
        slot: 0,
    });
    let sh = translate_fixture(&n);
    let c = Container::parse(&sh.dxil).unwrap();
    assert_ne!(c.part(FourCC::SFI0).unwrap().data[1] & 0x10, 0);
    assert_eq!(draw(&n, 7, 1), vec![[9.; 4]]);
}

#[test]
fn ps_unpack_half2_to_r16g16f_has_no_redundant_mask() {
    // Minimal PS matching `PS_AlphaVelocityDepthResolve`: unpack low and high
    // f16 halves from a packed 32-bit word (`v_cvt_f32_f16` + SDWA `WORD_1`),
    // export depth and xy color. Redundant `and (lshr x, 16), 0xFFFF` before
    // `legacyF16ToF32` miscompiles on RDNA4 when exporting to `R16G16_FLOAT`.
    let mut n = program(
        HwStage::Ps,
        pixel(None),
        &[
            // v_mov_b32 v0, 0x2cd544e8 (f16(+4.90625), f16(+0.07550))
            0x7e00_02ff, 0x2cd5_44e8,
            // v_cvt_f32_f16 v2, v0
            0x7e04_1700,
            // v_cvt_f32_f16_sdwa v3, v0 src0_sel:WORD_1
            0x7e06_16f9, 0x0005_0600,
            // exp mrt0, v2, v3, v2, v3 done vm
            0xf800_180f, 0x0302_0302,
            // s_endpgm
            0xbf81_0000,
        ],
    );
    n.wave64 = true;
    let image = draw(&n, 1, 4);
    // f16(0x44e8) = 4.90625, f16(0x2cd5) = 0.07550049
    for px in &image {
        assert!((px[0] - 4.90625).abs() < 1e-4, "vx={}", px[0]);
        assert!((px[1] - 0.07550049).abs() < 1e-4, "vy={}", px[1]);
    }
}
