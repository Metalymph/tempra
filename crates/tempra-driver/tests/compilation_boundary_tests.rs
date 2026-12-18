use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use tempra_driver::{
    compile_file_to_bytecode_with_analysis, compile_to_bytecode_with_analysis,
    inspect_effects_file, run_file, run_file_vm, run_source, run_source_hir, run_source_vm,
    run_source_vm_profiled, DriverError, EffectQueryError, SpecializedContractViolation,
    SpecializedMatch, VmCompilation,
};
use tempra_effects::{
    CapabilityAnalysisError, EffectOperation, LocalEffectFact, SpecializedOperationFact,
};
use tempra_vm::profile::VmOptions;
use tempra_vm::VmValue;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/support/current_semantics.rs"
));

struct CacheGuard {
    path: PathBuf,
    previous: Option<Vec<u8>>,
}

impl CacheGuard {
    fn for_source(source: &str) -> Self {
        let path = tempra_driver::cache::get_cache_path(
            &tempra_driver::cache::compute_source_hash(source),
        );
        Self {
            previous: fs::read(&path).ok(),
            path,
        }
    }
}

impl Drop for CacheGuard {
    fn drop(&mut self) {
        if let Some(bytes) = &self.previous {
            let _ = fs::write(&self.path, bytes);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn compile_source(source: &str) -> Result<VmCompilation, DriverError> {
    let dir = tempfile::tempdir().unwrap();
    compile_to_bytecode_with_analysis(source, &dir.path().join("fresh.tbc"))
}

fn expect_specialized_violations(error: DriverError) -> Vec<SpecializedContractViolation> {
    match error {
        DriverError::SpecializedContractViolations(violations) => violations,
        other => panic!("expected specialized contract violations, got {other:?}"),
    }
}

fn specialized_fact(violation: &SpecializedContractViolation) -> &SpecializedOperationFact {
    match &violation.fact {
        LocalEffectFact::Specialized(fact) => fact,
        other => panic!("expected a specialized fact, got {other:?}"),
    }
}

fn expect_unclassified_extern(error: DriverError) {
    match error {
        DriverError::CapabilityAnalysisError(CapabilityAnalysisError::UnclassifiedExtern {
            name,
            ..
        }) => assert!(
            name.ends_with("k46b2_unclassified_native"),
            "unexpected extern name: {name}"
        ),
        other => panic!("expected an unclassified extern error, got {other:?}"),
    }
}

fn write_source(denied: &Path, written: &Path) -> String {
    format!(
        r#"
import std.fs;

@deny(fs.write(destination: "{denied}"))
pub fn main() -> Int64 {{
    let result = std.fs.write_text("{written}", "data");
    return match result {{
        Ok(_) => 0
        Err(_) => 1
    }};
}}
"#,
        denied = denied.display(),
        written = written.display(),
    )
}

#[test]
fn fresh_source_compilation_preserves_broad_pure_and_specialized_declarations() {
    let dir = tempfile::tempdir().unwrap();
    let broad_path = dir.path().join("broad.tbc");
    let broad = r#"
// k4.6b.2 fresh source broad contract
@deny(panic)
pub fn main() -> Int64 { return 10 / 2 }
"#;
    assert!(matches!(
        compile_to_bytecode_with_analysis(broad, &broad_path).unwrap_err(),
        DriverError::CapabilityContractViolations(ref violations) if violations.len() == 1
    ));
    assert!(!broad_path.exists());

    let pure = r#"
// k4.6b.2 fresh source pure contract
@pure
pub fn main() -> Int64 { return 10 / 2 }
"#;
    let pure_compilation = compile_source(pure).unwrap();
    let (_, pure_contract) = pure_compilation.contracts().next().unwrap();
    assert!(pure_contract.pure_span.is_some());

    let specialized = r#"
// k4.6b.2 fresh source valid specialized contract
@deny(fs.write(destination: "source-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    let compilation = compile_source(specialized).unwrap();
    let (_, contract) = compilation.contracts().next().unwrap();
    assert_eq!(contract.specialized_denied.len(), 1);
    assert_eq!(
        contract.specialized_denied[0].target,
        tempra_driver::SpecializedDenyTarget::Operation(EffectOperation::FsWrite)
    );
}

#[test]
fn module_graph_compilation_preserves_specialized_contract_bindings() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("helper.tmpr"),
        r#"
import std.fs;

pub fn write_blocked() -> Int64 {
    let result = std.fs.write_text("blocked.txt", "data");
    return match result { Ok(_) => 0 Err(_) => 1 };
}
"#,
    )
    .unwrap();

    let violating_path = dir.path().join("main.tmpr");
    fs::write(
        &violating_path,
        r#"
import helper;

@deny(fs.write(destination: "blocked.txt"))
pub fn main() -> Int64 { return helper.write_blocked() }
"#,
    )
    .unwrap();
    let violations = expect_specialized_violations(
        compile_file_to_bytecode_with_analysis(&violating_path).unwrap_err(),
    );
    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].classification,
        SpecializedMatch::DefiniteMatch
    );
    assert_eq!(violations[0].witness.calls.len(), 1);
    assert_eq!(
        specialized_fact(&violations[0]).extern_name,
        "std.fs.write_text"
    );

    let valid_path = dir.path().join("valid.tmpr");
    fs::write(
        &valid_path,
        r#"
import helper;

@deny(fs.write(destination: "allowed.txt"))
pub fn main() -> Int64 { return helper.write_blocked() }
"#,
    )
    .unwrap();
    let compilation = compile_file_to_bytecode_with_analysis(&valid_path).unwrap();
    let main = compilation
        .tir()
        .functions
        .iter()
        .find(|function| function.name == "valid.main")
        .unwrap();
    let contract = compilation.contract(main.id).unwrap();
    assert_eq!(contract.specialized_denied.len(), 1);
    assert_eq!(
        contract.specialized_denied[0].target,
        tempra_driver::SpecializedDenyTarget::Operation(EffectOperation::FsWrite)
    );
}

#[test]
fn vm_and_profiling_never_execute_contract_violations() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("vm-blocked.txt");
    let violating_path = dir.path().join("violating.tmpr");
    fs::write(&violating_path, write_source(&blocked, &blocked)).unwrap();

    let error = run_file_vm(&violating_path, &[]).unwrap_err();
    assert!(matches!(
        error,
        DriverError::SpecializedContractViolations(ref violations) if violations.len() == 1
    ));
    assert!(
        !blocked.exists(),
        "a violating program must fail before native execution"
    );

    let allowed = dir.path().join("vm-allowed.txt");
    let valid_path = dir.path().join("valid.tmpr");
    fs::write(&valid_path, write_source(&blocked, &allowed)).unwrap();
    let value = run_file_vm(&valid_path, &[]).unwrap();
    assert_eq!(value, VmValue::Int64(0));
    assert!(
        allowed.exists(),
        "a valid specialized contract must execute normally"
    );

    // The source-only VM entry point cannot resolve module imports, so its
    // contract parity is checked with source-local facts (division/panic).
    let profiled_violating = r#"
// k4.6b.2 ordinary and profiled VM contract parity
@deny(panic)
pub fn main() -> Int64 { return 10 / 2 }
"#;
    let _guard = CacheGuard::for_source(profiled_violating);
    for error in [
        run_source_vm(profiled_violating, &[]).unwrap_err(),
        run_source_vm_profiled(profiled_violating, VmOptions::default()).unwrap_err(),
    ] {
        assert!(matches!(
            error,
            DriverError::CapabilityContractViolations(ref violations) if violations.len() == 1
        ));
    }

    let profiled_valid = r#"
// k4.6b.2 profiled valid specialized contract
@deny(fs.write(destination: "profiled-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    let _guard = CacheGuard::for_source(profiled_valid);
    let options = VmOptions {
        profiling: true,
        ..Default::default()
    };
    let (value, profile) = run_source_vm_profiled(profiled_valid, options).unwrap();
    assert_eq!(value, VmValue::Int64(42));
    assert!(profile
        .function_stats
        .iter()
        .any(|stats| stats.function_name == "main"));
}

#[test]
fn profiled_vm_programs_retain_specialized_contracts() {
    let source = r#"
import std.fs;

// k4.6b.2 profiled VM valid specialized contract
fn add(a: Int64, b: Int64) -> Int64 { return a + b }

@deny(fs.write(destination: "profiled-vm-never.txt"))
pub fn main() -> Int64 {
    let xs = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    var sum = 0
    for i in xs {
        for j in xs {
            sum = add(sum, j)
        }
    }
    return sum - 550
}
"#;
    let _guard = CacheGuard::for_source(source);
    let options = VmOptions {
        profiling: true,
        hot_call_threshold: 10,
        hot_backedge_threshold: 10,
    };

    let (value, profile) = run_source_vm_profiled(source, options).unwrap();
    assert_eq!(value, VmValue::Int64(0));
    assert!(
        profile
            .function_stats
            .iter()
            .any(|stats| stats.is_hot && stats.call_count > 0),
        "the profiled VM path must record hot execution"
    );
}

#[test]
fn cache_miss_enforces_and_compatible_hit_is_reused() {
    let violating = r#"
// k4.6b.2 cache miss contract enforcement
@deny(fs.write(destination: "cache-miss-never.txt"), panic)
pub fn main() -> Int64 { return 10 / 2 }
"#;
    let _guard = CacheGuard::for_source(violating);
    let violating_path =
        tempra_driver::cache::get_cache_path(&tempra_driver::cache::compute_source_hash(violating));

    let error = run_source_vm(violating, &[]).unwrap_err();
    assert!(matches!(
        error,
        DriverError::CapabilityContractViolations(ref violations) if violations.len() == 1
    ));
    assert!(
        !violating_path.exists(),
        "a failed cache miss must not write an artifact"
    );

    let valid = r#"
import std.fs;

// k4.6b.2 compatible specialized cache hit
@deny(fs.write(destination: "cache-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    let _guard = CacheGuard::for_source(valid);
    let valid_path =
        tempra_driver::cache::get_cache_path(&tempra_driver::cache::compute_source_hash(valid));
    assert_eq!(run_source_vm(valid, &[]).unwrap(), VmValue::Int64(42));
    let artifact = tempra_driver::cache::read_cache_artifact(&valid_path).unwrap();
    assert_eq!(
        artifact.header.compiler_fingerprint,
        CURRENT_SEMANTICS_FINGERPRINT
    );
    let bytes = fs::read(&valid_path).unwrap();
    let modified = fs::metadata(&valid_path).unwrap().modified().unwrap();

    thread::sleep(Duration::from_millis(50));
    assert_eq!(run_source_vm(valid, &[]).unwrap(), VmValue::Int64(42));
    assert_eq!(fs::read(&valid_path).unwrap(), bytes);
    assert_eq!(
        fs::metadata(&valid_path).unwrap().modified().unwrap(),
        modified,
        "a compatible hit must reuse verified bytecode without rewriting it"
    );
}

#[test]
fn stale_semantic_revision_is_rejected_before_execution() {
    let source = r#"
// k4.6b.2 stale semantic revision enforcement
@deny(fs.write(destination: "stale-never.txt"), panic)
pub fn main() -> Int64 { return 10 / 2 }
"#;
    let _guard = CacheGuard::for_source(source);
    let cache_path =
        tempra_driver::cache::get_cache_path(&tempra_driver::cache::compute_source_hash(source));
    let source_hash = tempra_driver::cache::compute_source_hash(source);

    let seed_dir = tempfile::tempdir().unwrap();
    let seed = compile_to_bytecode_with_analysis(
        "fn main() -> Int64 { return 7 }",
        &seed_dir.path().join("seed.tbc"),
    )
    .unwrap();
    let stale = tempra_bytecode::BytecodeCacheArtifact {
        header: tempra_bytecode::BytecodeCacheHeader {
            compiler_fingerprint: format!("tempra-{}-semantics-5", env!("CARGO_PKG_VERSION")),
            source_hash,
            ..Default::default()
        },
        module: seed.bytecode().clone(),
    };
    tempra_driver::cache::write_cache_artifact(&cache_path, &stale).unwrap();
    let stale_bytes = fs::read(&cache_path).unwrap();

    let error = run_source_vm(source, &[]).unwrap_err();
    assert!(matches!(
        error,
        DriverError::CapabilityContractViolations(ref violations) if violations.len() == 1
    ));
    assert_eq!(fs::read(&cache_path).unwrap(), stale_bytes);
    assert_eq!(
        tempra_driver::cache::read_cache_artifact(&cache_path)
            .unwrap()
            .header
            .compiler_fingerprint,
        format!("tempra-{}-semantics-5", env!("CARGO_PKG_VERSION")),
        "a failed fresh compilation must not promote a stale artifact"
    );
}

#[test]
fn semantics_7_artifact_cannot_certify_numeric_backend_parity() {
    let source = "fn main() -> Float64 { return 1.5 + 2.5 }";
    let _guard = CacheGuard::for_source(source);
    let source_hash = tempra_driver::cache::compute_source_hash(source);
    let cache_path = tempra_driver::cache::get_cache_path(&source_hash);

    let seed_dir = tempfile::tempdir().unwrap();
    let seed = compile_to_bytecode_with_analysis(
        "fn main() -> Int64 { return 7 }",
        &seed_dir.path().join("seed.tbc"),
    )
    .unwrap();
    let stale = tempra_bytecode::BytecodeCacheArtifact {
        header: tempra_bytecode::BytecodeCacheHeader {
            compiler_fingerprint: format!("tempra-{}-semantics-7", env!("CARGO_PKG_VERSION")),
            source_hash,
            ..Default::default()
        },
        module: seed.bytecode().clone(),
    };
    tempra_driver::cache::write_cache_artifact(&cache_path, &stale).unwrap();
    let stale_bytes = fs::read(&cache_path).unwrap();

    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Float64(4.0),
        "a semantics-7 artifact must not execute Float64 bytecode under current semantics"
    );

    let promoted = tempra_driver::cache::read_cache_artifact(&cache_path).unwrap();
    assert_eq!(
        promoted.header.compiler_fingerprint, CURRENT_SEMANTICS_FINGERPRINT,
        "fresh compilation must replace the incompatible artifact"
    );
    assert_ne!(fs::read(&cache_path).unwrap(), stale_bytes);
}

#[test]
fn v02_targets_reject_imported_origins_before_vm_execution() {
    let dir = tempfile::tempdir().unwrap();
    let written = dir.path().join("must-not-exist.txt");
    fs::write(
        dir.path().join("helper.tmpr"),
        format!(
        "import std.fs; pub fn write() {{ let result = std.fs.write_text({:?}, \"blocked\"); }}",
        written.to_string_lossy()
    ),
    )
    .unwrap();
    let path = dir.path().join("main.tmpr");
    for target in ["fs", "io.write", "fs.write"] {
        fs::write(
            &path,
            format!("import helper; @deny({target}) pub fn main() {{ helper.write() }}"),
        )
        .unwrap();
        let violations = expect_specialized_violations(run_file_vm(&path, &[]).unwrap_err());
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].classification,
            SpecializedMatch::DefiniteMatch
        );
        assert_eq!(violations[0].witness.calls.len(), 1);
        assert_eq!(violations[0].witness.origin, violations[0].fact);
        assert!(!written.exists());
    }
}

#[test]
fn source_changes_select_a_new_verified_cache_identity() {
    const VALID: &str = r#"
import std.fs;

// k4.6b.2 source identity specialized artifact
@deny(fs.write(destination: "identity-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    let changed = VALID.replace("return 42", "return 43");
    let valid_hash = tempra_driver::cache::compute_source_hash(VALID);
    let changed_hash = tempra_driver::cache::compute_source_hash(&changed);
    assert_ne!(changed_hash, valid_hash);
    assert_ne!(
        tempra_driver::cache::get_cache_path(&valid_hash),
        tempra_driver::cache::get_cache_path(&changed_hash),
        "source changes must not share a cache identity"
    );

    let _valid_guard = CacheGuard::for_source(VALID);
    let _changed_guard = CacheGuard::for_source(&changed);
    assert_eq!(run_source_vm(VALID, &[]).unwrap(), VmValue::Int64(42));
    assert_eq!(run_source_vm(&changed, &[]).unwrap(), VmValue::Int64(43));
    assert_eq!(
        tempra_driver::cache::read_cache_artifact(&tempra_driver::cache::get_cache_path(
            &valid_hash
        ))
        .unwrap()
        .header
        .source_hash,
        valid_hash
    );
    assert_eq!(
        tempra_driver::cache::read_cache_artifact(&tempra_driver::cache::get_cache_path(
            &changed_hash
        ))
        .unwrap()
        .header
        .source_hash,
        changed_hash
    );
}

#[test]
fn failed_compilation_does_not_replace_a_valid_specialized_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source-identity.tbc");
    let valid = r#"
import std.fs;

// k4.6b.2 failed compilation preservation
@deny(fs.write(destination: "preserve-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    compile_to_bytecode_with_analysis(valid, &path).unwrap();
    let original_bytes = fs::read(&path).unwrap();
    let original_header = tempra_driver::cache::read_cache_artifact(&path)
        .unwrap()
        .header;

    let violating = r#"
// k4.6b.2 failed compilation preservation
@deny(panic)
pub fn main() -> Int64 { return 10 / 2 }
"#;
    let error = compile_to_bytecode_with_analysis(violating, &path).unwrap_err();
    assert!(matches!(
        error,
        DriverError::CapabilityContractViolations(ref violations) if violations.len() == 1
    ));
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
    let preserved_header = tempra_driver::cache::read_cache_artifact(&path)
        .unwrap()
        .header;
    assert_eq!(preserved_header.source_hash, original_header.source_hash);
    assert_eq!(
        preserved_header.compiler_fingerprint,
        original_header.compiler_fingerprint
    );
}

#[test]
fn hir_and_source_tir_entry_points_reject_specialized_annotations() {
    const SOURCE: &str = r#"
import std.fs;

// k4.6b.2 unsupported specialized annotation path
@deny(fs.write(destination: "unsupported-never.txt"))
pub fn main() -> Int64 { return 42 }
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unsupported.tmpr");
    fs::write(&path, SOURCE).unwrap();

    let results = [
        run_source(SOURCE),
        run_source_hir(SOURCE, &[]).map(|_| ()),
        run_file(&path),
        tempra_driver::pipeline::test_source(SOURCE),
        tempra_driver::pipeline::interpret_tir_source(SOURCE, "main", vec![]).map(|_| ()),
    ];
    for result in results {
        match result {
            Err(DriverError::RuntimeError(message)) => assert!(
                message.contains("Capability-contract enforcement is not supported"),
                "unexpected rejection message: {message}"
            ),
            other => panic!("expected explicit annotation rejection, got {other:?}"),
        }
    }
}

#[test]
fn unknown_externs_fail_closed_in_fresh_compilation_and_inspection_paths() {
    const UNKNOWN: &str = r#"
// k4.6b.2 unknown extern fresh boundary

pub extern fn k46b2_unclassified_native() -> Int64
fn main() -> Int64 { return k46b2_unclassified_native() }
"#;
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("unknown.tmpr");
    fs::write(&source_path, UNKNOWN).unwrap();
    let fresh_path = dir.path().join("fresh.tbc");
    expect_unclassified_extern(
        compile_to_bytecode_with_analysis(UNKNOWN, &fresh_path).unwrap_err(),
    );
    assert!(!fresh_path.exists());
    expect_unclassified_extern(compile_file_to_bytecode_with_analysis(&source_path).unwrap_err());

    let _guard = CacheGuard::for_source(UNKNOWN);
    expect_unclassified_extern(run_source_vm(UNKNOWN, &[]).unwrap_err());
    expect_unclassified_extern(run_source_vm_profiled(UNKNOWN, VmOptions::default()).unwrap_err());
    expect_unclassified_extern(run_file_vm(&source_path, &[]).unwrap_err());
    match inspect_effects_file(&source_path).unwrap_err() {
        EffectQueryError::Compiler(error) => expect_unclassified_extern(error),
        other => panic!("expected inspection to fail closed, got {other:?}"),
    }
}

#[test]
fn a3_2a_source_contract_survives_tir_bytecode_and_cache_encoding() {
    use tempra_bytecode::function::BytecodeType;
    let source = r#"
        fn prefix(count: Int, data: Slice(Int)) -> Slice(Int) {
            let limit = count
            data[0..limit]
        }
        fn forward(data: Slice(Int)) -> Slice(Int) {
            prefix(1, data)
        }
        fn main() -> Int {
            let data = [10, 20, 30]
            let view = forward(data[1..3])
            view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    for (name, origin) in [("prefix", 1usize), ("forward", 0usize)] {
        let tir = compilation
            .tir()
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        assert_eq!(
            tir.return_provenance,
            tempra_tir::ir::TirReturnProvenance::Borrowed(origin)
        );
        let bytecode = compilation
            .bytecode()
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        assert_eq!(
            bytecode.return_provenance,
            tempra_bytecode::function::BytecodeReturnProvenance::Borrowed(origin as u32)
        );
        assert_eq!(bytecode.params[origin], BytecodeType::ReadSlice);
        assert_eq!(bytecode.ret, BytecodeType::ReadSlice);
    }
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(20)
    );
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(20));
}

#[test]
fn a3_2b1_source_downgrade_contract_survives_encoding() {
    use tempra_bytecode::function::BytecodeType;
    use tempra_bytecode::opcode::BytecodeInstr;
    let source = r#"
        fn normalize(inout data: Slice(Int)) -> Slice(Int) {
            data[0] = 99
            data[0..1]
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            let view = normalize(inout data[1..3])
            view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let f = compilation
        .bytecode()
        .functions
        .iter()
        .find(|f| f.name == "normalize")
        .unwrap();
    assert_eq!(f.params, vec![BytecodeType::ExclusiveSlice]);
    assert_eq!(f.ret, BytecodeType::ReadSlice);
    assert_eq!(
        f.return_provenance,
        tempra_bytecode::function::BytecodeReturnProvenance::Borrowed(0)
    );
    assert!(f
        .code
        .iter()
        .any(|i| matches!(i, BytecodeInstr::ReadInoutSlice(_))));
    let encoded = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&encoded).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(99)
    );
}

#[test]
fn a3_2b2_source_emits_read_array_loan() {
    use tempra_bytecode::opcode::BytecodeInstr;
    let source = "fn main() -> Int { let data = [10, 20, 30]; let view = data[1..3]; view[0] }";
    let compilation = compile_source(source).unwrap();
    let f = compilation
        .bytecode()
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    let acquire = f
        .code
        .iter()
        .position(|i| matches!(i, BytecodeInstr::BorrowReadArray(_)))
        .unwrap();
    let narrow = f
        .code
        .iter()
        .position(|i| matches!(i, BytecodeInstr::Slice))
        .unwrap();
    assert!(acquire < narrow);
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(20)
    );
}

#[test]
fn a3_2b2_f01_source_emits_bound_array_read_loan() {
    use tempra_bytecode::function::LocalId;
    use tempra_bytecode::opcode::BytecodeInstr;
    let source = r#"
        fn inspect(inout data: Array(Int)) -> Int {
            let view = data[0..2]
            view[0] + view[1]
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            inspect(inout data)
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let f = compilation
        .bytecode()
        .functions
        .iter()
        .find(|f| f.name == "inspect")
        .unwrap();
    assert_eq!(f.inout_params, vec![true]);
    assert!(f.code.contains(&BytecodeInstr::BorrowReadArray(LocalId(0))));
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(30)
    );
}

#[test]
fn a4_1a_owned_string_slice_roundtrips_as_frame_loan() {
    let source = r#"
        fn main() -> String {
            let data = ["first", "second"]
            let view = data[1..2]
            view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let main = compilation
        .bytecode()
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert!(main.code.iter().any(|i| matches!(
        i,
        tempra_bytecode::opcode::BytecodeInstr::BorrowReadArray(_)
    )));
    let encoded = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&encoded).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::String("second".into())
    );
}

#[test]
fn a4_1a2_nominal_layout_survives_verified_artifact_roundtrip() {
    let source = r#"
        struct Point { x: Int }
        fn main() -> Int {
            let data = [Point { x: 42 }]
            let view = data[0..1]
            view[0].x
        }
    "#;
    let compilation = compile_source(source).unwrap();
    assert!(compilation.tir().owned_struct_layouts.contains_key("Point"));
    assert!(compilation
        .bytecode()
        .owned_struct_layouts
        .contains_key("Point"));
    assert!(compilation
        .bytecode()
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::BorrowReadArray(_))));
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        decoded.module.owned_struct_layouts,
        compilation.bytecode().owned_struct_layouts
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1a2b_generic_layout_keys_survive_verified_roundtrip() {
    let source = r#"
        struct Box(type T) { value: T }
        fn main() -> String {
            let a = [Box(Int) { value: 42 }]
            let b = [Box(String) { value: "ok" }]
            let x = a[0..1]
            let y = b[0..1]
            if x[0].value == 42 { return y[0].value }
            return "bad"
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let layouts = &compilation.tir().owned_struct_layouts;
    assert_eq!(layouts.len(), 2);
    assert!(layouts
        .values()
        .any(|fields| fields.get("value") == Some(&tempra_tir::ir::TirType::Int64)));
    assert!(layouts
        .values()
        .any(|fields| fields.get("value") == Some(&tempra_tir::ir::TirType::String)));
    assert_eq!(
        compilation
            .bytecode()
            .functions
            .iter()
            .flat_map(|f| &f.code)
            .filter(|i| matches!(i, tempra_bytecode::BytecodeInstr::BorrowReadArray(_)))
            .count(),
        2
    );
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        decoded.module.owned_struct_layouts,
        compilation.bytecode().owned_struct_layouts
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::String("ok".into())
    );
}

#[test]
fn a4_1a2c_typed_enum_read_loan_artifact_roundtrip_executes() {
    use tempra_tir::builder::ModuleBuilder;
    use tempra_tir::ir::{TirConst, TirType};
    let mut module = ModuleBuilder::new();
    let choice = TirType::Enum("Choice".into());
    module.module.owned_enum_layouts.insert(
        "Choice".into(),
        [
            ("Empty".into(), vec![]),
            ("Value".into(), vec![TirType::Int64]),
        ]
        .into(),
    );
    let mut f = module.new_function("main", TirType::Int64);
    let block = f.new_block();
    f.set_current_block(block);
    let value = f.build_const(TirConst::Int64(42)).unwrap();
    let tagged = f
        .build_make(choice.clone(), Some("Value".into()), vec![value])
        .unwrap();
    let array_ty = TirType::Array(Box::new(choice));
    let array = f.build_make(array_ty.clone(), None, vec![tagged]).unwrap();
    let owner = f.build_slot(array_ty.clone(), Some("owner")).unwrap();
    f.build_store(owner, array).unwrap();
    let view = f.build_borrow_read_array(owner).unwrap();
    let zero = f.build_const(TirConst::Int64(0)).unwrap();
    let copied = f.build_get_index(view, zero).unwrap();
    // The copy survives replacement of the original owner after last-use.
    let empty = f.build_make(array_ty, None, vec![]).unwrap();
    f.build_store(owner, empty).unwrap();
    let result = f.build_unwrap(copied, "Value".into(), 0).unwrap();
    f.build_ret(Some(result)).unwrap();
    module.add_function(f.build());
    let bytecode = tempra_bytecode_lower::lower_tir_module(&module.module).unwrap();
    let encoded = tempra_bytecode::serialize::encode_module(&bytecode).unwrap();
    let artifact = tempra_bytecode::serialize::decode_and_verify_artifact(&encoded).unwrap();
    assert_eq!(
        tempra_vm::run_function(&artifact.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1a2c2_source_enum_read_loan_roundtrip() {
    let source = r#"
        enum Choice { Vacant, Stored(String) }
        fn main() -> String {
            var data = [Stored("owned")]
            let view = data[0..1]
            let copied = view[0]
            data = [Vacant]
            match copied { Stored(value) => value, Vacant => "bad" }
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let variants = compilation.tir().owned_enum_layouts.get("Choice").unwrap();
    assert_eq!(variants["Stored"], vec![tempra_tir::ir::TirType::String]);
    assert!(variants["Vacant"].is_empty());
    assert!(compilation
        .bytecode()
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::BorrowReadArray(_))));
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        decoded.module.owned_enum_layouts,
        compilation.bytecode().owned_enum_layouts
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::String("owned".into())
    );
}

#[test]
fn a4_1a2c2_non_owned_variant_prevents_nominal_certification() {
    let source = r#"
        enum Window { Absent, View(Slice(Int)) }
        fn main() -> Int {
            let window = Absent
            match window { Absent => 0, View(_) => 1 }
        }
    "#;
    let err = compile_source(source).expect_err("borrowed variant must prevent certification");
    assert!(
        matches!(err, DriverError::UnsupportedExperimentalVm(ref message)
        if message.contains("has no certified concrete owned layout")),
        "{err:?}"
    );
}

#[test]
fn a4_1a2c2_source_enum_projection_respects_deny_alloc() {
    let source = r#"
        enum Choice { Stored(String) }
        @deny(alloc)
        fn extract(choice: Choice) -> String {
            match choice { Stored(value) => value }
        }
        fn main() -> Int { 0 }
    "#;
    let err = compile_source(source).expect_err("nominal projection requires alloc");
    assert!(
        matches!(err, DriverError::CapabilityContractViolations(ref violations)
        if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{err:?}"
    );
}

#[test]
fn a4_1a2c3_generic_enum_layout_identity_and_read_loan_roundtrip() {
    let source = r#"
        enum Choice(type T) { Vacant, Stored(T) }
        fn main() -> Int {
            var data: Array(Choice(Int)) = [Stored(42)]
            let empty: Choice(Int) = Vacant
            let wide: Choice(Int64) = Vacant
            let text: Choice(String) = Stored("ok")
            let view = data[0..1]
            let copied = view[0]
            data = [empty]
            match copied { Stored(value) => value, Vacant => 0 }
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let layouts = &compilation.tir().owned_enum_layouts;
    assert_eq!(layouts.len(), 3);
    assert_eq!(
        layouts["@nominal:E6:Choice1:i"]["Stored"],
        vec![tempra_tir::ir::TirType::Int64]
    );
    assert_eq!(
        layouts["@nominal:E6:Choice1:m"]["Stored"],
        vec![tempra_tir::ir::TirType::Int64]
    );
    assert_eq!(
        layouts["@nominal:E6:Choice1:s"]["Stored"],
        vec![tempra_tir::ir::TirType::String]
    );
    assert!(compilation
        .bytecode()
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::BorrowReadArray(_))));
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        decoded.module.owned_enum_layouts,
        compilation.bytecode().owned_enum_layouts
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1a2c3_borrowed_specialization_prevents_certification_even_for_empty_variant() {
    let source = r#"
        enum Window(type T) { Absent, View(T) }
        fn main() -> Int {
            let window: Window(Slice(Int)) = Absent
            match window { Absent => 0, View(_) => 1 }
        }
    "#;
    let err = compile_source(source).expect_err("borrowed specialization must not certify");
    assert!(
        matches!(err, DriverError::UnsupportedExperimentalVm(ref message)
        if message.contains("has no certified concrete owned layout")),
        "{err:?}"
    );
}

#[test]
fn a4_1a2c3_generic_enum_projection_respects_deny_alloc() {
    let source = r#"
        enum Choice(type T) { Stored(T) }
        @deny(alloc)
        fn extract(choice: Choice(String)) -> String {
            match choice { Stored(value) => value }
        }
        fn main() -> Int { 0 }
    "#;
    let err = compile_source(source).expect_err("nominal projection requires alloc");
    assert!(
        matches!(err, DriverError::CapabilityContractViolations(ref violations)
        if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{err:?}"
    );
}

#[test]
fn a4_1b1_string_exclusive_contract_survives_artifact_roundtrip() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let source = r#"
        fn replace(inout data: Slice(String)) -> String {
            let old = data[0]
            data[0] = "new"
            return old
        }
        fn main() -> String {
            var data = ["old"]
            return replace(inout data[0..1])
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    let replace = decoded
        .module
        .functions
        .iter()
        .find(|f| f.name == "replace")
        .unwrap();
    assert_eq!(
        replace.exclusive_slice_elements.get(&0),
        Some(&Shape::String)
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::String("old".into())
    );
}

#[test]
fn a4_1b1_string_exclusive_read_is_alloc_but_scalar_read_is_not() {
    let denied = r#"
        @deny(alloc)
        fn read(inout data: Slice(String)) -> String { return data[0] }
        fn main() -> Int { 0 }
    "#;
    let error = compile_source(denied).expect_err("owned string read requires alloc");
    assert!(
        matches!(error, DriverError::CapabilityContractViolations(ref violations) if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{error:?}"
    );
    let allowed = r#"
        @deny(alloc)
        fn read(inout data: Slice(Int)) -> Int { return data[0] }
        fn main() -> Int { 0 }
    "#;
    compile_source(allowed).unwrap();
}

#[test]
fn a4_1b2_aggregate_exclusive_contract_survives_roundtrip() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let source = r#"
        fn exchange(inout data: Slice(Array(Int)), replacement: Array(Int)) -> Array(Int) {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn main() -> Int {
            var data: Array(Array(Int)) = [[42]]
            let replacement: Array(Int) = [7]
            let old = exchange(inout data[0..1], replacement)
            return old[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    let exchange = decoded
        .module
        .functions
        .iter()
        .find(|f| f.name == "exchange")
        .unwrap();
    assert_eq!(
        exchange.exclusive_slice_elements.get(&0),
        Some(&Shape::Array(Box::new(Shape::Int64)))
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1b2_aggregate_extraction_retains_conservative_alloc_effect() {
    let source = r#"
        @deny(alloc)
        fn read(inout data: Slice(Array(Int))) -> Array(Int) { return data[0] }
        fn main() -> Int { 0 }
    "#;
    let error =
        compile_source(source).expect_err("aggregate extraction must conservatively require alloc");
    assert!(
        matches!(error, DriverError::CapabilityContractViolations(ref violations) if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{error:?}"
    );
}

#[test]
fn a4_1b3_whole_array_roundtrip_retains_contract() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let source = r#"
        fn exchange(inout data: Array(Int), replacement: Array(Int)) -> Array(Int) {
            let old = data
            data = replacement
            return old
        }
        fn main() -> Int {
            var data = [42]
            let replacement = [7]
            let old = exchange(inout data, replacement)
            return old[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    let exchange = decoded
        .module
        .functions
        .iter()
        .find(|f| f.name == "exchange")
        .unwrap();
    assert_eq!(
        exchange.whole_place_contracts.get(&0),
        Some(&Shape::Array(Box::new(Shape::Int64)))
    );
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1b3_whole_string_extraction_has_alloc_effect() {
    let denied = r#"
        @deny(alloc)
        fn read(inout data: String) -> String { return data }
        fn main() -> Int { 0 }
    "#;
    let error = compile_source(denied).expect_err("whole String extraction may allocate");
    assert!(
        matches!(error, DriverError::CapabilityContractViolations(ref violations) if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{error:?}"
    );
    let allowed = r#"
        @deny(alloc)
        fn read(inout data: Int) -> Int { return data }
        fn main() -> Int { 0 }
    "#;
    compile_source(allowed).unwrap();
}

#[test]
fn a4_1c1_projected_field_uses_nonowning_opcode_and_roundtrips() {
    let source = r#"
        struct Record { items: Array(Int) }
        fn main() -> Int {
            let data = Record { items: [42] }
            let view = data.items[0..1]
            return view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let module = compilation.bytecode();
    assert!(module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(
            i,
            tempra_bytecode::BytecodeInstr::BorrowReadFieldArray(_, _, _)
        )));
    assert!(module.owned_struct_layouts.contains_key("Record"));
    assert!(!module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::GetField(_))));
    let bytes = tempra_bytecode::serialize::encode_module(module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1c2a_nested_projection_uses_static_path_without_value_getters() {
    let source = r#"
        struct Inner { items: Array(Int) }
        struct Root { inner: Inner }
        fn main() -> Int {
            let data = Root { inner: Inner { items: [42] } }
            let view = data.inner.items[0..1]
            return view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let module = compilation.bytecode();
    let path = module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .find_map(|i| match i {
            tempra_bytecode::BytecodeInstr::BorrowReadFieldArray(_, _, path) => Some(*path),
            _ => None,
        })
        .expect("nested static loan");
    assert!(matches!(&module.constants[path.0 as usize],
        tempra_bytecode::constant::BytecodeConstant::FieldList(fields)
            if fields.as_slice() == [String::from("inner"), String::from("items")]));
    assert!(!module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::GetField(_))));
    let bytes = tempra_bytecode::serialize::encode_module(module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1c2b1_indexed_projection_uses_nonowning_opcode() {
    let source = r#"
        struct Group { items: Array(Int) }
        struct Root { groups: Array(Group) }
        fn main() -> Int {
            let data = Root { groups: [Group { items: [42] }] }
            let index = 0
            let view = data.groups[index].items[0..1]
            return view[0]
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let module = compilation.bytecode();
    let suffix = module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .find_map(|i| match i {
            tempra_bytecode::BytecodeInstr::ProjectReadIndexArray(suffix) => Some(*suffix),
            _ => None,
        })
        .expect("indexed nonowning projection");
    assert!(matches!(&module.constants[suffix.0 as usize],
        tempra_bytecode::constant::BytecodeConstant::FieldList(fields)
            if fields.as_slice() == [String::from("Group"), String::from("items")]));
    assert!(!module
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|i| matches!(i, tempra_bytecode::BytecodeInstr::GetField(_))));
    let bytes = tempra_bytecode::serialize::encode_module(module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1c_projected_ownership_integration_gate() {
    use tempra_bytecode::BytecodeInstr as I;
    let source = r#"
        struct Group { items: Array(Array(Int)) }
        struct Root { groups: Array(Group) }
        fn make() -> Root { return Root { groups: [Group { items: [[7]] }] } }
        fn change(inout view: Slice(Int)) { view[0] = 42 }
        fn main() -> Int {
            let temporary = make().groups[0].items[0][0..1]
            let before = temporary[0]
            var root = make()
            change(inout root.groups[0].items[0][0..1])
            let after = root.groups[0].items[0][0..1]
            if before == 7 { return after[0] }
            return 0
        }
    "#;
    let compilation = compile_source(source).unwrap();
    let module = compilation.bytecode();
    let main = module.functions.iter().find(|f| f.name == "main").unwrap();
    assert_eq!(
        main.code
            .iter()
            .filter(|i| matches!(i, I::ProjectReadIndexArray(_)))
            .count(),
        6
    );
    assert_eq!(
        main.code
            .iter()
            .filter(|i| matches!(i, I::BorrowProjectedSliceMut(_)))
            .count(),
        1
    );
    assert!(!main.code.iter().any(|i| matches!(i, I::GetField(_))));
    let bytes = tempra_bytecode::serialize::encode_module(module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1c_projection_arena_allocation_is_visible_to_effects() {
    let denied = r#"
        @deny(alloc)
        fn read(data: Array(Array(Int))) -> Int {
            let view = data[0][0..1]
            return view[0]
        }
        fn main() -> Int { 0 }
    "#;
    let error = compile_source(denied).expect_err("dynamic projection may allocate arena storage");
    assert!(
        matches!(error, DriverError::CapabilityContractViolations(ref violations) if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{error:?}"
    );
}

#[test]
fn a4_1df_indexed_byte_view_projection_keeps_arena_alloc_effect() {
    let source = r#"
        @deny(alloc)
        fn read(data: Array(String)) -> UInt8 { return data[0].bytes()[0] }
        fn main() -> Int { 0 }
    "#;
    let error = compile_source(source).expect_err("indexed byte view may allocate arena storage");
    assert!(
        matches!(error, DriverError::CapabilityContractViolations(ref violations) if violations.iter().any(|v| v.capability == tempra_effects::Capability::Alloc)),
        "{error:?}"
    );
}

#[test]
fn a4_1df_abi_split_iterator_roundtrip_preserves_read_and_cursor_access() {
    use tempra_bytecode::function::BytecodeType;
    use tempra_tir::ir::TirType;
    let source = r#"
        fn observe(type T: Iterator, it: T) -> T.Item? {
            var copy = it
            copy.next()
        }
        fn advance(type T: Iterator, inout it: T) -> T.Item? {
            it.next()
        }
        fn main() -> Int? {
            let data = [42]
            var it = data[0..1].iter()
            let observed = observe(it)
            return advance(inout it)
        }
    "#;
    let compilation = compile_source(source).unwrap();
    for (name, inout) in [("observe$", false), ("advance$", true)] {
        let tir = compilation
            .tir()
            .functions
            .iter()
            .find(|f| f.name.starts_with(name))
            .unwrap();
        assert_eq!(tir.params.len(), 2);
        assert_eq!(tir.params[0].1, TirType::Slice(Box::new(TirType::Int64)));
        assert_eq!(tir.params[1].1, TirType::Int64);
        assert_eq!(tir.inout_params, vec![false, inout]);
        assert_eq!(
            tir.return_provenance,
            tempra_tir::ir::TirReturnProvenance::Owned
        );
        let bytecode = compilation
            .bytecode()
            .functions
            .iter()
            .find(|f| f.name == tir.name)
            .unwrap();
        assert_eq!(
            bytecode.params,
            vec![BytecodeType::ReadSlice, BytecodeType::Int64]
        );
        assert_eq!(bytecode.inout_params, vec![false, inout]);
        assert_eq!(
            bytecode.return_provenance,
            tempra_bytecode::function::BytecodeReturnProvenance::Owned
        );
    }
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(42)])
    );
}

#[test]
fn a4_1df_abi_integer_aliases_keep_checked_specialization_identity() {
    use tempra_hir::Type;
    use tempra_tir::ir::TirType;
    use tempra_tir_lower::lower::specialized_function_name;
    let source = r#"
        fn observe(type T: Iterator, it: T) -> T.Item? {
            var copy = it
            copy.next()
        }
        fn main() -> (Int?, Int64?) {
            let inferred = [11]
            let explicit: Array(Int64) = [22]
            let first = inferred[0..1].iter()
            let second = explicit[0..1].iter()
            return (observe(first), observe(it=second))
        }
    "#;
    let compilation = compile_source(source).unwrap();
    for item in [Type::Int, Type::Int64] {
        let name = specialized_function_name("observe", &[Type::SliceIter(Box::new(item))]);
        let function = compilation
            .tir()
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("checked specialization must retain its source identity");
        assert_eq!(function.params.len(), 2);
        assert_eq!(
            function.params[0].1,
            TirType::Slice(Box::new(TirType::Int64))
        );
        assert_eq!(function.inout_params, vec![false, false]);
    }
    let bytes = tempra_bytecode::serialize::encode_module(compilation.bytecode()).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    let some = |n| VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(n)]);
    assert_eq!(
        tempra_vm::run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Tuple(vec![some(11), some(22)])
    );
}
