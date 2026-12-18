// Independent test oracle for the current cache compatibility contract.
// Update this single fixture when SEMANTIC_REVISION changes. Historical
// incompatible artifact fixtures must keep their original fingerprints.
const CURRENT_SEMANTICS_FINGERPRINT: &str =
    concat!("tempra-", env!("CARGO_PKG_VERSION"), "-semantics-43");
