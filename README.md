# doomsday — Windows 原生 D3D12 移植公开仓库

**简体中文** | [English](README.en.md)

> **项目定位**：`doomsday` 是一个正在进行的 **Windows 原生 D3D12 移植**。我们不使用运行时兼容层/翻译器，也不 hook 引擎函数——在**构建期**把游戏 EXE 重链接为原生程序、用原生 D3D12 平台层整体替换主机图形平台层，并用自研**离线着色器编译器**把 Xbox GFX10 着色器翻译为 SM 6.6 DXIL（Wave64 + Wave32 双目标）。运行时不转发、不翻译、不模拟。
>
> **当前状态（`0.0.14`）**：可安装、可进入 3D 自由漫游与驾驶；本版落地 **第 5 轮键鼠修复**——修复非暂停 3D 局内菜单上下文门控（安全屋床上按 `X` 正常进入睡觉并推进时间，同步放行手机提醒事项 `X`、武器轮盘切页 `E/Q` 与衣柜/商店等非暂停 3D 菜单键，暂停与大地图原操作零回归）与 **台球鼠标/键盘瞄准转动**（补齐 `766/767/768/770` 轴绑定并新增通用鼠标增量→模拟轴通路，按住 `RMB` 移动鼠标即可平滑转杆且停手零弹回）；完整保留 `0.0.13` 的 RDNA2 `32.0.21045.35002` PS 预热崩溃离线根治与描述符尾帧优化（RX 9070 1440p 1:1 市中心 `60.8–61.4 fps`、RTX 4060 Ti 1440p 市区 `24.9 fps` / 驾驶 `20.3 fps`）。已完成实机验证的硬件：**AMD RX 9070 16 GB（Win11）**、**AMD RDNA2 集显 `0x13C0`（Win11，同款 `32.0.21045.35002` 驱动第 8 步 `96,375/96,375` 全通）**、**NVIDIA RTX 4060 Ti 16 GB（Win10 22H2）**；路线图：通用性能优化 → 细分画质选项 → 8 GB 显存 / 老架构适配（详见配置要求）。每版更新公告见下方。
>
> **声明**：本项目与 Rockstar Games / Take-Two Interactive 无任何关联，**不包含任何游戏原始文件、受版权保护的游戏资产或密钥**；使用者必须自备合法拥有的 Xbox Series 原版文件（版本 `1.0.2.1`）。本仓库仅用于互操作性研究与自制移植开发。



本仓库是 `doomsday`（Xbox Series 版原生 Windows / D3D12 移植项目）的公开仓库，包含三部分内容：

1. **开源启动器 UI 壳**（[`tools/installer/`](tools/installer/)，**MIT 许可**）：WPF 单文件安装与启动器界面、硬件/磁盘检测、转译调度封装、分辨率与原生键鼠偏好管理、GitHub Releases 自动更新模块与独立回归测试。
2. **GPL-3.0 离线着色器编译器完整对应源码**（[`tools/shader_compiler/`](tools/shader_compiler/)，**GNU GPL v3.0**）：独立外部命令行工具 `shader_compiler.exe` 及其 GFX10.3 → SM 6.6 DXIL 翻译库 `gfx10_dxil`。
3. **可转译的二进制发布包**（见 [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases)）：包含完整可运行的启动器、原生运行库与离线转译工具链，玩家自备合法原版文件即可在本地完成转译并游玩。

> **开源边界说明**：本项目仅开源上述启动器 UI 壳（`tools/installer/`）与依法必须公开的 GPL-3.0 `tools/shader_compiler/` 对应源码。**核心原生运行库（`doomsday_native.dll`、`doomsday_platform.dll`）与离线转译工具链（`rpf9_cooker`、`bink_cooker`、`pe_relinker`、`pso_prewarm`、`adapter_probe`、`xm_c.dll` 等）为闭源组件**，仅随 GitHub Releases 发布包以二进制形式分发，本仓库不包含其源码。
>
> **免责与资产边界声明**：本仓库与 GitHub Releases 发布包均**不包含任何游戏原始文件、受版权保护的游戏资产、密钥或已转译资产**；使用者须自备合法的 Xbox Series 原版文件（版本 `1.0.2.1`）。

---

## 更新公告（`0.0.14`）

### doomsday 0.0.14 更新公告（键鼠第 5 轮：非暂停 3D 局内菜单门控修复 + 台球鼠标/键盘瞄准转动）

- **修复非暂停 3D 局内菜单按键失效（睡觉 `X` 等）**：
  - 将原统挂 `PauseOrMap` 的菜单按键按 RAGE 实时使能动作集拆分为通用上下文门控（`MenuAny` / `MenuNoWheel` / `MenuExclusive` / `CursorOrOverlay` / `PauseOrMap`）；
  - 安全屋上床后按 `X` 正常进入睡觉菜单（复合方向键闹钟自动显示方向键图标、方向键调闹钟、`Enter` 确认入睡并推进时间），同步修复手机主屏提醒事项（`X`）、武器轮盘切页（`E/Q`）及衣柜/商店等非暂停 3D 局内菜单按键；暂停菜单与大地图原有操作保持零回归。
- **修复台球瞄准轨迹无法转动（通用鼠标增量→模拟轴通路）**：
  - 补齐台球专属模拟轴（瞄准/拉杆/旋球）与 25 项场景独占未命名模拟轴绑定，同步更新单源键帽图标；
  - 新增与普通 3D 镜头解耦的通用 Raw Input 鼠标增量→模拟轴通路：台球按住 `RMB` 瞄准时，左右移动鼠标即可平滑转动球杆与瞄准轨迹（停手零弹回），同时支持 `A/D` 与 `←/→` 方向键微调，`S`/`LMB` 正常拉杆击球；普通 3D 镜头与 Xbox 手柄原始透传不受影响。
- **极速免重译升级**：
  - 本版仅更新原生键鼠平台运行库与启动器，已完成 `0.0.13` 转译的用户升级后自动跳过全部第 1–8 步（零重译、零重新预热），更新完毕即可直接启动游戏；`0.0.12` 及更早版本用户升级时仍会自动增量补齐 `0.0.13` 着色器与预热更新。

### 历史版本摘要（`0.0.13`）

- **RDNA2 `32.0.21045.35002` 像素着色器预热崩溃离线根治 + 描述符尾帧专项优化（零降质）**：离线新增 `opt.rs::guard_sunk_input_sample_coords()`（严格 IEEE-754 恒等 `fadd -0.0`），同驱动 RDNA2 全量 `96,375/96,375` 预热 0 崩溃通过；落地 `P380` 紧凑静态池与原地 L2 热动态槽位复用（新建描述符降 `44%–48%`，RX 9070 1440p 市中心达 `60.8–61.4 fps`、RTX 4060 Ti 1440p 市区 `24.9 fps` / 驾驶 `20.3 fps`）。

### 历史版本摘要（`0.0.12`）

- **RX 6000 / RDNA2 预热 PBQP 崩溃修复 + 60 fps 性能突破 + 体验修复**：离线保留 waterfall 循环 `getDimensions` 句柄一致性并补齐预热 SEH 黑匣子；新增 `dag_collapse.rs`（`CS_ScreenProbes_ActivateRays -92%`）、GPU 等待省略与主线程物理核隔离（RX 9070 1440p 市中心突破 `60 fps`）；修复开场 Logo 5.75× 加速、44.1 kHz 音频撕裂（掉包归零）与跨区 `MEM_PRESSURE` 震荡掉帧。

### 历史版本摘要（`0.0.11`）

- **第 4 轮键鼠补完 + Low 帧尾帧专项优化（零降质）**：修复手机 `Backspace` 逐级返回与退出（按 `Esc` 不弹暂停）；修正吃苹果等 13 处 Xbox 提示图标回退错位并统一为单一真源；落地异步纹理流送、资源/分配器池化与几何后台预解码（RX 9070 1440p 1:1 `1% low` 降低 `4.5%–18.9%`、`>25 ms` 慢帧减少 `36%–99%`）。

### 历史版本摘要（`0.0.10`）

- **键鼠操作 5 项专项修复**：修复家里长按 `Esc` 关电视误触发「休息」（界面切换须先松手，保留短按 `Esc` 开关暂停）；新增撬锁与偷车点火（搭线启动）键鼠统一「按住涨 / 松开落」操作（手柄原版摇杆操作不变）；修复来电通知横幅与切窗场景按键失灵；修复按 `TAB` 打开武器转盘把鼠标箭头拉到前台的问题（光标保持隐藏锁定、松开无甩镜头）。

### 历史版本摘要（`0.0.9`）

- **帧数与流畅度再提升（零画质/分辨率/光追降级）**：
  - 进一步优化 CPU 主线程多核调度、渲染录制热路径与 Wave32 离线着色器生成（净精简约 99.5 万条 Wave32 指令），城市与驾驶场景帧数提高、慢帧与卡顿减少；
  - **1:1 原生最高画质无升采样实测**：AMD RX 9070 16 GB（Win11）1440p 市中心漫游约 **`56–57 fps`**、驾驶约 **`52–53 fps`**（`>33.3 ms` 慢帧归零），1% low 明显改善；NVIDIA RTX 4060 Ti 16 GB（Win10 22H2 + i5-12490F）异步计算（`Q_COMPUTE`）耗时降约 **`24%`**、关键 Compute 批量剔除 Pass 降 **`37%–98%`**，1440p 驾驶均耗时降至约 **`50.8 ms`**（约 `19.7 fps`，1080p 驾驶约 `25.3 fps`）、1440p 市区约 **`23.7–24.1 fps`**，6 核市中心音频轻微欠载进一步减半至 `<0.4%`（过场与驾驶均为 `0`）。
- **未开启 Resizable BAR 的 N 卡显存访问优化**：
  - 针对未开启 Resizable BAR 的机器，将 `CS_InstanceRotationFixup` 等高频计算缓冲改为直接驻留本地显存并批量同步，不再走慢速 PCIe 系统内存路径，相关计算阶段耗时最高降低 **`95%`**。
- **修复换新版着色器后 N 卡首跑闪退**：
  - 修复更换新版着色器后首次加载集中编译超过 30 秒时，可能被主机版遗留的 30 秒心跳超时机制误杀闪退的问题。
- **增量升级与适配范围说明**：
  - 已完成 `0.0.8` 转译的用户升级后自动跳过约 280 GB 大文件、全部 789 条视频与主程序重链接，仅自动更新着色器与缓存预热；
  - 当前仅在 **AMD RX 9070 16 GB（Win11）** 与 **NVIDIA RTX 4060 Ti 16 GB（Win10 22H2）** 完成实机验证，最低要求 12 GB 显存（RX 6000+ / RTX 20+），推荐 16 GB 显存；8 GB 显存 / 老架构适配与画质调节选项仍在后续排期，其它型号尚未逐一实机覆盖，Intel 显卡未支持。

---

## 配置要求（以 `0.0.14` 时点为准）

> **诚实说明**：以下硬件与系统兼容性结论均以当前正式发布版本 **`0.0.14`**（tag `v0.0.14`）的实测状态为准，不夸大、不隐瞒已知限制。

### 配置一览

| 项目 | 最低配置 | 推荐配置 |
|---|---|---|
| **操作系统** | 64 位 Windows 10 2004 (19041)+<br>（须显卡与驱动支持 D3D12 增强屏障；**Win10 22H2 已实机验证通过**） | 64 位 Windows 11 22H2 / 24H2+ |
| **处理器** | 支持 AVX2 / FMA / F16C / BMI1 / BMI2 / ADX / LZCNT / AES-NI / PCLMULQDQ / MOVBE / POPCNT / SSE4.2（Intel 6 代+ / AMD Ryzen 1000+） | 6 核 12 线程及以上现代 CPU<br>（AMD Zen 2+ 自动启用原生优化路径） |
| **显卡（已实机验证）** | **AMD** RX 6000+ / **NVIDIA** RTX 20+（12 GB 显存，须支持 DXR 1.1 / Mesh Shaders / Enhanced Barriers / SM 6.6） | **AMD** RX 7000/9000 / **NVIDIA** RTX 40+（16 GB 显存；**RX 9070 16 GB 与 RTX 4060 Ti 16 GB 均已实机验证通过**） |
| **显存** | **12 GB**（8 GB 显存低于最低配置、尚未适配） | **16 GB 及以上** |
| **系统内存** | **16 GB**（须保留 ≥ 16 GB 系统页面文件并关闭高内存后台程序） | **32 GB 及以上** |
| **硬盘空间** | 转译目标盘预留 **≥ 320 GB** 可用空间（完整产物约 280–290 GB，强烈建议 SSD） | 非系统盘 NVMe SSD，预留 ≥ 320 GB |
| **操控外设** | 免手柄原生键鼠 / Xbox 手柄（XInput） | 原生键鼠 + Xbox 手柄无缝共存 |

### 1. AMD 显卡（当前可玩）

- **实机验证型号**：目前在 **AMD Radeon RX 9070 16 GB** 上完成完整 3D 实机验证（2560×1440 最高画质、内部渲染比例 1:1、无升采样、不锁帧），开场与轻载场景约 60–72 fps，开放世界市中心漫游达 **60.8–61.4 fps**（约 `16.29–16.44 ms/帧`）、驾驶约 **54.6 fps**（约 `18.31 ms/帧`，`1% low 24.60 ms`）；并已在 RDNA2 架构硬件（`0x13C0`，同款 `32.0.21045.35002` 驱动）上验证 `0.0.13` 第 8 步全量 `96,375/96,375` PSO 预热 0 崩溃通过。
- **硬件与驱动要求**：需支持 DXR 1.1、网格着色器（Mesh Shaders）、D3D12 增强屏障（Enhanced Barriers）、Shader Model 6.6 与百万级视图堆（对应 RX 6000 / RX 7000 / RX 9000 系列，驱动最低 Adrenalin 23.2.1，强烈推荐最新正式版；`0.0.12~0.0.13` 已离线根治 RX 6000 / RDNA2 第 8 步预热两类驱动编译器崩溃；RX 5000 及更早显卡不支持 DXR 1.1 与网格着色器）。**除 RX 9070 16 GB 外的其它 AMD 独显 3D 帧率尚未逐一实机测试。**
- **系统与 Agility SDK**：要求 64 位 Windows 10 2004 (19041)+ 或 Windows 11（推荐 Win11 22H2+）。发布包已随带微软官方可再分发 D3D12 Agility SDK（`d3d12/D3D12Core.dll` 1.621.0），在驱动支持 D3D12 Enhanced Barriers 的环境下自动加载。
- **显存要求与 8 GB 显存警示**：
  - `0.0.3` 零画质降级纯原生释放优化后，2560×1440 最高画质 1:1 实测本地显存占用：开场/植被轻载约 **6.7–7.0 GiB**，高速驾驶/市中心漫游约 **7.1–7.7 GiB**，跨区与长时移动可真实回落不再单调只增；因此**显存最低 12 GB、推荐 16 GB+**。
  - **8 GB 显存显卡（例如 RX 9060 XT 8 GB）仍低于最低配置、尚未完全适配**：在 1440p 默认最高画质下的市中心与跨区卸载场景仍超出本地显存预算约 **0.6–1.4 GiB**，溢出至系统共享内存/页面文件可能导致卡顿或被内存保护终止退出（`0xDEAD0001`）。本程序不会自动降质；8 GB 显存用户可尝试在启动器下拉框改选 1080p，并通过 `F9` 回传 `mem_ledger.txt` 协助评估。
- **内存要求**：`0.0.3` 3D 稳态物理内存已压至约 **7.8–9.5 GiB**（10 分钟多区末态约 **10.4 GiB**），虚拟内存提交稳态约 **17.6–20.0 GiB**（10 分钟峰值约 **24.7 GiB**）。**最低 16 GB、推荐 32 GB+**（16 GB 内存用户请确保系统页面文件 ≥ 16 GB 并关闭浏览器等高内存占用程序）。

### 2. NVIDIA 显卡（`0.0.7`–`0.0.9` 已完成 RTX 4060 Ti 16 GB 实机验证）

- **实机验证型号**：已在 **NVIDIA GeForce RTX 4060 Ti 16 GB + Intel Core i5-12490F + Windows 10 22H2（驱动 560.94）** 上完成全流程实机闭环验证：人物服装/皮肤黑块与面部黑膜已归零，跨进程 PSO 复用自检 `120/120 PASS_FAST`，过场 `1.00×` 正常倍速、`0.0.9` 新增未开启 Resizable BAR 本地显存访问优化与换新版着色器防误杀修复，本地显存约 `6.4–7.0 GiB`。
- **1:1 原生最高画质实测性能与诚实说明**：在 1:1 内部渲染比例（零升采样、全硬件光追 GI+反射、Series X 最高画质）下，RTX 4060 Ti 16 GB 开放世界实测为 **1080p 市区约 28–32 fps / 驾驶约 25 fps，1440p 市区约 23.7–24.1 fps / 驾驶约 19.7 fps，4K 约 12–14 fps**（异步计算 `Q_COMPUTE` 降约 24%、关键 Compute 批量剔除 Pass 降 37%–98%，1440p 最高画质主要受 128-bit 显存带宽限制）；建议中端 N 卡优先选择 1080p，画质调节选项与进一步优化仍在后续排期。
- **其它型号提示**：除 RTX 4060 Ti 16 GB 外的其它 GeForce RTX 20 / 30 / 40 / 50 系列显卡（驱动 ≥ 531.18）尚未逐一实机覆盖；游玩中若遇到异常请按 `F9`，退出后在启动器点「导出日志」并在 [Issues](https://github.com/Native-Game-S/doomsday/issues) 反馈（公开上传前请自检隐私，**切勿上传任何游戏原件、存档、PSO 缓存或已转译资产**）。

### 3. Intel / 其它显卡

- **未测试，不支持**。

---

## 下载与转译使用说明

1. 前往 [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) 下载最新正式发布包（当前为 [`v0.0.12`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.12)，含 `doomsday-0.0.12.zip` 与 `.sha256` 校验文件），核对 SHA-256 后解压到任意独立目录（**不要**解压到游戏原件目录内）。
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
| `doomsday-0.0.2`（`seq=730`，[`v0.0.2`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.2)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | 新增 16-bit 整数类型化缓冲通道（`typed_int.rs`）、Wave32 PS `nonUniformIndex` 与跨半波 `LKI-05` 门控、Wave32 `v_rcp_f32` IEEE 精度增强、`ds_swizzle_b32` 失活 lane 归零与 Wave32 冗余 `waveReadLaneFirst` 折叠。 |
| `doomsday-0.0.3`（`seq=735`，[`v0.0.3`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.3)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | `tools/shader_compiler.exe` 与 `0.0.2` 逐字节一致。 |
| `doomsday-0.0.4`（`seq=740`，[`v0.0.4`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.4)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | `tools/shader_compiler.exe` 与 `0.0.2` 逐字节一致。 |
| `doomsday-0.0.5`（`seq=743`，[`v0.0.5`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.5)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | `tools/shader_compiler.exe` 与 `0.0.2` 逐字节一致。 |
| `doomsday-0.0.6`（`seq=745`，[`v0.0.6`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.6)） | `37C6D7B49461434809C5AE935DE70AF9A54905FEC18314C3A2028EFA2AAAA7E1` | [`shader-compiler-bab088f`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-bab088f) | `tools/shader_compiler.exe` 与 `0.0.2` 逐字节一致。 |
| `doomsday-0.0.7`（`seq=750`，[`v0.0.7`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.7)） | `DAD8C1C6EB496B49DDBBB23E2F26ED497D89DD57C9760C4A18E3563A6D6F8C81` | [`shader-compiler-857219e`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-857219e) | 几何阶段保留非融合两步舍入 `v_mad`/`v_mac` 并为 `SV_Position` 反向切片全部浮点算术附着 `!dx.precise`（根治 NVIDIA 人物服装/皮肤 Early-Z 黑色三角块与面部黑膜）。 |
| `doomsday-0.0.8`（`seq=766`，[`v0.0.8`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.8)） | `35701B82BA63589A3B4F295EF7BB2B8DC092A51E16D2A57DD5C32B489181B94D` | [`shader-compiler-c76541a`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c76541a) | 通用离线优化（OPT2–OPT4）：Wave32 静态安全 `max_min`/`fract` 与符号零不敏感裁剪、`lane_pairs` 守卫下沉/死半跳过/统一值单次求值，以及全量 8,765 支 Mesh Shader 动态 `setMeshOutputCounts` 与冗余 prologue `emitIndices` 消除。 |
| `doomsday-0.0.9`（`seq=780`，[`v0.0.9`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.9)） | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | 通用性能优化 R2：Wave32 `lane_pairs` 深度优化（`mask_bits`/`waveAnyTrue` 折叠、原生 SM 6.6 `wave_section` 降级、支配树 `phi` 与局部守卫下沉 `sink_guarded_selects`，Wave32 指令净减 995,323 条）。 |
| `doomsday-0.0.10`（`seq=783`，[`v0.0.10`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.10)） | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | `tools/shader_compiler.exe` 与 `0.0.9` 逐字节一致。 |
| `doomsday-0.0.11`（`seq=803`，[`v0.0.11`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.11)） | `0C599D694DA93F765851AE56D51CCA5C2E8E21780AEA6C65494A443907C97651` | [`shader-compiler-10ab7fe`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-10ab7fe) | `tools/shader_compiler.exe` 与 `0.0.9` 逐字节一致。 |
| `doomsday-0.0.12`（`seq=822`，[`v0.0.12`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.12)） | `4F3DD6085ED9F7BF93ABEEE632C7BB5C75339E2136053702AE15B772AD352441` | [`shader-compiler-c0b1781`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c0b1781) | 新增通用自验证纯读决策 DAG 塌缩 pass（`dag_collapse.rs`）与显式 waterfall 循环 `getDimensions` 句柄一致性保留（`opt.rs::localize_heap_handles()`，离线修复 AMD RX 6000 / RDNA2 驱动 PBQP 预热崩溃）。 |
| `doomsday-0.0.13`（`seq=831`，[`v0.0.13`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.13)） | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | 新增像素着色器非入口块隐式导数采样坐标守卫（`opt.rs::guard_sunk_input_sample_coords()`，严格 IEEE-754 逐比特恒等 `fadd -0.0`），离线根治 AMD RDNA2 驱动 `32.0.21045.35002` 第 8 步预热 `amdxc64+0xcdef1c` 空指针崩溃。 |
| **`doomsday-0.0.14`**（`seq=836`，[`v0.0.14`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.14)） | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | `tools/shader_compiler.exe` 与 `0.0.13` 逐字节一致。 |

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
