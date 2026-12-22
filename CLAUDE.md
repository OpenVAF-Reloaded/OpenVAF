# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

OpenVAF-reloaded is a Verilog-A compiler written in Rust that outputs dynamic libraries compatible with the OSDI API (currently version 0.5). The compiler transforms Verilog-A compact device models into optimized native code for circuit simulators like ngspice, SPICE OPUS, and VACASK.

The project is a fork of Pascal Kuthe's original OpenVAF compiler, maintained by Árpád Bűrmen since 2024, with LLVM 18 support contributed by Kreijstal.

## Build Commands

### Prerequisites
- **Rust toolchain**: Install with profile "complete"
- **LLVM 18 to 23**: chosen at build time with the Cargo feature `llvm18` … `llvm23`. There is no default, so every `cargo build`/`check`/`test` needs `--features llvmXX`.
- **Environment variable**: Set `LLVM_SYS_<ver>_PREFIX` to the LLVM installation directory (`LLVM_SYS_181_PREFIX` for LLVM 18, `LLVM_SYS_211_PREFIX` for LLVM 21, …, `LLVM_SYS_231_PREFIX` for LLVM 23)
- **Auto-detection**: `./configure` finds an installed LLVM (or `./configure --llvm=18` forces one) and saves the choice to `.llvm-version`; `./build.sh` then builds and tests with it (`./build.sh --release`, `./build.sh --test --release`)

### Building the Compiler
```bash
# Build release version (recommended)
cargo build --release --features llvm18 --bin openvaf-r

# Build debug version
cargo build --features llvm18 --bin openvaf-r

# The binaries are output to:
# - target/release/openvaf-r (release)
# - target/debug/openvaf-r (debug)
```

### Testing
```bash
# Run fast tests only (default)
cargo test --features llvm18
cargo test --release --features llvm18  # On release build

# Run all tests including slow ones
RUN_SLOW_TESTS=1 cargo test --release --features llvm18

# Run the integration tests (real-world models in integration_tests/)
RUN_DEV_TESTS=1 cargo test --release --features llvm18 --test integration

# Update test snapshots (when you've intentionally changed MIR/IR generation)
UPDATE_EXPECT=1 cargo test --release --features llvm18
```

**Note**: Some expected test results are in `.snap` files in `openvaf/test_data/`, while others are hard-coded in test source files (e.g., `openvaf/mir_autodiff/src/builder/tests.rs`) and must be updated manually.

### Python Bindings
```bash
# Build verilogae Python package
cargo xtask verilogae build

# Run verilogae tests
cargo xtask verilogae test

# Publish verilogae (with platform flags)
cargo xtask verilogae publish --windows
```

## Architecture

### Compilation Pipeline

The compiler follows a multi-stage pipeline similar to rustc:

1. **Lexing & Parsing** (`openvaf/lexer`, `openvaf/parser`, `openvaf/tokens`)
   - Tokenizes Verilog-A source files
   - `tokens`: Token and syntax kinds shared by the lexer and the parser
   - Builds concrete syntax trees using the `rowan` library

2. **Preprocessing** (`openvaf/preprocessor`)
   - Handles `include directives and macro expansion
   - Controlled by macro flags passed via CLI

3. **HIR (High-Level Intermediate Representation)** (`openvaf/hir_def`, `openvaf/hir`, `openvaf/hir_lower`, `openvaf/hir_ty`)
   - `hir_def`: Desugars syntax into HIR definitions
   - `hir_ty`: Type inference and checking
   - `hir_lower`: Lowers HIR to MIR

4. **MIR (Mid-Level Intermediate Representation)** (`openvaf/mir`, `openvaf/mir_build`, `openvaf/mir_opt`, `openvaf/mir_autodiff`)
   - `mir_build`: Constructs MIR from HIR
   - `mir_autodiff`: Automatic differentiation for Jacobian computation
   - `mir_opt`: MIR-level optimizations
   - `mir_reader`: Utilities for reading/debugging MIR
   - `mir_interpret`: MIR interpreter (used by autodiff, sim_back and osdi tests)

5. **Code Generation** (`openvaf/mir_llvm`, `openvaf/linker`)
   - `mir_llvm`: LLVM IR generation from MIR
   - `linker`: Links generated code into `.osdi` dynamic libraries

6. **OSDI Interface** (`openvaf/osdi`)
   - Defines the OSDI 0.5 API structures (header `openvaf/osdi/header/osdi_0_5.h`)
   - Handles module descriptors, parameters, Jacobian entries

### Database Architecture

Uses `salsa` for incremental compilation:
- **BaseDB** (`openvaf/basedb`): File system, VFS, parsing, linting
- **CompilationDB** (`openvaf/hir`): Extends BaseDB with semantic analysis

### Key Components

- **VFS** (`openvaf/vfs`): Virtual file system for source management
- **Syntax** (`openvaf/syntax`): Rowan-based CST with source mapping
- **Target** (`openvaf/target`): Platform-specific codegen configurations
- **Sim Backend** (`openvaf/sim_back`): Simulation-specific transformations
- **Driver** (`openvaf/openvaf`): Library that runs the whole compilation (`compile`, `expand`), selects the llvm-sys version by feature
- **CLI** (`openvaf/openvaf-driver`): The `openvaf-r` binary (argument definitions in `cli_def.rs`, crash reports)
- **Supporting Libraries** (`lib/`):
  - `arena`: Arena allocator for HIR/MIR nodes
  - `bforest`: B-tree forest data structure
  - `typed_indexmap`: Type-safe indexed collections
  - `stdx`: Standard library extensions
  - `paths`: Path handling utilities
  - `bitset`: Dense, sparse and hybrid bit sets and bit matrices
  - `workqueue`: De-duplicating work queue over dense indices
  - `list_pool`: Small lists of entity references
  - `base_n`: Converts unsigned integers to strings in a given base
  - `mini_harness`: Test runner for the tests that run over a directory of test files

### Python/FFI Bindings

- **verilogae** (`verilogae/`): Python package exposing OpenVAF functionality
  - `verilogae_ffi`: C/C++ FFI layer (cbindgen/cppbindgen)
  - `verilogae_py`: PyO3-based Python bindings

## Development Workflow

### Debugging in VS Code
- Copy `.vscode/launch-openvaf-r.json` to `.vscode/launch.json`
- Two configurations available: Linux (CodeLLDB) and Windows (C++ tools)
- Debug builds disable rayon parallelization (`RAYON_NUM_THREADS=1`) for easier debugging

### Compiler Output Options
```bash
# Dump unoptimized MIR
openvaf-r --dump-unopt-mir model.va

# Dump optimized MIR
openvaf-r --dump-mir model.va

# Dump unoptimized LLVM IR
openvaf-r --dump-unopt-ir model.va

# Dump optimized LLVM IR
openvaf-r --dump-ir model.va

# Print the hidden state of each compiled module (implies -s/--hidden-state)
openvaf-r --dump-hs model.va
```

### WebAssembly Target
`openvaf-r --target wasm32-unknown-emscripten model.va -o model.osdi` builds an Emscripten side module (for Pyodide). This needs an LLVM built with the `WebAssembly` target (check with `llvm-config --targets-built`) and `wasm-ld`, taken from `OPENVAF_WASM_LD`, else `$EMSDK/upstream/bin/wasm-ld`, else the PATH. Without the WebAssembly target the `cli::link_diode_wasm` test fails; without `wasm-ld` it is skipped.

### Integration Tests
Located in `integration_tests/` with real-world device models (BSIM, MEXTRAM, EKV, etc.). Some models have restrictive licenses and don't affect the OpenVAF binary license.

Test data snapshots are in `openvaf/test_data/` organized by category:
- `ast/`: Abstract syntax tree snapshots
- `mir/`: MIR snapshots
- `osdi/`: OSDI descriptor snapshots
- `ui/`, `syn_ui/`: User-facing diagnostic snapshots
- `item_tree/`, `body/`: HIR item tree, def map and body dumps (`hir_def` tests)
- `contributions/`: Branch contribution topology and MIR snapshots (`sim_back` topology tests)
- `dae/`: DAE system and MIR snapshots (`sim_back` DAE tests)
- `init/`: Instance setup and eval MIR snapshots (`sim_back` init tests)
- `hidden_state/`: Models for the hidden state detection tests (`sim_back` context tests)

## OSDI 0.5 API

OpenVAF-reloaded generates models with OSDI 0.5 API. OSDI 0.4 extended 0.3 with:
- Parameter given flags for model/instance parameters
- Jacobian array extraction functions
- Model input lists (node pairs)
- Offset-based Jacobian loading (for harmonic balance)
- Nature/discipline/unit descriptors
- `OSDI_DESCRIPTOR_SIZE` symbol for binary compatibility

OSDI 0.5 adds:
- Support for Meisam Bahadori's extensions (absdelay(), indirect branch assignments, vector ports, Laplace transforms, hierarchy via flattening)
- Proper support for hidden state
- Device flags in the descriptor (e.g. whether the model uses `$abstime`)
- A changed nature/discipline API (not compatible with 0.4)

New members are always appended after the existing ones, so the descriptor stays backward-compatible with OSDI 0.3 when cast appropriately. The README describes what a 0.3 simulator must change to load 0.5 models; the Verilog-A extensions are listed in `Verilog-A.md`.

## Code Organization

- **openvaf/**: Main compiler crates
- **verilogae/**: Python bindings
- **lib/**: Shared utility libraries
- **integration_tests/**: Real-world test models
- **xtask/**: Build automation tasks
- **melange/**: (Secondary component, minimal documentation)
- **sourcegen/**: Code generation utilities

## Important Notes

- The project uses workspace resolver version 2
- LLVM 18 to 23 are supported, each through its own `llvm-sys` crate (`llvm-sys-181` … `llvm-sys-231` in `openvaf/mir_llvm/Cargo.toml`), selected by the `llvmXX` feature
- Custom salsa fork: `git = 'https://github.com/pascalkuthe/salsa'`
- Rust edition: 2021, minimum version varies by crate
- Release builds use `lto = "off"` and `incremental = true` for faster iteration
- Optimized profile (`opt`) available with full LTO for production builds

## Conventions

- **Formatting**: format only the files you changed, with `rustfmt --edition 2021 <file>...`. `cargo fmt -- <file>` formats the whole workspace. Some imported code is committed unformatted on purpose and is reformatted in a separate commit.
- **Test helpers**: Cargo builds every top-level `tests/*.rs` file as its own test crate, so helper modules go in a subdirectory (`tests/<name>/mod.rs`, like `tests/load/` and `tests/mock_sim/`).
- **Before reporting tests as passing**: filtered runs are fine while iterating, but finish with the full `cargo test --release --features llvm18`.
- **VACASK**: never edit `external/vacask`, even when an OpenVAF change (e.g. to the OSDI header) makes it out of date. Only note what VACASK would need.

## Pull request review
- Read the PR message. If it is not clear what PR does, ask. 
- See if PR affects only the feature is it fixing (adding). 
- See if it affects existing functionality. 
- Report things that are not ok (have been overseen by the contributor). 
- Check if equivalent functionality is already present. 
