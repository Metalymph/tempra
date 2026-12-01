<h1 align="center">
  <img src="assets/branding/tempra-logo.png" alt="Tempra" width="320">
</h1>

<p align="center"><strong>One specification. Many worlds.</strong></p>

A simple, type-safe, expressive programming language designed for pure scripting
and efficient native software. AI-friendly by design.

> **Experimental — in active development.** Tempra Script is the first delivery
> target. The native backend and full memory-model conformance are not yet complete.

[Documentation](docs/README.md) · [Examples](examples/) · [Roadmap](docs/roadmap.md)

## Why Tempra?

Tempra aims to make the journey from a small script to native software feel like
working in the same language, not moving between different languages or dialects.
Its design favors explicit semantics, readable code and predictable execution.

- **Simple:** a small, consistent syntax, immutable bindings by default and
  explicit mutation.
- **Type-safe:** static checking, algebraic data types and explicit optional and
  fallible values instead of null references and exceptions.
- **Value-oriented:** value semantics by default, with explicit ownership and
  borrowing contracts rather than an implicit object-reference model.
- **Effect-aware:** capability contracts such as `@deny(...)` and `@pure` make
  restrictions on observable behavior explicit on supported compilation paths.
- **AI-friendly by design:** consistent syntax and semantics, explicit contracts,
  deterministic diagnostics and verifiable compiler artifacts help both humans
  and coding agents understand, generate and review code. Dedicated agent tooling
  is part of the planned toolchain.

These are design principles, not a claim that every specified feature has already
passed its implementation or proof gates.

## A taste of Tempra

### Pure scripting

A script can run directly from source without a user-managed ahead-of-time build
or a mandatory `main` function. For example, the repository contains this
[file-reading script](examples/script_read.tmpr):

```tempra
let text = fs.read("examples/sample.txt")?
print(text)
```

Here *pure scripting* means a direct scripting workflow, not functional purity
or a restriction on I/O. The `@pure` effect contract has its own precise meaning
in the [capability specification](docs/specs/effects-v0.1.md).

### Structured programs

The same language supports named functions and an explicit application entry
point, as in [hello.tmpr](examples/hello.tmpr):

```tempra
fn main() {
    print("hello")
}
```

Explore [the source examples](examples/), the [type tutorial](docs/TYPES_TUTORIAL.md)
and the [standard library tutorial](docs/STDLIB_TUTORIAL.md) for more. Execution
coverage varies by runtime while the VM migration is in progress.

## One language, two delivery targets

| | Tempra Script | Tempra Native |
| --- | --- | --- |
| Purpose | Scripts, automation and interactive development | Efficient native applications and systems software |
| Execution target | Verified bytecode and a stack VM | LLVM ahead-of-time native compilation |
| Memory-management target | Acyclic automatic reference counting (ARC NO-CYCLE) | GC-free and reference-counting-free managed values where sound and practical |
| Status | In development; VM execution is experimental | Planned |

Both targets share the source language, type system, ownership rules and effect
contracts. Backend-specific optimizations must not change source-level semantics.

The intended compiler pipeline is:

```text
Source → Lexer → Parser → Checked HIR → Verified TIR
                                        ├─ Bytecode → Verified stack VM
                                        └─ LLVM AOT → Native executable (planned)
```

The current default `run` path still uses the HIR interpreter; the experimental
VM must pass the remaining parity and semantic gates before becoming the default.
The memory-management targets are not current implementation guarantees.

## Getting started

The compiler is written in Rust. To build the development CLI, install the stable
Rust toolchain (see [rust-toolchain.toml](rust-toolchain.toml)), clone the repository
and run these commands from its root:

```bash
git clone https://github.com/Metalymph/tempra.git
cd tempra
cargo build --locked -p tempra-cli
cargo run --locked -p tempra-cli -- run examples/hello.tmpr
```

To try the experimental bytecode VM, use the [VM smoke example](examples/vm_smoke.tmpr):

```bash
cargo run --locked -p tempra-cli -- run --experimental-vm examples/vm_smoke.tmpr
```

This example performs an array read and returns exit status `0` on success;
it does not print output. `hello.tmpr` and the file-reading script above use
built-in I/O that is not yet supported by the experimental VM path.

To inspect diagnostics, effects and intermediate representation of a program
in the supported VM subset:

```bash
cargo run --locked -p tempra-cli -- check examples/vm_smoke.tmpr
cargo run --locked -p tempra-cli -- effects examples/vm_smoke.tmpr
cargo run --locked -p tempra-cli -- emit-tir examples/vm_smoke.tmpr
```

These are development commands, not a stable distribution or installation API.
See the [Developer Guide](docs/DEV_GUIDE.md) and [Tooling](docs/TOOLING.md) for
additional workflows.

## Implementation status

| Area | Current status |
| --- | --- |
| Language frontend | Lexer, parser, HIR and type checking implemented on the supported surface |
| Compiler and VM | TIR, bytecode, verification, cache and experimental stack VM implemented; parity ongoing |
| Effects | Capability analysis and enforcement implemented on documented paths |
| Ownership | Read loans and owned nominal layouts supported on bounded paths; full conformance pending |
| Compile-time execution | HIR-based evaluation; shared VM execution planned |
| Tooling | Development CLI and existing language tooling; broader tooling and agent workflows planned |
| Native AOT | Planned; not a released backend |

Ownership conformance remains in progress: generic enum certification, exclusive
and projected loans, structural borrow provenance, legacy slice removal and
final certification gates are still open. P0.7 and M5 are not complete. Passing
regression tests are not a formal proof or a release certificate.

See the [roadmap](docs/roadmap.md) for milestones and acceptance criteria.

## Documentation

| Topic | Reference |
| --- | --- |
| Documentation index and authority map | [Documentation](docs/README.md) |
| Language surface | [Surface Specification v0.2](docs/TEMPRA_SURFACE_SPEC_v0.2.md) |
| Memory and ownership | [Memory & Ownership v0.4](docs/Tempra_Memory_Ownership_v0.4.md) |
| Effects | [Capability Contracts](docs/specs/effects-v0.1.md) · [Specialized Effects](docs/specs/specialized-effects-v0.2.md) |
| Compiler and runtime | [Architecture](docs/architecture/ARCHITECTURE.md) · [TIR](docs/TIR_SPEC.md) · [Bytecode ISA](docs/BYTECODE_ISA.md) |
| Standard library and tooling | [Standard Library](docs/STDLIB.md) · [Tooling](docs/TOOLING.md) |
| Development and roadmap | [Developer Guide](docs/DEV_GUIDE.md) · [Roadmap](docs/roadmap.md) |

## Contributing

Use the [contributor guidance](AGENTS.md) and the [Developer Guide](docs/DEV_GUIDE.md).
Run the relevant checks before submitting changes. The workspace provides these
common commands:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-features --locked
cargo test --workspace --all-features --locked
```

The repository also provides a [justfile](justfile) for development workflows.

## License

See [LICENSE](LICENSE).
