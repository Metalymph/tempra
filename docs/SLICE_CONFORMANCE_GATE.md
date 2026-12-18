# A4.1d–f integrated slice conformance gate

Status: candidate, not normative certification. Previous executable baseline:
semantic 42, format 25, tree be406876f418eea51b2a52c936535bf9160472ad.

| Contract | Coverage |
|---|---|
| Dynamic non-owning bytes and projected paths | Existing workspace regressions |
| Lexical ownership, generation checks, COW | Existing HIR/VM regressions |
| Static immutable byte and scalar-array producers | TIR and bytecode/VM internal fixtures |
| Static / borrowed return joins and forwarding | Verified internal TIR/bytecode contracts |
| Scalar static views | Typed empty arrays, subranges, bounds, all five scalar kinds, exact float bits |
| Wire and external boundary integrity | Invalid tags, sizes, kinds, forged/erased descriptors, promotion rejection |
| Borrowed iterator forwarding | Closed same-module acyclic chains; one parameter; same cursor access mode |
| Effect authority | Real direct calls and scalar observation Panic without Alloc |
| Source static promotion | Negative tests; no implicit literal, let or comptime promotion |

Gate: complete locked workspace tests, check, roadmap checker, explicit
regression execution coverage, exact staged tree and aggregate test counts.
A green gate certifies only exercised contracts.

Integration v2 carries the resolved qualified symbolic forwarding edge in
checked HIR. HIR execution rechecks the complete acyclic chain, cursor access
mode and same-module target identity before running a wrapper. Each concrete
next-edge contract is installed only on a local function clone, preserving
ordinary call frames and independent generic specializations. Missing or
inconsistent proof metadata fails closed. This runtime validation traverses
the remaining chain at each wrapper; its performance is not certified.


## Closure blockers

The v0.4 specification requires a proven static lifetime, but does not choose a
source declaration or module/embedding lifetime policy. A public producer,
source-level static return summaries, persistent storage across host or module
lifetimes and their aggregate/capture rules require an explicit design decision.
Do not simulate static lifetime by leaking buffers or assigning a fake frame.
Internal scalar arrays do not certify nested or owned String/nominal payloads.
The direct observer forwarding proof does not cover arbitrary functions,
indirect calls, recursive chains, multiple iterator parameters or cross-module
forwarding. Full independent HIR/TIR/VM parity (including projected and
exclusive array operations) and performance qualification remain open.
A4.1d–f is not closed; P0.7 and M5 are not closed by this gate.
