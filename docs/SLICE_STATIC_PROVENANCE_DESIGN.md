# Slice static provenance — implementation design (not normative)

Status: revision 42 / bytecode format 25 internal candidate, pending executable
validation. This is not a public storage class or a normative syntax change.

## Authority and lifetime

Static is a proven immutable storage lifetime, not a property of a binding,
constant-folded expression or descriptor bit. In particular, ordinary `let`,
`comptime` and literal expressions are not implicitly static. Revision 41 adds
source rejection tests for these cases; they retain lexical borrowing semantics.

The first internal producer is `TirConst::StaticBytes(String)`, explicitly
identified in verified TIR. Bytecode `ConstStaticBytes` references a distinct
immutable constant-pool entry, not a local loaded from an ordinary constant. Its view must not contain a dynamic frame token, retain a frame, or
copy the underlying bytes. Module lifetime must cover all consumers; until a
module lease/lifetime contract is specified, host entry and return must continue
to reject such descriptors. Persistent storage cannot be claimed beyond the
lifetime actually guaranteed by the owning runtime. A persistent source-level
storage declaration requires a separate surface decision.

## Return proof

Implemented internal contract (parameter index type varies by IR):

```rust
enum ReturnProvenance<P> {
    Owned,
    Borrowed(P),
    Static,
}
```

A verified return of a borrowed slice must derive from the declared caller
parameter. A Static return must derive from a certified static producer (or a
verified callee or subview preserving that origin). All reachable returns must
satisfy the declared contract. Revision 42 replaces parameter-index-only metadata in TIR and bytecode. The
wire tags are 0 (Owned), 1 (Borrowed followed by u32), and 2 (Static). Format
24 is incompatible. The source borrow summary still uses parameter indices.

At control-flow joins, preserve the v0.4 provenance rules: Static with Static
remains Static; Static with Borrowed(X) is conservatively Borrowed(X); distinct
borrowed origins must be rejected when one origin cannot be proved. The
verifier must not interpret a claimed return annotation as proof of the
producer. Static data is read-only regardless of the public Slice(T) type;
no exclusive promotion, mutable reprojection or erased ABI laundering.

## Implementation and acceptance boundary

- Introduce the immutable module-storage authority and a non-owning descriptor
  with explicit origin and checked range. Define unload/reentry behavior before
  allowing persistence at embedding boundaries.
- Introduce distinct return metadata in TIR and bytecode, canonical serialization,
  versioning and proof in both verifiers. Preserve existing dynamic forwarding,
  liveness and effect contracts.
- Implement the same storage and observation semantics in supported interpreters
  and VM; classify any allocation and panic sources conservatively. Do not add a
  fallback owning copy to make an unsupported backend succeed.
- Add positive internal static producers, forwarding, subviews, empty ranges and
  returned views after callee destruction; negative forged origins, invalid
  ranges, mixed origins, mutation, old caches and foreign/module mismatch.
- Separately resolve public static storage declaration and persistent aggregate /
  capture / task use under the v0.4 constraints. The internal implementation
  alone cannot certify these language surfaces.

The candidate implements module-relative UTF-8 byte views in the TIR interpreter
and VM, including internal returns, subviews, and mixed provenance. The module
is immutably borrowed during execution; static descriptors cannot cross public
entry/return, native, opaque aggregate or capture boundaries. No new HIR producer,
public static declaration, persistent host lease, static array storage, general
iterator forwarding or full backend parity is implemented. The TIR interpreter
continues to reject unsupported ordinary array/projected/exclusive operations.
Executable acceptance remains pending; no macro completion is claimed.

## Revision 43 integration candidate

The revision 42 internal byte producer passed the workspace gate. Revision 43
extends the internal authority to homogeneous scalar arrays with closed payload
variants Bool, Int64, UInt64, UInt8 and Float64. The type is preserved even for
empty storage. The VM uses one module-relative `StaticView` descriptor for byte
and scalar-array storage; its range is in elements (bytes for UTF-8 data).
The TIR interpreter references the defining constant instruction, not a local
frame. Bounds and kind checks are mandatory. No nested or owning element
payloads are accepted by the new constant representation. Static views remain
read-only, and public/native boundaries remain closed. The source borrow summary
and syntax do not yet expose a static producer. Format 26 and revision 43 require
fresh validation; this is not a public storage lifetime contract.
