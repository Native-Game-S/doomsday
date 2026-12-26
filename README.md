# doomsday — Windows 原生 D3D12 移植公开仓库

**简体中文** | [English](README.en.md)

> **项目定位**：`doomsday` 是一个正在进行的 **Windows 原生 D3D12 移植**。我们不使用运行时兼容层/翻译器，也不 hook 引擎函数——在**构建期**把游戏 EXE 重链接为原生程序、用原生 D3D12 平台层整体替换主机图形平台层，并用自研**离线着色器编译器**把 Xbox GFX10 着色器翻译为 SM 6.6 DXIL（Wave64 + Wave32 双目标）。运行时不转发、不翻译、不模拟。
>
> **当前状态（`0.0.17a`）**：可安装、可进入 3D 自由漫游、主线任务与驾驶；本版为基于 `0.0.17` 的**键鼠热修小版本（仅含 1 项修复，其余图形/着色器/PSO/主程序与 `0.0.17` 完全一致）**，根治第一章终局《游客陷阱》需要“狂点左键”的挣扎 QTE（背后擒抱白环）点不动的问题（补齐原生 `ActionNode::DispatchInputEvent (0x041c6040)` 回调派发并落地无损 `DigitalEdgeState` 连点边沿队列，实测 10 Hz / 5 Hz 狂点顺畅拉满挣脱反杀，同时恢复常规近战连击输入缓冲；Xbox 手柄保持 100% 原样透传）；`0.0.17` 老用户升级跳过全部第 1–8 步，仅更新启动器与 `doomsday_platform.dll` 秒进游戏。完整保留 `0.0.17` 性能收口成果（BUG #11 追杀区粒子雪崩根治 `19 → 62.2–66.8 fps`、`1% low` 录制尾帧治理、PSO 热集第 4+5 轮 `G6SD0002` `3,251` 键干净首局 `WORLD_ANCHOR=0/0.0 ms`）。1440p 1:1 最高画质无升采样实测：RX 9070 市中心 **`60.8–61.3 fps`**（`city_1209` `16.32 ms` / `city_2148` `16.44 ms`，均 `>33.3 ms = 0`）/ 驾驶 **`55.8 fps`**（`17.91 ms`）/ 新档固定帧 `72.75 fps`（`>33.3 ms = 0`）；RTX 4060 Ti 16 GB（`0.0.15` 实测，本版未追加远程复测）干净首局市区 **`25.8 fps`**（暖局 `25.3 fps`）。已完成实机验证的硬件：**AMD RX 9070 16 GB（Win11）**、**AMD RDNA2 集显 `0x13C0`（Win11，同款 `32.0.21045.35002` 驱动第 8 步 `96,375/96,375` 全通）**、**NVIDIA RTX 4060 Ti 16 GB（Win10 22H2）**；路线图：通用性能优化 → 细分画质选项与设置页 → 8 GB 显存 / 老架构适配（详见配置要求）。每版更新公告见下方。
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

## 更新公告（`0.0.17a`）

### doomsday 0.0.17a 键鼠热修小版本（基于 `0.0.17`，仅含此 1 项修复，零重译免预热）

- **第一章终局《游客陷阱》「狂点左键」挣扎 QTE 点不动修复（P0，Xbox 手柄 100% 原样透传）**：
  - **纯原生补齐 `ActionNode::DispatchInputEvent (0x041c6040)` 事件派发**：RAGE 挣扎条状态机（`0x04672fa0 → 0x04673b10`）与近战连击输入缓冲（`cb3 @ 0x04639240`）不轮询通道当前值，只依赖动作节点回调事件（`cb1 @ 0x046558a0`、`cb2 @ 0x046558c0`、`cb3`）；补齐无白名单通用派发并严格按 `SimpleBinding` 原生触发模式分流（`mode == 3` 上升沿 1:1 计次，`mode == 6` 按住连发）；
  - **新增 `DigitalEdgeState` 无损快速连点边沿队列**：消除 10+ Hz 狂点或帧间 `up+down` 被布尔锁存合并吞边沿的问题，同时完整保留常规长按语义（瞄准/射击/奔跑/长按退出）；
  - **RX 9070 第一章终局实机验收**：黑面罩背后擒抱 `[LMB]` 圆形白环（`321 INPUTHC_0xadeaf48c`）在 10 Hz / 5 Hz 狂点下稳定 1:1 触发上升沿（`321:78`），白环在 +1 s 即涨至 ~75% 并顺畅拉满挣脱反杀（对照持续长按负向对照：`321` 在第一段 0 次重复上升沿、+1.9 s 白环仍为空灰，仅走引擎原生慢速兜底），常规近战/暂停/自由漫游零回归。
- **极速零重译增量升级说明**：
  - 本热修**仅改动 `assets/doomsday_platform.dll` 与启动器/教程**，`doomsday_native.dll`、着色器、PSO 清单与主程序 `doomsday.exe` 相对 `0.0.17` 零改动；已完成 `0.0.17` 转译的用户升级后自动跳过全部第 1–8 步（零重译、零重跑 PSO 预热）即可直接游玩。
- **已知问题（诚实说明，与 `0.0.17` 一致）**：
  - 2560×1440 1:1 最高画质下，RX 9070 稳态实测 `city_1209` **`16.32 ms (61.27 fps, >33.3=0)`**、`city_2148` **`16.44 ms (60.82 fps, >33.3=0)`**、`drive_real` **`17.91 ms (55.84 fps, >33.3=2)`**——**`drive_real` 均帧与三路线 `1% low` 倍率（`1.48×–1.63×`）仍未全线达目标线**；
  - **BUG #11 原剧情摩托追逐节点**、**键鼠 `#12/#14/#16` 原剧情点位** 及 **320 Hz 高刷 + 驱动叠加层环境** 待玩家实机复测确认；本版未追加远程 **RTX 4060 Ti** 实测；
  - 实验性双在途帧 3/4 槽资源环开关保持默认关闭。

### 历史版本摘要（`0.0.17`）

- **性能收口专版：BUG #11 追杀区粒子雪崩根治 + 1% low 录制尾帧治理 + PSO 热集第 4+5 轮 `G6SD0002`**：

- **BUG #11（P0）追杀区粒子雪崩掉帧修复**：
  - **纯原生修正 `PcProgram +0x27` ABI 错位**：修复自早期提交引入的 `PcProgram` 字段布局错位导致未改写 RAGE 粒子分发器跳过推送 `emitter_slot`、全部 GPU 粒子发射器挤入 `slot 0` 持续滚雪球出数万至数十万幽灵粒子的根因；
  - **RX 9070 1440p 1:1 实测**：原卡至 `19 fps` 的空水泥桥 `mark_004` 恢复至 **`62.2–66.8 fps`**（`14.98 ms`, `1% low 20.78 ms`, `>33.3 ms = 0`），灌木点位 `mark_003` 达 **`65.1 fps`**（`15.36 ms`, `1% low 19.45 ms`, `>33.3 ms = 0`），粒子光栅计算 `P95` 压降约 `97.5%`。
- **`1% low` 录制尾帧与气泡治理（零画质/分辨率/光追降级）**：
  - **命令录制与描述符热路径瘦身**：落地单调用纹理屏障相邻/重叠 mip/array 区间合并（每帧减少 `129–321` 条屏障）、每命令列表 `ExecuteIndirect (sig, argbuf)` 缓存（命中 `96.1%–98.3%`）、`CopyDescriptors` 连续源句柄合并（单段直走 `CopyDescriptorsSimple`）；
  - **动态几何预解码有界 LRU 守卫**：定位 `drive_real` 汽车旅馆点位高频远距 LOD 切换暴露的 `dxr_geom_sidecar` 无效重复解码缺陷，新增有界 `hot_repeat` 预解码守卫（显存承压立刻归零），同步将缓冲上传批上限提至 `1,024`、`Normal` 压下离线备用 slab 增至 `2`；
  - **同条件实测收益**：同会话 `city_1209` `1% low` 降低 **`2.10 ms`**（`FRAME_TRACE` 降低 **`2.33 ms`**），`drive_real` 重复几何解码 CPU 耗时（原 `2.003 ms/f`）双双跌出 Top-30，录制线程同步停顿次数降 `67%`。
- **PSO 热集第 4+5 轮收口（`G6SD0002` + 只读 `shaders.rpf` 按需借用）**：
  - 补录清单外动态蓝图（`bp_id=74204`）等实测键，随包热种子扩至 **`3,251` 键**，并新增零 DXIL 落盘的紧凑描述符包 **`G6SD0002`**（`1,600` 项，`110,388 B`）与两阶段门控预加载，对极少数延迟至 3D 才注册的阶段直接从只读 `shaders.rpf` 按需借用并通过 5 层校验（每趟仅借用 `4` PSO / `22.3 KiB` / `0.11–0.18 ms`, `fail=0`）；
  - **干净首局实测**：全部 12/12 趟 RX 9070 跑测 **`WORLD_ANCHOR fg_disk_hit = 0/0.0 ms`**、B 类动态 Gfx 全部归零（`newgame` 全程 `0/0.0 ms`、`city_1209` Clean S1 `gfx=0 / comp=0`）、`cold_compile = 0 / load_miss = 0 / fg_fresh_pso = 0`。
- **增量升级说明**：
  - 已完成 `0.0.16` 转译的用户升级后自动跳过约 280 GB 大文件、全部 789 条视频、着色器与主程序重链接（Steps 1–7），自动同步新版运行库并按更新后的 PSO 清单刷新一次第 8 步以生成最新 `3,251` 键种子与 `G6SD0002` 描述符包。
- **已知问题（诚实说明）**：
  - 2560×1440 1:1 最高画质下，RX 9070 3 趟稳态均值实测 `city_1209` **`16.95 ms (59.01 fps, >33.3=0/3r, r2 16.49 ms)`**、`city_2148` **`16.53 ms (60.51 fps, >33.3=2/3r)`**、`drive_real` **`17.85 ms (56.01 fps, >33.3=3/3r)`**——**`drive_real` 均帧与三路线 `1% low` 倍率（`1.48×–1.63×`）仍未全线达目标线**；
  - **BUG #11 原剧情摩托追逐节点**、**键鼠 `#12/#14/#16` 原剧情点位** 及 **320 Hz 高刷 + 驱动叠加层环境** 待玩家实机复测确认；本版未追加远程 **RTX 4060 Ti** 实测；
  - 实验性双在途帧 3/4 槽资源环开关 **`GTA6_EXP_INFLIGHT_2` 保持默认关闭**。

### 历史版本摘要（`0.0.16`）

- **BUG #13（P0）跟马提亚飙车进城掉帧/卡顿修复**：
  - **后台流送与内存预清零不再抢核**：3D 活跃期将后台流送解压与内存预清零改为自适应并发并避开主渲染核心，避免高速进城流送高峰挤占渲染与音频线程；
  - **单帧纹理爆发改 128 MiB 异步暂存环 + 环回回收**：消除大批量纹理加载时的同步回退拷贝与池未命中阻塞（实测 `fb_tot=0 / pool_miss=0`）；
  - **32 GiB 机 RAM 压力误判修正**：修正 32 GiB 物理内存机器在可用内存充裕时误触发内存压力阈值导致的抖动。
- **PSO 热集第 3 轮收口（随包内置 3,224 键，零画质/光追降级）**：
  - 将 13 号单飙车进城新增的 10 个重型 PSO 与夜店点位（Nine1Nine）24 个漏键写入随包内置热集表（`pso_hot_seed_w64_v6.bin` 共 `3,224` 键）；
  - 干净首局实测：夜店点位锚点后 `fg_disk_hit` 由 **`28 次 / 30.1 ms`** 降至 **`4 次 / 0.8 ms`**（`cold_compile=0 / load_miss=0`）；RX 9070 1440p 1:1 最高画质无升采样稳态实测：`city_1209` **`62.8 fps`**（`15.92 ms`）、`city_2148` **`61.0 fps`**（`16.41 ms`）、`drive_real` **`57.0 fps`**（`17.55 ms`），三路线 `>33.3 ms` 慢帧全归零。
- **键鼠第 8 轮修复（Xbox 手柄 100% 原样透传）**：
  - **过场与交互场景长按 `LMB`/`E` 无反应（`#12/#14`）**：`is_pause_menu_open` 改由原生 HUD 管理器查询真实暂停菜单与设置菜单状态，不再将黑屏过渡或活跃脚本场景误判为暂停菜单，保留 `Esc` 正常开关暂停与恢复；
  - **手持照片/笔记本检视 `X`/`Y` 无反应（`#16`）**：补齐物品检视界面核心动作放行，同时保持自由漫游下 `X`/`Y`/`Q`/`E` 零菜单串扰。
- **极速增量升级说明**：
  - 已完成 `0.0.15` 转译的用户升级后自动跳过约 280 GB 大文件、全部 789 条视频、着色器与主程序重链接（Steps 1–7），仅同步新版运行库即可启动；老用户可在启动器可选重跑一次第 8 步以立即同步全量 3,224 键内置 PSO 热种子（新装用户自动包含）。
- **已知问题（诚实说明）**：
  - 2560×1440 1:1 最高画质下，**`drive_real` 均帧（`17.55–17.57 ms`）与三路线 1% low 倍率（`1.36×–1.48×`，候选回归 `1.405×–1.460×`）仍高于目标线**；
  - 尚未在 **6 核 12 线程物理机** 与 **320 Hz 高刷 + 驱动叠加层** 环境下实测，需依靠新日志等玩家实机反馈；
  - 键鼠 **`#12/#14/#16` 原剧情点位** 待玩家实机复测确认；本版发版期间 **RTX 4060 Ti 远程机不可达**，未追加 `0.0.16` 实机复测；
  - 实验性双在途帧 3/4 槽资源环开关 **`GTA6_EXP_INFLIGHT_2` 保持默认关闭**。

### 历史版本摘要（`0.0.15`）

- **键鼠 R6 + R7 专项修复（Xbox 手柄 100% 原样透传）**：
  - **洗游艇喷水枪等混合瞄准视角转动（`#4`）**：修复同帧背景相机抢吞活跃瞄准相机鼠标增量的问题，同步 `ActionNode[6..11]` 与摇杆兜底，确保 `RMB` 瞄准与混合相机可正常转动且零双倍旋转；
  - **第一章终局《游客陷阱》R 反击与近战 P0**：补齐三段埋伏反抗 QTE 与二阶段抱摔读取的 `308 INPUT_MELEE_ATTACK_RESIST` 并归属左键 `[LMB]`（随近战攻击改键原子镜像）；放行手持近战武器（`GROUP_MELEE` 小刀/球棒等）；将近战格挡/反击（`315/316`）统一至 `Space` 并与 `RMB` 锁定（`307`）解耦；修正缠斗转身（`325`）改 `Ctrl`、推搡（`836/299/683`）改 `R`；
  - **偷袭抓取（`#9-A`）、查克武器店 `Q/E`（`#10`）与自行车/摩托键位解耦（`#5`）**：修复空手状态恒判持枪导致近战抓取 `[LMB]` 被拦的根因并增加手机打开时近战压制；补齐武器店顶栏切换页签动作 `453/454`（`Q/E`）；自行车/摩托俯仰迁至 `LShift/LCtrl`（副键 `Numpad8/5`）、`S` 渐进前刹、`Space` 后刹、`E` 车铃、`J` 兔跳，同步单一真源键帽图标。
- **音频与 HUD / 手机文字 P0 修复**：
  - **根治全局突然无声音（`#6/#9-B`）**：核对原版 Opus 音频状态机后补齐 `Reset`/`Close` 队列清理与 `Open` 残余槽位防御回收，彻底消除队头死锁（RX 9070 与 RTX 4060 Ti 高频开关 `12,518–20,824` 次压测全程 `err=0 / orphan_ws=0 / q_stuck=(0/0)`、`spatial skips=0`）；
  - **根治手机「聊么」与 HUD 动态文字缺字乱码（`#7`）**：为全部动态映射纹理提供独立持久上传背衬与脏行带拷贝，并在直连图形队列头单批刷出保 WAR/RAW 顺序（手机「聊么」全部 7 行联系人、聊天详情页与主屏通知恢复 100% 完整清晰）。
- **流畅度、Present 周期卡顿与 PSO 首局体验优化（零画质/分辨率/光追降级）**：
  - **Present 周期卡顿治理（`#8`）与鼠标快转 Mip 颠簸优化**：`Present` 前释放直连队列锁、默认移除与 `ALLOW_TEARING` 冲突的 Waitable 等待对象、抑制同尺寸冗余 `ResizeBuffers` 并合并动态纹理直连上传批次；在显存正常压力下延展视锥外 Mip 驱逐窗（800°/s 鼠标快转 1% low 降低 `12.5 ms`、`>25 ms` 慢帧降 `95%`）；
  - **PSO 升级写回修复与「干净首局即预热」内置热集（`#1`）**：修复历史膨胀 `pso_hot_keys` 永久写回断链（升级有界版本化 `G6HK0002`）、预热上限提至 `3,584` 并在启动 `~0.5 s` 双层预热，补齐 648 支 `CS_RaytracingResolve` 与 503 条双波实测捕获规范键入随包内置表（干净首局 RX 9070 `WORLD_ANCHOR` 前台加载归零、`city_1209 61.1 fps / city_2148 61.8 fps / drive_real 56.5 fps` 且三路线 `>33.3 ms` 全归零；RTX 4060 Ti 干净首局前台 PSO 加载由 `1,838 ms` 压至 `66.9 ms`、`>=20 ms` 尖刺归零、1440p 市区升至 `25.8 fps`）。
- **增量升级说明**：
  - 已完成 `0.0.13` / `0.0.14` 转译的用户升级后自动跳过约 280 GB 大文件、全部 789 条视频与着色器（Steps 1–6），仅需几秒自动重跑第 7 步主程序更新即可游玩；老用户也可在启动器内手动重跑一次第 8 步以立即生成最新全量内置 PSO 热集种子（新装用户自动包含）。
- **已知问题（诚实说明）**：
  - 2560×1440 1:1 最高画质下，全路线 **1% low 倍率（RX 9070 `1.32×–1.52×`）仍高于 `1.25×` 目标线**；
  - 除 RX 9070 / RTX 4060 Ti 外的其它 **NVIDIA / AMD 显卡长时游玩稳定性**、320 Hz 高刷 + Adrenalin 叠加层下的 Present 周期表现、数小时长局音频与洗游艇实景/真实自行车物理手感待玩家实机反馈闭环；
  - 实验性双在途帧 3/4 槽资源环开关 **`GTA6_EXP_INFLIGHT_2` 保持默认关闭**（开启会增加 +1 帧输入延迟且默认关闭在 1% low 上更优）；
  - 进入 3D 后由引擎动态新建的极少数延迟蓝图（`bp_id >= 74,198`）及开放世界随机车流稀有组合在首次遇见时仍可能触发 1 次短暂加载，并会在下局由本地热键自动消除。

### 历史版本摘要（`0.0.14`）

- **键鼠第 5 轮修复**：修复非暂停 3D 局内菜单上下文门控（安全屋床睡觉 `X`、手机主屏提醒 `X`、武器轮盘 `E/Q`、衣柜/商店，暂停与大地图零回归），补齐台球瞄准/拉杆/旋球轴向与通用鼠标增量→模拟轴通路（按住 `RMB` 移动鼠标平滑转杆且停手零弹回）。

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

## 配置要求（以 `0.0.17` 时点为准）

> **诚实说明**：以下硬件与系统兼容性结论均以当前正式发布版本 **`0.0.17`**（tag `v0.0.17`）的实测状态为准，不夸大、不隐瞒已知限制。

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

- **实机验证型号**：目前在 **AMD Radeon RX 9070 16 GB** 上完成完整 3D 实机验证（2560×1440 最高画质、内部渲染比例 1:1、无升采样、不锁帧），开场与轻载场景约 60–73 fps，开放世界市中心漫游约 **59.0–60.5 fps**（单趟可达 `60.7–61.3 fps`，`city_1209` 3/3 趟 `>33.3 ms = 0`）、驾驶约 **56.0 fps**（`17.85 ms/帧`）、追杀区空桥 `mark_004` **66.8 fps** / 灌木区 `mark_003` **65.1 fps**（`>33.3 ms = 0`）；并已在 RDNA2 架构硬件（`0x13C0`，同款 `32.0.21045.35002` 驱动）上验证第 8 步全量 `96,375/96,375` PSO 预热 0 崩溃通过。
- **硬件与驱动要求**：需支持 DXR 1.1、网格着色器（Mesh Shaders）、D3D12 增强屏障（Enhanced Barriers）、Shader Model 6.6 与百万级视图堆（对应 RX 6000 / RX 7000 / RX 9000 系列，驱动最低 Adrenalin 23.2.1，强烈推荐最新正式版；`0.0.12~0.0.13` 已离线根治 RX 6000 / RDNA2 第 8 步预热两类驱动编译器崩溃；RX 5000 及更早显卡不支持 DXR 1.1 与网格着色器）。**除 RX 9070 16 GB 外的其它 AMD 独显 3D 帧率尚未逐一实机测试。**
- **系统与 Agility SDK**：要求 64 位 Windows 10 2004 (19041)+ 或 Windows 11（推荐 Win11 22H2+）。发布包已随带微软官方可再分发 D3D12 Agility SDK（`d3d12/D3D12Core.dll` 1.621.0），在驱动支持 D3D12 Enhanced Barriers 的环境下自动加载。
- **显存要求与 8 GB 显存警示**：
  - `0.0.3` 零画质降级纯原生释放优化后，2560×1440 最高画质 1:1 实测本地显存占用：开场/植被轻载约 **6.7–7.0 GiB**，高速驾驶/市中心漫游约 **7.1–7.7 GiB**，跨区与长时移动可真实回落不再单调只增；因此**显存最低 12 GB、推荐 16 GB+**。
  - **8 GB 显存显卡（例如 RX 9060 XT 8 GB）仍低于最低配置、尚未完全适配**：在 1440p 默认最高画质下的市中心与跨区卸载场景仍超出本地显存预算约 **0.6–1.4 GiB**，溢出至系统共享内存/页面文件可能导致卡顿或被内存保护终止退出（`0xDEAD0001`）。本程序不会自动降质；8 GB 显存用户可尝试在启动器下拉框改选 1080p，并通过 `F9` 回传 `mem_ledger.txt` 协助评估。
- **内存要求**：`0.0.3` 3D 稳态物理内存已压至约 **7.8–9.5 GiB**（10 分钟多区末态约 **10.4 GiB**），虚拟内存提交稳态约 **17.6–20.0 GiB**（10 分钟峰值约 **24.7 GiB**）。**最低 16 GB、推荐 32 GB+**（16 GB 内存用户请确保系统页面文件 ≥ 16 GB 并关闭浏览器等高内存占用程序）。

### 2. NVIDIA 显卡（`0.0.7`–`0.0.15` 已完成 RTX 4060 Ti 16 GB 实机验证）

- **实机验证型号**：已在 **NVIDIA GeForce RTX 4060 Ti 16 GB + Intel Core i5-12490F + Windows 10 22H2（驱动 560.94）** 上完成全流程实机闭环验证：人物服装/皮肤黑块与面部黑膜已归零，干净 Step 8 与干净首局 PSO 内置热集预热通过（`PASS_FAST 60/60`，全程前台 PSO 加载压至 `66.9 ms`、`>=20 ms` 尖刺归零、`cold_compile=0`），过场 `1.00×` 正常倍速，本地显存约 `6.4–7.9 GiB`。
- **1:1 原生最高画质实测性能与诚实说明**：在 1:1 内部渲染比例（零升采样、全硬件光追 GI+反射、Series X 最高画质）下，RTX 4060 Ti 16 GB 开放世界实测为 **1080p 市区约 28–32 fps / 驾驶约 25 fps，1440p 市区达 25.3–25.8 fps（`38.81–39.52 ms`）/ 驾驶约 20.3 fps，4K 约 12–14 fps**（1440p 最高画质主要受 128-bit 显存带宽限制）；建议中端 N 卡优先选择 1080p，画质调节选项与进一步优化仍在后续排期。
- **其它型号提示**：除 RTX 4060 Ti 16 GB 外的其它 GeForce RTX 20 / 30 / 40 / 50 系列显卡（驱动 ≥ 531.18）尚未逐一实机覆盖；游玩中若遇到异常请按 `F9`，退出后在启动器点「导出日志」并在 [Issues](https://github.com/Native-Game-S/doomsday/issues) 反馈（公开上传前请自检隐私，**切勿上传任何游戏原件、存档、PSO 缓存或已转译资产**）。

### 3. Intel / 其它显卡

- **未测试，不支持**。

---

## 下载与转译使用说明

1. 前往 [**GitHub Releases**](https://github.com/Native-Game-S/doomsday/releases) 下载最新正式发布包（当前为 [`v0.0.16`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.16)，含 `doomsday-0.0.16.zip` 与 `.sha256` 校验文件），核对 SHA-256 后解压到任意独立目录（**不要**解压到游戏原件目录内）。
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
| `doomsday-0.0.14`（`seq=836`，[`v0.0.14`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.14)） | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | `tools/shader_compiler.exe` 与 `0.0.13` 逐字节一致。 |
| `doomsday-0.0.15`（`seq=868`，[`v0.0.15`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.15)） | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | `tools/shader_compiler.exe` 与 `0.0.13` 逐字节一致。 |
| **`doomsday-0.0.16`**（`seq=881`，[`v0.0.16`](https://github.com/Native-Game-S/doomsday/releases/tag/v0.0.16)） | `B99D2D1BAD127F309B0C982699320797306DE50205E9FED0B381D56E6D61E702` | [`shader-compiler-c3f61d5`](https://github.com/Native-Game-S/doomsday/tree/shader-compiler-c3f61d5) | `tools/shader_compiler.exe` 与 `0.0.13` 逐字节一致。 |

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
