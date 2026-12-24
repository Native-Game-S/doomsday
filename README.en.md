# doomsday — Native Windows D3D12 Port Public Repository

[简体中文](README.md) | **English**

> **What this is**: `doomsday` is an in-progress **native Windows D3D12 port**. No runtime compatibility layer or translator, no engine function hooks: the game executable is re-linked into a native program at build time, the console graphics platform layer is replaced wholesale with a native D3D12 implementation, and Xbox GFX10 shaders are translated offline by our own shader compiler to SM 6.6 DXIL (both Wave64 and Wave32 targets). Nothing is forwarded, translated, or emulated at runtime.
>
> **Status (`0.0.8`)**: installable; 3D free roam and driving work. Hardware verified on real machines so far: **AMD RX 9070 16 GB (Win11)** and **NVIDIA RTX 4060 Ti 16 GB (Win10 22H2)**. Roadmap: general performance optimization -> fine-grained graphics options -> 4 GB VRAM / older-architecture support (see System Requirements). Per-release notes are below.
>
> **Notice**: This project is not affiliated with Rockstar Games or Take-Two Interactive and contains **no original game files, copyrighted game assets, or keys**; users must supply their own legally owned Xbox Series original files (version `1.0.2.1`). This repository is for interoperability research and a homegrown port.



This is the public repository for `doomsday` (a native Windows / D3D12 port of the Xbox Series edition). It contains three parts:

1. **Open-Source Launcher UI Shell** ([`tools/installer/`](tools/installer/), **MIT License**): single-EXE WPF installer and launcher UI, hardware/storage checks, cooking pipeline orchestration, resolution and native keyboard/mouse preferences, GitHub Releases auto-updater, and standalone regression tests.
2. **GPL-3.0 Offline Shader Compiler Corresponding Source** ([`tools/shader_compiler/`](tools/shader_compiler/), **GNU GPL v3.0**): standalone external CLI tool `shader_compiler.exe` and its GFX10.3 → SM 6.6 DXIL translator library `gfx10_dxil`.
3. **Ready-to-Cook Binary Releases** (see [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases)): complete runnable launcher, native runtime libraries, and offline cooking toolchain. Players supply their own legally obtained original game files to translate and play locally.

> **Open-Source Boundary**: Only the launcher UI shell (`tools/installer/`) and the legally required GPL-3.0 corresponding source (`tools/shader_compiler/`) are open-source. **The core native runtime libraries (`doomsday_native.dll`, `doomsday_platform.dll`) and offline cooking toolchain (`rpf9_cooker`, `bink_cooker`, `pe_relinker`, `pso_prewarm`, `adapter_probe`, `xm_c.dll`, etc.) are closed-source proprietary components**, distributed solely as binaries in GitHub Releases and not included as source in this repository.
>
> **Asset & Copyright Disclaimer**: Neither this repository nor any GitHub Release package contains **any original game files, copyrighted game assets, cryptographic keys, or pre-translated assets**. Users must supply their own legally obtained Xbox Series original files (version `1.0.2.1`).

---

## Release Notes (`0.0.8`)

### doomsday 0.0.8 Update (Audio Stutter & Cutscene Slow-Motion Fix + Cross-Vendor Performance Optimization)

- **Fixed Audio Stuttering/Tearing & Cutscene Slow-Motion (Zero Audio Quality Loss)**:
  - Rebuilt convolution reverb with native AVX2+FMA SIMD and an independent async worker pool, offloaded Opus decoding to a native async pool, eliminated per-frame XMA2 heap allocations, replaced coarse mixer sleep with high-resolution deadline catch-up pacing, and clamped 14-thread thread-group affinity masks for 6-core/12-thread CPUs;
  - **Verified**: RTX 4060 Ti 16 GB + i5-12490F (Win10 22H2) restores exact **`1.00×`** cutscene playback speed with zero spatial audio underruns in cutscenes and driving; RX 9070 (Win11) achieves zero audio underruns across downtown roaming and cutscenes (dense downtown peak on 6-core/12-thread CPUs retains `<0.6%` minor residual skips; subjective speaker/headphone listening on a visible desktop remains to be confirmed).
- **Cross-Vendor Performance & Smoothness Improvements (Zero Quality/Resolution Downgrade)**:
  - Merged redundant command-list Enhanced Barriers (~50% fewer barriers), pruned ~1.98M redundant Wave32 DXIL instructions offline, added dynamic `setMeshOutputCounts` across all 8,765 Mesh Shaders, and freed the CPU core previously saturated by the audio mixer;
  - **1:1 Native Max Quality (No Upscaling)**: AMD RX 9070 1440p downtown roaming ~**`53 fps`** (1% low frame time `-22%`), driving ~**`50–51 fps`**; NVIDIA RTX 4060 Ti 16 GB (Win10 + i5-12490F) 1440p downtown ~**`23 fps`** (`+30%`, 1% low `-88%`), 1080p downtown ~**`28 fps`** (`+17%`, worst frame spike capped at `82 ms`).
- **Incremental Upgrade & Hardware Scope**:
  - Existing `0.0.7` users automatically skip ~280 GB of translated assets and all 789 movies, updating only shaders, the game executable, and PSO prewarm;
  - Verified hardware remains **AMD RX 9070 16 GB (Win11)** and **NVIDIA RTX 4060 Ti 16 GB (Win10 22H2)**; 12 GB VRAM minimum (RX 6000+ / RTX 20+), 8 GB VRAM is below minimum spec, other AMD/NVIDIA models are not yet individually verified, and Intel GPUs are unsupported.

---

## System Requirements (as of `0.0.8`)

> **Honest Compatibility Notice**: All hardware and platform compatibility statements below reflect actual testing as of the **`0.0.8`** (`v0.0.8`) release, without exaggeration or omitted limitations.

### Overview

| Component | Minimum | Recommended |
|---|---|---|
| **OS** | 64-bit Windows 10 2004 (19041)+<br>(GPU & driver must support D3D12 Enhanced Barriers; **verified on Win10 22H2**) | 64-bit Windows 11 22H2 / 24H2+ |
| **CPU** | AVX2 / FMA / F16C / BMI1 / BMI2 / ADX / LZCNT / AES-NI / PCLMULQDQ / MOVBE / POPCNT / SSE4.2 (Intel 6th Gen+ / AMD Ryzen 1000+) | Modern 6-core / 12-thread CPU or higher<br>(AMD Zen 2+ automatically enables native path) |
| **GPU (Verified)** | **AMD** RX 6000+ / **NVIDIA** RTX 20+ (12 GB VRAM; DXR 1.1 / Mesh Shaders / Enhanced Barriers / SM 6.6) | **AMD** RX 7000/9000 / **NVIDIA** RTX 40+ (16 GB VRAM; **verified on RX 9070 16 GB & RTX 4060 Ti 16 GB**) |
| **VRAM** | **12 GB** (8 GB VRAM is below minimum spec and not yet adapted) | **16 GB or more** |
| **System RAM** | **16 GB** (requires ≥ 16 GB Windows pagefile; close memory-heavy background apps) | **32 GB or more** |
| **Storage** | **≥ 320 GB** free space on target drive (translated output is ~280–290 GB; SSD strongly recommended) | Non-system NVMe SSD with ≥ 320 GB free |
| **Input** | Native keyboard & mouse (no controller required) / Xbox controller (XInput) | Native keyboard & mouse + Xbox controller seamlessly coexisting |

### 1. AMD GPUs (Currently Playable)

- **Verified Hardware**: Complete 3D gameplay testing has so far been performed only on an **AMD Radeon RX 9070 16 GB** at 2560×1440 native maximum quality (1:1 render scale, no upscaling, uncapped framerate): ~60–70 fps in opening/light scenes and ~44–58 fps during open-world city traversal.
- **Architecture & Driver Requirements**: Requires DXR 1.1, Mesh Shaders, D3D12 Enhanced Barriers, Shader Model 6.6, and a 1,000,000-descriptor View Heap (AMD Radeon RX 6000 / RX 7000 / RX 9000 Series; Adrenalin 23.2.1 minimum, latest stable release strongly recommended; RX 5000 and older lack DXR 1.1 and Mesh Shaders). **Other AMD GPU models have not yet been tested.**
- **OS & Agility SDK**: Requires 64-bit Windows 10 2004 (19041)+ or Windows 11 (Win11 22H2+ recommended). The release package bundles Microsoft's official redistributable D3D12 Agility SDK (`d3d12/D3D12Core.dll` 1.621.0), loaded automatically whenever the driver supports D3D12 Enhanced Barriers.
- **VRAM & 8 GB GPU Warning**:
  - Measured local VRAM usage in `0.0.3` (zero quality downgrade) on RX 9070 16 GB at 2560×1440 native 1:1 max settings: **~6.7–7.0 GiB** in opening/vegetation scenes and **~7.1–7.7 GiB** during driving/downtown roaming, with genuine post-peak release across zone changes. Therefore **12 GB VRAM is the minimum and 16 GB+ is recommended**.
  - **8 GB VRAM GPUs (e.g., RX 9060 XT 8 GB) remain below the minimum specification**: dense downtown and multi-zone unload scenes at 1440p default max settings still exceed an 8 GB card's usable local budget by **~0.6–1.4 GiB**, which can spill into shared system memory/pagefile and cause stuttering or forced memory-protection termination (`0xDEAD0001`). The game does not automatically downgrade quality; 8 GB VRAM users may try selecting 1080p and sharing `F9` `mem_ledger.txt` snapshots.
- **System RAM**: Measured 3D steady-state working set in `0.0.3` is **~7.8–9.5 GiB** (~10.4 GiB after 10 min multi-zone traversal) with steady virtual commit of **~17.6–20.0 GiB** (10-min peak ~24.7 GiB). **16 GB RAM is the minimum and 32 GB+ is recommended** (16 GB users should keep ≥ 16 GB system pagefile enabled and close heavy background applications).

### 2. NVIDIA GPUs (Verified on RTX 4060 Ti 16 GB in `0.0.7`; Wave32 Perf Optimization Ongoing)

- **Verified Hardware**: End-to-end verified on **NVIDIA GeForce RTX 4060 Ti 16 GB + Intel Core i5-12490F + Windows 10 22H2 (Driver 560.94)**: ped clothing/skin black blotches & face masks are eliminated, cross-process PSO selfcheck passes `120/120 PASS_FAST`, cold-boot foreground PSO wait dropped `-99.92%` (`55.2 s → 0.04 s`), steady-state 3D `cold_compile = 0`, and local VRAM stays at `~6.7–7.0 GiB`.
- **Honest 1:1 Native Max-Quality Performance**: At 1:1 native render scale (no upscaler, full hardware RTGI + RT reflections, Series X max quality), RTX 4060 Ti 16 GB open-world steady-state measures **~25–32 fps at 1080p / ~19–23 fps at 1440p / ~12–14 fps at 4K** (`94.1%` GPU busy, reflecting both 128-bit memory bandwidth and Wave32 translation instruction overhead). Mid-range NVIDIA GPUs are recommended to run 1080p for now; dedicated Wave32 shader performance optimization and native upscaler support are planned next.
- **Other Models**: Other GeForce RTX 20 / 30 / 40 / 50 models (driver ≥ 531.18) have not yet been individually tested. Press `F9` in-game if you encounter issues, click **Export Logs**, and share feedback in [Issues](https://github.com/Native-Game-S/doomsday/issues) (review logs for local paths before posting publicly, and **never upload original game files, saves, PSO caches, or translated assets**).

### 3. Intel / Other GPUs

- **Untested and unsupported.**

---

## Download & Usage Guide

1. Go to [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) and download the latest official release archive (currently [`v0.0.8`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.8), including `doomsday-0.0.8.zip` and `.sha256`). Verify the SHA-256 checksum and extract it into a standalone folder (**do not** extract inside your original game directory).
2. Double-click `doomsday启动器.exe` and configure:
   - **Original Game Location**: your legally obtained Xbox Series `1.0.2.1` directory (accessed strictly read-only);
   - **Translated Output Directory**: a standalone, writable SSD folder with **≥ 320 GB** free space (e.g., `E:\doomsday`).
3. Click **Start Translation** (`开始转译`). The launcher runs the bundled 8-step local cooking pipeline (invoking the open-source GPL-3.0 `tools/shader_compiler.exe` alongside the closed-source offline tools) and PSO prewarming; once complete, click **Play** (`开始游戏`).
4. Detailed controls (native keyboard/mouse, Xbox controller, `F9` issue marker, `F10` performance OSD) and troubleshooting are provided in the bundled `使用教程.txt` and the launcher's built-in Controls & Requirements dialog.

> **Update Channel**: Launcher builds compiled from this repository check GitHub Releases by default (`https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json`). This can be overridden via `--update-feed <url>` or the `GTA6_UPDATE_FEED` environment variable. Auto-updates replace only the small launcher directory files and never touch the ~290 GB translated game directory or user preferences.

---

## License & Process-Isolation Boundary

See the root [`LICENSE`](LICENSE) and [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt) for complete licensing terms:

- **Launcher UI Shell (`tools/installer/`) — MIT License**:
  - Covers only the launcher UI shell and test sources under `tools/installer/` (full text in root [`LICENSE`](LICENSE) Section 1).
- **Offline Shader Compiler (`tools/shader_compiler/`) — GNU GPL v3.0**:
  - Scoped strictly to `tools/shader_compiler/`, containing the standalone batch shader compiler `shader_compiler` (`src/main.rs`) and its translator library `gfx10_dxil` (derived from the GPL-3.0 upstream project VIctory / larp `crates/victory-shader`).
  - Full GPL-3.0 text: [`tools/shader_compiler/LICENSE`](tools/shader_compiler/LICENSE); upstream attribution, prominent modifications, and corresponding source notice: [`tools/shader_compiler/NOTICE`](tools/shader_compiler/NOTICE).
  - In binary distributions, `tools/shader_compiler.exe` runs **strictly as an independent external CLI subprocess** and is never statically or dynamically linked into any other binary.
- **Closed-Source Binaries in Releases (Proprietary / All Rights Reserved)**:
  - Includes `assets/doomsday_native.dll`, `assets/doomsday_platform.dll`, `tools/rpf9_cooker.exe`, `tools/bink_cooker.exe`, `tools/pe_relinker.exe`, `tools/pso_prewarm.exe`, `tools/adapter_probe.exe`, `tools/xm_c.dll`, etc. They contain **zero GPL-3.0 derived source code or copyleft dependencies**. Licensed strictly for personal, non-commercial use; modification, reverse engineering, commercial exploitation, and unauthorized redistribution are prohibited.
- **Third-Party Permissive & Microsoft Redistributable Components**:
  - All permissive upstream notices (MIT / Apache-2.0 / Unlicense) and Microsoft redistributable notices (`tools/dxil.dll`, `d3d12/D3D12Core.dll` Agility SDK `1.621.0`) are listed in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt).

---

## Build & Test from Source

### 1. Launcher UI Shell (`tools/installer/`, MIT)

Requirements: 64-bit Windows with built-in `.NET Framework 4.8` (`csc.exe` and WPF assemblies; Visual Studio is not required).

#### Build `doomsday启动器.exe` (GitHub Releases update channel)

```powershell
$csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$wpf = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\WPF'
& $csc /nologo /warnaserror+ /define:GITHUB_RELEASE /target:winexe /platform:x64 /optimize+ /debug- /utf8output `
    /win32manifest:tools\installer\app.manifest `
    "/r:$(Join-Path $wpf 'PresentationFramework.dll')" `
    "/r:$(Join-Path $wpf 'PresentationCore.dll')" `
    "/r:$(Join-Path $wpf 'WindowsBase.dll')" `
    /r:System.Xaml.dll `
    /r:System.Windows.Forms.dll /r:System.Drawing.dll `
    /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
    /out:doomsday启动器.exe `
    tools\installer\Program.cs `
    tools\installer\LauncherDirectionH.cs `
    tools\installer\NvProfile.cs
```

#### Run Public Launcher Build & Standalone Regression Tests

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\installer\tests\run_launcher_tests.ps1
```

This script builds the launcher shell with `/warnaserror+ /define:GITHUB_RELEASE` and executes all standalone regression tests in `tools/installer/tests/LauncherRegressionTests.cs` (no closed-source cooking binaries required).

---

### 2. Offline Shader Compiler (`tools/shader_compiler/`, GNU GPL v3.0)

Requirements: Windows x64 + Rust toolchain (`edition = "2024"`, `x86_64-pc-windows-msvc`; supports `--offline --locked` reproducible builds).

#### Build `shader_compiler.exe`

```powershell
cargo build --release --locked -p shader_compiler
```

Output binary: `target/release/shader_compiler.exe`. Offline DXIL validation and signing require Microsoft's redistributable `dxil.dll` (placed alongside the binary or located in the Windows SDK).

#### Run Tests

```powershell
# CLI crate tests
cargo test --release --locked -p shader_compiler

# Targeted tests for ExecuteIndirect, Wave32 equivalence, 16-bit typed-int buffers, rcp precision, and Wave32 uniform folding
cargo test --release --locked -p gfx10_dxil ei_fold
cargo test --release --locked -p gfx10_dxil wave32_equiv
cargo test --release --locked -p gfx10_dxil typed_int
cargo test --release --locked -p gfx10_dxil refine_rcp_nearest
cargo test --release --locked -p gfx10_dxil wave32_uniform_table

# Full translator library test suite (skips tests requiring shaders.rpf by default;
# Note: 26 legacy upstream valu_tests / wave64_tests still expect an older root-input
# layout, while all core IR, optimizer, rayquery, timing, Wave32, and EI pass tests pass)
cargo test --release --locked -p gfx10_dxil
```

To run the offline rayquery shader validation tests against a read-only original `shaders.rpf`:

```powershell
$env:GTA6_SHADERS_RPF = "path\to\shaders.rpf"
cargo test --release --locked -p gfx10_dxil rayquery_gi_tests
```

---

## Binary Releases to Corresponding Source Tag Mapping (GPL-3.0 §6)

Every distributed `tools/shader_compiler.exe` binary maps directly to an exact source tag in this repository:

| Release Package | Bundled `tools/shader_compiler.exe` SHA-256 | Corresponding Source Tag | Notes |
|---|---|---|---|
| `doomsday-04b9953` (`seq=670`) | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | Matches `04b9953` compiler source; `7ee48bd` only removed a local test path in `#[cfg(test)]` with zero release-code changes. |
| `doomsday-ab6962c` (`seq=676`) | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | Byte-identical `tools/shader_compiler.exe`. |
| `doomsday-fe9a88b` (`seq=680`) | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | Added bundled D3D12 Agility SDK 1.621.0; `tools/shader_compiler.exe` unchanged. |
| `doomsday-fe9eb24` (`seq=685`) | `46607B6FF56F8969FFECB02117633AD4A8AC22AD214A0EFA1B9F75A809802140` | [`shader-compiler-ff93564`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-ff93564) | Added generic Wave32 lane-pair lowering and pre-barrier early-out stripping (`lane_pairs.rs`, `wave32_audit.rs`, `wave32_equiv_tests.rs`). |
| `doomsday-bf4b935` (`seq=695`) | `8093F9530B85E85533F7F3C5E4F4D1048E6DC5C8B8D842C160FBB2EADC8074BD` | [`shader-compiler-56d553e`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-56d553e) | Added `ei_fold::ProducerMeshTessCalcChunkOffsets` fixing indirect `DispatchMesh` args `(X,0,0) -> (X,1,1)` (black terrain/rock fix). |
| `doomsday-0.0.1` (`seq=723`, [`v0.0.1`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.1)) | `3F9D44D0E2CA2FBA578504DC78FC750572C679CF4305DFA0CDC12C9499882476` | [`shader-compiler-7fc4f72`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7fc4f72) | Added 4K `>65535` dispatch folding, 9-bit `tileY` widening, and fixed `lane_pairs.rs` Wave32 `apply_ei_fold` invocation (4K bottom bright-spot & dispatch fixes). |
| `doomsday-0.0.2` (`seq=730`, [`v0.0.2`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.2)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Added 16-bit integer typed-buffer lowering (`typed_int.rs`), Wave32 PS `nonUniformIndex` & `LKI-05` gating, Wave32 `v_rcp_f32` IEEE refinement, `ds_swizzle_b32` inactive-lane zeroing, and Wave32 redundant `waveReadLaneFirst` folding. |
| `doomsday-0.0.3` (`seq=735`, [`v0.0.3`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.3)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Byte-identical `tools/shader_compiler.exe` to `0.0.2`. |
| `doomsday-0.0.4` (`seq=740`, [`v0.0.4`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.4)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Byte-identical `tools/shader_compiler.exe` to `0.0.2`. |
| `doomsday-0.0.5` (`seq=743`, [`v0.0.5`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.5)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Byte-identical `tools/shader_compiler.exe` to `0.0.2`. |
| `doomsday-0.0.6` (`seq=745`, [`v0.0.6`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.6)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Byte-identical `tools/shader_compiler.exe` to `0.0.2`. |
| `doomsday-0.0.7` (`seq=750`, [`v0.0.7`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.7)) | `DAD8C1C6EB496B49DDBBB23E2F26ED497D89DD57C9760C4A18E3563A6D6F8C81` | [`shader-compiler-857219e`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-857219e) | Preserved unfused two-rounding `v_mad`/`v_mac` in geometry stages and `!dx.precise` across the `SV_Position` backward slice (eliminates NVIDIA ped Early-Z black blotches). |
| **`doomsday-0.0.8`** (`seq=766`, [`v0.0.8`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.8)) | `35701B82BA63589A3B4F295EF7BB2B8DC092A51E16D2A57DD5C32B489181B94D` | [`shader-compiler-c76541a`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c76541a) | Cross-vendor offline passes (OPT2–OPT4): Wave32 static-safe `max_min`/`fract` & signed-zero-insensitive pruning, enhanced `lane_pairs` guard sinking / dead-half skip / uniform single-evaluation, and dynamic `setMeshOutputCounts` with redundant prologue `emitIndices` elimination across all 8,765 Mesh Shaders. |

---

## Directory Structure (Open-Source Components Only)

```text
.
├── Cargo.toml                        # Minimal standalone workspace (shader_compiler & gfx10_dxil only)
├── Cargo.lock                        # Locked Rust dependencies for offline/reproducible builds
├── .gitignore
├── LICENSE                           # License overview (MIT launcher shell / GPL-3.0 shader_compiler / proprietary binaries)
├── README.md                         # Documentation (Simplified Chinese)
├── README.en.md                      # Documentation (English)
├── THIRD_PARTY_NOTICES.txt           # Third-party permissive & Microsoft redistributable notices
└── tools/
    ├── installer/                    # MIT License: open-source WPF launcher UI shell & standalone tests
    │   ├── Program.cs
    │   ├── LauncherDirectionH.cs
    │   ├── NvProfile.cs
    │   ├── app.manifest
    │   └── tests/
    │       ├── LauncherRegressionTests.cs
    │       └── run_launcher_tests.ps1
    └── shader_compiler/              # GNU GPL v3.0: standalone offline shader compiler corresponding source
        ├── LICENSE
        ├── NOTICE
        ├── README.md
        ├── Cargo.toml
        ├── src/main.rs
        └── gfx10_dxil/
```
