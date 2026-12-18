# Tempra — Bytecode ISA

**Version:** v0.2 (documentation consolidation)
**Status:** Current v0 stack-VM instruction families plus normative requirements for future ownership-aware execution. **Not** an implementation or ABI-completeness certificate.
**Scope:** Tempra Script's portable bytecode instruction semantics, structural verification, arithmetic, calls, and the migration requirements from [Memory & Ownership v0.4](Tempra_Memory_Ownership_v0.4.md).

## 1. Authority and boundaries

This document replaces the former *Bytecode ISA Specification v0.1*. It is read together with:

- [BYTECODE_VM.md](BYTECODE_VM.md) — VM execution, frames, runtime values and current integration.
- [TIR_SPEC.md](TIR_SPEC.md) — typed intermediate semantics.
- [TIR_TO_BYTECODE.md](TIR_TO_BYTECODE.md) — translation and relocation.
- [BYTECODE_CACHE.md](BYTECODE_CACHE.md) — cache container, trust, verification and invalidation.
- [Tempra Memory & Ownership v0.4](Tempra_Memory_Ownership_v0.4.md) — **sole normative authority** for value, ownership, borrow, resource and memory safety semantics.
- [Specialized Effects v0.2](specs/specialized-effects-v0.2.md) and [Capability Contracts v0.1](specs/effects-v0.1.md) — effect-contract meaning.

**Status convention:** *Existing v0 instruction* describes the documented bytecode family, **not** guaranteed full source-level reachability. *Required by v0.4* indicates a future lowering/verifier obligation, **not** an implemented opcode. Historical claims should be checked against the active feature branch before any release.

The stack VM is the planned Tempra Script scripting runtime; Tempra Native's planned native backend is LLVM AOT. **No JIT or Cranelift path belongs to the target architecture.** Removing experimental Rust code is a separate engineering change.

## 2. Pipeline and representation

```text
Source
  → Lexer / Parser
  → Typed HIR + specialization/comptime pruning
  → TIR + verification/semantic contracts
  → TIR → Bytecode lowering
  → Bytecode verification
  → Tempra Script stack VM
```

The default execution path on the remote `main` snapshot may still be the HIR interpreter. The VM must not silently fall back after a failed bytecode lowering, verifier check, capability restriction or memory safety check. Switching the default requires an explicit parity gate.

The VM is stack-based. A function has a code body, local slots, an operand stack, a signature, a maximum stack bound, and optional debug information. A bytecode module contains constants, functions and code.

- Arguments are evaluated and pushed **left to right**.
- A `Call` consumes the declared arguments and initializes the callee's parameter locals.
- A non-`Unit` `Return` transfers one result to the caller. A `Unit` `Return` transfers no value.
- Control-flow targets must identify instruction boundaries; byte offsets, indices and encoding particulars are private to the current bytecode format.
- Source `let`/`var`, `ref`/`inout`, and `consume` meaning must not be inferred from physical slot or stack operations alone.

### 2.1 Binary stability and cache headers

The v0 instruction encoding and serialized cache are **not stable public ABI**. Source and compiler semantic revisions can invalidate existing artifacts.

The historical ISA document described a module magic value `TMPR`, while [BYTECODE_CACHE.md](BYTECODE_CACHE.md) documents the persisted **cache-container** magic `TMBC` and bytecode format version 2. These are not interchangeable claims: the cache spec governs its actual serialized header. Do not hard-code `TMPR` as the current cache magic.

A cache hit must pass compatibility/trust validation **and** bytecode verification. A raw decoder is not itself an execution authorization. Introducing ownership metadata, new verification semantics or changed effect enforcement requires the appropriate semantic-revision/cache migration.

## 3. Operand notation

In tables, `[a, b] → [c]` shows the top-of-stack input suffix (left to right) and its replacement. `T` denotes a verified operand type. The display names are documented v0 opcode names; byte values, exact operands, encodings, availability of optimised variants and current arity must be taken from the implementation when emitting test vectors.

### 3.1 Constants — existing v0 families

| Opcode | Operand | Stack effect | Meaning |
|---|---|---|---|
| `ConstUnit` | — | `[] → [Unit]` | Unit value |
| `ConstBool` | Boolean | `[] → [Bool]` | Boolean value |
| `ConstI64` | `i64` | `[] → [Int64]` | Signed integer |
| `ConstU64` | `u64` | `[] → [UInt64]` | Unsigned integer |
| `ConstF64` | `f64` | `[] → [Float64]` | Floating-point value |
| `ConstString` | Constant index | `[] → [String]` | UTF-8 value from constant pool |

`UInt8` exists in the language/runtime but the original v0 ISA does **not** list a dedicated `ConstU8`; do not infer one from this document. Numeric source reachability and conversion support may be narrower than bytecode-level tests.

### 3.2 Locals and stack — existing v0 families

| Opcode | Operand | Stack effect | Meaning |
|---|---|---|---|
| `LoadLocal` | Local index | `[] → [T]` | Read local value |
| `StoreLocal` | Local index | `[T] → []` | Assign local from stack |
| `Pop` | — | `[T] → []` | Discard stack value |
| `Dup` | — | `[T] → [T, T]` | Duplicate stack operand |

**Ownership qualification:** these are *physical instruction descriptions*, not permissions to duplicate resources or implicitly turn a borrow into an owned value. Under v0.4:

- Loading a duplicable value may be lowered with a physical copy, reuse, or move if observationally equivalent.
- Loading or duplicating a nonduplicable resource cannot create two independent owners.
- A `consume` transfer invalidates the source **semantically**; the checker/verifier must reject later uses.
- `Pop`/slot overwrite/return/unwind must not leak or double-release owned resources.
- Existing opcodes alone do not establish these guarantees. An ownership-aware TIR/bytecode representation, metadata, or an equivalent verified protocol must supply them. **No new concrete opcode is mandated here.**

**A1 ownership-aware implementation contract:** `LoadLocal` reads a value at
the time of the instruction, including when the slot is an incoming scalar
borrow. It must not put a raw borrow handle on the operand stack. `StoreLocal`
assigns a value (through an exclusive incoming place when applicable); it cannot
bind or copy a raw handle. `BorrowLocal`, `BorrowLocalMut` and `BorrowSliceMut`
are the explicit handle producers. The verifier checks the matching capture or
direct-call consumer. The serialized format version is incremented when this
contract changes because old code may rely on implicit handle copying.

**A3.2a read-return contract (format 11):** a read-only slice uses the
`ReadSlice` type tag (10), distinct from `Any` and `ExclusiveSlice`. Function
records include an optional zero-based runtime parameter index after the return
type (presence byte 0 or 1, then a little-endian u32 when present). A defined
function returning `ReadSlice` must identify a non-exclusive read-slice
parameter. The verifier checks that each reachable return preserves that
origin through loads, stores, subviews and direct calls; CFG merges retain only
proven origins. Unknown aggregate projections and indirect return ABIs cannot
establish the proof. This gate does not yet establish all dynamic read-loan
lifetimes or change the physical `Rc`-backed runtime representation. Exclusive
slice return/downgrade remains unsupported. The instruction IDs are unchanged.

### 3.3 Arithmetic — existing v0 families

| Type | Add | Sub | Mul | Div |
|---|---|---|---|---|
| `Int64` | `AddI64` | `SubI64` | `MulI64` | `DivI64` |
| `UInt64` | `AddU64` | `SubU64` | `MulU64` | `DivU64` |
| `Float64` | `AddF64` | `SubF64` | `MulF64` | `DivF64` |

Each binary arithmetic instruction consumes two same-typed operands and produces one same-typed result.

**`Int64`:** checked add, subtract, multiply and divide. Overflow is a controlled error; division by zero is a separate controlled error; `Int64::MIN / -1` overflows. Unary signed negation must obey the checked contract, regardless of its lowering sequence. These operations conservatively require `Panic` until proven otherwise by an independently approved mechanism.

**`UInt64`:** checked addition/multiplication overflow, subtraction underflow, division by zero. Do not silently reinterpret them as signed integer operations or wrap.

**`Float64`:** IEEE 754 behaviour, including NaN, infinities, signed zero and division by zero. Arithmetic must not be rewritten into checked integer operations. `LtF64` and `GtF64` are ordered comparisons, both false if either operand is NaN.

The runtime must report controlled Tempra failures rather than expose Rust panics, undefined behaviour, incidental host traps or unchecked arithmetic.

### 3.4 Comparison and Boolean operations — existing v0 families

| Opcode | Stack effect | Meaning |
|---|---|---|
| `Eq` | `[T, T] → [Bool]` | Equality subject to type/operator rules |
| `LtI64`, `GtI64` | `[Int64, Int64] → [Bool]` | Signed comparisons |
| `LtU64`, `GtU64` | `[UInt64, UInt64] → [Bool]` | Unsigned comparisons |
| `LtF64`, `GtF64` | `[Float64, Float64] → [Bool]` | IEEE-ordered comparisons |
| `Not` | `[Bool] → [Bool]` | Negation |
| `And`, `Or` | `[Bool, Bool] → [Bool]` | Boolean combination |

`Eq` is not a licence to compare closure values, arbitrary raw addresses or noncomparable resources. The type checker determines comparability. Source-level `&&` and `||` must retain short-circuit evaluation; an eager `And` or `Or` opcode cannot replace it unless the operands have already been evaluated with equivalent control flow.

### 3.5 Branches, calls and returns — existing v0 families

| Opcode | Operand | Stack effect | Meaning |
|---|---|---|---|
| `Jump` | Target | No data result | Unconditional branch |
| `JumpIfFalse` | Target | `[Bool] → []` | Conditional branch |
| `Call` | Function index, arity | `[args…] → [ret?]` | Direct call |
| `Return` | — | `[ret?] → []` | Function return |
| `Unreachable` | — | No valid successor | Controlled execution failure if reached |

At joins, the stack shape and types must agree. Jumps cannot enter the middle of an operand encoding. Call arity and argument types must match the target function's verified signature; source-specialization IDs must map consistently to concrete bytecode function indices.

Error propagation through `?` is ordinary checked control flow over `Result` values; it is **not** exception unwinding.

### 3.6 Enums — existing documented v0 families

| Opcode | Operand | Stack effect | Meaning |
|---|---|---|---|
| `MakeEnum` | Enum, variant, count | `[payloads…] → [enum]` | Create variant |
| `Tag` | — | `[enum] → [tag]` | Inspect variant tag |
| `Unwrap` | Variant, index | `[enum] → [T]` | Checked payload extraction |

The tag's exact runtime representation is an implementation detail. Pattern matching must preserve arm order, guards, exhaustiveness and source-level ownership rules, even if a particular lowering stage does not yet support every pattern.

### 3.7 Arrays, tuples, slices and strings — existing documented v0 families

| Opcode | Operand | Stack effect | Meaning |
|---|---|---|---|
| `MakeArray` | Element count | `[elements…] → [Array]` | Own array value |
| `MakeTuple` | Element count | `[fields…] → [Tuple]` | Positional product |
| `GetIndex` | — | `[collection, index] → [T]` | Bounds-checked lookup |
| `Slice` | — | `[collection, start, end] → [Slice(T)]` | Borrowed view |
| `Len` | — | `[collection] → [Int]` | Element count / string scalar count |
| `Size` | — | `[String] → [Int]` | UTF-8 byte size |
| `Bytes` | — | `[String] → [Slice(UInt8)]` | Read-only bytes view |

The notation does **not** prescribe whether a collection operand is physically retained, borrowed, consumed or loaded via a helper: that distinction is semantic and depends on the verified contract.

Normative requirements from v0.4:

1. `Slice(T)` is a non-owning read-only view; `inout Slice(T)` is a checked exclusive mutable access, **not** a separate public `MutableSlice(T)`.
2. A borrowed slice does not keep its owner alive; every live use requires valid provenance.
3. `Range` is a value independent of a buffer. Slicing applies a half-open interval `[start, end)` and checks bounds at application.
4. `Bytes` must not expose writable string bytes through a read-only view.
5. No silent copy may repair an illegal escaping borrow.
6. Mutable access, views of temporary owners and data crossing suspension points require v0.4 checks. The `Slice` instruction alone does not encode a complete borrow proof.

`GetIndex` and `Slice` require checked indices. A malformed operand or wrong type must not trigger an uncontrolled host panic.

## 4. Structural bytecode verification

Before execution of a bytecode module the verifier must establish, within its currently supported feature surface:

1. **Instruction decoding:** valid opcodes, operands and constant/function/local indices.
2. **CFG integrity:** jump targets align with instruction boundaries; all reachable blocks have legal terminators.
3. **Stack discipline:** no underflow; consistent stack height/type on join; correct return shape; declared `max_stack` respected.
4. **Locals:** definite initialization before load; assignments meet slot/type constraints.
5. **Calls:** arity, argument type, return type and function identity are correct.
6. **Typed operations:** numeric opcode selection follows verified types; no accidental unsigned/float-to-signed rewriting.
7. **Failure containment:** invalid input or impossible reachable `Unreachable` is reported safely, not converted into undefined host behaviour.

Structural verification **is not equivalent** to having implemented the entire v0.4 ownership checker. A future verified bytecode boundary must also preserve ownership-acquisition and consumption, loan scopes, provenance, exclusive access, cleanup on every exit, nonduplicable types, capture modes and suspension restrictions. These requirements may be encoded by additional facts/instructions or by a checked lowering certificate; the representation remains **open**, not silently assumed present.

Untrusted or stale cache artifacts must never bypass these checks.

## 5. Capability and effects boundary

`@deny(...)`, `@pure`, and specialized effect restrictions are checked by the compiler on the supported path. Current frontend-only `check` or generic IR emission is **not automatically** a certificate that all runtime/capability contracts were enforced.

- `@pure` denies I/O, process, spawn and nondeterminism; it does **not** by itself deny allocation or panic.
- `@deny(alloc)` must apply a conservative, backend-independent allocation contract. A possible dynamic copy/compaction cannot be accepted merely because one optimizer may eliminate it.
- A bytecode cache hit cannot bypass a newly required semantic analysis. A compatible artifact must carry sufficient trust information, or compilation must rerun the relevant check.
- A JIT is **not** part of the target architecture.

## 6. Lowering and optimization invariants

The original stack lowering materializes TIR values in local slots, emits loads before consumers, stores results after producers and patches branch targets after block emission. See [TIR_TO_BYTECODE.md](TIR_TO_BYTECODE.md).

Existing optimisation ideas include stack preallocation, superinstructions, instruction dispatch improvements and peephole removal of redundant temporary `StoreLocal`/`LoadLocal` pairs.

Each optimisation must preserve:

- evaluation order and Result/controlled-error behaviour;
- observable value independence and copy effects;
- `consume` invalidation and correct ownership transfer;
- borrow provenance, exclusive access and last-use termination;
- cleanup on ordinary return, error and cancellation where applicable;
- effect contracts and deterministic compiler outputs.

An optimisation may avoid a *physical* copy only when the semantic operation remains valid. It cannot make invalid source ownership or `@deny(alloc)` contracts acceptable through a target-specific lucky outcome.

## 7. Profiling and performance — VM only

Call counts, instruction counts, backedge counts, opcode histograms and superinstruction statistics may remain useful for VM profiling, benchmarking and optimisation. **Hotness is telemetry**, not a trigger for JIT compilation.

Do not document JIT options, native promotion, JIT fallback or Cranelift-specific ABI as future ISA capabilities. Historical prototypes belong under `docs/archive/jit/`.

## 8. Comptime migration gate

Current remote documentation describes a K1 HIR-based `comptime` evaluator. Planned Tempra Script consolidation moves compile-time execution to the VM **only after** semantic parity is demonstrated.

The bytecode execution boundary must preserve selected-branch pruning, specializations, deterministic fuel/call-depth policies (or an explicitly approved revised policy), restricted host effects, error diagnostics and memory semantics. Counting raw bytecode instructions is not automatically equivalent to the existing HIR semantic-tick policy.

Comptime is an execution phase, **not** a public effect or permission to bypass borrowing.

## 9. Worked examples (illustrative, not serialized byte offsets)

### Arithmetic

```tempra
fn add(a: Int64, b: Int64) -> Int64 {
    a + b
}
```

```text
LoadLocal 0
LoadLocal 1
AddI64
Return
```

### Conditional

```tempra
fn max(a: Int64, b: Int64) -> Int64 {
    if a > b { a } else { b }
}
```

```text
LoadLocal 0
LoadLocal 1
GtI64
JumpIfFalse else
LoadLocal 0
Return
else:
LoadLocal 1
Return
```

Labels here illustrate CFG structure and are **not** literal bytecode operands.

## 10. Conformance and implementation ledger

| Case | Required result | Current guarantee? |
|---|---|---|
| Well-typed verified arithmetic | Correct typed value or controlled failure | Existing v0 contract on supported paths |
| Wrong numeric opcode/type | Rejected before execution | Existing structural/typed verification |
| Bad jump or uninitialized local | Rejected | Existing verification requirement |
| Cache artifact with stale semantics | Invalidated/recompiled | Existing cache contract |
| `Dup` of nonduplicable resource | Rejected | **v0.4 requirement; implementation not certified** |
| Borrow escaping an owner | Rejected | **v0.4 requirement; implementation not certified** |
| Mutating a live read-only slice | Rejected | **v0.4 requirement; implementation not certified** |
| Dynamic borrow through `.await()` | Rejected | **v0.4 requirement; async not certified** |
| Actor state isolated and handles cycle-safe | Per v0.4, handles deferred | **Not implemented/certified** |
| Comptime via bytecode VM | K1 parity gate passes before promotion | **Planned** |
| JIT/Cranelift runtime | No target path | **Legacy code removal separate** |

## 11. Implementation validation required before the documentation PR

Read the active VM branch and confirm actual instruction variants/operands, the precise structural verifier surface, source reachability, bytecode cache format, optimisation and profiling options. This document deliberately does **not** invent numeric opcode values, a final instruction count or completed ownership opcode definitions.

Future native Tempra Native/LLVM AOT must preserve the **same language semantics**, but is not required to share the bytecode encoding.

---

**Invariant:** *Bytecode may change; Tempra's checked semantics must not.*

### A3.2b.1 — Direct downgrade (format 12)

Format 12 extends the read-return contract to an incoming `ExclusiveSlice`
parameter with matching `inout` metadata. Opcode 63 (`ReadInoutSlice`, u32
local index) pops two Int64 bounds (start then end in stack order) and pushes
one `ReadSlice` value. It requires an incoming exclusive slice parameter, not
an ordinary owner or arbitrary local. Bounds are relative to that parameter.
The produced frame read loan owns no `Rc` and preserves the original owner
frame, slot and absolute subrange. Returning it releases the callee's
transient exclusive acquisition, where applicable; it does not release an
ancestor's enclosing exclusive access. A live read loan blocks incompatible
writes and reborrows; CFG last-use checks avoid retaining dead SSA aliases.

The existing format-11 descriptions above document the previous gate. This
extension covers direct scalar slice downgrade and typed read descriptors.
Legacy ordinary slices/bytes and untyped aggregate/foreign/callable lifetime
contracts are not certified by this gate.

### A3.2b.2 — Frame-owned scalar array read loans

`BorrowReadArray(LocalId)` (opcode 64; format 13, semantic revision 21)
consumes no stack operands and pushes a `ReadSlice` descriptor for the entire
initialized array local or a verified incoming whole-array `inout` parameter.
For a parameter, the VM validates the active exclusive handle and resolves its
original caller-frame array. `BorrowSliceMut` may reborrow that same whole
place with explicit bounds, without acquiring a second exclusive owner token.
The following `Slice` narrows the absolute read interval. Returning a read
slice directly from an `inout Array` remains outside the read-return ABI.
The owner is borrowed before either bound is evaluated. The descriptor does
not acquire an `Rc` of the underlying buffer. A symbolic owner and the current
value's liveness are checked before a conflicting write or exclusive borrow.
Because array locals still use `Any`, the VM also validates the actual value.
Typed incoming `ReadSlice` parameters are checked as potential frame loans.
This gate does not migrate temporary, static, projected or non-scalar array
views or string bytes. Opaque aggregate storage of frame loans is rejected
until a structural provenance contract exists.

### A4.1a.1 — Read loans for explicit owned element shapes

Format 13 and opcode 64 are unchanged; compiler semantic revision advances to
22. `BorrowReadArray` now supports local arrays whose TIR element type is
recursively composed of scalars, Unit, String, Array, Tuple, Option and
Result. Nominal structs/enums, callables and all Slice element types remain
outside this increment. The exclusive array/slice ABI remains scalar-only.

`GetIndex` on a frame read loan validates the actual selected element before
cloning it: nested legacy slices, frame loans, exclusive handles, callables
and uncertified nominal layouts are rejected, even inside arrays, tuples or
builtin enum payloads. This is a dynamic shape check, not a static shape
proof for bytecode `Any`. It does not scan the owner when creating a loan;
`Len` and subview creation do not inspect element values. Symbolic loan
provenance, owner invalidation and aggregate/ABI escape checks remain
independent of the dynamic guard. The extracted value owns its own value
semantics; a nested array can share its own COW buffer, not the outer view.

### Certified owned struct layouts (A4.1a.2a)

Format 14 adds a canonical owned-layout table after the function table.
The table is encoded as a u32 layout count, followed by each layout's name,
field count (u32), and field name/shape pairs, sorted by name. Shape tags
0–6 are Unit, Bool, Int64, UInt64, UInt8, Float64 and String; 7 is Array
(one shape), 8 Tuple (u32 length and shapes), 9 Option (one shape), 10 Result
(two shapes), 11 Struct (layout name). Strings use the existing u32 byte
length and UTF-8 encoding. Unknown tags, duplicate names/fields, unresolved
nominal references, recursive layouts and nesting of 64 or more are rejected
by decoding or verification. The metadata does not encode an ownership flag.

The verifier checks certified MakeStruct field sets and visible primitive
stack types. Any still erases aggregate shapes; before cloning a nominal
read element the VM checks its concrete field set and recursively checks the
field values against the serialized layout. The shape check does not establish
that a forged Any value has the nominal type expected by source code. It does
ensure that a successfully extracted value has no hidden slice, handle or
callable under the certified layout. No opcode changes. Semantic revision 23.

#### Concrete generic nominal keys (A4.1a.2b)

The existing nominal name and certified layout fields can carry reserved
`@nominal:` keys for concrete generic struct instances. These keys are opaque
identities to bytecode consumers; runtime validation checks the complete
layout associated with the actual key. The encoding does not itself certify
ownership. Format 14 and opcode count 65 are unchanged; semantic revision 24
invalidates previous compiler cache artifacts. General static nominal identity
checking for erased `Any` values remains out of scope.

### Format 15 — concrete owned enum layouts

After the existing struct layout table, format 15 appends an enum table:
`u32 enum_count`, then each name string, `u32 variant_count`, each variant
name string, `u32 payload_count`, and that many ordered owned shapes. Names
are canonically ordered; duplicate names or variants are rejected by the decoder.
Owned shape tag 12 references an enum by name. Layout verification checks mixed
struct/enum graphs; Option and Result remain built-in reserved enum names.
MakeEnum retains its opcode and validates known certified payload types; VM
checks actual erased payloads. Read-loan extraction checks the selected variant
and all of its payloads recursively. No general typed Any ABI is introduced.

### Format 16 — Exclusive slice element contracts (A4.1b.1 candidate)

Immediately after each function's parameter access flags and before its return
type, format 16 writes a `u32` count followed by `(u32 parameter_index,
OwnedReadShape element)` entries in ascending parameter order. Each shape uses
the existing bounded owned-layout encoding. Every `ExclusiveSlice` parameter
has exactly one entry; no other parameter has an entry. Duplicate entries,
missing contracts, invalid indices and unsupported shapes are rejected. The
admitted shapes in this increment are Bool, Int64, UInt64, UInt8, Float64 and
String. Aggregate shapes are reserved for later certification. Format 15
artifacts are not decoded as format 16. The 65 opcodes and their encodings
are unchanged.

`InoutSliceGet` produces the certified stack type. `InoutSliceSet` requires a
matching type or `Any` subject to a concrete runtime check. The borrow
provenance verifier rejects a known exclusive reborrow with a different
element shape, even for an empty interval. The VM checks each element of an
initially borrowed erased interval without copying it, retains the certificate
on the handle and enforces it on reads and writes. Nested typed reborrows retain
the certificate. Read-only downgrades retain the leaf certificate and the
existing lifetime checks. This is not a general typed array ABI.

### A4.1b.2 — Exclusive aggregate elements (candidate)

Format 16 already encodes recursive `OwnedReadShape` contracts, so no wire
change or new instruction is required. `InoutSliceGet` and `InoutSliceSet`
use the existing erased `Any` stack representation for aggregates; the
verifier validates each complete contract root, including the depth of
nominal references, and rejects absent, recursive or inconsistent layouts.
Every reborrow from a typed exclusive parameter compares the full shape,
not the erased stack type, including empty intervals. Whole-place aggregate
reborrows are not admitted by this increment. The VM resolves a compact
function/parameter contract key and validates the concrete initial interval
and both the existing and replacement element before mutation. An ordinary
`Any` argument or return of an exclusive-slice function must hold an owned
value; exact ordinary aggregate ABI identity is not yet certified. Owned
shape checking is bounded by the existing depth limit. Read-loan extraction
of erased structural values now uses that same depth bound.

### A4.1b.3 — Whole-place contracts (candidate)

Format 17 adds a second canonical `u32` count and sorted `(u32 parameter,
OwnedReadShape)` entries after the exclusive slice element table, before the
return type. This table is required exactly for `Any` parameters marked
`inout`; other parameters must not have entries. Scalar and String whole-place
loans retain their exact stack type. Duplicate entries, excess counts and
unclosed owned nominal layouts are rejected. Format 16 is not decoded as 17.

The verifier compares exact whole-place parameter contracts on direct reborrow,
including structurally empty values. It also checks leaf slice reborrows against
the enclosing array contract. The VM checks actual owner values at entry and
replacement values before writes through whole-place aliases. Hidden exclusive
captures are checked at closure construction and invocation; capturing an
incoming exclusive parameter remains prohibited. Existing frame,
single-write, provenance and indirect callable restrictions remain. The 65
opcodes and their encodings are unchanged.

### A4.1c.1 — Direct nominal field read loan (candidate)

Format 18 adds opcode 65 `BorrowReadFieldArray(local, owner_name, field_name)`;
all operands are u32 IDs. The two constant IDs must name a certified nominal
struct layout and an array field. The root is a frame-owned non-parameter
local. The verifier tracks the entire root for initialization, conflicts,
non-escape and last-use; sibling field disjointness is not inferred.
The VM validates the concrete erased root against its complete nominal layout
before constructing the non-owning descriptor. The descriptor stores the
original frame, root slot, field constant ID and absolute array interval;
no array Rc is retained. Forwarded read returns preserve the field identity.

### A4.1c.2a — Nested static field paths (candidate)

Format 19 extends opcode 65 `BorrowReadFieldArray(local, owner_name, path)`
without changing its operand widths or the opcode count. A single field uses
the existing String constant; a multi-field path uses the existing ordered
FieldList constant (at least two entries). The path must be nonempty, contain
nonempty names, and remain below the owned-layout depth limit. The verifier
resolves every intermediate field to a certified nominal struct and requires
an array terminal. The VM retains the same constant ID across subviews and
borrowed returns; it walks the path by reference without cloning the root or
retaining any buffer Rc. Root-level conflict tracking is unchanged. Indexed
paths, projected exclusive loans and temporary owners remain outside this gate.

### A4.1c.2b.1 — Single indexed read projection (candidate)

Format 20 adds opcode 66 `ProjectReadIndexArray(suffix)`, with one u32
constant ID. It consumes a local frame read loan and a signed Int64 index,
producing a read loan over the selected array. The suffix is a FieldList:
empty for an array element that is itself an array, otherwise the exact
selected nominal name followed by a nonempty certified static field path.
The verifier rejects invalid suffixes, nonlocal loan origins, incoming
exclusive aliases and repeated indexed projection of the same descriptor.
The VM validates the index within the source interval, checks selected owned
values and nominal identity, and records the absolute index and suffix ID.
The resulting descriptor remains Copy and non-owning. Existing subviews and
borrowed returns preserve both fields. Multiple indices, projected writes,
temporary roots and structural disjointness are not certified.


### A4.1c — Projected ownership completion (candidate)

Format 21 retains opcodes 65/66 and permits repeated `ProjectReadIndexArray`
operations on a proven local root; each consumes a read descriptor and a
signed index, then checks the actual selected array or nominal suffix. The
absolute index is recorded once in an immutable root-frame arena edge. Paths
share their parent edges, have a bounded depth, and are reclaimed when no
physically present descriptor (or retained ancestor) references them. The arena
may allocate; this is not a zero-allocation runtime contract.

Opcode 67 `BorrowProjectedSliceMut(local)` encodes a single u32 local ID.
Stack input, bottom to top: `ReadSlice`, signed start, signed end; output:
`ExclusiveSlice`. The verifier requires exact local-root provenance, initialized
non-incoming storage, and no competing live read or pending exclusive access.
The runtime independently checks bounds, origin and active loans and converts
the descriptor to an exclusive handle for a verified direct call. Existing
exclusive element contracts, release, reborrow and downgrade rules apply.
A downgraded read descriptor retains its exclusive element certificate and
is not a valid input to opcode 66 or 67. Verification propagates this may-fact
through direct borrowed returns, subviews, locals, duplication and CFG joins.
A fresh local-root loan after the earlier read ends remains supported.
Mutation walks the stored path and uses COW at each traversed array. No pointer
or owned buffer is kept in the descriptor. The earlier single-write restriction
for exclusive roots still applies. Format 20 is rejected by format 21.


### A4.1d–f candidate — byte views and scalar cursor (format 23)

`BorrowReadBytes(LocalId)` (opcode 68) has no stack operands and pushes one
read-only Slice(UInt8) descriptor. Its local must be an initialized,
frame-owned String; incoming inout aliases are not accepted by this draft.
The view borrows the actual UTF-8 storage and uses byte offsets. The existing
`Slice`, `GetIndex`, `Len`, direct read-slice calls and returns preserve its
loan identity. Array reprojection and exclusive promotion are forbidden.
The previous formats 21 and 22 are rejected. Opcode 46 (`Bytes`) is
reserved and rejected by verification and execution; it no longer constructs
an owning byte slice. `Slice` consumes an existing certified read view.
Opcode 69 (`StringScalarAt`) pops a signed byte offset and a String, then
pushes one owned scalar String. Negative, out-of-bounds and non-boundary
offsets fail. This candidate is pending executable validation.

### A4.1d–f dynamic-slice candidate (format 24)

Opcode 70 `BorrowReadFieldBytes(local, owner_name, path)` uses a frame-owned
nominal root and an exactly verified String field terminal. Opcode 71
`ProjectReadIndexBytes(suffix)` consumes a certified array read descriptor
and an Int64 index; the selected element (possibly through a nominal
field suffix) must be a String. Both produce immutable UTF-8 byte views.
The VM validates the concrete terminal; indexed paths use the existing
frame projection arena. Neither operation copies the terminal byte buffer.
The verifier preserves a conservative may-be-byte-view fact across loads,
stores, subviews, direct return-borrow forwarding and control-flow joins.
It forbids re-projection and exclusive promotion of such descriptors.
Opcode 46 remains retired; IDs 0–69 are unchanged. Static storage is not
implemented by this candidate. Executable validation is pending.

### A4.1d–f internal static byte candidate (format 25)

Opcode 72, `ConstStaticBytes(ConstId)`, pushes a read-only module-relative
UTF-8 byte view. Constant tag 7 encodes its immutable UTF-8 payload using the
existing string encoding. Ordinary String constants are not static producers.
The return contract uses explicit tags: 0 Owned, 1 Borrowed with u32 parameter
index, 2 Static. All prior opcode identities are unchanged; format 24 is
rejected. Static views have checked ranges, no frame token and no exclusive
promotion. Mixed static/parameter returns use the Borrowed contract. The
module is borrowed for execution; host/native/opaque aggregate boundaries
remain closed. No source syntax or persistent host lease is introduced.

### Format 26: immutable scalar array storage (candidate)

Format 26 preserves prior opcode and return-provenance tags. Constant tag 8
encodes a homogeneous immutable scalar array: one kind byte, a little-endian
u32 element count, then the payload. Kind 0 is Bool (canonical bytes 0 or 1),
1 is Int64, 2 is UInt64, 3 is UInt8, 4 is Float64 (exact IEEE bits). The 64-bit
payloads are little-endian. Unknown kinds, noncanonical booleans and insufficient
payload bytes are rejected; typed empty arrays are valid. Opcode 73
`ConstStaticArray(ConstId)` requires the matching constant kind and yields a
read-only view. Opcode 72 `ConstStaticBytes` remains distinct; both resolve to
module-relative `StaticView` in the VM, with checked element ranges and no
frame token. Host/native ingress and egress, opaque aggregation and exclusive
promotion remain closed. Format 25 is incompatible. The Rust VM enum name
changes from `StaticBytes` to `StaticView`; this is not a source-language change.
