# doomsday — Native Windows D3D12 Port Public Repository

[简体中文](README.md) | **English**

> **What this is**: `doomsday` is an in-progress **native Windows D3D12 port**. No runtime compatibility layer or translator, no engine function hooks: the game executable is re-linked into a native program at build time, the console graphics platform layer is replaced wholesale with a native D3D12 implementation, and Xbox GFX10 shaders are translated offline by our own shader compiler to SM 6.6 DXIL (both Wave64 and Wave32 targets). Nothing is forwarded, translated, or emulated at runtime.
>
> **Status (`0.0.17a`)**: installable; 3D free roam, story missions, and driving work; **Targeted KBM Hotfix on top of `0.0.17`** (carries ONLY this single fix — native graphics runtime, shaders, PSO manifests, and relinked `doomsday.exe` are 100% unchanged from `0.0.17`), fixing the Chapter 1 Finale rapid-tap `[LMB]` struggle QTE (`321` behind-grapple white ring) unresponsive bug via native `ActionNode::DispatchInputEvent (0x041c6040)` event dispatch and a lossless `DigitalEdgeState` rapid-tap edge queue (verified at 10 Hz / 5 Hz on RX 9070; also restores melee combo input buffering; Xbox controller 100% untouched). Users on `0.0.17` skip ALL Steps 1–8 (zero recook, zero PSO re-prewarm) and only sync `doomsday_platform.dll`. Retains all `0.0.17` performance-closure gains (BUG #11 particle avalanche fix `19 → 62.2–66.8 fps`, 1% low command-recording optimizations, and PSO Hot-Seed Rounds 4+5 `G6SD0002` `3,251` keys with `0/0.0 ms` clean first-run `WORLD_ANCHOR` hits). Native 1440p 1:1 max quality (no upscaling): RX 9070 **`60.8–61.3 fps`** downtown (`city_1209` `16.32 ms` / `city_2148` `16.44 ms`, both `0` frames `>33.3 ms`) / **`55.8 fps`** driving (`17.91 ms`) / `72.75 fps` opening regression (`0` frames `>33.3 ms`); RTX 4060 Ti 16 GB (measured on `0.0.15`; not re-tested on `0.0.17a`) clean first run **`25.8 fps`** downtown (`25.3 fps` warm). Hardware verified on real machines so far: **AMD RX 9070 16 GB (Win11)**, **AMD RDNA2 `0x13C0` (Win11, exact `32.0.21045.35002` driver full `96,375/96,375` Step 8 prewarm verified)**, and **NVIDIA RTX 4060 Ti 16 GB (Win10 22H2)**. Roadmap: general performance optimization -> fine-grained graphics options & settings UI -> 8 GB VRAM / older-architecture support (see System Requirements). Per-release notes are below.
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

## Release Notes (`0.0.17a`)

### doomsday 0.0.17a Targeted KBM Hotfix (Built on `0.0.17`, Only 1 Fix, Zero Recook / Zero Re-Prewarm)

- **Chapter 1 Finale Rapid-Tap `[LMB]` Struggle QTE Fix (P0, Xbox Controller 100% Untouched)**:
  - **Native `ActionNode::DispatchInputEvent (0x041c6040)` Dispatch**: RAGE's struggle meter state machine (`0x04672fa0 → 0x04673b10`) and melee combo input buffer (`cb3 @ 0x04639240`) consume native action event callbacks (`cb1 @ 0x046558a0`, `cb2 @ 0x046558c0`, `cb3`) rather than polling `GetCurVal()`. Added generic zero-whitelist event dispatch adhering strictly to each `SimpleBinding`'s native trigger mode (`mode == 3` rising-edge-only 1:1 counting; `mode == 6` continuous while-down);
  - **Lossless `DigitalEdgeState` Rapid-Tap Edge Queue**: Prevents 10+ Hz rapid clicks or inter-frame `up+down` cycles from collapsing into a continuous `1.0` without a release tick, while preserving uninterrupted continuous holds (aim/fire/sprint/hold-to-exit);
  - **RX 9070 Chapter 1 Finale Verification**: On the live black-mask behind-grapple `[LMB]` ring (`321 INPUTHC_0xadeaf48c`), 10 Hz / 5 Hz LMB rapid-tapping dispatches 1:1 rising edges (`321:78`), fills the ring to ~75% within +1 s, breaks free, and counters to win (paired continuous-hold control fired `0` repeated `321` edges in segment 1 and left the ring empty at +1.9 s, falling back solely to the engine's slower native hold rate); zero regressions in melee, pause, or free roam.
- **Zero-Recook Incremental Upgrade**:
  - Only `assets/doomsday_platform.dll` and the launcher/guide changed (`doomsday_native.dll`, shaders, PSO manifest, and `doomsday.exe` have zero diff vs `0.0.17`). Users upgrading from `0.0.17` automatically skip **all Steps 1–8** (zero recook, zero PSO re-prewarm) and launch immediately.
- **Known Issues (Honest Status, Unchanged from `0.0.17`)**:
  - At 2560×1440 1:1 max settings, RX 9070 steady-state measurements are `city_1209` **`16.32 ms (61.27 fps, 0 >33.3 ms)`**, `city_2148` **`16.44 ms (60.82 fps, 0 >33.3 ms)`**, and `drive_real` **`17.91 ms (55.84 fps, 2 >33.3 ms)`** — **`drive_real` average and 3-route 1% low ratios (`1.48×–1.63×`) remain above target**;
  - Exact story checkpoints for **BUG #11** and **KBM `#12/#14/#16`** plus **320 Hz + driver overlay** environments await player confirmation; remote **RTX 4060 Ti** was not re-tested for `0.0.17a`;
  - Experimental 3/4-slot in-flight ring toggle remains OFF by default.

### Previous Release Summary (`0.0.17`)

- **Performance Closure: BUG #11 Particle Avalanche Fix, 1% Low Recording Tail Optimization, and PSO Hot-Seed Rounds 4+5 `G6SD0002`**:

- **BUG #11 (P0) Chase-Zone Particle Avalanche Frame-Drop Fix**:
  - **Native `PcProgram +0x27` ABI Layout Fix**: Reordered `PcProgram` so `root_const_words` sits back at native byte `+0x27`, fixing unpatched RAGE particle dispatchers skipping `emitter_slot` root constants and piling all active GPU particle emitters into `slot 0` (ghost-particle avalanche);
  - **RX 9070 1440p 1:1 Verification**: Restored `mark_004` concrete bridge from `19 fps` to **`62.2–66.8 fps`** (`14.98 ms`, `1% low 20.78 ms`, `0` frames `>33.3 ms`) and `mark_003` palm bushes to **`65.1 fps`** (`15.36 ms`, `1% low 19.45 ms`, `0` frames `>33.3 ms`), cutting particle light-atlas compute `P95` by ~`97.5%`.
- **1% Low Command-Recording & Bubble Optimizations (Zero Quality/Resolution/RT Downgrade)**:
  - **Recording & Descriptor Hot-Path Slimming**: Added within-call contiguous/overlapping texture barrier mip/array coalescing (`-129` to `-321` barriers/frame), per-CL `ExecuteIndirect (sig, argbuf)` caching (`96.1%–98.3%` hit rate), and `CopyDescriptors` contiguous source-handle run coalescing (using `CopyDescriptorsSimple` for single-run tables);
  - **Bounded `dxr_geom_sidecar` Predecode LRU Guard**: Diagnosed `drive_real` motel far-LOD cycling exposing `37.5k` redundant sidecar re-decodes and added a bounded `hot_repeat` guard (immediately cleared on `Moderate+` VRAM pressure), plus raised buffer DMA batch cap to `1,024` and normal-pressure spare `DEFAULT` slabs to `2`;
  - **Measured Gains**: Same-session downtown `1% low` improved by **`-2.10 ms`** (`-2.33 ms` on `FRAME_TRACE`), `drive_real` redundant sidecar+zlib CPU cost (`2.003 ms/f`) dropped out of Top-30, and render-worker `>250 µs` sidecar stalls dropped `-67%`.
- **PSO Hot-Seed Rounds 4+5 (`G6SD0002` + Read-Only `shaders.rpf` Stage Borrowing)**:
  - Added recovered dynamic blueprint keys (`bp_id=74204`, etc.) for **`3,251`** built-in seed keys plus a compact zero-DXIL **`G6SD0002`** descriptor pack (`1,600` entries, `110,388 B`) with two-phase gated `DynPreloadRunner` borrowing missing stages on demand from read-only `shaders.rpf` under 5-layer verification (`4` PSOs / `22.3 KiB` / `0.11–0.18 ms`, `fail=0`);
  - **Clean First-Run Results**: **`0/0.0 ms`** `WORLD_ANCHOR fg_disk_hit` and `0` Class-B dynamic Gfx hits across all 12/12 RX 9070 runs (`newgame` `0/0.0 ms` total, `city_1209` clean S1 `gfx=0 / comp=0`), with `cold_compile=0 / load_miss=0 / fg_fresh_pso=0`.
- **Incremental Upgrade**:
  - Users upgrading from `0.0.16` automatically skip Steps 1–7 (~280 GB assets, all 789 movies, shaders, and `doomsday.exe` relink), sync updated runtime DLLs, and refresh Step 8 once for the updated PSO manifest to generate the 3,251-key seed and `G6SD0002` descriptor pack.
- **Known Issues (Honest Status)**:
  - At 2560×1440 1:1 max settings, RX 9070 3-run steady means are `city_1209` **`16.95 ms (59.01 fps, 0/3r >33.3 ms; r2 16.49 ms)`**, `city_2148` **`16.53 ms (60.51 fps, 2/3r >33.3 ms)`**, and `drive_real` **`17.85 ms (56.01 fps, 3/3r >33.3 ms)`** — **`drive_real` average and 3-route 1% low ratios (`1.48×–1.63×`) remain above target**;
  - Exact story checkpoints for **BUG #11** and **KBM `#12/#14/#16`** plus **320 Hz + driver overlay** environments await player confirmation; remote **RTX 4060 Ti** was not re-tested for `0.0.17`;
  - Experimental 3/4-slot in-flight ring toggle **`GTA6_EXP_INFLIGHT_2` remains OFF by default**.

### Previous Release Summary (`0.0.16`)

- **BUG #13 (P0) High-Speed City-Entry Stutter & Frame-Drop Fixes**:
  - **Adaptive 3D Concurrency & Core Isolation**: Background streaming decompression and memory prezero workers now adapt concurrency during active 3D gameplay and avoid main render cores so streaming spikes no longer starve rendering or audio threads;
  - **128 MiB Async Texture Staging Ring with Wraparound Reclamation**: Replaces blocking fallback uploads during heavy single-frame texture bursts (`fb_tot=0 / pool_miss=0`);
  - **32 GiB RAM Pressure Fix**: Eliminated false `MEM_PRESSURE` triggers on 32 GiB RAM systems when physical memory headroom is ample.
- **PSO Hot-Seed Round 3 (3,224 Built-in Keys, Zero Quality/RT Downgrade)**:
  - Added 10 heavy BUG #13 city-entry PSOs and 24 Nine1Nine club leaked keys into the built-in manifest (`pso_hot_seed_w64_v6.bin`: `3,224` keys);
  - Clean first-run measurements: post-anchor `fg_disk_hit` at Nine1Nine cut from **`28 / 30.1 ms`** to **`4 / 0.8 ms`** (`cold_compile=0 / load_miss=0`); RX 9070 1440p 1:1 max quality steady-state: `city_1209` **`62.8 fps`** (`15.92 ms`), `city_2148` **`61.0 fps`** (`16.41 ms`), `drive_real` **`57.0 fps`** (`17.55 ms`), with **`0`** frames `>33.3 ms` across all three routes.
- **Round 8 Native KBM Fixes (Xbox Controller 100% Untouched)**:
  - **Interactive Cutscene Hold `LMB`/`E` Unresponsive (`#12/#14`)**: `is_pause_menu_open` now queries native HUD pause/settings menu state instead of mistaking screen fades or active scripted scenes for the pause menu, while preserving normal `Esc` pause/resume;
  - **Handheld Photo / Notebook Inspect `X`/`Y` Unresponsive (`#16`)**: Unblocked inspect-mode actions while keeping freeroam `X`/`Y`/`Q`/`E` free of menu bleed.
- **Incremental Upgrade**:
  - Users upgrading from `0.0.15` automatically skip Steps 1–7 (~280 GB assets, all 789 movies, shaders, and `doomsday.exe` relink) and only sync updated runtime DLLs. Existing users may optionally re-run Step 8 once from the launcher to immediately refresh their `pso_hot_seed` to all 3,224 keys (fresh installs get it automatically).
- **Known Issues (Honest Status)**:
  - At 2560×1440 1:1 max settings, **`drive_real` average (`17.55–17.57 ms`) and the 3-route 1% low ratio (`1.36×–1.48×`; candidate regression `1.405×–1.460×`) remain above target**;
  - Not yet verified on physical **6-core / 12-thread CPUs** or **320 Hz + Adrenalin overlay** displays — awaiting player logs/feedback;
  - Exact story mission checkpoints for **`#12/#14/#16`** await live player confirmation; remote **RTX 4060 Ti** test machine was unavailable during the `0.0.16` release window;
  - Experimental 3/4-slot in-flight ring toggle **`GTA6_EXP_INFLIGHT_2` remains OFF by default**.

### Previous Release Summary (`0.0.15`)

- **Rounds 6 & 7 Native KBM Fixes (Xbox Controller 100% Untouched)**:
  - **Yacht Water-Cannon / Mixed-Aim Camera Rotation (`#4`)**: Fixed blocked background cameras stealing same-frame mouse deltas from active blended aim cameras, synced `ActionNode[6..11]` and stick fallbacks with zero double-rotation;
  - **Chapter 1 Finale Resist QTE & Melee Combat P0**: Bound `308 INPUT_MELEE_ATTACK_RESIST` to `[LMB]` (atomically mirrored with melee attack rebinds), allowed equipped melee weapons (`GROUP_MELEE`), unified melee block/counter (`315/316`) onto `Space` decoupled from `RMB` lock-on (`307`), fixed grapple turn (`325`) to `Ctrl`, and moved shove (`836/299/683`) to `R`;
  - **Stealth Grab (`#9-A`), Chuck's Weapon Shop `Q/E` (`#10`), and Bicycle/Motorcycle Bindings (`#5`)**: Fixed unarmed detection so `[LMB]` melee/stealth grab is no longer blocked while suppressing melee bleed when the phone is open; bound weapon-shop tab actions `453/454` (`Q/E`); decoupled bicycle/motorcycle pitch to `LShift/LCtrl` (`+Numpad8/5`), progressive front brake to `S`, rear brake to `Space`, bell to `E`, and hop to `J` with single-source prompt icons.
- **P0 Audio & Dynamic Glyph Fixes**:
  - **Eliminated Global Audio Silence (`#6/#9-B`)**: Fixed Opus `Reset`/`Close` queue purging and defensive `Open` work-slot reclamation matching the original state machine, eliminating queue-head deadlocks (verified across `12,518–20,824` rapid stream cycles on RX 9070 & RTX 4060 Ti with `err=0`, `orphan_ws=0`, `q_stuck=(0/0)`, `spatial skips=0`);
  - **Eliminated Phone/HUD Missing & Garbled Text (`#7`)**: Gave all writable dynamic mapped textures a persistent `UPLOAD` backing with dirty row-band copies batched at the head of `Q_DIRECT_0` for strict WAR/RAW ordering (phone messaging rows, chat detail pages, home notifications, and HUD glyphs render 100% intact).
- **Frame Pacing, Present Stutter & Clean-First-Run PSO Optimizations (Zero Quality/Resolution/RT Downgrade)**:
  - **Present Periodic-Stutter Mitigation (`#8`) & Fast-Mouse Mip-Thrash Fix**: Released `direct_queue_lock` before `Present`, removed the default `FRAME_LATENCY_WAITABLE_OBJECT` conflict with `ALLOW_TEARING`, suppressed redundant same-size `ResizeBuffers`, batched direct linear texture uploads, and extended out-of-frustum Mip retention under normal VRAM pressure (`-12.5 ms` 1% low and `-95%` `>25 ms` frames under 800°/s camera whips);
  - **PSO Writeback Fix & Built-in Hot-Seed Closure (`#1`)**: Replaced unbounded legacy `pso_hot_keys` with bounded versioned `G6HK0002`, raised hot-prewarm cap to `3,584`, added all 648 missing `CS_RaytracingResolve` shaders plus 503 dual-wave captured keys to the built-in manifest so clean first runs prewarm upfront (RX 9070 clean S1: `0` `WORLD_ANCHOR` foreground PSO hits, `61.1–61.8 fps` downtown / `56.5 fps` driving with `0` frames `>33.3 ms`; RTX 4060 Ti clean S1: foreground PSO load cut `1,838 → 66.9 ms`, `0` `>=20 ms` spikes, `25.8 fps` downtown at 1440p 1:1).
- **Incremental Upgrade**:
  - Users upgrading from `0.0.13` / `0.0.14` skip Steps 1–6 (~280 GB assets, all 789 videos, and shaders) and only re-run Step 7 (`doomsday.exe` relink, a few seconds). Existing users may optionally run Step 8 once from the launcher to immediately refresh their `pso_hot_seed` with all new built-in hot keys (fresh installs get it automatically).
- **Known Issues (Honest Status)**:
  - At 2560×1440 1:1 max settings, the **1% low frame-time ratio (`1.32×–1.52×` on RX 9070) remains above the `1.25×` target**;
  - Long-session stability on other **NVIDIA / AMD GPUs**, 320 Hz + Adrenalin overlay Present behavior, multi-hour audio endurance, and live yacht/bicycle/armed-melee playtesting await community feedback;
  - The experimental 3/4-slot in-flight ring toggle **`GTA6_EXP_INFLIGHT_2` remains OFF by default** (enabling adds +1 frame input latency and OFF delivers better 1% low);
  - A handful of late dynamically created blueprints (`bp_id >= 74,198`) and rare random traffic variants can still trigger a one-time short load on first encounter, after which bounded local hot-key writeback prewarms them automatically on the next session.

### Previous Release Summary (`0.0.14`)

- **Round 5 Native KBM Fixes**: Fixed non-pause 3D in-game menu gating (safehouse bed Sleep `X`, Phone Reminders `X`, Weapon Wheel `E/Q`, wardrobe/shop with zero Pause/Map regression) and added billiards cue aiming via mouse delta + keyboard (`A/D`, arrows) with zero snap-back.

### Previous Release Summary (`0.0.13`)

- **RDNA2 `32.0.21045.35002` Pixel-Shader Prewarm Crash Fix + Descriptor Tail-Frame Optimization (Zero Quality Downgrade)**: Added `opt.rs::guard_sunk_input_sample_coords()` (IEEE-754 bit-exact `fadd -0.0`) passing full `96,375/96,375` prewarm on RDNA2 `.35002`; landed compact `P380` static pool and in-place L2-hot dynamic slot reuse (`-44%–48%` new descriptors/frame; RX 9070 1440p `60.8–61.4 fps` downtown; RTX 4060 Ti 1440p `24.9 fps` downtown / `20.3 fps` driving).

### Previous Release Summary (`0.0.12`)

- **RX 6000 / RDNA2 PBQP Prewarm Crash Fix + 60 fps Performance Breakthrough + Experience Fixes**: Preserved uniform `getDimensions` handles inside explicit waterfall loops offline + added Step 8 SEH blackbox capture; added `dag_collapse.rs` (`CS_ScreenProbes_ActivateRays -92%`), completed GPU wait elision, and main-thread physical Core 0 isolation (RX 9070 1440p downtown broke `60 fps`); fixed opening Logo 5.75× speedup, 44.1 kHz audio tearing (`0` skips), and cross-zone `MEM_PRESSURE` stutter spikes.

### Previous Release Summary (`0.0.11`)

- **Round 4 Native KBM & Low-Frame Tail-Latency Optimization (Zero Quality Downgrade)**: Fixed phone `Backspace` step-back/exit (`Esc` closes phone without opening Pause); fixed 13 misaligned Xbox fallback prompt icons onto a single source of truth; added async texture streaming, pooled resources/allocators, and background geometry pre-decoding (RX 9070 1440p 1:1 `1% low` `-4.5%–18.9%`, `>25 ms` slow frames `-36%–99%`).

### Previous Release Summary (`0.0.10`)

- **Five Targeted Native KBM Fixes**: Fixed safehouse hold-`Esc` TV quit accidentally triggering Rest (requires key release across prompt transitions while preserving short-tap `Esc` pause); added unified Hold-to-Rise / Release-to-Fall keyboard/mouse control for lockpicking and car hotwire/ignition (leaving Xbox controller sticks untouched); fixed incoming-call banner and focus-change input lockouts; fixed `TAB` weapon wheel exposing the OS cursor (keeps cursor hidden/clipped with zero camera whip on release).

### Previous Release Summary (`0.0.9`)

- **Higher Frame Rates & Smoother Frame Pacing (Zero Quality/Resolution/RT Downgrade)**:
  - Further optimized CPU main-thread multi-core scheduling, render-thread recording hot paths, and offline Wave32 shader lowering (~995K fewer Wave32 DXIL instructions), improving average frame rate and cutting slow frames across city and driving routes;
  - **1:1 Native Max Quality (No Upscaling)**: AMD RX 9070 16 GB (Win11) 1440p downtown roaming ~**`56–57 fps`**, driving ~**`52–53 fps`** (`0` frames `>33.3 ms`) with markedly improved 1% low; NVIDIA RTX 4060 Ti 16 GB (Win10 22H2 + i5-12490F) cuts async compute (`Q_COMPUTE`) time by ~**`24%`** and key batch-cull Compute passes by **`37%–98%`**, bringing 1440p driving to ~`50.8 ms` (~`19.7 fps`, 1080p driving ~`25.3 fps`) and 1440p downtown to ~`23.7–24.1 fps`, while halving minor downtown 6-core audio skips (`<0.4%`, `0` in cutscenes & driving).
- **VRAM Access Optimization for Non-Resizable BAR NVIDIA Systems**:
  - On systems without Resizable BAR enabled, high-frequency compute buffers (such as `CS_InstanceRotationFixup`) now reside directly in native local VRAM with batched synchronization instead of slow PCIe system memory, reducing affected compute passes by up to **`95%`**.
- **Fixed First-Run Crash After Shader Updates on NVIDIA**:
  - Fixed a crash where compiling updated shaders for more than 30 seconds during first load could be erroneously terminated by the legacy console 30-second heartbeat timeout.
- **Incremental Upgrade & Hardware Scope**:
  - Existing `0.0.8` users automatically skip ~280 GB of translated assets, all 789 movies, and executable relinking, updating only shaders and PSO prewarm;
  - Verified hardware remains **AMD RX 9070 16 GB (Win11)** and **NVIDIA RTX 4060 Ti 16 GB (Win10 22H2)**; 12 GB VRAM minimum (RX 6000+ / RTX 20+), 16 GB VRAM recommended; 8 GB VRAM / older-architecture adaptation and graphics quality options remain on the roadmap; other AMD/NVIDIA models are not yet individually verified and Intel GPUs are unsupported.

---

## System Requirements (as of `0.0.17`)

> **Honest Compatibility Notice**: All hardware and platform compatibility statements below reflect actual testing as of the **`0.0.17`** (`v0.0.17`) release, without exaggeration or omitted limitations.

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

- **Verified Hardware**: Complete 3D gameplay testing has been performed on an **AMD Radeon RX 9070 16 GB** at 2560×1440 native maximum quality (1:1 render scale, no upscaling, uncapped framerate): ~60–73 fps in opening/light scenes, **59.0–60.5 fps** downtown open-world roaming (single runs up to `60.7–61.3 fps`, `0/3r` frames `>33.3 ms` on `city_1209`), **56.0 fps** (`17.85 ms/frame`) while driving, and **65.1–66.8 fps** (`0` frames `>33.3 ms`) on `#11` `mark_003`/`mark_004`; full `96,375/96,375` Step 8 PSO prewarm compilation has also been verified on RDNA2 hardware (`0x13C0`, exact `32.0.21045.35002` driver).
- **Architecture & Driver Requirements**: Requires DXR 1.1, Mesh Shaders, D3D12 Enhanced Barriers, Shader Model 6.6, and a 1,000,000-descriptor View Heap (AMD Radeon RX 6000 / RX 7000 / RX 9000 Series; Adrenalin 23.2.1 minimum, latest stable release strongly recommended; `0.0.12–0.0.13` fix both AMD RX 6000 / RDNA2 Step 8 prewarm compiler crashes offline; RX 5000 and older lack DXR 1.1 and Mesh Shaders). **Other discrete AMD GPU models have not yet been individually benchmarked in 3D.**
- **OS & Agility SDK**: Requires 64-bit Windows 10 2004 (19041)+ or Windows 11 (Win11 22H2+ recommended). The release package bundles Microsoft's official redistributable D3D12 Agility SDK (`d3d12/D3D12Core.dll` 1.621.0), loaded automatically whenever the driver supports D3D12 Enhanced Barriers.
- **VRAM & 8 GB GPU Warning**:
  - Measured local VRAM usage in `0.0.3` (zero quality downgrade) on RX 9070 16 GB at 2560×1440 native 1:1 max settings: **~6.7–7.0 GiB** in opening/vegetation scenes and **~7.1–7.7 GiB** during driving/downtown roaming, with genuine post-peak release across zone changes. Therefore **12 GB VRAM is the minimum and 16 GB+ is recommended**.
  - **8 GB VRAM GPUs (e.g., RX 9060 XT 8 GB) remain below the minimum specification**: dense downtown and multi-zone unload scenes at 1440p default max settings still exceed an 8 GB card's usable local budget by **~0.6–1.4 GiB**, which can spill into shared system memory/pagefile and cause stuttering or forced memory-protection termination (`0xDEAD0001`). The game does not automatically downgrade quality; 8 GB VRAM users may try selecting 1080p and sharing `F9` `mem_ledger.txt` snapshots.
- **System RAM**: Measured 3D steady-state working set in `0.0.3` is **~7.8–9.5 GiB** (~10.4 GiB after 10 min multi-zone traversal) with steady virtual commit of **~17.6–20.0 GiB** (10-min peak ~24.7 GiB). **16 GB RAM is the minimum and 32 GB+ is recommended** (16 GB users should keep ≥ 16 GB system pagefile enabled and close heavy background applications).

### 2. NVIDIA GPUs (Verified on RTX 4060 Ti 16 GB through `0.0.15`)

- **Verified Hardware**: End-to-end verified on **NVIDIA GeForce RTX 4060 Ti 16 GB + Intel Core i5-12490F + Windows 10 22H2 (Driver 560.94)**: ped clothing/skin black blotches & face masks are eliminated, clean Step 8 + clean-first-run built-in PSO hot-seed prewarm passes (`PASS_FAST 60/60`, total foreground PSO load `66.9 ms`, zero `>=20 ms` spikes, `cold_compile=0`), cutscenes run at exact `1.00×`, and local VRAM stays at `~6.4–7.9 GiB`.
- **Honest 1:1 Native Max-Quality Performance**: At 1:1 native render scale (no upscaler, full hardware RTGI + RT reflections, Series X max quality), RTX 4060 Ti 16 GB open-world steady-state measures **~28–32 fps (city) / ~25 fps (driving) at 1080p, 25.3–25.8 fps (`38.81–39.52 ms`, city) / ~20.3 fps (driving) at 1440p, and ~12–14 fps at 4K** (1440p max settings remain primarily bound by 128-bit VRAM bandwidth). Mid-range NVIDIA GPUs are recommended to run 1080p for now; graphics quality options and further optimization remain on the roadmap.
- **Other Models**: Other GeForce RTX 20 / 30 / 40 / 50 models (driver ≥ 531.18) have not yet been individually tested. Press `F9` in-game if you encounter issues, click **Export Logs**, and share feedback in [Issues](https://github.com/Native-Game-S/doomsday/issues) (review logs for local paths before posting publicly, and **never upload original game files, saves, PSO caches, or translated assets**).

### 3. Intel / Other GPUs

- **Untested and unsupported.**

---

## Download & Usage Guide

1. Go to [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) and download the latest official release archive (currently [`v0.0.16`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.16), including `doomsday-0.0.16.zip` and `.sha256`). Verify the SHA-256 checksum and extract it into a standalone folder (**do not** extract inside your original game directory).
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
| `doomsday-0.0.8` (`seq=766`, [`v0.0.8`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.8)) | `35701B82BA63589A3B4F295EF7BB2B8DC092A51E16D2A57DD5C32B489181B94D` | [`shader-compiler-c76541a`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c76541a) | Cross-vendor offline passes (OPT2–OPT4): Wave32 static-safe `max_min`/`fract` & signed-zero-insensitive pruning, enhanced `lane_pairs` guard sinking / dead-half skip / uniform single-evaluation, and dynamic `setMeshOutputCounts` with redundant prologue `emitIndices` elimination across all 8,765 Mesh Shaders. |
| `doomsday-0.0.9` (`seq=780`, [`v0.0.9`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.9)) | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | General Performance Optimization R2: deep Wave32 `lane_pairs` compiler passes (`mask_bits`/`waveAnyTrue` collapsing, native SM 6.6 `wave_section` lowering, dominator-tree `phi` & partial-use guarded-select sinking `sink_guarded_selects`, `-995,323` Wave32 instructions). |
| `doomsday-0.0.10` (`seq=783`, [`v0.0.10`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.10)) | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | Byte-identical `tools/shader_compiler.exe` to `0.0.9`. |
| `doomsday-0.0.11` (`seq=803`, [`v0.0.11`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.11)) | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | Byte-identical `tools/shader_compiler.exe` to `0.0.9`. |
| `doomsday-0.0.12` (`seq=822`, [`v0.0.12`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.12)) | `4F3DD6085ED9F7BF93ABEEE632C7BB5C75339E2136053702AE15B772AD352441` | [`shader-compiler-c0b1781`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c0b1781) | Added generic self-verifying pure-read decision-DAG collapsing pass (`dag_collapse.rs`) and explicit waterfall-loop `getDimensions` uniformity preservation (`opt.rs::localize_heap_handles()`, fixing AMD RX 6000 / RDNA2 driver PBQP prewarm crashes offline). |
| `doomsday-0.0.13` (`seq=831`, [`v0.0.13`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.13)) | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | Added pixel-shader non-entry-only `loadInput.f32` implicit-derivative sample coordinate guard (`opt.rs::guard_sunk_input_sample_coords()`, IEEE-754 bit-exact `fadd -0.0`), fixing AMD RDNA2 driver `32.0.21045.35002` Step 8 prewarm `amdxc64+0xcdef1c` null-dereference crashes offline. |
| `doomsday-0.0.14` (`seq=836`, [`v0.0.14`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.14)) | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | Byte-identical `tools/shader_compiler.exe` to `0.0.13`. |
| `doomsday-0.0.15` (`seq=868`, [`v0.0.15`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.15)) | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | Byte-identical `tools/shader_compiler.exe` to `0.0.13`. |
| **`doomsday-0.0.16`** (`seq=881`, [`v0.0.16`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.16)) | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | Byte-identical `tools/shader_compiler.exe` to `0.0.13`. |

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
