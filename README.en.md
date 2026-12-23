# doomsday — Native Windows D3D12 Port Public Repository

[简体中文](README.md) | **English**

This is the public repository for `doomsday` (a native Windows / D3D12 port of the Xbox Series edition). It contains three parts:

1. **Open-Source Launcher UI Shell** ([`tools/installer/`](tools/installer/), **MIT License**): single-EXE WPF installer and launcher UI, hardware/storage checks, cooking pipeline orchestration, resolution and native keyboard/mouse preferences, GitHub Releases auto-updater, and standalone regression tests.
2. **GPL-3.0 Offline Shader Compiler Corresponding Source** ([`tools/shader_compiler/`](tools/shader_compiler/), **GNU GPL v3.0**): standalone external CLI tool `shader_compiler.exe` and its GFX10.3 → SM 6.6 DXIL translator library `gfx10_dxil`.
3. **Ready-to-Cook Binary Releases** (see [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases)): complete runnable launcher, native runtime libraries, and offline cooking toolchain. Players supply their own legally obtained original game files to translate and play locally.

> **Open-Source Boundary**: Only the launcher UI shell (`tools/installer/`) and the legally required GPL-3.0 corresponding source (`tools/shader_compiler/`) are open-source. **The core native runtime libraries (`doomsday_native.dll`, `doomsday_platform.dll`) and offline cooking toolchain (`rpf9_cooker`, `bink_cooker`, `pe_relinker`, `pso_prewarm`, `adapter_probe`, `xm_c.dll`, etc.) are closed-source proprietary components**, distributed solely as binaries in GitHub Releases and not included as source in this repository.
>
> **Asset & Copyright Disclaimer**: Neither this repository nor any GitHub Release package contains **any original game files, copyrighted game assets, cryptographic keys, or pre-translated assets**. Users must supply their own legally obtained Xbox Series original files (version `1.0.2.1`).

---

## Release Notes (`0.0.4`)

### doomsday 0.0.4 Release Announcement

> **First-Launch Note for NVIDIA Players**: After updating, the launcher automatically skips Steps 1–7 and re-runs only Step 8 (PSO prewarming + a 3–10 s standalone cache self-check). **On your first launch into the game, if the window title shows `"正在编译着色器 (x 条)"` ("Compiling shaders"), please wait until you enter the 3D world and do NOT close the game**; once you enter 3D and exit normally, subsequent launches will be much faster.

- **Cross-Process PSO Prewarm Reuse Fixes & Automatic Standalone Self-Check (Zero Quality Downgrade)**: Reworked Step 8 prewarm teardown to release `ID3D12Device` cleanly to zero refs so driver background threads drain and flush to disk, added a post-serialize hot-set `Load*Pipeline` reload pass, aligned the prewarm device with gameplay (8 queues: 2 Direct + 4 Compute + 2 Copy, 1M view + 2,048 sampler heaps, read-only DXR prebuild probe), moved the empirical 2,097-entry boot+3D hot set to the end of prewarming, and added the 2 missing `db=1` depth-bounds Gfx PSOs (`gfx_pso_manifest.tsv.gz` now `106,566` rows). After Step 8, the launcher automatically spawns an isolated standalone `--prewarm-selfcheck` child process (120 samples, ~3–10 s) and bundles its verdict into exported feedback logs.
- **In-Process Parallel Hot-Set Prewarming**: Enabled by default on hardware GPUs (off on WARP); during the loading screen, 2–4 RAM-adaptive background workers preload the 2,097-entry 3D hot set on the game's own D3D12 device (pausing automatically when available RAM `< 1.5 GiB` or memory pressure is High). Measured on AMD RX 9070 (2560×1440 1:1): foreground `Load*Pipeline` calls before `WORLD_ANCHOR` dropped **91.2%** (`1,436 → 127`, `419.9 → 34.2 ms`), full-session foreground loads dropped **84.2%** (`2,128 → 336`, `≥20 ms` hits `2 → 0`), with zero steady-state framerate regression.
- **First-Compile Loading Watchdog Companion (Companion Only — Not a Fix)**: While foreground shader compilation is actively making progress during loading (and GPU queues remain healthy), the loading timer refreshes on each completed PSO up to a 180 s overall cap so first-time compilation can finish and persist to the driver cache (3 s GPU fence stall, 3 s Present stall, and `DeviceRemoved` hard rules are unchanged); the window title displays live shader-compile progress.
- **5 Engineering & Stability Fixes**: Resolved the low-RAM circuit-breaker race (preventing `0xC0000409` / 0 B dumps) with pagefile-aware physical RAM thresholds; auto-clamped Step 8 prewarm thread counts by available physical RAM; excluded one-time pipeline-library open latency from the first PSO's timing; skipped redundant full ~700 MiB pipeline-library rewrites on bounded exit when only tiny cheap dirty entries exist (plus stale `.bin.tmp` cleanup); and hardened pipeline-library exit release ordering.
- **Honest Verification Notice**: Because the development machine has no NVIDIA GPU, this release is verified via unit tests, Wave32 WARP 75 s Debug+GBV, and AMD RX 9070 hardware. **Whether NVIDIA GPUs reuse the prewarmed cache and how first-time 3D entry behaves will be determined automatically from `0.0.4` RTX 4070 / 4070 SUPER feedback zips.** Upgrade via **Check for Updates / Restart to Update** and share **Export Logs** if you hit issues (never upload original game files, saves, or `.bin` caches).

---

## System Requirements (as of `0.0.4`)

> **Honest Compatibility Notice**: All hardware and platform compatibility statements below reflect actual testing as of the **`0.0.4`** (`v0.0.4`) release, without exaggeration or omitted limitations.

### Overview

| Component | Minimum | Recommended |
|---|---|---|
| **OS** | 64-bit Windows 10 2004 (19041)+<br>(GPU & driver must support D3D12 Enhanced Barriers; Win10 not yet hardware-verified) | 64-bit Windows 11 22H2 / 24H2+ |
| **CPU** | AVX2 / FMA / F16C / BMI1 / BMI2 / ADX / LZCNT / AES-NI / PCLMULQDQ / MOVBE / POPCNT / SSE4.2 (Intel 6th Gen+ / AMD Ryzen 1000+) | Modern 6-core / 12-thread CPU or higher<br>(AMD Zen 2+ automatically enables native path) |
| **GPU (Currently Playable)** | **AMD** RX 6000 Series+ (12 GB VRAM; DXR 1.1 / Mesh Shaders / Enhanced Barriers / SM 6.6) | **AMD** RX 7000 / RX 9000 Series (16 GB VRAM; **verified on RX 9070 16 GB**) |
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

### 2. NVIDIA GPUs (In Progress: Awaiting `0.0.4` Real-Hardware Confirmation — Usability Not Guaranteed)

- **Current Status**: **`0.0.4`** adds clean prewarm device teardown, device environment alignment, hot-set tail ordering, automatic post-Step-8 standalone cache self-check, in-process parallel hot-set prewarming, and a shader-compile loading-watchdog companion targeting reported RTX 4070 / 4070 SUPER cross-process PSO recompilation. **On your first launch after updating, if the window title shows shader-compilation progress, please wait until you enter 3D and do not close the game** — subsequent launches will be significantly faster once cached.
- **Unverified Notice**: Because the development machine lacks an NVIDIA GPU, **all NVIDIA cache-reuse, visual, and performance fixes remain unverified on NVIDIA hardware and await `0.0.4` feedback zips**.
- **Experimentation Risk Warning**: If you have a GeForce RTX 20 / 30 / 40 / 50 series GPU (driver ≥ 531.18) and wish to test and report feedback, you may try at your own discretion, but **usability and smooth performance are explicitly not guaranteed** — you may still encounter **visual artifacting, rendering corruption, black screens, multi-second freezes/stutters, loading timeouts, or crashes**.
- **Progress & Feedback**: Press `F9` in-game whenever you see rendering issues or severe frame drops, then click **Export Logs** in the launcher and submit the package in [Issues](https://github.com/Native-Game-S/doomsday/issues) (diagnostic logs may include local paths and memory excerpts — review before posting publicly, and **never upload original game files, saves, PSO caches, or translated assets**).

### 3. Intel / Other GPUs

- **Untested and unsupported.**

---

## Download & Usage Guide

1. Go to [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) and download the latest official release archive (currently [`v0.0.4`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.4), including `doomsday-0.0.4.zip` and `.sha256`). Verify the SHA-256 checksum and extract it into a standalone folder (**do not** extract inside your original game directory).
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
| **`doomsday-0.0.4`** (`seq=740`, [`v0.0.4`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.4)) | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | Byte-identical `tools/shader_compiler.exe` to `0.0.2`. |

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
