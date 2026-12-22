# doomsday — 开源组件与对应源码仓库

> **doomsday for Windows — Open-Source Components & Corresponding Source Repository**

本仓库是 `doomsday`（Windows 原生 D3D12 移植项目）的公开开源组件仓库，当前发布独立的离线着色器编译工具 **`tools/shader_compiler/`**（**GNU GPL v3.0**）完整对应源码及第三方许可声明。

> **免责与资产边界声明**：本仓库**不包含任何游戏原始文件、受版权保护的游戏资产、密钥或已转译资产**；使用者需自备合法原件。

---

## 许可与隔离边界（License & Process-Isolation Boundary）

- **`tools/shader_compiler/`（GNU GPL v3.0）**：
  - 包含离线批量着色器编译器 `shader_compiler`（`src/main.rs`）及其翻译库 `gfx10_dxil`（衍生自 GPL-3.0 上游项目 VIctory / larp `crates/victory-shader`）。
  - 完整许可正文见 [`tools/shader_compiler/LICENSE`](tools/shader_compiler/LICENSE)，上游署名、修改摘要与对应源码说明见 [`tools/shader_compiler/NOTICE`](tools/shader_compiler/NOTICE)。
  - `shader_compiler.exe` 在离线准备阶段**仅作为独立外部命令行子进程运行**，不链接入任何其他二进制，也不共享进程地址空间。
- **其余闭源组件**：
  - `doomsday` 的其余闭源组件（启动器、原生 Windows / D3D12 运行库及其他离线准备工具）另行以二进制形式分发，**不含任何 GPL-3.0 衍生源码或 Copyleft 依赖**。
- **第三方许可声明**：
  - 全部宽松许可上游组件（MIT / Apache-2.0 / Unlicense）与 Microsoft Windows SDK `dxil.dll` 再分发声明见 [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt)。

---

## 独立构建与测试（Build & Test）

环境要求：Windows x64 + Rust 工具链（`edition = "2024"`，`x86_64-pc-windows-msvc`）。

### 1. 构建 `shader_compiler.exe`

```powershell
cargo build --release --locked -p shader_compiler
```

构建产物位于 `target/release/shader_compiler.exe`。离线签名与校验需要 Windows SDK 可再分发组件 `dxil.dll`（位于工具同目录或 Windows SDK 安装路径）。

### 2. 运行测试

```powershell
# CLI crate 测试
cargo test --release --locked -p shader_compiler

# 翻译库单元测试（默认在无外部资产时跳过依赖 shaders.rpf 的用例；
# 注：26 项遗留上游 valu_tests / wave64_tests 仍沿用旧根输入布局，
# 其余 217 项核心 IR/优化/光追/时间化 Pass 单测均通过）
cargo test --release --locked -p gfx10_dxil
```

如需运行依赖只读原版 `shaders.rpf` 的离线光追着色器校验用例，可通过环境变量指定路径：

```powershell
$env:GTA6_SHADERS_RPF = "path\to\shaders.rpf"
cargo test --release --locked -p gfx10_dxil rayquery_gi_tests
```

---

## 二进制发版与对应源码 Tag 对照表（GPL-3.0 §6）

每个对外分发包中包含的 `tools/shader_compiler.exe` 均可精确对应到本仓库中的源码标签：

| 分发包版本 | 包内 `tools/shader_compiler.exe` SHA-256 | 对应源码 Tag | 说明 |
|---|---|---|---|
| `doomsday-ab6962c`（`seq=676`） | `07317BA29577E866B84DAA1F21324B5DD0BF19766D862D0A46E90CBB97DC1BC4` | `shader-compiler-7ee48bd` | 与 `ab6962c` 编译期代码一致；`7ee48bd` 仅去除 `#[cfg(test)]` 测试文件 `rayquery_gi_tests.rs` 中的本机绝对路径，零改动发布版编译器代码。 |

---

## 目录结构

```text
.
├── Cargo.toml                  # 仅包含 shader_compiler 与 gfx10_dxil 的最小独立 workspace
├── Cargo.lock                  # 锁定依赖版本，支持离线/可复现构建
├── .gitignore
├── README.md
├── THIRD_PARTY_NOTICES.txt     # 第三方与微软 SDK 许可声明
└── tools/
    └── shader_compiler/        # GNU GPL v3.0 独立离线着色器编译器完整源码
        ├── LICENSE
        ├── NOTICE
        ├── README.md
        ├── Cargo.toml
        ├── src/main.rs
        └── gfx10_dxil/
```
