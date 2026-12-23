# doomsday — Windows 原生 D3D12 移植公开仓库

**简体中文** | [English](README.en.md)

本仓库是 `doomsday`（Xbox Series 版原生 Windows / D3D12 移植项目）的公开仓库，包含三部分内容：

1. **开源启动器 UI 壳**（[`tools/installer/`](tools/installer/)，**MIT 许可**）：WPF 单文件安装与启动器界面、硬件/磁盘检测、转译调度封装、分辨率与原生键鼠偏好管理、GitHub Releases 自动更新模块与独立回归测试。
2. **GPL-3.0 离线着色器编译器完整对应源码**（[`tools/shader_compiler/`](tools/shader_compiler/)，**GNU GPL v3.0**）：独立外部命令行工具 `shader_compiler.exe` 及其 GFX10.3 → SM 6.6 DXIL 翻译库 `gfx10_dxil`。
3. **可转译的二进制发布包**（见 [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases)）：包含完整可运行的启动器、原生运行库与离线转译工具链，玩家自备合法原版文件即可在本地完成转译并游玩。

> **开源边界说明**：本项目仅开源上述启动器 UI 壳（`tools/installer/`）与依法必须公开的 GPL-3.0 `tools/shader_compiler/` 对应源码。**核心原生运行库（`doomsday_native.dll`、`doomsday_platform.dll`）与离线转译工具链（`rpf9_cooker`、`bink_cooker`、`pe_relinker`、`pso_prewarm`、`adapter_probe`、`xm_c.dll` 等）为闭源组件**，仅随 GitHub Releases 发布包以二进制形式分发，本仓库不包含其源码。
>
> **免责与资产边界声明**：本仓库与 GitHub Releases 发布包均**不包含任何游戏原始文件、受版权保护的游戏资产、密钥或已转译资产**；使用者须自备合法的 Xbox Series 原版文件（版本 `1.0.2.1`）。

---

## 更新公告（`0.0.2`）

### doomsday 0.0.2 更新公告

- **针对 NVIDIA 显卡修复角色说话不张嘴及部分人物小黑块、区块异常问题**：重构离线着色器 16-bit 整数类型化缓冲语义、Wave32 跨半波描述符读取与精简多余跨通道广播（注：开发机无 NVIDIA 真卡，实际改善效果须待 N 卡玩家升级至 `0.0.2` 后实机确认）。
- **修复部分载具与驾驶场景下的偶发闪退**：修复相关计算着色器并发读写数据损坏导致的闪退问题。
- **降低 F9 常驻回放录屏的显卡负担并按显存容量自适应管理光追缓存**：常驻回放视频默认改用硬件缩放至 720p / 30fps（菜单与暂停画面不编码），F9 截图继续保持原生分辨率无损清晰度；光追静态 BLAS 缓存按显卡显存预算自适应调节以缓解 12 GB 显卡显存压力。
- **改进反馈导出（零额外操作）**：游玩中看到说话不张嘴、人物小黑块、花屏或明显掉帧，直接按 `F9` 标记即可；退出后在启动器点「导出日志」，将自动打包原始分辨率截图、720p 回放视频与显卡耗时明细快照（如出现持续低帧也会自动采集耗时快照，无需配置任何参数）。
- **延续提醒**：NVIDIA 显卡当前仍处于适配阶段，仍可能出现加载超时、数秒级卡顿、花屏或显示异常；**8 GB 显存低于最低配置（12 GB）且尚未完成适配**，高分辨率下可能卡顿或退出（可尝试改选 1080p）；`0.0.1` 启用的 1 ms 高精度系统时钟对 42 FPS 锯齿的改善仍待干净系统实测确认。
- **升级方式**：`0.0.1` 及旧版在启动器点「检查更新 / 重启更新」即可自动升级，也可下载整包解压覆盖启动器目录（存档与偏好保留；仅需按提示自动补跑着色器、预热与重链接，原版文件校验、贴图与视频会自动跳过；反馈时切勿上传任何游戏原件或存档）。

---

## 配置要求（以 `0.0.2` 时点为准）

> **诚实说明**：以下硬件与系统兼容性结论均以当前正式发布版本 **`0.0.2`**（tag `v0.0.2`）的实测状态为准，不夸大、不隐瞒已知限制。

### 配置一览

| 项目 | 最低配置 | 推荐配置 |
|---|---|---|
| **操作系统** | 64 位 Windows 10 2004 (19041)+<br>（须显卡与驱动支持 D3D12 增强屏障；Win10 尚未实机验证） | 64 位 Windows 11 22H2 / 24H2+ |
| **处理器** | 支持 AVX2 / FMA / F16C / BMI1 / BMI2 / ADX / LZCNT / AES-NI / PCLMULQDQ / MOVBE / POPCNT / SSE4.2（Intel 6 代+ / AMD Ryzen 1000+） | 6 核 12 线程及以上现代 CPU<br>（AMD Zen 2+ 自动启用原生优化路径） |
| **显卡（当前可玩）** | **AMD** RX 6000 系列+（12 GB 显存，支持 DXR 1.1 / Mesh Shaders / Enhanced Barriers / SM 6.6） | **AMD** RX 7000 / RX 9000 系列（16 GB 显存；**RX 9070 16 GB 实测通过**） |
| **显存** | **12 GB**（8 GB 显存低于最低配置、尚未适配） | **16 GB 及以上** |
| **系统内存** | **16 GB**（须保留 ≥ 16 GB 系统页面文件并关闭高内存后台程序） | **32 GB 及以上** |
| **硬盘空间** | 转译目标盘预留 **≥ 320 GB** 可用空间（完整产物约 280–290 GB，强烈建议 SSD） | 非系统盘 NVMe SSD，预留 ≥ 320 GB |
| **操控外设** | 免手柄原生键鼠 / Xbox 手柄（XInput） | 原生键鼠 + Xbox 手柄无缝共存 |

### 1. AMD 显卡（当前可玩）

- **实机验证型号**：目前仅在 **AMD Radeon RX 9070 16 GB** 上完成完整 3D 实机验证（2560×1440 最高画质、内部渲染比例 1:1、无升采样、不锁帧），开场与轻载场景约 60–70 fps，开放世界市区漫游实测约 44–58 fps。
- **硬件与驱动要求**：需支持 DXR 1.1、网格着色器（Mesh Shaders）、D3D12 增强屏障（Enhanced Barriers）、Shader Model 6.6 与百万级视图堆（对应 RX 6000 / RX 7000 / RX 9000 系列，驱动最低 Adrenalin 23.2.1，强烈推荐最新正式版；RX 5000 及更早显卡不支持 DXR 1.1 与网格着色器）。**除 RX 9070 16 GB 外的其它 AMD 型号尚未实机测试。**
- **系统与 Agility SDK**：要求 64 位 Windows 10 2004 (19041)+ 或 Windows 11（推荐 Win11 22H2+）。发布包已随带微软官方可再分发 D3D12 Agility SDK（`d3d12/D3D12Core.dll` 1.621.0），在驱动支持 D3D12 Enhanced Barriers 的环境下自动加载。
- **显存要求与 8 GB 显存警示**：
  - 2560×1440 最高画质 1:1 下实测本地显存占用：开场/轻载约 **7.5–8.2 GiB**，市区步行/驾驶/长时漫游约 **8.6–9.9 GiB**；因此**显存最低 12 GB、推荐 16 GB+**。
  - **8 GB 显存显卡（例如 RX 9060 XT 8 GB）低于最低配置、尚未适配**：在 1440p 默认最高画质下会超出本地显存预算并溢出至系统共享内存/页面文件，可能导致卡顿、画面异常，或被内存保护机制终止退出（`0xDEAD0001`）。本程序不会自动降质；8 GB 显存用户可尝试在启动器下拉框改选 1080p，但不保证稳定运行。
- **内存要求**：3D 稳态物理内存约 **10.7–13.1 GiB**，虚拟内存提交峰值约 **22.5–24.6 GiB**。**最低 16 GB、推荐 32 GB+**（曾见 8 GB 显存 + 16 GB 内存机器因显存溢出后提交超限被内存保护终止；16 GB 内存用户请确保系统页面文件 ≥ 16 GB 并关闭浏览器等高内存占用程序）。

### 2. NVIDIA 显卡（适配中：尚未完成实机验证，不保证可用）

- **当前状态**：在 **`0.0.2`** 时点，部分 NVIDIA 显卡（如 RTX 4070）反馈已可进入 3D 世界，但仍存在画面异常与性能问题；不同型号或驱动下亦可能仍出现加载超时或数秒级卡顿。
- **`0.0.2` 已合入改动与未验证声明**：本版本合入针对 RTX 4070 反馈的角色说话不张嘴、人物小黑块/区块异常的离线着色器与描述符修复、720p/30fps 轻量 F9 回放录屏、显存自适应光追缓存，以及 F9/持续低帧自动显卡耗时快照。但因开发机无 NVIDIA 真卡，**所有 N 卡画面与性能修复均尚未在 NVIDIA 真卡上验证，实际效果须待 N 卡玩家升级后实测确认**。
- **自行测试风险提示**：如果你使用 GeForce RTX 20 / 30 / 40 / 50 系列（驱动 ≥ 531.18）并愿意升级体验与反馈，可自行测试，但**明确不保证可用或流畅**，过程中仍可能出现**花屏、显示错误、黑屏、数秒级卡顿/冻结、加载超时或闪退**。
- **进展与反馈**：游玩中遇到异常或明显掉帧直接按 `F9`，退出后在启动器点「导出日志」，欢迎在 [Issues](https://github.com/Native-Game-S/doomsday/issues) 提交反馈包协助定位（反馈日志可能包含本机路径与内存片段，公开上传前请先自检隐私，**切勿上传任何游戏原件、存档、PSO 缓存或已转译资产**）。

### 3. Intel / 其它显卡

- **未测试，不支持**。

---

## 下载与转译使用说明

1. 前往 [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) 下载最新正式发布包（当前为 [`v0.0.2`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.2)，含 `doomsday-0.0.2.zip` 与 `.sha256` 校验文件），核对 SHA-256 后解压到任意独立目录（**不要**解压到游戏原件目录内）。
2. 双击 `doomsday启动器.exe`，依次指定：
   - **游戏本体位置**：你合法自备的 Xbox Series 原版文件目录（版本 `1.0.2.1`，程序对其严格只读）；
   - **游戏转译目录**：独立、可写、剩余空间 **≥ 320 GB** 的固态硬盘目录（例如 `E:\doomsday`）。
3. 点击 **开始转译**，启动器将调用发布包内附带的离线转译工具链（含开源 GPL-3.0 `tools/shader_compiler.exe` 与闭源离线工具）完成本地 8 步转换与 PSO 预热；完成后点击 **开始游戏** 即可启动。
4. 详细操作表（原生键鼠 / Xbox 手柄 / `F9` 标记 / `F10` 性能监控 OSD）与常见故障排查见发布包根目录随附的 `使用教程.txt` 及启动器内「操作表与配置要求」弹窗。

> **更新通道说明**：本仓库源码编译出的公开版启动器默认检查 GitHub Releases 更新清单（`https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json`）；也可通过启动参数 `--update-feed <url>` 或环境变量 `GTA6_UPDATE_FEED` 覆盖。自动更新仅替换启动器目录的少量文件，绝不触碰约 290 GB 的游戏转译目录与用户偏好设置。

---

## 许可与隔离边界

本仓库与二进制发布包的完整许可划分见根目录 [`LICENSE`](LICENSE) 与 [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt)：

- **启动器 UI 壳（`tools/installer/`）—— MIT License**：
  - 仅覆盖 `tools/installer/` 下的启动器界面与测试源码（完整条款见根 [`LICENSE`](LICENSE) 第 1 节）。
- **离线着色器编译器（`tools/shader_compiler/`）—— GNU GPL v3.0**：
  - 仅限 `tools/shader_compiler/` 子目录，包含独立批量着色器编译器 `shader_compiler`（`src/main.rs`）及其翻译库 `gfx10_dxil`（衍生自 GPL-3.0 上游项目 VIctory / larp `crates/victory-shader`）。
  - 完整 GPL-3.0 正文见 [`tools/shader_compiler/LICENSE`](tools/shader_compiler/LICENSE)，上游署名、显著修改摘要与对应源码说明见 [`tools/shader_compiler/NOTICE`](tools/shader_compiler/NOTICE)。
  - 在发布包中，`tools/shader_compiler.exe` **仅作为独立外部命令行子进程运行**，不静态或动态链接入任何其它二进制，也不共享进程地址空间。
- **发布包内其余闭源二进制组件（专有许可 / All Rights Reserved）**：
  - 包括 `assets/doomsday_native.dll`、`assets/doomsday_platform.dll`、`tools/rpf9_cooker.exe`、`tools/bink_cooker.exe`、`tools/pe_relinker.exe`、`tools/pso_prewarm.exe`、`tools/adapter_probe.exe`、`tools/xm_c.dll` 等，**不含任何 GPL-3.0 衍生源码或 Copyleft 依赖**。仅限个人非商业使用，未经许可禁止修改、反编译、商业利用或二次再分发。
- **第三方许可与微软可再分发组件**：
  - 全部宽松许可依赖（MIT / Apache-2.0 / Unlicense）与微软官方可再分发二进制（`tools/dxil.dll`、`d3d12/D3D12Core.dll` Agility SDK `1.621.0`）声明见 [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt)。

---

## 从源码构建与测试

### 1. 启动器 UI 壳（`tools/installer/`，MIT）

环境要求：64 位 Windows + 系统内置 `.NET Framework 4.8`（`csc.exe` 与 WPF 程序集，无需安装 Visual Studio）。

#### 独立编译 `doomsday启动器.exe`（GitHub 公开版更新源）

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

#### 运行公开版启动器编译与独立回归测试

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\installer\tests\run_launcher_tests.ps1
```

该脚本会以 `/warnaserror+ /define:GITHUB_RELEASE` 编译启动器 UI 壳，并运行 `tools/installer/tests/LauncherRegressionTests.cs` 中的全部独立用例（无需闭源转译工具二进制）。

---

### 2. 离线着色器编译器（`tools/shader_compiler/`，GNU GPL v3.0）

环境要求：Windows x64 + Rust 工具链（`edition = "2024"`，`x86_64-pc-windows-msvc`；支持 `--offline --locked` 离线可复现构建）。

#### 构建 `shader_compiler.exe`

```powershell
cargo build --release --locked -p shader_compiler
```

构建产物位于 `target/release/shader_compiler.exe`。离线签名与校验需要 Windows SDK 可再分发组件 `dxil.dll`（位于工具同目录或 Windows SDK 安装路径）。

#### 运行测试

```powershell
# CLI crate 测试
cargo test --release --locked -p shader_compiler

# 新增离线 Pass 专项单测（ExecuteIndirect、Wave32 等价性、16-bit 整数类型化缓冲与倒数精度/Wave32 uniform 折叠）
cargo test --release --locked -p gfx10_dxil ei_fold
cargo test --release --locked -p gfx10_dxil wave32_equiv
cargo test --release --locked -p gfx10_dxil typed_int
cargo test --release --locked -p gfx10_dxil refine_rcp_nearest
cargo test --release --locked -p gfx10_dxil wave32_uniform_table

# 全量翻译库单元测试（默认在无外部原盘资产时跳过依赖 shaders.rpf 的用例；
# 注：26 项遗留上游 valu_tests / wave64_tests 仍沿用旧根输入布局，
# 其余核心 IR / 优化 / 光追 / 时间化 / Wave32 / EI Pass 单测均通过）
cargo test --release --locked -p gfx10_dxil
```

如需运行依赖只读原版 `shaders.rpf` 的离线光追着色器校验用例，可通过环境变量指定路径：

```powershell
$env:GTA6_SHADERS_RPF = "path\to\shaders.rpf"
cargo test --release --locked -p gfx10_dxil rayquery_gi_tests
```

---

## 二进制发版与对应源码 Tag 对照表（GPL-3.0 §6）

每个对外分发包中包含的独立 GPL-3.0 工具 `tools/shader_compiler.exe` 均可精确对应到本仓库中的源码标签：

| 分发包版本 | 包内 `tools/shader_compiler.exe` SHA-256 | 对应源码 Tag | 说明 |
|---|---|---|---|
| `doomsday-04b9953`（`seq=670`） | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | 与 `04b9953` 编译期代码一致；`7ee48bd` 仅移除 `#[cfg(test)]` 单测中的本机路径，零改动发布版编译器代码。 |
| `doomsday-ab6962c`（`seq=676`） | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | 同上，`tools/shader_compiler.exe` 逐字节一致。 |
| `doomsday-fe9a88b`（`seq=680`） | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | [`shader-compiler-7ee48bd`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7ee48bd) | 引入随包 D3D12 Agility SDK 1.621.0，`tools/shader_compiler.exe` 逐字节未变。 |
| `doomsday-fe9eb24`（`seq=685`） | `46607B6FF56F8969FFECB02117633AD4A8AC22AD214A0EFA1B9F75A809802140` | [`shader-compiler-ff93564`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-ff93564) | 合入 Wave32 通用 lane-pair 降级与 barrier 前 early-out 剥离（`lane_pairs.rs`、`wave32_audit.rs`、`wave32_equiv_tests.rs`）。 |
| `doomsday-bf4b935`（`seq=695`） | `8093F9530B85E85533F7F3C5E4F4D1048E6DC5C8B8D842C160FBB2EADC8074BD` | [`shader-compiler-56d553e`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-56d553e) | 新增 `ei_fold::ProducerMeshTessCalcChunkOffsets` 修复间接 `DispatchMesh` 参数 `(X,0,0) -> (X,1,1)`（修复岩石与地面发黑）。 |
| `doomsday-0.0.1`（`seq=723`，[`v0.0.1`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.1)） | `3F9D44D0E2CA2FBA578504DC78FC750572C679CF4305DFA0CDC12C9499882476` | [`shader-compiler-7fc4f72`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-7fc4f72) | 补全 4K `>65535` 派发折叠、`tileY` 9-bit 位宽扩宽并修复 `lane_pairs.rs` Wave32 漏调 `apply_ei_fold`（修复 4K 底部光斑与 4K 派发）。 |
| **`doomsday-0.0.2`**（`seq=730`，[`v0.0.2`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.2)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | 新增 16-bit 整数类型化缓冲通道（`typed_int.rs`）、Wave32 PS `nonUniformIndex` 与跨半波 `LKI-05` 门控、Wave32 `v_rcp_f32` IEEE 精度增强、`ds_swizzle_b32` 失活 lane 归零与 Wave32 冗余 `waveReadLaneFirst` 折叠。 |

---

## 目录结构（仅包含开源组件）

```text
.
├── Cargo.toml                        # 仅包含 shader_compiler 与 gfx10_dxil 的最小独立 workspace
├── Cargo.lock                        # 锁定 Rust 依赖版本，支持离线/可复现构建
├── .gitignore
├── LICENSE                           # 许可边界总览（启动器壳 MIT / shader_compiler GPL-3.0 / 发布包闭源声明）
├── README.md                         # 项目说明（简体中文）：配置要求、构建与发版对照表
├── README.en.md                      # 项目说明（English）
├── THIRD_PARTY_NOTICES.txt           # 第三方开源组件与微软可再分发组件（dxil.dll / D3D12Core.dll）声明
└── tools/
    ├── installer/                    # MIT 许可：开源启动器 UI 壳（WPF 单文件界面与独立测试）
    │   ├── Program.cs
    │   ├── LauncherDirectionH.cs
    │   ├── NvProfile.cs
    │   ├── app.manifest
    │   └── tests/
    │       ├── LauncherRegressionTests.cs
    │       └── run_launcher_tests.ps1
    └── shader_compiler/              # GNU GPL v3.0：独立离线着色器编译器完整对应源码
        ├── LICENSE
        ├── NOTICE
        ├── README.md
        ├── Cargo.toml
        ├── src/main.rs
        └── gfx10_dxil/
```
