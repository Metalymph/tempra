# Tempra — TIR to Bytecode Lowering

**Version:** v0.2 (documentation consolidation)
**Status:** Existing SSA-like TIR → stack-bytecode strategy, with future ownership-aware obligations explicitly identified.
**Authority:** [Memory & Ownership v0.4](Tempra_Memory_Ownership_v0.4.md) governs semantic correctness. This document is not evidence that all v0.4 rules are implemented.

## 1. Place in the pipeline

```text
Source → Typed HIR → TIR → TIR verification
       → Bytecode lowering → Bytecode verification → Tempra Script VM
```

The initial implementation prioritises a simple, auditable mapping instead of whole-program stack scheduling. A source feature may be accepted by the parser/type checker but unsupported by TIR or bytecode lowering. This must produce a controlled diagnostic; it must **never** silently fall back to the HIR interpreter after a semantic, capability or verifier failure.

The current remote `main` snapshot may still default to HIR execution. The planned VM-first promotion requires parity gates. No JIT or Cranelift backend belongs to the target execution pipeline.

## 2. Persistent values: SSA-like IDs → bytecode locals

Each `TirValueId` is assigned a bytecode temporary local:

1. **Produce:** emit instructions for the TIR producer, then `StoreLocal(temp)`.
2. **Use:** emit `LoadLocal(temp)` before the consuming operation.
3. **Return:** load the result local, then `Return` (or return directly when equivalent).
4. **Parameters:** initialized in the function entry; their identity is not assumed to match an unrelated function index.

This yields redundant loads and stores but makes scheduling and debugging straightforward. In the **legacy v0 physical design**, a load may be repeated. Under **Memory v0.4**, repetition is only valid if it preserves semantic value independence, resource ownership and borrowing constraints. Loading a nonduplicable resource twice is **not** a licence to create two owners.

`TirSlotId` for explicit mutable slots maps to a distinct local range from temporaries. Source immutability and `inout` exclusivity must be preserved through the mapping.

### Exclusive parameter places (A1 implementation)

For the ownership-aware VM, `BindInout(slot, parameter_index)` explicitly binds
an incoming non-slice exclusive parameter to a storage slot. The binding is
verified in the entry block and lowers to the corresponding parameter local,
not to `LoadLocal` followed by `StoreLocal`. Ordinary `Load` and `Store` operate
on the value at that place; only the explicit borrow instructions transfer an
exclusive handle. Hidden mutable closure captures use the same binding and
parameter access metadata. Public `inout` callable arguments remain unsupported.

### 2.1 Demonstration

```text
TIR:
    %0 = load $a
    %1 = load $b
    %2 = add.i64 %0, %1
    ret %2

Bytecode schematic:
    LoadLocal a
    StoreLocal tmp0
    LoadLocal b
    StoreLocal tmp1
    LoadLocal tmp0
    LoadLocal tmp1
    AddI64
    StoreLocal tmp2
    LoadLocal tmp2
    Return
```

This is illustrative. The actual lowerer can omit unnecessary temporaries after verified optimisation.

## 3. Typed instruction selection

The lowerer **consumes verified TIR type information**, not the apparent source spelling of a literal.

| TIR operation | Bytecode families |
|---|---|
| `Const` | `ConstUnit`, `ConstBool`, `ConstI64`, `ConstU64`, `ConstF64`, `ConstString` |
| `Add`, `Sub`, `Mul`, `Div` | Matching `I64`, `U64` or `F64` typed arithmetic |
| `Lt`, `Gt` | Matching `LtI64/GtI64`, `LtU64/GtU64` or `LtF64/GtF64` |
| `Eq` | `Eq`, only for permitted comparable types |
| `Call` | `Call` with verified target and arity |
| `Ret` | Return according to verified signature |
| `Br`, `CondBr` | `Jump`, `JumpIfFalse`, with patching |
| Enum/tuple/array/string operations | Only implemented opcode families verified for their type and ownership semantics |

The original v0 lowerer used `verify_module_with_types` to prevent unsigned or float operations from being emitted as signed `Int64`. This remains mandatory. Unsupported or unresolved numeric types are rejected rather than coerced.

The historical snapshot reports that `UInt8` arithmetic is not expanded by TIR lowering. `UInt64` bytecode/VM arithmetic has dedicated checked semantics, although source-level reachability may be narrower. Reachability must be verified against the active branch before a release claim.

**Arithmetic guarantees:** checked `Int64`/`UInt64` operations report controlled failures; `Float64` preserves IEEE 754, including signed zero and NaN. Numeric type selection is not an optimisation hint.

## 4. Control-flow blocks and relocation

Lowering proceeds block-by-block:

1. Assign each TIR block a symbolic label.
2. Emit instructions for the block, recording its start offset.
3. Emit branches with relocation placeholders.
4. After code emission, patch branch operands to verified target instruction boundaries.
5. Verify stack depth, type consistency, reachability and valid terminators.

The translator must not accidentally attach a source `TirFunctionId` to a different position in the bytecode function table. Specialization IDs and physical indices must remain separate and deterministic.

`if`, loops, `match`, early return and `Result` propagation must preserve CFG and evaluation order. `?` lowers through ordinary `Result` branching/unwrapping; it does not introduce exceptions.

## 5. Existing v0 coverage versus historical restrictions

The original `TIR_TO_BYTECODE.md` described `Make/Get/Set` (struct/tuple) and `Tag/Unwrap` (enum) as unsupported and listed peephole optimisation as future work. **That list was tied to an early bootstrap stage and is not a valid description of every later VM phase.**

Other current repository docs describe subsequent ADT, array, tuple, index, pattern and peephole work. Therefore:

- Do not restore the old blanket `Unsupported Instructions (v0)` list as current truth.
- A construct may be *documented as present* at VM level while its current HIR → TIR → bytecode path remains incomplete.
- Use a branch-specific coverage ledger and regression tests to establish which sources are executable today.
- Unsupported lowering must fail deterministically with a useful diagnostic.

See [VM_COVERAGE.md](VM_COVERAGE.md), [TIR_LOWERING.md](TIR_LOWERING.md) and [BYTECODE_VM.md](BYTECODE_VM.md). They also require branch-aligned review.

## 6. Ownership-aware lowering obligations — v0.4, not certified as implemented

The source checker, typed TIR and lowerer must collectively preserve these contracts:

| Semantic event | Required verified behaviour |
|---|---|
| Passing a duplicable value | Original stays semantically valid; independent copy semantics |
| Last-use physical move | Permitted only if observationally equivalent |
| Explicit `consume` | Ownership transfers and source becomes unusable |
| Nonduplicable resource | One owner; no implicit duplicate through local loads, `Dup`, call or closure |
| `ref` access | Valid owner, shared read-only loan, non-owning |
| `inout` access | Exclusive mutating loan and no incompatible simultaneous access |
| `Slice(T)` | Borrowed, read-only; does not extend owner lifetime |
| `inout Slice(T)` | Exclusive write access to underlying elements |
| `Range` | Owned independent descriptor; bounds checked when applied |
| Closure environment | Explicit `ref`, `inout`, `consume`; recursive `fn[self]` cannot create a strong owner cycle |
| Async suspension | No live dynamic borrow crosses `.await()` |
| Exit/error/cancellation | Proper ownership cleanup; no double destruction or use-after-release |

No concrete new opcode names are assigned here. The final mechanism may use explicit instructions, ownership-typed operands, verifier metadata, or a combination. The verifier must have enough normalized facts to reject an incorrect lowering; it must not rely on an undocumented optimizer convention.

In particular, **replacing `StoreLocal(tmp); LoadLocal(tmp)`** is only legal when it does not change ownership transfer, copy effects, borrower lifetime, diagnostics or resource cleanup.

## 7. Effects, specializations and module boundaries

`@deny` and `@pure` constraints are established by compiler-owned semantic facts on supported paths; lowering must not bypass them. For `@deny(alloc)`, possible physical allocations from semantic copies or compacting buffers cannot be dismissed because one backend *might* optimise them away.

For imported functions and specializations, the contract must be available at the boundary through verified summaries. Modifying semantics or specialization identity can invalidate dependent caches.

If a bytecode cache artifact lacks sufficient trust to prove newly added ownership or effect obligations, reject the hit and recompile; **do not** assume old verified bytes imply current semantic correctness.

## 8. Optimisation policy

The bootstrap translator emits deliberately redundant `LoadLocal` and `StoreLocal` instructions. The VM documentation records later conservative peephole optimisation for generated temporaries and optional superinstructions. Treat that as an implementation optimisation, not a change to the source language.

Required guards:

- Apply transformations only to verified instruction ranges with adjusted branch targets.
- Re-run the relevant bytecode verifier after rewriting.
- Keep user-visible local/debug semantics consistent.
- Reject or roll back an invalid optimisation without executing unverified bytecode.
- Preserve effects and ownership facts; structural stack verification alone is not enough for v0.4.

AOT LLVM may optimise representations independently; it must satisfy the same language-level memory/effect semantics.

## 9. Comptime migration

On the documented K1 baseline, `comptime` is executed by the HIR interpreter before runtime TIR emission. The future VM-based evaluator must preserve semantics for compile-time branches, specialization, errors, effect restrictions, deterministic fuel/call-depth and memory invariants.

A compile-time VM evaluator is not automatically available merely because runtime bytecode executes; it must support evaluation during type checking before a complete runtime TIR module necessarily exists.

## 10. Validation matrix

| Gate | Minimum validation |
|---|---|
| Numeric typing | Signed/unsigned/float opcode matches checked TIR |
| CFG | All forward/backward targets patched to instruction boundaries |
| Function identity | Specialization and call targets deterministic |
| Stack/locals | Init-before-load, arity and merge checks pass |
| ADT/collection | Only supported typed operations lower; unsupported fail closed |
| Result | Propagation, early return, controlled failures preserved |
| Ownership | Copy/move/consume, exclusivity, provenance and cleanup verified |
| Effects | Deny/pure contracts survive compilation and cache hits |
| Reproducibility | Same supported inputs/build/options produce canonical artifacts |
| Backend parity | VM and future LLVM AOT agree on observable semantics |

The ownership row describes a **future gate**, not a passed implementation milestone.

## 11. Status and next review

The currently accessible source is the GitHub `main` snapshot, not the local `feature/k5-compiler-timings` branch. Before merging the documentation PR, compare this specification with the active `tempra-bytecode-lower` and verifier implementations, record the exact tested commit and revise any remaining historical status statements.

**Principle:** the lowering stage schedules and encodes computation; it does not define who owns memory.

### A3.2a — Typed read-return provenance

`TirFunction::return_borrow` identifies a runtime parameter, not a source
parameter or SSA value. The source `BorrowSummary` index is translated when
compile-time type parameters are omitted. The TIR verifier independently
checks reachable return paths with a must-provenance CFG analysis. Only aliases,
subviews and direct calls with a proven return contract preserve the origin.
Storage exposed to exclusive writes cannot establish the proof. Bytecode
lowering preserves this index and maps ordinary `Slice(T)` to `ReadSlice`,
including the result of `Slice` and `Bytes`. Exclusive parameter slots remain
`ExclusiveSlice`. Format 11 and semantic revision 19 replace older artifacts.

The bytecode verifier repeats the return-provenance check across its own stack,
locals and CFG. The VM checks the physical slice descriptor at typed boundaries.
This is the typed direct-return foundation, not the final non-owning slice
representation or a complete read-loan liveness verifier. `Any` aggregates,
static/temporary byte views and Exclusive-to-Read execution remain follow-up
work. No new opcode is introduced by this gate.

### A3.2b.1 — Direct exclusive-to-read downgrade

`ReadInoutSlice(result, parameter, start, end)` creates a non-owning read
subview of an incoming scalar `inout Slice(T)` parameter. Bounds are relative
to the incoming interval; execution preserves the original owner frame and
slot and converts the interval to absolute bounds. The result maps to
`ReadSlice`, not to an exclusive handle or an owned array. The opcode is
`ReadInoutSlice` (63); format 12 and semantic revision 20 are required.

The declared read-return source may be an exclusive slice parameter. TIR and
bytecode independently prove the return source and perform may-provenance
checks for locally created frame read loans and direct downgrade results.
A write or exclusive reborrow conflicts with a still-live read loan of that
owner, including aliases in slots/SSA temporaries and live operand-stack
values. Last use follows reachable CFG paths, not the physical lifetime of
an SSA slot. Nested reborrows preserve the original owner. The runtime also
checks the live owner, bounds, return source and local/stack liveness.

This is a deliberately bounded direct-descriptor gate: legacy `Slice` and
`Bytes` still use their prior representation, and frame-derived read loans
are not admitted into opaque aggregates, closure captures, indirect calls,
extern/native or host ABIs, or untyped slots. The HIR reference interpreter
supports the corresponding source behavior with its existing slice storage.
General non-owning read loans, aggregate provenance, temporary/static byte
views and full lifetime certification remain follow-up work.

### A3.2b.2 — Direct array read loans

`BorrowReadArray(value, slot)` produces a full non-owning scalar array view,
lowers to opcode 64, and is followed by `Slice` to restrict the range.
The original initialized slot, not an SSA copy of the array, is the owner.
A verified `BindInout` array slot denotes its caller's whole place. The same
symbolic slot identifies reads, whole-place stores and exclusive reborrows;
the VM resolves the actual original owner without retaining its buffer.
Direct calls support mutable scalar arrays in addition to scalar places;
a slice reborrow from such a parameter uses the existing slice ABI. Returning
a slice derived from the whole-array parameter remains unsupported. Whole
array replacement and mutation via the existing exclusive slice ABI are
covered; direct array-index assignment and mixed whole-array/exclusive-slice
parameter signatures are not added by this gate. Direct whole-array inout
calls remain unsupported in the legacy HIR reference interpreter: enabling
them requires a separate audit of its mutable array value semantics. This
VM gate does not certify same-source HIR/VM parity for those new calls.
Both TIR and bytecode check symbolic read provenance and liveness; direct
read-only parameters may carry a caller's frame loan. Slice `for` lowering
retains a typed slice value and an independent index slot instead of hiding
the view inside an opaque iterator struct. Eager Array/Slice collection helpers
use the same separation: a lowering-only cursor holds the collection SSA ID
and an independent index slot; two-input helpers use two cursors. No iterator
aggregate, new opcode, or ownership promotion is required. Results are still
materialized as specified. Explicit `iter()` / `next()` and other legacy slice
creation paths are not migrated by this change. Aggregate and indirect/native ABI support
for frame loans remains conservative and is not certified by this gate.

### A4.1a.1 — Explicit owned read elements

The lowering and TIR verifier share `TirType::is_owned_read_element` for the
non-exclusive local-array path. String, Unit, scalar values, nested arrays,
tuples, Option and Result are admitted recursively; Slice, callable and
nominal layouts are not. The existing scalar-only exclusive ABI is not
expanded. `GetIndex` materializes an owned element, and may allocate for
String or aggregate copies. The effect analysis classifies unknown dynamic
index types conservatively and propagates Slice/GetIndex type facts. Creating
a view is still not an Alloc effect. The VM guards concrete extracted values
because the erased bytecode Any type does not certify element shape.
Nominal layout certification, static/temporary/projected views, structural
borrow provenance and legacy slice removal remain subsequent gates.

### A4.1a.2a — Concrete non-generic struct read elements

The TIR module carries canonical complete owned struct field layouts for
non-owning array reads. Lowering derives them from the checked type context,
not from a partial set of constructors. The verifier checks layout closure,
rejects borrowed/unknown/recursive shapes, and verifies certified constructors
and field updates. Bytecode format 14 retains a separate closed shape table;
Any remains the ordinary aggregate stack type. Runtime extraction checks the
actual nominal fields and recursively validates payloads before cloning.

This increment excludes erased generic struct identities, user-defined enum
layouts, recursive nominal types, and layouts containing slices or callables.
Exclusive array/slice ABI stays scalar-only. Uncertified source shapes retain
the existing legacy slicing path until its dedicated removal gate. The
previous conservative GetIndex Alloc classification already covers structs.

### A4.1a.2b — Concrete generic struct identities (candidate)

Explicit concrete struct applications preserve their ordered semantic type
arguments in `TirType::Struct` and `MakeStruct` names. A reserved `@nominal:`
key uses tagged type trees, length-prefixed nominal names and argument counts;
it is reversible, deterministic, and distinct from source identifiers. The
key preserves source numeric identities even when their runtime scalar types
coincide. Non-generic and internal iterator names are unchanged. The codec
rejects unresolved arguments and bounds depth (64) and key size (64 KiB).

Concrete fields are substituted using declared generic parameter IDs. The
same read-only field-instantiation helper is used by borrow flow and layout
collection. Owned certification and recursion checks are per concrete
instance, not per generic base name. Borrowed fields, unresolved projections,
recursive layout graphs and unsupported shapes remain uncertified. Generic
callable specialization naming and generic receiver dispatch are unchanged.
This increment does not implement user-defined enum lowering or structural
borrow provenance. Bytecode keeps nominal keys opaque and checks their
concrete layouts, not the source type-argument encoding. `Any` is not a proof
of exact nominal identity. No bytecode format or opcode change is needed.

F01 bounds generic layout certification with a cumulative 4096-unit type-node
work budget per proof. Concrete arguments are borrowed by the substitution
map; repeated argument trees are charged before each deep clone. Borrow flow
and TIR layout collection each share their budget across recursive visits.
Field instantiation outside a proof receives a fresh per-call budget. The
existing depth, concrete-cycle and nominal-key limits still apply. Exhaustion
is not an ownership proof: source provenance is retained and lowering does not
publish the uncertified layout. Existing uncertified slicing paths remain
until their separate removal gate. This is a local certification bound, not
a global resource limit for all compiler phases.

### Owned enum artifact layouts (A4.1a.2c.1)

Concrete enum names reference a canonical map of variant names to ordered
payload types. The same nominal closure traversal as structs rejects unknown
references, mixed nominal cycles, borrowed types and reserved enum names
`Option`/`Result`. TIR Make checks variant, arity and payload types; Unwrap
resolves the selected payload type. Bytecode lowering preserves the nominal
name instead of the previous fallback `Enum`. Format 15 retains both tables.
Known constructor payload mismatches are rejected by the bytecode verifier;
erased values are dynamically checked before construction and read extraction.
Nominal Unwrap is conservatively Alloc + Panic. F01 classifies payload
projections using the exact module's verified TIR value types, including types
resolved through field access, nested Unwrap and indexing. Only a verified
builtin Option/Result operand retains the existing Panic-only contract; absent
type facts conservatively require Alloc + Panic. The driver reuses the result
of its existing TIR verification phase. Other opcode classifications and the
legacy builtin effect contract are unchanged. Source lowering and general
nominal identity validation for erased ABI values are not enabled by this gate.

### Concrete source enums (A4.1a.2c.2)

Checked non-generic enum constructors now lower to nominal `Make` instructions;
variant payloads and names come from the complete TypeContext declaration.
The borrow flow and the TIR collector use the bounded, ordered declaration
lookup, with a cumulative type-expansion budget and mixed nominal cycle checks.
The collector registers the entire owned closure transactionally. A borrowed,
unsupported or recursive variant prevents certification even when the selected
variant has no payload. Explicit enum types in ordinary function signatures
also require certification; the extern ABI is not extended. Simple variant
matches (identifier/wildcard payload bindings) and single-binding `is` narrowing
use the existing typed projections. Nested refutable patterns, guarded matches,
generic enums and general erased ABI identity validation remain outside this
increment. Semantic revision 26; bytecode format 15 and the instruction set
remain unchanged. Source-level conformance requires the accompanying regression
and workspace validation gates.

### Generic enum certification (A4.1a.2c.3)

Checked constructors retain their semantic type arguments in HIR. Concrete
user enum specializations use the existing reversible nominal codec with the
`E` tag (structs retain `N`); non-generic identities remain unchanged. The
complete variant layout is substituted using declared generic parameter IDs,
sharing the bounded substitution algorithm and cumulative proof budget with
structs. All variants must be owned; borrowed payloads and recursive layouts
remain uncertified. Typed simple patterns recover concrete source payload types
without reconstructing them from erased numeric representations. Constructor
contexts must resolve concrete arguments before lowering; this gate does not
introduce payload-driven inference or constructors with unresolved generic
parameters inside generic callable bodies. Generic dispatch, nested refutable
patterns and erased ABI certification remain outside this increment. Semantic
revision 27; bytecode format 15 and the instruction set remain unchanged.

### A4.1b.1 — Typed exclusive slice leaf elements (candidate)

The direct exclusive slice parameter contract retains its concrete owned leaf
shape through lowering, serialization and independent bytecode verification.
The erased `ExclusiveSlice` descriptor is not itself a type certificate.
Initially borrowed intervals are checked against the contract at the VM call
boundary. A typed subloan must preserve the contract, including empty ranges.
`InoutSliceGet` and `InoutSliceSet` enforce the exact element type. A read-only
downgrade preserves the leaf certificate and existing owner provenance.

Direct mutable local arrays with String elements now support `inout Slice(String)`
with explicit bounds, direct typed forwarding, element extraction/replacement and
read-only downgrade. String extraction is conservatively Alloc and Panic;
scalar extraction remains Panic only. The existing allocation-sensitive write
contract is preserved. Whole-place non-scalar `inout`, aggregate element
certification, mixed whole-array/slice signatures, projected or temporary owners,
and indirect/native ABI remain out of scope. The existing bytecode single-write
owner contract for exclusive slice borrow sources remains in force: a second
exclusive call after the last use of a downgraded read view is supported, but
whole-owner reassignment (a second StoreLocal to that source) is not yet
certified even after the read loan dies. This frontend/bytecode conformance
gap must be resolved by A4.1b/A4.3 before the ownership certification gate.
HIR/VM parity is not certified.
Initial interval validation is linear in its length; typed forwarding does not
rescan the interval. Format 16, semantic revision 28, no new opcodes or dependencies.

### A4.1b.2 — Exclusive aggregate elements (candidate)

Register and certify complete owned element layouts for direct exclusive
slice parameters and direct local array owners. Accept certified structural
and nominal aggregate elements in the existing slice get/set/reborrow and
read-downgrade operations. Ordinary by-value aggregate parameters and returns
are checked as concrete owned types in TIR, but remain erased in bytecode;
the VM checks ownership at these boundaries and exact element shape at
slice acquisition, read and replacement. The original verified contract key
survives nested reborrows and returned downgraded views. No change to owner
initialization, loan liveness, exclusivity or conservative Alloc/Panic effects.
Initial interval certification and element checks visit the actual recursive
value shape (not constant time for aggregates). Unit elements, whole-place
aggregate reborrows, projected owners, borrowed/callable elements, recursive
layouts, and exact erased ordinary ABI identity remain outside this gate.
The existing single-write restriction remains in force. HIR/VM parity is
not certified. Semantic revision 29; bytecode format 16, opcodes unchanged.

### A4.1b.3 — Whole-place owned contracts (candidate)

Direct `inout` of a mutable whole place may use a complete owned leaf or
structural/nominal aggregate. TIR validates the full parameter type even if
unused; erased whole-place contracts survive lowering independently of the
exclusive slice table. The VM checks actual values at call entry (including
existing hidden exclusive captures on creation and invocation) and before replacement. The
verifier compares complete erased contracts on direct reborrow. Loads from
String, tuple, Option, Result and nominal bound places conservatively require
Alloc (`whole_place_read`); array handles retain their Rc without copying the
buffer. Validation traverses actual owned values and does not clone them.

This increment keeps the existing restriction on aggregate slice reborrows from
whole-place aliases and read subviews of non-scalar arrays, mixed non-scalar
whole-place/exclusive-slice signatures, projected owners, and single-write
owners. Ordinary erased ABI identity, generalized closure contracts, full
HIR/VM parity and the ownership certification gate are not established.

### A4.1c.1 — Direct nominal field read loan (candidate)

A direct `root.field[a..b]` over a certified owned struct with an array
field lowers to `BorrowReadFieldArray` before the bounds are evaluated,
followed by `Slice`. TIR verifies the exact nominal root and field element
type; the bytecode verifier independently checks the layout IDs and tracks
root-local provenance. Effects include conservative Panic for acquisition
and bounds, with the existing owned extraction allocation rules.
Only a single named field of a frame-owned struct is certified here;
nested or indexed projections, exclusive projections, temporary roots,
projected inout roots and structural disjointness remain open. Other existing
legacy slice paths are not migrated by this candidate.

### A4.1c.2a — Nested static field paths (candidate)

A local certified nominal root followed by a nonempty chain of named struct
fields ending in an array uses a single `BorrowReadFieldArray` TIR operation,
with an ordered field path and the claimed terminal element type. TIR verifies
each nominal transition and the terminal type. Lowering encodes a single field
as String and multiple fields as FieldList. Acquisition precedes bounds
expressions and retains the original root provenance; no intermediate GetField
value materialization is required. Existing read-view, liveness, non-escape,
and conservative Panic/owned-extraction effects apply unchanged. No dynamic
indices, exclusive projections, temporary roots or disjointness are certified.

### A4.1c.2b.1 — Single indexed read projection (candidate)

A frame-owned array or certified static array field chain followed by one
signed index and optional static field suffix ending in an array uses
`BorrowReadArray`/`BorrowReadFieldArray`, `ProjectReadIndexArray`, and `Slice`.
The prefix loan is acquired before index evaluation, and the index is
captured before evaluating slice bounds. TIR verifies the selected element
and terminal shape. Bytecode preserves root provenance and validates the
suffix independently; the VM checks actual erased selected values before
creating the projected loan. No intermediate owned aggregate getter is
required. Whole-root conflict tracking and conservative Panic effects apply.
The index and suffix are retained by value without retaining an array Rc.
Ordinary erased ABI identity, multiple indices, incoming inout roots,
projected writes, temporary roots and HIR/VM parity remain outside this gate.


### A4.1c — Projected ownership completion (candidate)

Lower a certified owned local or materialized expression root once, acquire a
read loan to the first array prefix, and then lower each index left-to-right,
followed by its static suffix through `ProjectReadIndexArray`. The exact
intermediate and terminal TIR types must match the owned layout. Finally lower
slice bounds. The source borrow-flow holds the root during every index and
bound evaluation and through the last use of the resulting descriptor.

For a mutable local projected slice argument, `BorrowProjectedSliceInout`
records the root, parent view and bounds and is emitted as opcode 67 at the
direct callsite. It cannot be stored, returned or captured as a raw exclusive
value. Promotion requires that the consumed parent has the exact root origin
and that no competing loan remains live. A possibly downgraded exclusive read
descriptor retains its element certificate and cannot be reprojected or
promoted; the verifier preserves this may-fact across forwarding, subviews,
slots and CFG joins. A fresh loan from the root remains valid after the read
ends. Temporary owned roots instead use
anonymous frame slots and read loans with lexical non-escape checks. Physical
storage is not necessarily released at lexical scope exit. Repeated index
projection can allocate arena metadata; the effect analysis conservatively
records Alloc and Panic. Incoming whole-place aliases and general projected
non-slice inout arguments remain outside the gate.


### A4.1d–f candidate — explicit String.bytes() and scalar iteration

`BorrowReadBytes(result, slot)` lowers to bytecode opcode 68 and acquires
a non-owning byte view of the initialized String slot. The source borrow
flow records the owner and lexical temporary lifetime. A non-place String
expression is evaluated once into an anonymous frame-owned slot. This does
not give a literal or comptime value static provenance. Projected String
places and incoming whole-place inout aliases require further work.
The legacy `Bytes` instruction is rejected. `StringScalarAt(result, string,
offset)` lowers to opcode 69 and extracts a single owned Unicode scalar String
from a checked byte offset. Direct String iteration advances by the scalar's
UTF-8 size; the owned String iterator maintains an independent cursor.
`StringScalarAt` has Alloc and Panic effects. General slice iterator and
static provenance conformance remain open.
The new primitive has no semantic Alloc effect; acquisition itself creates
only a descriptor, and checked indexing/slicing retain their normal Panic
classification. This cumulative candidate is pending compilation and validation.

### Internal static byte candidate (semantic 42, format 25)

`TirConst::StaticBytes` lowers to a distinct constant-pool entry and
`ConstStaticBytes`. The earlier `return_borrow` field is superseded by
`return_provenance` (Owned, Borrowed(parameter), Static). Borrowed indices are
checked when converting to u32. Both verifiers independently check return
origins. Source lowering still emits dynamic slice contracts only.
