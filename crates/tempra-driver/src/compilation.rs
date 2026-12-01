use crate::timings::{measure, CompilationPhase as Phase, CompilationTimings};
use crate::{contracts::ContractBindings, DriverError, FunctionCapabilityContract};
use tempra_bytecode::BytecodeModule;
use tempra_effects::CapabilityAnalysis;
use tempra_tir::ir::{TirFunctionId, TirModule};

// Keep the immutable analysis tied to exactly the module that produced it.
#[derive(Debug)]
pub(crate) struct AnalyzedTir {
    pub(crate) module: TirModule,
    pub(crate) capabilities: CapabilityAnalysis,
    pub(crate) contracts: Vec<(TirFunctionId, FunctionCapabilityContract)>,
}

/// A fresh VM compilation with verified TIR, capability facts and verified bytecode.
///
/// Cache-hit execution does not produce this value. Facts describe the retained
/// TIR conservatively. All retained declaration contracts have passed enforcement.
/// Declaration source provenance is retained; instruction-level mapping is absent.
#[derive(Debug)]
pub struct VmCompilation {
    analyzed: AnalyzedTir,
    bytecode: BytecodeModule,
}

impl VmCompilation {
    /// Returns the verified TIR used for capability analysis and bytecode lowering.
    pub fn tir(&self) -> &TirModule {
        &self.analyzed.module
    }

    /// Returns the capability facts computed once for this TIR.
    pub fn capabilities(&self) -> &CapabilityAnalysis {
        &self.analyzed.capabilities
    }

    /// Returns explicit user intent for this compilation's function ID, if any.
    pub fn contract(&self, function: TirFunctionId) -> Option<&FunctionCapabilityContract> {
        self.analyzed
            .contracts
            .binary_search_by_key(&function.0, |(id, _)| id.0)
            .ok()
            .map(|index| &self.analyzed.contracts[index].1)
    }

    /// Iterates explicit contracts in ascending TIR function ID order.
    /// Unannotated functions have no synthetic empty contract.
    pub fn contracts(&self) -> impl Iterator<Item = (TirFunctionId, &FunctionCapabilityContract)> {
        self.analyzed
            .contracts
            .iter()
            .map(|(id, contract)| (*id, contract))
    }

    /// Returns the verified bytecode lowered from the retained TIR.
    pub fn bytecode(&self) -> &BytecodeModule {
        &self.bytecode
    }

    /// Consumes the compilation, retaining only its verified bytecode.
    pub fn into_bytecode(self) -> BytecodeModule {
        self.bytecode
    }

    /// Projects retained E1–E4 facts into the immutable E6 inspection model.
    pub fn effect_inspection(
        &self,
    ) -> Result<crate::EffectInspection, crate::EffectProjectionError> {
        crate::effect_tooling::inspect_compilation(self)
    }
}

#[cfg(test)]
pub(crate) fn compile_tir_module(
    module: TirModule,
    bindings: ContractBindings,
) -> Result<VmCompilation, DriverError> {
    let mut disabled = None;
    compile_tir_module_instrumented(module, bindings, &mut disabled)
}

pub(crate) fn compile_tir_module_instrumented(
    module: TirModule,
    bindings: ContractBindings,
    timings: &mut Option<&mut CompilationTimings>,
) -> Result<VmCompilation, DriverError> {
    let analyzed = analyze_tir_module_instrumented(module, bindings, timings)?;
    measure(timings, Phase::DenyEnforcement, || {
        enforce_analyzed_tir(&analyzed)
    })?;
    lower_analyzed_tir_instrumented(analyzed, timings)
}

pub(crate) fn analyze_tir_module_instrumented(
    module: TirModule,
    bindings: ContractBindings,
    timings: &mut Option<&mut CompilationTimings>,
) -> Result<AnalyzedTir, DriverError> {
    let verified = measure(timings, Phase::TirVerify, || {
        tempra_tir::verifier::verify_module_with_types(&module)
            .map_err(DriverError::TirVerificationError)
    })?;
    let capabilities = measure(timings, Phase::EffectsAnalysis, || {
        tempra_effects::analyze_with_verified_types(&module, &verified)
            .map_err(DriverError::CapabilityAnalysisError)
    })?;
    Ok(AnalyzedTir {
        module,
        capabilities,
        contracts: bindings.finish(),
    })
}

pub(crate) fn enforce_analyzed_tir(analyzed: &AnalyzedTir) -> Result<(), DriverError> {
    crate::enforcement::enforce_contracts(
        &analyzed.module,
        &analyzed.capabilities,
        &analyzed.contracts,
    )
}

pub(crate) fn lower_analyzed_tir(analyzed: AnalyzedTir) -> Result<VmCompilation, DriverError> {
    let mut disabled = None;
    lower_analyzed_tir_instrumented(analyzed, &mut disabled)
}

pub(crate) fn lower_analyzed_tir_instrumented(
    analyzed: AnalyzedTir,
    timings: &mut Option<&mut CompilationTimings>,
) -> Result<VmCompilation, DriverError> {
    let bytecode = measure(timings, Phase::BytecodeLower, || {
        tempra_bytecode_lower::lower_tir_module(&analyzed.module).map_err(|e| {
            DriverError::UnsupportedExperimentalVm(format!("bytecode lowering error: {:?}", e))
        })
    })?;
    measure(timings, Phase::BytecodeVerify, || {
        tempra_bytecode::verify::verify_module(&bytecode).map_err(|e| {
            DriverError::UnsupportedExperimentalVm(format!("verification error: {:?}", e))
        })
    })?;
    Ok(VmCompilation { analyzed, bytecode })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempra_tir::{
        builder::ModuleBuilder,
        ir::{TirConst, TirType},
    };

    #[test]
    fn tir_verification_precedes_capability_analysis() {
        let mut builder = ModuleBuilder::new();
        let mut external = builder.new_function("unclassified", TirType::Int64).build();
        external.is_extern = true;
        let external_id = external.id;
        builder.add_function(external);
        let mut main = builder.new_function("main", TirType::Int64);
        let block = main.new_block();
        main.set_current_block(block);
        main.build_call(external_id, vec![]).unwrap();
        let wrong = main.build_const(TirConst::Bool(true)).unwrap();
        main.build_ret(Some(wrong)).unwrap();
        builder.add_function(main.build());
        assert!(matches!(
            tempra_effects::analyze(&builder.module),
            Err(tempra_effects::CapabilityAnalysisError::UnclassifiedExtern { .. })
        ));
        match compile_tir_module(builder.module, ContractBindings::default()).unwrap_err() {
            DriverError::TirVerificationError(errors) => assert!(errors.contains(
                &tempra_tir::verifier::VerifierError::TypeMismatch {
                    expected: TirType::Int64,
                    actual: TirType::Bool
                }
            )),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn a4_1a2c_f01_verified_enum_field_unwrap_enforces_deny_alloc() {
        use tempra_effects::{Capability, CapabilitySet, DirectCapabilitySource};
        use tempra_span::Span;
        use tempra_tir::ir::TirKey;

        let mut builder = ModuleBuilder::new();
        builder.module.owned_enum_layouts.insert(
            "Choice".into(),
            [("Value".into(), vec![TirType::String])].into(),
        );
        builder.module.owned_struct_layouts.insert(
            "Container".into(),
            [("choice".into(), TirType::Enum("Choice".into()))].into(),
        );
        let mut f = builder.new_function("project", TirType::String);
        let parameter = f.add_param(TirType::Struct("Container".into()));
        let block = f.new_block();
        f.set_current_block(block);
        let field = f
            .build_get(parameter, TirKey::Field("choice".into()))
            .unwrap();
        let payload = f.build_unwrap(field, "Value".into(), 0).unwrap();
        f.build_ret(Some(payload)).unwrap();
        let f = f.build();
        let id = f.id;
        builder.add_function(f);

        let mut analyzed =
            analyze_tir_module_instrumented(builder.module, ContractBindings::default(), &mut None)
                .unwrap();
        analyzed.contracts.push((
            id,
            FunctionCapabilityContract {
                explicit_denied: CapabilitySet::singleton(Capability::Alloc),
                denied: CapabilitySet::singleton(Capability::Alloc),
                specialized_denied: Vec::new(),
                declaration_span: Span::new(0, 1),
                attribute_spans: vec![Span::new(0, 1)],
                pure_span: None,
                source: crate::ContractSource::InMemory,
            },
        ));
        match enforce_analyzed_tir(&analyzed).unwrap_err() {
            DriverError::CapabilityContractViolations(violations) => {
                assert_eq!(violations.len(), 1);
                let violation = &violations[0];
                assert_eq!(violation.function, id);
                assert_eq!(violation.capability, Capability::Alloc);
                assert_eq!(
                    violation.witness.origin.source,
                    DirectCapabilitySource::Unwrap
                );
                assert_eq!(violation.witness.origin.location.instruction_index, 1);
                assert!(violation.witness.calls.is_empty());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
