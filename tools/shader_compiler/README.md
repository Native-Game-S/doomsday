# `shader_compiler` (Offline GFX10.3 → PC SM 6.6 DXIL Compiler)

`shader_compiler` is an **independent, GPL-3.0-licensed** offline command-line
tool that translates AMD GFX10.3 / RDNA2 console shaders into PC Shader Model 6.6
DXIL packages (`G6DX`), validated and signed offline using Microsoft's
redistributable `dxil.dll`.

## License

- **License**: GNU General Public License v3.0 (`LICENSE`).
- **Attribution & Modifications**: See `NOTICE`.
- **Scope**: Both `tools/shader_compiler/src/main.rs` (CLI front-end) and
  `tools/shader_compiler/gfx10_dxil/` (translator library, derived from the
  GPL-3.0 `victory-shader` crate of VIctory / larp) are distributed together
  under GNU GPL v3.0.
- **Process Boundary**: `shader_compiler.exe` runs only as a standalone external
  CLI process during offline asset cooking. It is never statically or dynamically
  linked into the launcher, runtime DLLs, or other offline tools.

## Building from Source

Requirements: Rust toolchain (`edition = "2024"`, `x86_64-pc-windows-msvc`).

```powershell
cargo build --release --locked -p shader_compiler
```

Output binary: `target/release/shader_compiler.exe`.

## Running Tests

```powershell
cargo test --release --locked -p gfx10_dxil
```
