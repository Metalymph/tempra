type BorrowedByteRange<'a> = (&'a [u8], usize, usize);

use crate::error::VmError;
use crate::profile::{FunctionProfile, ProfilingState, VmOptions, VmProfile};
use crate::value::{VmBorrow, VmClosure, VmValue};
use std::collections::HashSet;
use std::rc::Rc;
use tempra_bytecode::bytecode::BytecodeModule;
use tempra_bytecode::constant::{BytecodeConstant, ConstId};
use tempra_bytecode::function::{
    BytecodeReturnProvenance, BytecodeSignature, BytecodeType, FunctionId, SignatureId,
};
use tempra_bytecode::opcode::BytecodeInstr;
use tempra_bytecode::owned_layout::{
    OwnedEnumLayouts, OwnedReadShape, OwnedStructLayouts, MAX_OWNED_LAYOUT_DEPTH,
};
use tempra_bytecode::verify::{local_value_is_live, verify_module};

/// Immutable edge in an indexed projection path. Edges are shared by
/// descendants and by copied/forwarded descriptors, never by owned values.
#[derive(Clone, Copy, Debug)]
struct ProjectionStep {
    parent: Option<u32>,
    index: usize,
    suffix: ConstId,
    depth: usize,
    marked: bool,
}

/// Frame-owned storage. On exhaustion of free entries, retain only paths
/// reachable from physically present descriptors (including dead SSA slots).
/// Allocation never occurs in a descendant frame for an ancestor's root.
#[derive(Default)]
struct ProjectionArena {
    steps: Vec<Option<ProjectionStep>>,
}

impl ProjectionArena {
    fn step(&self, id: u32) -> Result<ProjectionStep, VmError> {
        self.steps
            .get(id as usize)
            .and_then(|step| *step)
            .ok_or_else(|| VmError::Message("expired projection path".into()))
    }

    fn mark(&mut self, mut id: Option<u32>) -> Result<(), VmError> {
        while let Some(current) = id {
            let step = self
                .steps
                .get_mut(current as usize)
                .and_then(Option::as_mut)
                .ok_or_else(|| VmError::Message("expired projection path".into()))?;
            if step.marked {
                break;
            }
            step.marked = true;
            id = step.parent;
        }
        Ok(())
    }

    fn path(
        &self,
        id: Option<u32>,
    ) -> Result<([Option<ProjectionStep>; MAX_OWNED_LAYOUT_DEPTH], usize), VmError> {
        let mut path = [None; MAX_OWNED_LAYOUT_DEPTH];
        let Some(id) = id else {
            return Ok((path, 0));
        };
        let depth = self.step(id)?.depth;
        if depth == 0 || depth > path.len() {
            return Err(VmError::Message("projection depth limit exceeded".into()));
        }
        let mut current = Some(id);
        for position in (0..depth).rev() {
            let step = self.step(
                current.ok_or_else(|| VmError::Message("invalid projection chain".into()))?,
            )?;
            if step.depth != position + 1 {
                return Err(VmError::Message("invalid projection chain".into()));
            }
            path[position] = Some(step);
            current = step.parent;
        }
        if current.is_some() {
            return Err(VmError::Message("invalid projection chain".into()));
        }
        Ok((path, depth))
    }
}

pub struct Frame {
    /// Unique lifetime identity; never reused within this interpreter.
    pub token: u64,
    pub function_id: FunctionId,
    pub ip: usize,
    pub locals: Vec<Option<VmValue>>,
    pub stack: Vec<VmValue>,
    /// Transient exclusive owner loans acquired by the caller for this frame.
    /// Release them on every normal return, including nested calls.
    pub inout_loans: Vec<(u64, u32)>,
    projections: ProjectionArena,
}

pub type NativeResolver = fn(&str, &str) -> Option<fn(&[VmValue]) -> Result<VmValue, String>>;

pub struct Interpreter<'a> {
    pub module: &'a BytecodeModule,
    pub call_stack: Vec<Frame>,
    next_frame_token: u64,
    borrowed_sources: HashSet<(u64, u32)>,
    exclusive_sources: HashSet<(u64, u32)>,
    has_read_loans: bool,
    pub(crate) profiling: Option<ProfilingState>,
    pub native_resolver: Option<NativeResolver>,
}

impl<'a> Interpreter<'a> {
    pub fn new(module: &'a BytecodeModule) -> Self {
        Self {
            module,
            call_stack: Vec::with_capacity(32),
            next_frame_token: 0,
            borrowed_sources: HashSet::new(),
            exclusive_sources: HashSet::new(),
            has_read_loans: false,
            profiling: None,
            native_resolver: None,
        }
    }

    pub fn with_options(module: &'a BytecodeModule, options: VmOptions) -> Self {
        let profiling = if options.profiling {
            Some(ProfilingState::new(module.functions.len(), options))
        } else {
            None
        };

        Self {
            module,
            call_stack: Vec::with_capacity(32),
            next_frame_token: 0,
            borrowed_sources: HashSet::new(),
            exclusive_sources: HashSet::new(),
            has_read_loans: false,
            profiling,
            native_resolver: None,
        }
    }

    pub fn run_function_id(
        &mut self,
        function_id: FunctionId,
        args: Vec<VmValue>,
    ) -> Result<VmValue, VmError> {
        // Verify module before execution
        verify_module(self.module)?;

        let func = self
            .module
            .functions
            .get(function_id.0 as usize)
            .ok_or_else(|| VmError::UnknownFunction(function_id.to_string()))?;

        if func.is_extern || func.code.is_empty() {
            return Err(VmError::Message(
                "VM entry requires an executable function body".into(),
            ));
        }
        if func.inout_params.iter().any(|is_inout| *is_inout) {
            return Err(VmError::Message(
                "inout entry arguments require a live caller frame".into(),
            ));
        }
        if func.params.len() != args.len() {
            return Err(VmError::WrongArity {
                expected: func.params.len() as u16,
                found: args.len() as u16,
            });
        }

        if !self.call_stack.is_empty() {
            return Err(VmError::Message(
                "VM entry requires an empty call stack".into(),
            ));
        }
        for arg in &args {
            validate_external_value(
                arg,
                "frame borrow descriptors cannot enter the VM from the host",
            )?;
        }
        // Initialize locals
        for (ty, arg) in func.params.iter().zip(&args) {
            if *ty == BytecodeType::ReadSlice {
                self.validate_read_slice(arg)?;
            }
        }
        let mut locals = vec![None; func.locals.len()];
        for (i, arg) in args.into_iter().enumerate() {
            locals[i] = Some(arg);
        }

        let initial_max_stack = func.max_stack as usize;
        let initial_token = self.allocate_frame_token()?;
        let initial_frame = Frame {
            token: initial_token,
            function_id,
            ip: 0,
            locals,
            stack: Vec::with_capacity(initial_max_stack),
            inout_loans: Vec::new(),
            projections: ProjectionArena::default(),
        };

        self.call_stack.push(initial_frame);

        if let Some(ref mut prof) = self.profiling {
            prof.stats[function_id.0 as usize].call_count += 1;
        }

        let result = self.execute();
        // A failed execution may leave frames and outstanding source loans.
        // Never allow a later host invocation to reuse them. Frame tokens stay
        // monotonic, even across a failed execution.
        self.call_stack.clear();
        self.borrowed_sources.clear();
        self.exclusive_sources.clear();
        self.has_read_loans = false;
        let value = result?;
        validate_external_value(
            &value,
            "frame borrow descriptors cannot leave the VM for the host",
        )?;
        Ok(value)
    }

    pub fn run_function_profiled(
        module: &'a BytecodeModule,
        name: &str,
        args: Vec<VmValue>,
        options: VmOptions,
    ) -> Result<(VmValue, VmProfile), VmError> {
        Self::run_function_profiled_with_resolver(module, name, args, options, None)
    }

    pub fn run_function_profiled_with_resolver(
        module: &'a BytecodeModule,
        name: &str,
        args: Vec<VmValue>,
        options: VmOptions,
        resolver: Option<NativeResolver>,
    ) -> Result<(VmValue, VmProfile), VmError> {
        let id = module
            .functions
            .iter()
            .position(|f| f.name == name)
            .map(|i| FunctionId(i as u32))
            .ok_or_else(|| VmError::UnknownFunction(name.to_string()))?;

        let mut interpreter = Interpreter::with_options(module, options);
        interpreter.native_resolver = resolver;
        let res = interpreter.run_function_id(id, args)?;
        let profile = interpreter.build_profile();
        Ok((res, profile))
    }

    pub fn build_profile(&self) -> VmProfile {
        let stats = match &self.profiling {
            Some(s) => s,
            None => {
                return VmProfile {
                    function_stats: vec![],
                    global_opcode_counts: vec![],
                }
            }
        };

        let mut function_stats = Vec::new();
        for (i, s) in stats.stats.iter().enumerate() {
            let func = &self.module.functions[i];
            let is_hot = s.call_count >= stats.options.hot_call_threshold
                || s.backedge_count >= stats.options.hot_backedge_threshold;

            let mut top_opcodes: Vec<_> = s
                .opcode_counts
                .iter()
                .enumerate()
                .filter(|(_, &count)| count > 0)
                .collect();
            top_opcodes.sort_by_key(|(_, &count)| std::cmp::Reverse(count));

            let top_opcodes_named = top_opcodes
                .iter()
                .take(5)
                .map(|&(id, count)| (self.get_opcode_name(id), *count))
                .collect();

            function_stats.push(FunctionProfile {
                function_id: FunctionId(i as u32),
                function_name: func.name.clone(),
                call_count: s.call_count,
                instruction_count: s.instruction_count,
                backedge_count: s.backedge_count,
                is_hot,
                top_opcodes: top_opcodes_named,
            });
        }

        VmProfile {
            function_stats,
            global_opcode_counts: stats.global_opcode_counts.clone(),
        }
    }

    fn get_opcode_name(&self, id: usize) -> &'static str {
        match id {
            0 => "ConstUnit",
            1 => "ConstBool",
            2 => "ConstI64",
            3 => "ConstU64",
            4 => "ConstF64",
            5 => "ConstString",
            6 => "LoadLocal",
            7 => "StoreLocal",
            8 => "Pop",
            9 => "Dup",
            10 => "AddI64",
            11 => "SubI64",
            12 => "MulI64",
            13 => "DivI64",
            14 => "AddU64",
            15 => "SubU64",
            16 => "MulU64",
            17 => "DivU64",
            18 => "AddF64",
            19 => "SubF64",
            20 => "MulF64",
            21 => "DivF64",
            22 => "Eq",
            23 => "LtI64",
            24 => "GtI64",
            25 => "LtU64",
            26 => "GtU64",
            27 => "LtF64",
            28 => "GtF64",
            29 => "Not",
            30 => "And",
            31 => "Or",
            32 => "Jump",
            33 => "JumpIfFalse",
            34 => "Return",
            35 => "Unreachable",
            36 => "Call",
            37 => "MakeEnum",
            38 => "Tag",
            39 => "Unwrap",
            40 => "MakeArray",
            41 => "MakeTuple",
            42 => "GetIndex",
            43 => "Slice",
            44 => "Len",
            45 => "Size",
            46 => "Bytes",
            47 => "MakeStruct",
            48 => "GetField",
            49 => "SetField",
            50 => "ArrayPush",
            51 => "AddI64LL",
            52 => "AddI64LC",
            53 => "MakeClosure",
            54 => "CallClosure",
            55 => "BorrowLocal",
            56 => "MakeClosureRef",
            57 => "BorrowLocalMut",
            58 => "MakeClosureInout",
            59 => "BorrowSliceMut",
            60 => "InoutSliceGet",
            61 => "InoutSliceSet",
            62 => "InoutSliceLen",
            63 => "ReadInoutSlice",
            64 => "BorrowReadArray",
            65 => "BorrowReadFieldArray",
            66 => "ProjectReadIndexArray",
            67 => "BorrowProjectedSliceMut",
            68 => "BorrowReadBytes",
            69 => "StringScalarAt",
            70 => "BorrowReadFieldBytes",
            71 => "ProjectReadIndexBytes",
            72 => "ConstStaticBytes",
            73 => "ConstStaticArray",
            _ => "Unknown",
        }
    }

    fn execute(&mut self) -> Result<VmValue, VmError> {
        loop {
            let (instr, ret_type) = {
                let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                let func = &self.module.functions[frame.function_id.0 as usize];
                if frame.ip >= func.code.len() {
                    return Err(VmError::InvalidInstructionPointer(frame.ip));
                }
                (func.code[frame.ip], func.ret)
            };

            // Increment IP before execution
            let (frame_func_id, current_ip) = {
                let frame = self.call_stack.last_mut().unwrap();
                let func_id = frame.function_id;
                let ip = frame.ip;
                frame.ip += 1;
                (func_id, ip)
            };

            if let Some(ref mut prof) = self.profiling {
                let stats = &mut prof.stats[frame_func_id.0 as usize];
                stats.instruction_count += 1;
                let op_id = instr.opcode_id();
                if op_id < stats.opcode_counts.len() {
                    stats.opcode_counts[op_id] += 1;
                }
                if op_id < prof.global_opcode_counts.len() {
                    prof.global_opcode_counts[op_id] += 1;
                }
            }

            match instr {
                BytecodeInstr::ConstUnit => self.push(VmValue::Unit)?,
                BytecodeInstr::ConstBool(b) => self.push(VmValue::Bool(b))?,
                BytecodeInstr::ConstI64(id) => {
                    let val = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::Int64(i)) => VmValue::Int64(*i),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.push(val)?;
                }
                BytecodeInstr::ConstU64(id) => {
                    let val = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::UInt64(u)) => VmValue::UInt64(*u),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.push(val)?;
                }
                BytecodeInstr::ConstF64(id) => {
                    let val = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::Float64(f)) => VmValue::Float64(*f),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.push(val)?;
                }
                BytecodeInstr::ConstStaticArray(id) => {
                    let end = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::StaticArray(values)) => values.len(),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.has_read_loans = true;
                    self.push(VmValue::StaticView {
                        constant: id,
                        start: 0,
                        end,
                    })?;
                }
                BytecodeInstr::ConstStaticBytes(id) => {
                    let end = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::StaticBytes(bytes)) => bytes.len(),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.has_read_loans = true;
                    self.push(VmValue::StaticView {
                        constant: id,
                        start: 0,
                        end,
                    })?;
                }
                BytecodeInstr::ConstString(id) => {
                    let val = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::String(s)) => VmValue::String(s.clone()),
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    self.push(val)?;
                }

                BytecodeInstr::LoadLocal(id) => {
                    let val = {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        frame
                            .locals
                            .get(id.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(id.0))?
                            .as_ref()
                            .ok_or(VmError::LocalNotInitialized(id.0))?
                            .clone()
                    };
                    let value = self.resolve_borrowed_value(val)?;
                    if self.module.functions[frame_func_id.0 as usize]
                        .locals
                        .get(id.0 as usize)
                        == Some(&BytecodeType::ReadSlice)
                    {
                        self.validate_read_slice(&value)?;
                    }
                    self.push(value)?;
                }
                BytecodeInstr::StoreLocal(id) => {
                    let val = self.pop_raw()?;
                    if matches!(&val, VmValue::ReadLoan(_) | VmValue::StaticView { .. })
                        && self.module.functions[frame_func_id.0 as usize]
                            .locals
                            .get(id.0 as usize)
                            != Some(&BytecodeType::ReadSlice)
                    {
                        return Err(VmError::Message(
                            "frame read loan requires a typed read-slice slot".into(),
                        ));
                    }
                    if self.module.functions[frame_func_id.0 as usize]
                        .locals
                        .get(id.0 as usize)
                        == Some(&BytecodeType::ReadSlice)
                    {
                        self.validate_read_slice(&val)?;
                    }
                    let (token, existing) = {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        let existing = frame
                            .locals
                            .get(id.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(id.0))?
                            .clone();
                        (frame.token, existing)
                    };
                    if matches!(&val, VmValue::BorrowedLocal(_)) {
                        return Err(VmError::Message(
                            "raw borrow handle cannot be stored as a value".into(),
                        ));
                    }
                    if let Some(VmValue::BorrowedLocal(handle)) = existing {
                        if matches!(&val, VmValue::ReadLoan(_) | VmValue::StaticView { .. }) {
                            return Err(VmError::Message(
                                "frame read loan cannot be stored through an exclusive alias"
                                    .into(),
                            ));
                        }
                        if handle.range.is_some() {
                            return Err(VmError::Message(
                                "exclusive slice parameter cannot be rebound".into(),
                            ));
                        }
                        if !handle.mutable {
                            return Err(VmError::Message(
                                "cannot mutate through immutable ref capture".into(),
                            ));
                        }
                        if !self
                            .exclusive_sources
                            .contains(&(handle.owner_frame, handle.local_id.0))
                        {
                            return Err(VmError::Message(
                                "exclusive borrowed owner loan is no longer active".into(),
                            ));
                        }
                        self.ensure_no_live_read_loan((handle.owner_frame, handle.local_id.0))?;
                        let func = &self.module.functions[frame_func_id.0 as usize];
                        if !self.matches_whole_place(func, id.0 as usize, &val) {
                            return Err(VmError::Message(
                                "whole-place replacement violates type contract".into(),
                            ));
                        }
                        let owner = self
                            .call_stack
                            .iter_mut()
                            .find(|frame| frame.token == handle.owner_frame)
                            .ok_or_else(|| {
                                VmError::Message(
                                    "exclusive borrowed owner frame is no longer alive".into(),
                                )
                            })?;
                        let target = owner
                            .locals
                            .get_mut(handle.local_id.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(handle.local_id.0))?;
                        if matches!(target, Some(VmValue::BorrowedLocal(_))) {
                            return Err(VmError::Message(
                                "nested exclusive borrowed owner is unsupported".into(),
                            ));
                        }
                        *target = Some(val);
                        continue;
                    }
                    self.ensure_no_live_read_loan((token, id.0))?;
                    if self.borrowed_sources.contains(&(token, id.0)) {
                        return Err(VmError::Message(
                            "cannot overwrite an active borrowed owner directly".into(),
                        ));
                    }
                    self.call_stack
                        .last_mut()
                        .ok_or(VmError::MissingReturn)?
                        .locals[id.0 as usize] = Some(val);
                }

                BytecodeInstr::Pop => {
                    self.pop()?;
                }
                BytecodeInstr::Dup => {
                    let val = self.pop()?;
                    self.push(val.clone())?;
                    self.push(val)?;
                }

                BytecodeInstr::AddI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Int64(tempra_runtime::add_i64(a, b)?))?;
                }
                BytecodeInstr::SubI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Int64(tempra_runtime::sub_i64(a, b)?))?;
                }
                BytecodeInstr::MulI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Int64(tempra_runtime::mul_i64(a, b)?))?;
                }
                BytecodeInstr::DivI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Int64(tempra_runtime::div_i64(a, b)?))?;
                }

                BytecodeInstr::AddU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::UInt64(tempra_runtime::add_u64(a, b)?))?;
                }
                BytecodeInstr::SubU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::UInt64(tempra_runtime::sub_u64(a, b)?))?;
                }
                BytecodeInstr::MulU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::UInt64(tempra_runtime::mul_u64(a, b)?))?;
                }
                BytecodeInstr::DivU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::UInt64(tempra_runtime::div_u64(a, b)?))?;
                }

                BytecodeInstr::AddF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    self.push(VmValue::Float64(a + b))?;
                }
                BytecodeInstr::SubF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    self.push(VmValue::Float64(a - b))?;
                }
                BytecodeInstr::MulF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    self.push(VmValue::Float64(a * b))?;
                }
                BytecodeInstr::DivF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    // Float division by zero follows IEEE 754 (results in Inf/NaN)
                    self.push(VmValue::Float64(a / b))?;
                }

                BytecodeInstr::Eq => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    if matches!(&a, VmValue::ReadLoan(_) | VmValue::StaticView { .. })
                        || matches!(&b, VmValue::ReadLoan(_) | VmValue::StaticView { .. })
                    {
                        return Err(VmError::Message(
                            "read loan equality is not supported".into(),
                        ));
                    }
                    self.push(VmValue::Bool(a == b))?;
                }
                BytecodeInstr::LtI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Bool(a < b))?;
                }
                BytecodeInstr::GtI64 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    self.push(VmValue::Bool(a > b))?;
                }
                BytecodeInstr::LtU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::Bool(a < b))?;
                }
                BytecodeInstr::GtU64 => {
                    let b = self.pop_u64()?;
                    let a = self.pop_u64()?;
                    self.push(VmValue::Bool(a > b))?;
                }
                BytecodeInstr::LtF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    self.push(VmValue::Bool(a < b))?;
                }
                BytecodeInstr::GtF64 => {
                    let b = self.pop_f64()?;
                    let a = self.pop_f64()?;
                    self.push(VmValue::Bool(a > b))?;
                }

                BytecodeInstr::Not => {
                    let a = self.pop_bool()?;
                    self.push(VmValue::Bool(!a))?;
                }
                BytecodeInstr::And => {
                    let b = self.pop_bool()?;
                    let a = self.pop_bool()?;
                    self.push(VmValue::Bool(a && b))?;
                }
                BytecodeInstr::Or => {
                    let b = self.pop_bool()?;
                    let a = self.pop_bool()?;
                    self.push(VmValue::Bool(a || b))?;
                }

                BytecodeInstr::Jump(offset) => {
                    if let Some(ref mut prof) = self.profiling {
                        if offset.0 <= current_ip {
                            let stats = &mut prof.stats[frame_func_id.0 as usize];
                            stats.backedge_count += 1;
                        }
                    }
                    self.call_stack.last_mut().ok_or(VmError::MissingReturn)?.ip = offset.0;
                }
                BytecodeInstr::JumpIfFalse(offset) => {
                    let cond = self.pop_bool()?;
                    if !cond {
                        if let Some(ref mut prof) = self.profiling {
                            if offset.0 <= current_ip {
                                let stats = &mut prof.stats[frame_func_id.0 as usize];
                                stats.backedge_count += 1;
                            }
                        }
                        self.call_stack.last_mut().ok_or(VmError::MissingReturn)?.ip = offset.0;
                    }
                }

                BytecodeInstr::BorrowSliceMut(local) => {
                    let end =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let start =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let handle = self.borrow_slice_mut(local, start, end)?;
                    self.push(VmValue::BorrowedLocal(handle))?;
                }
                BytecodeInstr::BorrowProjectedSliceMut(local) => {
                    let end =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let start =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let VmValue::ReadLoan(mut handle) = self.pop_raw()? else {
                        return Err(VmError::Message(
                            "exclusive projection requires a live read descriptor".into(),
                        ));
                    };
                    let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    if handle.owner_frame != frame.token
                        || handle.local_id != local
                        || handle.element.is_some()
                        || handle.byte_view
                    {
                        return Err(VmError::Message(
                            "exclusive projection root mismatch".into(),
                        ));
                    }
                    let (_, parent_start, parent_end) = self.read_loan_bounds(handle)?;
                    let len = parent_end - parent_start;
                    if start > end || end > len {
                        return Err(VmError::InvalidSliceRange { start, end, len });
                    }
                    let key = (handle.owner_frame, handle.local_id.0);
                    self.ensure_no_live_read_loan(key)?;
                    if self.borrowed_sources.contains(&key) || self.exclusive_sources.contains(&key)
                    {
                        return Err(VmError::Message(
                            "conflicting exclusive projected slice".into(),
                        ));
                    }
                    self.borrowed_sources.insert(key);
                    self.exclusive_sources.insert(key);
                    handle.mutable = true;
                    handle.range = Some((parent_start + start, parent_start + end));
                    self.push(VmValue::BorrowedLocal(handle))?;
                }
                BytecodeInstr::BorrowReadArray(local) => {
                    let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    let value = frame
                        .locals
                        .get(local.0 as usize)
                        .ok_or(VmError::LocalOutOfBounds(local.0))?
                        .as_ref()
                        .ok_or(VmError::LocalNotInitialized(local.0))?;
                    let (mut handle, len) = match value {
                        VmValue::Array(buffer) => {
                            if self.exclusive_sources.contains(&(frame.token, local.0)) {
                                return Err(VmError::Message(
                                    "cannot read array while an exclusive borrow is active".into(),
                                ));
                            }
                            (
                                VmBorrow {
                                    owner_frame: frame.token,
                                    local_id: local,
                                    mutable: false,
                                    byte_view: false,
                                    range: None,
                                    element: None,
                                    field: None,
                                    indexed: None,
                                },
                                buffer.len(),
                            )
                        }
                        VmValue::BorrowedLocal(_) => {
                            let handle = self.whole_array_parameter_handle(local)?;
                            (handle, self.slice_owner(handle)?.len())
                        }
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    };
                    // The read descriptor points directly to the original
                    // array, never to the callee's exclusive-handle slot.
                    handle.mutable = false;
                    handle.range = Some((0, len));
                    self.has_read_loans = true;
                    self.push(VmValue::ReadLoan(handle))?;
                }
                BytecodeInstr::BorrowReadBytes(local) => {
                    let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    let value = frame
                        .locals
                        .get(local.0 as usize)
                        .and_then(Option::as_ref)
                        .ok_or(VmError::LocalNotInitialized(local.0))?;
                    let VmValue::String(text) = value else {
                        return Err(VmError::Message(
                            "byte view requires an owned String".into(),
                        ));
                    };
                    if self.exclusive_sources.contains(&(frame.token, local.0)) {
                        return Err(VmError::Message(
                            "cannot read bytes during exclusive access".into(),
                        ));
                    }
                    let handle = VmBorrow {
                        owner_frame: frame.token,
                        local_id: local,
                        mutable: false,
                        byte_view: true,
                        range: Some((0, text.len())),
                        element: None,
                        field: None,
                        indexed: None,
                    };
                    self.has_read_loans = true;
                    self.push(VmValue::ReadLoan(handle))?;
                }
                BytecodeInstr::BorrowReadFieldArray(local, owner, field)
                | BytecodeInstr::BorrowReadFieldBytes(local, owner, field) => {
                    let bytes = matches!(instr, BytecodeInstr::BorrowReadFieldBytes(..));
                    let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    let value = frame
                        .locals
                        .get(local.0 as usize)
                        .and_then(Option::as_ref)
                        .ok_or(VmError::LocalNotInitialized(local.0))?;
                    let expected = match self.module.constants.get(owner.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(name)) => name,
                        _ => return Err(VmError::InvalidConstant(owner.0)),
                    };
                    if self.exclusive_sources.contains(&(frame.token, local.0))
                        || !matches!(value, VmValue::Struct { name, .. } if name == expected)
                        || !is_owned_read_element(
                            value,
                            &self.module.owned_struct_layouts,
                            &self.module.owned_enum_layouts,
                        )
                    {
                        return Err(VmError::Message(
                            "projected read owner violates nominal contract or exclusivity".into(),
                        ));
                    }
                    let selected = self.projected_value(value, field)?;
                    let len = match (bytes, selected) {
                        (true, VmValue::String(text)) => text.len(),
                        (false, VmValue::Array(buffer)) => buffer.len(),
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    };
                    let handle = VmBorrow {
                        owner_frame: frame.token,
                        local_id: local,
                        mutable: false,
                        byte_view: bytes,
                        range: Some((0, len)),
                        element: None,
                        field: Some(field),
                        indexed: None,
                    };
                    self.has_read_loans = true;
                    self.push(VmValue::ReadLoan(handle))?;
                }
                BytecodeInstr::ProjectReadIndexArray(suffix)
                | BytecodeInstr::ProjectReadIndexBytes(suffix) => {
                    let bytes = matches!(instr, BytecodeInstr::ProjectReadIndexBytes(..));
                    let index =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let VmValue::ReadLoan(mut handle) = self.pop_raw()? else {
                        return Err(VmError::Message(
                            "indexed projection requires a frame read loan".into(),
                        ));
                    };
                    let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    if handle.owner_frame != frame.token
                        || handle.element.is_some()
                        || handle.byte_view
                    {
                        return Err(VmError::Message(
                            "indexed projection requires a local owned array loan".into(),
                        ));
                    }
                    let (buffer, start, end) = self.read_loan_bounds(handle)?;
                    if index >= end - start {
                        return Err(VmError::IndexOutOfBounds(index));
                    }
                    let absolute = start + index;
                    let selected = &buffer[absolute];
                    if !is_owned_read_element(
                        selected,
                        &self.module.owned_struct_layouts,
                        &self.module.owned_enum_layouts,
                    ) {
                        return Err(VmError::Message(
                            "indexed projection selected value is not certified owned".into(),
                        ));
                    }
                    let selected = self.indexed_projected_value(selected, suffix, bytes)?;
                    let len = match (bytes, selected) {
                        (true, VmValue::String(text)) => text.len(),
                        (false, VmValue::Array(buffer)) => buffer.len(),
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    };
                    let frame = self.call_stack.last_mut().ok_or(VmError::MissingReturn)?;
                    handle.indexed = Some(Self::append_projection(
                        frame,
                        handle.indexed,
                        absolute,
                        suffix,
                    )?);
                    handle.range = Some((0, len));
                    handle.byte_view = bytes;
                    self.push(VmValue::ReadLoan(handle))?;
                }
                BytecodeInstr::ReadInoutSlice(local) => {
                    let end =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let start =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let (mut handle, parent_start, parent_end) =
                        self.exclusive_slice_handle(local)?;
                    let len = parent_end - parent_start;
                    if start > end || end > len {
                        return Err(VmError::InvalidSliceRange { start, end, len });
                    }
                    handle.mutable = false;
                    handle.range = Some((parent_start + start, parent_start + end));
                    self.has_read_loans = true;
                    self.push(VmValue::ReadLoan(handle))?;
                }
                BytecodeInstr::InoutSliceGet(local) => {
                    let index =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let (handle, start, end) = self.exclusive_slice_handle(local)?;
                    if index >= end - start {
                        return Err(VmError::IndexOutOfBounds(index));
                    }
                    let value = self
                        .slice_owner(handle)?
                        .get(start + index)
                        .ok_or(VmError::IndexOutOfBounds(index))?;
                    if !self.matches_exclusive_element(value, handle.element) {
                        return Err(VmError::Message(
                            "exclusive slice read violates element contract".into(),
                        ));
                    }
                    let value = value.clone();
                    self.push(value)?;
                }
                BytecodeInstr::InoutSliceSet(local) => {
                    let value = self.pop()?;
                    let index =
                        usize::try_from(self.pop_i64()?).map_err(|_| VmError::ExpectedIntIndex)?;
                    let (handle, start, end) = self.exclusive_slice_handle(local)?;
                    if index >= end - start {
                        return Err(VmError::IndexOutOfBounds(index));
                    }
                    self.ensure_no_live_read_loan((handle.owner_frame, handle.local_id.0))?;
                    let existing = self
                        .slice_owner(handle)?
                        .get(start + index)
                        .ok_or(VmError::IndexOutOfBounds(index))?;
                    if !self.matches_exclusive_element(existing, handle.element)
                        || !self.matches_exclusive_element(&value, handle.element)
                    {
                        return Err(VmError::Message(
                            "exclusive slice write violates element contract".into(),
                        ));
                    }
                    let owner = self
                        .call_stack
                        .iter_mut()
                        .find(|frame| frame.token == handle.owner_frame)
                        .ok_or_else(|| {
                            VmError::Message("exclusive slice owner is no longer alive".into())
                        })?;
                    // Validate immutably first (above), then perform COW at
                    // each traversed array, all the way to the terminal slot.
                    let buffer = Self::projection_buffer_mut(self.module, owner, handle)?;
                    Rc::make_mut(buffer)[start + index] = value;
                }
                BytecodeInstr::InoutSliceLen(local) => {
                    let (_, start, end) = self.exclusive_slice_handle(local)?;
                    let len = i64::try_from(end - start)
                        .map_err(|_| VmError::Message("exclusive slice length overflow".into()))?;
                    self.push(VmValue::Int64(len))?;
                }
                BytecodeInstr::BorrowLocal(local) | BytecodeInstr::BorrowLocalMut(local) => {
                    let owner = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                    let value = owner
                        .locals
                        .get(local.0 as usize)
                        .ok_or(VmError::LocalOutOfBounds(local.0))?
                        .as_ref()
                        .ok_or(VmError::LocalNotInitialized(local.0))?;
                    let exclusive = matches!(instr, BytecodeInstr::BorrowLocalMut(_));
                    if matches!(value, VmValue::ReadLoan(_) | VmValue::StaticView { .. }) {
                        return Err(VmError::Message(
                            "capturing a frame read loan is not supported".into(),
                        ));
                    }
                    if let VmValue::BorrowedLocal(handle) = value {
                        if !exclusive || !handle.mutable || handle.range.is_some() {
                            return Err(VmError::Message(
                                "cannot reborrow a read-only or invalid exclusive parameter".into(),
                            ));
                        }
                        let handle = *handle;
                        let key = (handle.owner_frame, handle.local_id.0);
                        if !self.exclusive_sources.contains(&key)
                            || !self
                                .call_stack
                                .iter()
                                .any(|frame| frame.token == handle.owner_frame)
                        {
                            return Err(VmError::Message(
                                "exclusive reborrow owner is not active".into(),
                            ));
                        }
                        // The parent call retains the loan. No second owner
                        // token is acquired or released by this nested call.
                        self.ensure_no_live_read_loan(key)?;
                        self.push(VmValue::BorrowedLocal(handle))?;
                        continue;
                    }
                    let token = owner.token;
                    let key = (token, local.0);
                    if exclusive {
                        self.ensure_no_live_read_loan(key)?;
                    }
                    if self.exclusive_sources.contains(&key)
                        || (exclusive && self.borrowed_sources.contains(&key))
                    {
                        return Err(VmError::Message(
                            "conflicting exclusive borrow of local".into(),
                        ));
                    }
                    if exclusive {
                        self.exclusive_sources.insert(key);
                    }
                    self.borrowed_sources.insert(key);
                    self.push(VmValue::BorrowedLocal(VmBorrow {
                        owner_frame: token,
                        local_id: local,
                        mutable: exclusive,
                        byte_view: false,
                        range: None,
                        element: None,
                        field: None,
                        indexed: None,
                    }))?;
                }
                BytecodeInstr::MakeClosureRef(target_id, capture_count)
                | BytecodeInstr::MakeClosureInout(target_id, capture_count) => {
                    let target = self
                        .module
                        .functions
                        .get(target_id.0 as usize)
                        .ok_or_else(|| VmError::UnknownFunction(target_id.to_string()))?;
                    let count = usize::from(capture_count);
                    if count == 0 || count > target.params.len() || target.is_extern {
                        return Err(VmError::Message(
                            "invalid borrowed closure target/capture count".into(),
                        ));
                    }
                    let public_signature = BytecodeSignature {
                        params: target.params[count..].to_vec(),
                        ret: target.ret,
                    };
                    let signature_id = self
                        .module
                        .signatures
                        .iter()
                        .position(|sig| sig == &public_signature)
                        .map(|index| SignatureId(index as u32))
                        .ok_or_else(|| {
                            VmError::Message("borrowed closure signature missing".into())
                        })?;
                    let owner_token = self.call_stack.last().ok_or(VmError::MissingReturn)?.token;
                    let exclusive = matches!(instr, BytecodeInstr::MakeClosureInout(_, _));
                    let mut captures = Vec::with_capacity(count);
                    for _ in 0..count {
                        let raw = self.pop_raw()?;
                        match &raw {
                            VmValue::BorrowedLocal(handle)
                                if handle.owner_frame == owner_token
                                    && handle.mutable == exclusive =>
                            {
                                captures.push(raw)
                            }
                            _ => {
                                return Err(VmError::Message(
                                    "MakeClosureRef requires current-frame borrow handles".into(),
                                ))
                            }
                        }
                    }
                    captures.reverse();
                    if exclusive {
                        // The constructor establishes the hidden parameter's
                        // contract before the closure can leave this frame's stack.
                        let target = &self.module.functions[target_id.0 as usize];
                        for (index, capture) in captures.iter().enumerate() {
                            let VmValue::BorrowedLocal(handle) = capture else {
                                return Err(VmError::Message(
                                    "missing exclusive capture handle".into(),
                                ));
                            };
                            self.validate_whole_place(target, index, *handle)?;
                        }
                    }
                    self.push(VmValue::Closure(VmClosure {
                        function_id: target_id,
                        signature_id,
                        captures,
                    }))?;
                }
                BytecodeInstr::MakeClosure(target_id, capture_count) => {
                    let target = self
                        .module
                        .functions
                        .get(target_id.0 as usize)
                        .ok_or_else(|| VmError::UnknownFunction(target_id.to_string()))?;
                    let capture_len = usize::from(capture_count);
                    if capture_len > target.params.len() {
                        return Err(VmError::WrongArity {
                            expected: target.params.len() as u16,
                            found: capture_count,
                        });
                    }
                    // The verifier requires the public signature to be in the
                    // module table. Resolve it when constructing the value,
                    // so indirect dispatch only compares compact SignatureIds.
                    let public_signature = BytecodeSignature {
                        params: target.params[capture_len..].to_vec(),
                        ret: target.ret,
                    };
                    let signature_id = self
                        .module
                        .signatures
                        .iter()
                        .position(|signature| signature == &public_signature)
                        .map(|index| SignatureId(index as u32))
                        .ok_or_else(|| {
                            VmError::Message("closure public signature missing from module".into())
                        })?;

                    let mut captures = Vec::with_capacity(capture_len);
                    for _ in 0..capture_len {
                        captures.push(self.pop()?);
                    }
                    captures.reverse();
                    self.push(VmValue::Closure(VmClosure {
                        function_id: target_id,
                        signature_id,
                        captures,
                    }))?;
                }
                BytecodeInstr::CallClosure(signature_id, argc) => {
                    // Stack contract: [..., callable, arg0, ..., argN].
                    let mut args = Vec::with_capacity(usize::from(argc));
                    for _ in 0..argc {
                        args.push(self.pop()?);
                    }
                    args.reverse();
                    if args.iter().any(contains_read_loan) {
                        return Err(VmError::Message(
                            "frame read loan requires a direct call contract".into(),
                        ));
                    }
                    let closure = match self.pop()? {
                        VmValue::Closure(closure) => closure,
                        other => {
                            return Err(VmError::TypeMismatch {
                                expected: "Closure".into(),
                                found: other.type_name().into(),
                            })
                        }
                    };
                    if closure.signature_id != signature_id {
                        return Err(VmError::TypeMismatch {
                            expected: format!("Callable(#{})", signature_id.0),
                            found: format!("Callable(#{})", closure.signature_id.0),
                        });
                    }
                    let (param_count, local_count, max_stack, is_extern) = {
                        let target = self
                            .module
                            .functions
                            .get(closure.function_id.0 as usize)
                            .ok_or_else(|| {
                                VmError::UnknownFunction(closure.function_id.to_string())
                            })?;
                        (
                            target.params.len(),
                            target.locals.len(),
                            target.max_stack as usize,
                            target.is_extern,
                        )
                    };
                    if is_extern {
                        return Err(VmError::Native(
                            "indirect calls to native externs are not supported yet".into(),
                        ));
                    }
                    let supplied = closure.captures.len() + args.len();
                    if supplied != param_count {
                        return Err(VmError::WrongArity {
                            expected: param_count as u16,
                            found: supplied as u16,
                        });
                    }
                    if local_count < supplied {
                        return Err(VmError::LocalOutOfBounds(local_count as u32));
                    }
                    let target = &self.module.functions[closure.function_id.0 as usize];
                    let count = closure.captures.len();
                    let signature = self
                        .module
                        .signatures
                        .get(signature_id.0 as usize)
                        .ok_or_else(|| VmError::Message("invalid closure signature".into()))?;
                    if target.params[count..] != signature.params[..]
                        || target.ret != signature.ret
                        || target.inout_params[count..].iter().any(|access| *access)
                        || closure
                            .captures
                            .iter()
                            .enumerate()
                            .any(|(index, capture)| match capture {
                                VmValue::BorrowedLocal(handle) => {
                                    let key = (handle.owner_frame, handle.local_id.0);
                                    handle.range.is_some()
                                        || handle.mutable != target.inout_params[index]
                                        || !self.borrowed_sources.contains(&key)
                                        || (handle.mutable
                                            && !self.exclusive_sources.contains(&key))
                                        || !self
                                            .call_stack
                                            .iter()
                                            .any(|frame| frame.token == handle.owner_frame)
                                }
                                _ => target.inout_params[index],
                            })
                    {
                        return Err(VmError::Message(
                            "closure access/signature contract mismatch".into(),
                        ));
                    }
                    for (index, capture) in closure.captures.iter().enumerate() {
                        if let VmValue::BorrowedLocal(handle) = capture {
                            if handle.mutable {
                                self.validate_whole_place(target, index, *handle)?;
                            }
                        }
                    }
                    let mut locals = vec![None; local_count];
                    // Captured parameters are hidden, ordered before the
                    // explicitly supplied arguments.
                    for (index, value) in closure.captures.into_iter().chain(args).enumerate() {
                        locals[index] = Some(value);
                    }
                    self.push_interpreted_frame(closure.function_id, locals, max_stack)?;
                }
                BytecodeInstr::Call(target_id, argc) => {
                    let target_func = self
                        .module
                        .functions
                        .get(target_id.0 as usize)
                        .ok_or_else(|| VmError::UnknownFunction(target_id.to_string()))?;

                    if target_func.is_extern {
                        let mut args = Vec::with_capacity(argc as usize);
                        for _ in 0..argc {
                            args.push(self.pop()?);
                        }
                        args.reverse();
                        for arg in &args {
                            validate_external_value(
                                arg,
                                "frame borrow descriptors cannot cross native ABI",
                            )?;
                        }
                        for (ty, arg) in target_func.params.iter().zip(&args) {
                            if *ty == BytecodeType::ReadSlice {
                                self.validate_read_slice(arg)?;
                            }
                        }

                        let resolver = self.native_resolver.ok_or_else(|| {
                            VmError::Native("native resolver not registered".into())
                        })?;

                        let name = target_func.name.as_str();
                        let last_dot = name.rfind('.');
                        let (mod_name, func_name) = if let Some(i) = last_dot {
                            (&name[..i], &name[i + 1..])
                        } else {
                            ("", name)
                        };

                        let func_ptr = resolver(mod_name, func_name).ok_or_else(|| {
                            VmError::Native(format!(
                                "unresolved native function: {}",
                                target_func.name
                            ))
                        })?;
                        let res = func_ptr(&args).map_err(VmError::Native)?;
                        validate_external_value(
                            &res,
                            "native ABI cannot manufacture frame borrow descriptors",
                        )?;

                        if target_func.ret != BytecodeType::Unit {
                            self.push(res)?;
                        }
                        continue;
                    }

                    let mut locals = vec![None; target_func.locals.len()];
                    let mut acquired_loans = Vec::new();
                    let mut exclusive_arguments = HashSet::new();
                    let caller_token = self.call_stack.last().ok_or(VmError::MissingReturn)?.token;
                    // Ordinary arguments are materialized by value, while
                    // exclusive parameters preserve the non-owning handle.
                    for i in (0..argc).rev() {
                        let value = if target_func
                            .inout_params
                            .get(i as usize)
                            .copied()
                            .unwrap_or(false)
                        {
                            let mut raw = self.pop_raw()?;
                            match &mut raw {
                                VmValue::BorrowedLocal(handle) if handle.mutable => {
                                    let key = (handle.owner_frame, handle.local_id.0);
                                    if handle.range.is_some()
                                        != (target_func.params[i as usize]
                                            == BytecodeType::ExclusiveSlice)
                                        || !exclusive_arguments.insert(key)
                                    {
                                        return Err(VmError::Message(
                                            "exclusive argument kind or owner alias mismatch"
                                                .into(),
                                        ));
                                    }
                                    if !self.exclusive_sources.contains(&key)
                                        || !self
                                            .call_stack
                                            .iter()
                                            .any(|frame| frame.token == handle.owner_frame)
                                    {
                                        return Err(VmError::Message(
                                            "invalid or expired exclusive inout handle".into(),
                                        ));
                                    }
                                    self.ensure_no_live_read_loan(key)?;
                                    if let Some((start, end)) = handle.range {
                                        let expected =
                                            &target_func.exclusive_slice_elements[&(i as u32)];
                                        if handle.element.is_some() {
                                            if self.exclusive_element_shape(handle.element)
                                                != Some(expected)
                                            {
                                                return Err(VmError::Message(
                                                    "exclusive slice reborrow changes element contract".into(),
                                                ));
                                            }
                                        } else {
                                            if handle.owner_frame != caller_token
                                                && expected.exclusive_element_type()
                                                    == Some(BytecodeType::Any)
                                            {
                                                return Err(VmError::Message(
                                                    "aggregate slice reborrow from whole-place inout is not certified".into(),
                                                ));
                                            }
                                            // The original owner is erased Any at the artifact boundary.
                                            // Certify only the actual borrowed interval, without copying.
                                            let buffer = self.slice_owner(*handle)?;
                                            if start > end
                                                || end > buffer.len()
                                                || !buffer[start..end].iter().all(|v| {
                                                    matches_owned_shape(
                                                        v,
                                                        expected,
                                                        &self.module.owned_struct_layouts,
                                                        &self.module.owned_enum_layouts,
                                                        0,
                                                    )
                                                })
                                            {
                                                return Err(VmError::Message(
                                                    "exclusive slice source violates element contract".into(),
                                                ));
                                            }
                                            handle.element = Some((target_id, i as u32));
                                        }
                                    }
                                    if handle.range.is_none() {
                                        self.validate_whole_place(
                                            target_func,
                                            i as usize,
                                            *handle,
                                        )?;
                                    }
                                    if handle.owner_frame == caller_token {
                                        acquired_loans.push(key);
                                    }
                                }
                                _ => {
                                    return Err(VmError::Message(
                                        "inout parameter requires an exclusive borrow handle"
                                            .into(),
                                    ))
                                }
                            }
                            raw
                        } else {
                            self.pop()?
                        };
                        if matches!(&value, VmValue::ReadLoan(_) | VmValue::StaticView { .. })
                            && target_func.params[i as usize] != BytecodeType::ReadSlice
                        {
                            return Err(VmError::Message(
                                "frame read loan requires a typed read-slice parameter".into(),
                            ));
                        }
                        if target_func.params.contains(&BytecodeType::ExclusiveSlice)
                            && target_func.params[i as usize] == BytecodeType::Any
                            && !is_owned_read_element(
                                &value,
                                &self.module.owned_struct_layouts,
                                &self.module.owned_enum_layouts,
                            )
                        {
                            return Err(VmError::Message(
                                "exclusive slice call requires owned aggregate arguments".into(),
                            ));
                        }
                        locals[i as usize] = Some(value);
                    }

                    let callee_max_stack = target_func.max_stack as usize;
                    self.push_interpreted_frame(target_id, locals, callee_max_stack)?;
                    self.call_stack
                        .last_mut()
                        .ok_or(VmError::MissingReturn)?
                        .inout_loans = acquired_loans;
                }

                BytecodeInstr::Return => {
                    let ret_val = if ret_type != BytecodeType::Unit {
                        Some(self.pop()?)
                    } else {
                        None
                    };

                    if ret_type == BytecodeType::Any
                        && self.module.functions[frame_func_id.0 as usize]
                            .params
                            .contains(&BytecodeType::ExclusiveSlice)
                        && !ret_val.as_ref().is_some_and(|value| {
                            is_owned_read_element(
                                value,
                                &self.module.owned_struct_layouts,
                                &self.module.owned_enum_layouts,
                            )
                        })
                    {
                        return Err(VmError::Message(
                            "exclusive slice call requires an owned aggregate return".into(),
                        ));
                    }
                    if ret_type == BytecodeType::ReadSlice {
                        self.validate_read_slice(ret_val.as_ref().ok_or(VmError::MissingReturn)?)?;
                    }
                    if let Some(VmValue::StaticView { .. }) = &ret_val {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        let func = &self.module.functions[frame.function_id.0 as usize];
                        if ret_type != BytecodeType::ReadSlice
                            || func.return_provenance == BytecodeReturnProvenance::Owned
                            || self.call_stack.len() == 1
                        {
                            return Err(VmError::Message("static view cannot cross the public VM boundary or an owned return".into()));
                        }
                    }
                    if let Some(VmValue::ReadLoan(handle)) = &ret_val {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        let func = &self.module.functions[frame.function_id.0 as usize];
                        if ret_type != BytecodeType::ReadSlice
                            || handle.owner_frame == frame.token
                            || self.call_stack.len() == 1
                        {
                            return Err(VmError::Message(
                                "frame read loan cannot escape its owner or typed return contract"
                                    .into(),
                            ));
                        }
                        // Verify the concrete returned interval is a subrange of
                        // the declared incoming descriptor, not just a matching type.
                        let source = func
                            .return_provenance
                            .borrowed_parameter()
                            .and_then(|i| frame.locals.get(i as usize))
                            .and_then(Option::as_ref);
                        let source = match source {
                            Some(VmValue::BorrowedLocal(source))
                            | Some(VmValue::ReadLoan(source)) => source,
                            _ => {
                                return Err(VmError::Message(
                                    "read loan return has no live source parameter".into(),
                                ))
                            }
                        };
                        let (start, end) = handle
                            .range
                            .ok_or_else(|| VmError::Message("missing read loan bounds".into()))?;
                        let (source_start, source_end) = source
                            .range
                            .ok_or_else(|| VmError::Message("missing source bounds".into()))?;
                        if source.owner_frame != handle.owner_frame
                            || source.local_id != handle.local_id
                            || source.element != handle.element
                            || source.byte_view != handle.byte_view
                            || source.field != handle.field
                            || source.indexed != handle.indexed
                            || start < source_start
                            || end > source_end
                        {
                            return Err(VmError::Message(
                                "read loan return violates its source interval".into(),
                            ));
                        }
                    }

                    if let Some(popped) = self.call_stack.pop() {
                        for key in &popped.inout_loans {
                            self.exclusive_sources.remove(key);
                            self.borrowed_sources.remove(key);
                        }
                        self.borrowed_sources
                            .retain(|(frame_id, _)| *frame_id != popped.token);
                        self.exclusive_sources
                            .retain(|(frame_id, _)| *frame_id != popped.token);
                    }

                    if let Some(prev_frame) = self.call_stack.last_mut() {
                        if let Some(val) = ret_val {
                            prev_frame.stack.push(val);
                        }
                    } else {
                        return Ok(ret_val.unwrap_or(VmValue::Unit));
                    }
                }

                BytecodeInstr::MakeEnum(enum_id, variant_id, count) => {
                    let mut payloads = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        payloads.push(self.pop()?);
                    }
                    payloads.reverse(); // Args are pushed left-to-right

                    let enum_name = match self.module.constants.get(enum_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s.clone(),
                        _ => return Err(VmError::Message("Invalid enum name constant".into())),
                    };
                    let variant_name = match self.module.constants.get(variant_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s.clone(),
                        _ => return Err(VmError::Message("Invalid variant name constant".into())),
                    };
                    if self.module.owned_enum_layouts.contains_key(&enum_name)
                        && !matches_owned_enum(
                            &enum_name,
                            &variant_name,
                            &payloads,
                            &self.module.owned_struct_layouts,
                            &self.module.owned_enum_layouts,
                            0,
                        )
                    {
                        return Err(VmError::Message("invalid certified enum payload".into()));
                    }
                    self.push(VmValue::Enum(enum_name, variant_name, payloads))?;
                }
                BytecodeInstr::Tag => {
                    let val = self.pop()?;
                    if let VmValue::Enum(_, variant, _) = val {
                        self.push(VmValue::String(variant))?;
                    } else {
                        return Err(VmError::ExpectedEnum);
                    }
                }
                BytecodeInstr::Unwrap(variant_id, index) => {
                    let expected_variant = match self.module.constants.get(variant_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s.clone(),
                        _ => return Err(VmError::Message("Invalid variant name constant".into())),
                    };
                    let val = self.pop()?;
                    if let VmValue::Enum(name, variant, payloads) = val {
                        if self.module.owned_enum_layouts.contains_key(&name)
                            && !matches_owned_enum(
                                &name,
                                &variant,
                                &payloads,
                                &self.module.owned_struct_layouts,
                                &self.module.owned_enum_layouts,
                                0,
                            )
                        {
                            return Err(VmError::Message("invalid certified enum payload".into()));
                        }
                        if variant != expected_variant {
                            return Err(VmError::WrongVariant {
                                expected: expected_variant,
                                found: variant,
                            });
                        }
                        if index as usize >= payloads.len() {
                            return Err(VmError::PayloadOutOfBounds(index));
                        }
                        self.push(payloads[index as usize].clone())?;
                    } else {
                        return Err(VmError::ExpectedEnum);
                    }
                }
                BytecodeInstr::MakeArray(count) => {
                    let mut elements = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        elements.push(self.pop()?);
                    }
                    elements.reverse();
                    self.push(VmValue::Array(Rc::new(elements)))?;
                }
                BytecodeInstr::MakeTuple(count) => {
                    let mut elements = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        elements.push(self.pop()?);
                    }
                    elements.reverse();
                    self.push(VmValue::Tuple(elements))?;
                }
                BytecodeInstr::StringScalarAt => {
                    let offset = match self.pop()? {
                        VmValue::Int64(index) => {
                            usize::try_from(index).map_err(|_| VmError::ExpectedIntIndex)?
                        }
                        _ => return Err(VmError::ExpectedIntIndex),
                    };
                    let VmValue::String(text) = self.pop()? else {
                        return Err(VmError::Message("StringScalarAt requires String".into()));
                    };
                    let scalar = text
                        .get(offset..)
                        .and_then(|tail| tail.chars().next())
                        .ok_or(VmError::IndexOutOfBounds(offset))?;
                    self.push(VmValue::String(scalar.to_string()))?;
                }
                BytecodeInstr::GetIndex => {
                    let index_val = self.pop()?;
                    let object = self.pop()?;
                    let index = match index_val {
                        VmValue::Int64(i) if i >= 0 => i as usize,
                        _ => return Err(VmError::ExpectedIntIndex),
                    };

                    match object {
                        VmValue::Array(arr) => {
                            if index >= arr.len() {
                                return Err(VmError::IndexOutOfBounds(index));
                            }
                            self.push(arr[index].clone())?;
                        }
                        VmValue::StaticView {
                            constant,
                            start,
                            end,
                        } => {
                            let value = self.static_element(constant, start, end, index)?;
                            self.push(value)?;
                        }
                        VmValue::ReadLoan(handle) => {
                            if let Some((bytes, start, end)) = self.read_byte_loan_bounds(handle)? {
                                if index >= end - start {
                                    return Err(VmError::IndexOutOfBounds(index));
                                }
                                let byte = bytes[start + index];
                                self.push(VmValue::UInt8(byte))?;
                                continue;
                            }
                            let (buffer, start, end) = self.read_loan_bounds(handle)?;
                            if index >= end - start {
                                return Err(VmError::IndexOutOfBounds(index));
                            }
                            let value = &buffer[start + index];
                            // A downgraded typed exclusive loan retains its
                            // exact owned shape even after the callee returns.
                            // Ordinary read loans use the original owned-shape check.
                            let valid = if handle.element.is_some() {
                                self.matches_exclusive_element(value, handle.element)
                            } else {
                                is_slice_scalar(value)
                                    || (!self
                                        .exclusive_sources
                                        .contains(&(handle.owner_frame, handle.local_id.0))
                                        && is_owned_read_element(
                                            value,
                                            &self.module.owned_struct_layouts,
                                            &self.module.owned_enum_layouts,
                                        ))
                            };
                            if !valid {
                                return Err(VmError::Message(
                                    "frame read loan element is not an explicitly owned value"
                                        .into(),
                                ));
                            }
                            let value = value.clone();
                            self.push(value)?;
                        }
                        VmValue::Tuple(elements) => {
                            if index >= elements.len() {
                                return Err(VmError::IndexOutOfBounds(index));
                            }
                            self.push(elements[index].clone())?;
                        }
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    }
                }
                BytecodeInstr::Slice => {
                    let end_val = self.pop()?;
                    let start_val = self.pop()?;
                    let object = self.pop()?;

                    let start = match start_val {
                        VmValue::Int64(i) if i >= 0 => i as usize,
                        _ => return Err(VmError::ExpectedIntIndex),
                    };
                    let end = match end_val {
                        VmValue::Int64(i) if i >= 0 => i as usize,
                        _ => return Err(VmError::ExpectedIntIndex),
                    };

                    match object {
                        VmValue::StaticView {
                            constant,
                            start: p_start,
                            end: p_end,
                        } => {
                            let len = self.static_length(constant, p_start, p_end)?;
                            if start > end || end > len {
                                return Err(VmError::InvalidSliceRange { start, end, len });
                            }
                            self.push(VmValue::StaticView {
                                constant,
                                start: p_start + start,
                                end: p_start + end,
                            })?;
                        }
                        VmValue::ReadLoan(mut handle) => {
                            let (p_start, p_end) = self.read_view_interval(handle)?;
                            let len = p_end - p_start;
                            if start > end || end > len {
                                return Err(VmError::InvalidSliceRange { start, end, len });
                            }
                            handle.range = Some((p_start + start, p_start + end));
                            self.push(VmValue::ReadLoan(handle))?;
                        }
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    }
                }
                BytecodeInstr::Len => {
                    let object = self.pop()?;
                    match object {
                        VmValue::Array(arr) => {
                            self.push(VmValue::Int64(arr.len() as i64))?;
                        }
                        VmValue::StaticView {
                            constant,
                            start,
                            end,
                        } => {
                            let len = i64::try_from(self.static_length(constant, start, end)?)
                                .map_err(|_| {
                                    VmError::Message("static view length overflow".into())
                                })?;
                            self.push(VmValue::Int64(len))?;
                        }
                        VmValue::ReadLoan(handle) => {
                            let (start, end) = self.read_view_interval(handle)?;
                            let len = i64::try_from(end - start).map_err(|_| {
                                VmError::Message("read loan length overflow".into())
                            })?;
                            self.push(VmValue::Int64(len))?;
                        }
                        VmValue::String(s) => {
                            // Number of Unicode scalar values (chars)
                            self.push(VmValue::Int64(s.chars().count() as i64))?;
                        }
                        _ => return Err(VmError::ExpectedArrayOrSlice),
                    }
                }
                BytecodeInstr::Size => {
                    let object = self.pop()?;
                    if let VmValue::String(s) = object {
                        self.push(VmValue::Int64(s.len() as i64))?; // UTF-8 byte count
                    } else {
                        return Err(VmError::Message("Expected String for .size()".into()));
                    }
                }
                BytecodeInstr::Bytes => {
                    return Err(VmError::Message(
                        "legacy owning Bytes is not executable".into(),
                    ));
                }
                BytecodeInstr::ArrayPush => {
                    let value = self.pop()?;
                    let array_val = self.pop()?;
                    match array_val {
                        VmValue::Array(arr) => {
                            let mut new_arr = (*arr).clone();
                            new_arr.push(value);
                            self.push(VmValue::Array(Rc::new(new_arr)))?;
                        }
                        _ => return Err(VmError::ExpectedArray),
                    }
                }
                BytecodeInstr::MakeStruct(name_id, fields_id, count) => {
                    let mut fields = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        fields.push(self.pop()?);
                    }
                    fields.reverse();

                    let name = match self.module.constants.get(name_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s,
                        _ => return Err(VmError::InvalidConstant(name_id.0)),
                    };

                    let field_names = match self.module.constants.get(fields_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::FieldList(fs)) => fs,
                        _ => return Err(VmError::InvalidConstant(fields_id.0)),
                    };

                    if field_names.len() != count as usize {
                        return Err(VmError::Message("MakeStruct field count mismatch".into()));
                    }

                    let mut named_fields = Vec::with_capacity(count as usize);
                    for (i, name) in field_names.iter().enumerate() {
                        named_fields.push((name.clone(), fields[i].clone()));
                    }

                    self.push(VmValue::Struct {
                        name: name.to_string(),
                        fields: named_fields,
                    })?;
                }
                BytecodeInstr::GetField(name_id) => {
                    let field_name = match self.module.constants.get(name_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s,
                        _ => return Err(VmError::InvalidConstant(name_id.0)),
                    };
                    let object = self.pop()?;

                    if let VmValue::Struct { name: _, fields } = object {
                        if let Some((_, val)) = fields.iter().find(|(k, _)| k == field_name) {
                            self.push(val.clone())?;
                        } else {
                            return Err(VmError::Message(format!("Unknown field: {}", field_name)));
                        }
                    } else {
                        return Err(VmError::Message("Expected Struct for field access".into()));
                    }
                }
                BytecodeInstr::SetField(name_id) => {
                    let field_name = match self.module.constants.get(name_id.0 as usize) {
                        Some(tempra_bytecode::constant::BytecodeConstant::String(s)) => s,
                        _ => return Err(VmError::InvalidConstant(name_id.0)),
                    };
                    let new_val = self.pop()?;
                    let object = self.pop()?;

                    if let VmValue::Struct { name, mut fields } = object {
                        let mut found = false;
                        for (k, v) in fields.iter_mut() {
                            if k == field_name {
                                *v = new_val.clone();
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            return Err(VmError::Message(format!("Unknown field: {}", field_name)));
                        }
                        self.push(VmValue::Struct { name, fields })?;
                    } else {
                        return Err(VmError::Message("Expected Struct for field set".into()));
                    }
                }
                BytecodeInstr::Unreachable => return Err(VmError::UnreachableExecuted),

                BytecodeInstr::AddI64LL(a, b) => {
                    let (left, right) = {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        let left = frame
                            .locals
                            .get(a.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(a.0))?
                            .as_ref()
                            .ok_or(VmError::LocalNotInitialized(a.0))?
                            .clone();
                        let right = frame
                            .locals
                            .get(b.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(b.0))?
                            .as_ref()
                            .ok_or(VmError::LocalNotInitialized(b.0))?
                            .clone();
                        (left, right)
                    };
                    let left = self.resolve_borrowed_value(left)?;
                    let right = self.resolve_borrowed_value(right)?;
                    match (left, right) {
                        (VmValue::Int64(x), VmValue::Int64(y)) => {
                            self.push(VmValue::Int64(tempra_runtime::add_i64(x, y)?))?;
                        }
                        _ => return Err(VmError::Message("Type mismatch in AddI64LL".into())),
                    }
                }
                BytecodeInstr::AddI64LC(a, id) => {
                    let raw = {
                        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
                        frame
                            .locals
                            .get(a.0 as usize)
                            .ok_or(VmError::LocalOutOfBounds(a.0))?
                            .as_ref()
                            .ok_or(VmError::LocalNotInitialized(a.0))?
                            .clone()
                    };
                    let value = self.resolve_borrowed_value(raw)?;
                    let constant = match self.module.constants.get(id.0 as usize) {
                        Some(BytecodeConstant::Int64(x)) => *x,
                        _ => return Err(VmError::InvalidConstant(id.0)),
                    };
                    match value {
                        VmValue::Int64(x) => {
                            self.push(VmValue::Int64(tempra_runtime::add_i64(x, constant)?))?;
                        }
                        _ => return Err(VmError::Message("Type mismatch in AddI64LC".into())),
                    }
                }
            }
        }
    }

    /// Enters a verified bytecode function using the same frame lifecycle for
    /// direct and indirect calls. The caller has already populated parameter
    /// locals and handled native extern dispatch where applicable.
    #[inline]
    fn push_interpreted_frame(
        &mut self,
        function_id: FunctionId,
        locals: Vec<Option<VmValue>>,
        max_stack: usize,
    ) -> Result<(), VmError> {
        let target = &self.module.functions[function_id.0 as usize];
        for (index, ty) in target.params.iter().enumerate() {
            if *ty == BytecodeType::ReadSlice {
                let arg = locals
                    .get(index)
                    .and_then(Option::as_ref)
                    .ok_or(VmError::LocalNotInitialized(index as u32))?;
                // A hidden ref capture may hold an existing scalar borrow
                // of a read-slice descriptor; validate the materialized view.
                if matches!(arg, VmValue::BorrowedLocal(_)) {
                    let value = self.resolve_borrowed_value(arg.clone())?;
                    self.validate_read_slice(&value)?;
                } else {
                    self.validate_read_slice(arg)?;
                }
            }
        }
        let token = self.allocate_frame_token()?;
        if let Some(ref mut profiling) = self.profiling {
            profiling.stats[function_id.0 as usize].call_count += 1;
        }
        self.call_stack.push(Frame {
            token,
            function_id,
            ip: 0,
            locals,
            stack: Vec::with_capacity(max_stack),
            inout_loans: Vec::new(),
            projections: ProjectionArena::default(),
        });
        Ok(())
    }

    #[inline(always)]
    fn push(&mut self, val: VmValue) -> Result<(), VmError> {
        // This gate supports direct descriptors, not aggregate/closure ABI.
        // Reject rather than erase provenance inside an Any value.
        if self.has_read_loans
            && !matches!(&val, VmValue::ReadLoan(_) | VmValue::StaticView { .. })
            && contains_read_loan(&val)
        {
            return Err(VmError::Message(
                "frame read loan aggregate or capture is not supported".into(),
            ));
        }
        self.call_stack.last_mut().unwrap().stack.push(val);
        Ok(())
    }

    /// Resolve the immutable module-relative range without copying storage.
    fn static_length(&self, constant: ConstId, start: usize, end: usize) -> Result<usize, VmError> {
        let len = match self.module.constants.get(constant.0 as usize) {
            Some(BytecodeConstant::StaticBytes(bytes)) => bytes.len(),
            Some(BytecodeConstant::StaticArray(array)) => array.len(),
            _ => return Err(VmError::InvalidConstant(constant.0)),
        };
        if start > end || end > len {
            return Err(VmError::InvalidSliceRange { start, end, len });
        }
        Ok(end - start)
    }

    fn static_element(
        &self,
        constant: ConstId,
        start: usize,
        end: usize,
        index: usize,
    ) -> Result<VmValue, VmError> {
        use tempra_bytecode::constant::BytecodeStaticArray as A;
        if index >= self.static_length(constant, start, end)? {
            return Err(VmError::IndexOutOfBounds(index));
        }
        let index = start + index;
        let value = match self.module.constants.get(constant.0 as usize) {
            Some(BytecodeConstant::StaticBytes(bytes)) => {
                bytes.as_bytes().get(index).copied().map(VmValue::UInt8)
            }
            Some(BytecodeConstant::StaticArray(array)) => match array {
                A::Bool(v) => v.get(index).copied().map(VmValue::Bool),
                A::Int64(v) => v.get(index).copied().map(VmValue::Int64),
                A::UInt64(v) => v.get(index).copied().map(VmValue::UInt64),
                A::UInt8(v) => v.get(index).copied().map(VmValue::UInt8),
                A::Float64(v) => v.get(index).copied().map(VmValue::Float64),
            },
            _ => return Err(VmError::InvalidConstant(constant.0)),
        };
        value.ok_or(VmError::IndexOutOfBounds(index))
    }

    fn validate_read_slice(&self, value: &VmValue) -> Result<(), VmError> {
        match value {
            VmValue::ReadLoan(handle) => self.read_view_interval(*handle).map(|_| ()),
            VmValue::StaticView {
                constant,
                start,
                end,
            } => self.static_length(*constant, *start, *end).map(|_| ()),
            other => Err(VmError::TypeMismatch {
                expected: "ReadSlice".into(),
                found: other.type_name().into(),
            }),
        }
    }

    fn projected_value<'root>(
        &self,
        root: &'root VmValue,
        field: tempra_bytecode::constant::ConstId,
    ) -> Result<&'root VmValue, VmError> {
        let path = self
            .module
            .constants
            .get(field.0 as usize)
            .and_then(tempra_bytecode::owned_layout::projected_field_path)
            .ok_or(VmError::InvalidConstant(field.0))?;
        self.projected_value_path(root, path)
    }

    fn projected_value_path<'root>(
        &self,
        root: &'root VmValue,
        path: &[String],
    ) -> Result<&'root VmValue, VmError> {
        let VmValue::Struct { name, .. } = root else {
            return Err(VmError::ExpectedArrayOrSlice);
        };
        let mut expected = name.as_str();
        let mut current = root;
        for (index, field) in path.iter().enumerate() {
            let VmValue::Struct { name, fields } = current else {
                return Err(VmError::ExpectedArrayOrSlice);
            };
            if name.as_str() != expected {
                return Err(VmError::Message(
                    "projected read field violates nominal contract".into(),
                ));
            }
            let shape = self
                .module
                .owned_struct_layouts
                .get(expected)
                .and_then(|layout| layout.get(field))
                .ok_or_else(|| {
                    VmError::Message("projected read field violates nominal contract".into())
                })?;
            current = fields
                .iter()
                .find(|(name, _)| name == field)
                .map(|(_, value)| value)
                .ok_or(VmError::ExpectedArrayOrSlice)?;
            if index + 1 == path.len() {
                if matches!(
                    (shape, current),
                    (OwnedReadShape::Array(_), VmValue::Array(_))
                        | (OwnedReadShape::String, VmValue::String(_))
                ) {
                    return Ok(current);
                }
                return Err(VmError::ExpectedArrayOrSlice);
            }
            let OwnedReadShape::Struct(next) = shape else {
                return Err(VmError::Message(
                    "projected read field violates nominal contract".into(),
                ));
            };
            expected = next.as_str();
        }
        Err(VmError::ExpectedArrayOrSlice)
    }

    fn indexed_projected_value<'root>(
        &self,
        selected: &'root VmValue,
        suffix: tempra_bytecode::constant::ConstId,
        bytes: bool,
    ) -> Result<&'root VmValue, VmError> {
        let path = self
            .module
            .constants
            .get(suffix.0 as usize)
            .and_then(|c| {
                tempra_bytecode::owned_layout::indexed_read_projection_suffix(
                    c,
                    &self.module.owned_struct_layouts,
                    bytes,
                )
            })
            .ok_or(VmError::InvalidConstant(suffix.0))?;
        if let Some((owner, fields)) = path.split_first() {
            if !matches!(selected, VmValue::Struct { name, .. } if name == owner) {
                return Err(VmError::Message(
                    "indexed projection nominal identity mismatch".into(),
                ));
            }
            self.projected_value_path(selected, fields)
        } else if matches!(
            (bytes, selected),
            (true, VmValue::String(_)) | (false, VmValue::Array(_))
        ) {
            Ok(selected)
        } else {
            Err(VmError::ExpectedArrayOrSlice)
        }
    }

    fn append_projection(
        frame: &mut Frame,
        parent: Option<u32>,
        index: usize,
        suffix: ConstId,
    ) -> Result<u32, VmError> {
        let depth = match parent {
            Some(id) => frame.projections.step(id)?.depth + 1,
            None => 1,
        };
        if depth > MAX_OWNED_LAYOUT_DEPTH {
            return Err(VmError::Message("projection depth limit exceeded".into()));
        }
        let step = ProjectionStep {
            parent,
            index,
            suffix,
            depth,
            marked: false,
        };
        if !frame.projections.steps.iter().any(Option::is_none) {
            // The popped parent is an additional root. Every other descriptor
            // for this owner is in this frame: projection is local-only and
            // descendants have returned before this instruction can execute.
            for entry in frame.projections.steps.iter_mut().flatten() {
                entry.marked = false;
            }
            frame.projections.mark(parent)?;
            for value in frame.stack.iter().chain(frame.locals.iter().flatten()) {
                if let VmValue::ReadLoan(handle) | VmValue::BorrowedLocal(handle) = value {
                    if handle.owner_frame == frame.token {
                        frame.projections.mark(handle.indexed)?;
                    }
                }
            }
            for entry in &mut frame.projections.steps {
                if entry.is_some_and(|entry| !entry.marked) {
                    *entry = None;
                }
            }
        }
        if let Some((id, entry)) = frame
            .projections
            .steps
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| entry.is_none())
        {
            let id = u32::try_from(id)
                .map_err(|_| VmError::Message("projection arena exhausted".into()))?;
            *entry = Some(step);
            return Ok(id);
        }
        let id = u32::try_from(frame.projections.steps.len())
            .map_err(|_| VmError::Message("projection arena exhausted".into()))?;
        frame
            .projections
            .steps
            .try_reserve(1)
            .map_err(|_| VmError::Message("projection arena allocation failed".into()))?;
        frame.projections.steps.push(Some(step));
        Ok(id)
    }

    /// Resolve the array selected by a descriptor, without owning any part of it.
    fn projection_value<'root>(
        &self,
        owner: &'root Frame,
        handle: VmBorrow,
    ) -> Result<&'root VmValue, VmError> {
        let root = owner
            .locals
            .get(handle.local_id.0 as usize)
            .and_then(Option::as_ref)
            .ok_or(VmError::LocalNotInitialized(handle.local_id.0))?;
        let mut current = if let Some(field) = handle.field {
            self.projected_value(root, field)?
        } else {
            root
        };
        if handle.indexed.is_none() {
            return Ok(current);
        }
        let (path, depth) = owner.projections.path(handle.indexed)?;
        for (position, step) in path[..depth].iter().flatten().enumerate() {
            let VmValue::Array(buffer) = current else {
                return Err(VmError::ExpectedArrayOrSlice);
            };
            let selected = buffer
                .get(step.index)
                .ok_or(VmError::IndexOutOfBounds(step.index))?;
            // Every intermediate projection selects an array. The immutable
            // String terminal is explicit in the descriptor, never inferred
            // from a failed array traversal.
            current = self.indexed_projected_value(
                selected,
                step.suffix,
                handle.byte_view && position + 1 == depth,
            )?;
        }
        Ok(current)
    }

    fn projection_buffer<'root>(
        &self,
        owner: &'root Frame,
        handle: VmBorrow,
    ) -> Result<&'root [VmValue], VmError> {
        if handle.byte_view {
            return Err(VmError::ExpectedArrayOrSlice);
        }
        match self.projection_value(owner, handle)? {
            VmValue::Array(buffer) => Ok(buffer.as_slice()),
            _ => Err(VmError::ExpectedArrayOrSlice),
        }
    }

    /// The immutable traversal and exact element contract have already been
    /// checked by the write instruction. Re-enter only the verified path and
    /// COW each traversed array to preserve independent value copies.
    fn projection_buffer_mut<'root>(
        module: &BytecodeModule,
        owner: &'root mut Frame,
        handle: VmBorrow,
    ) -> Result<&'root mut Rc<Vec<VmValue>>, VmError> {
        if handle.byte_view {
            return Err(VmError::Message(
                "immutable byte view cannot authorize writes".into(),
            ));
        }
        fn fields<'v>(
            mut value: &'v mut VmValue,
            path: &[String],
        ) -> Result<&'v mut VmValue, VmError> {
            for field in path {
                let VmValue::Struct { fields, .. } = value else {
                    return Err(VmError::ExpectedArrayOrSlice);
                };
                value = fields
                    .iter_mut()
                    .find(|(name, _)| name == field)
                    .map(|(_, value)| value)
                    .ok_or(VmError::ExpectedArrayOrSlice)?;
            }
            Ok(value)
        }
        let (path, depth) = owner.projections.path(handle.indexed)?;
        let mut current = owner
            .locals
            .get_mut(handle.local_id.0 as usize)
            .and_then(Option::as_mut)
            .ok_or(VmError::LocalNotInitialized(handle.local_id.0))?;
        if let Some(field) = handle.field {
            let prefix = module
                .constants
                .get(field.0 as usize)
                .and_then(tempra_bytecode::owned_layout::projected_field_path)
                .ok_or(VmError::InvalidConstant(field.0))?;
            current = fields(current, prefix)?;
        }
        for step in path[..depth].iter().flatten() {
            let VmValue::Array(buffer) = current else {
                return Err(VmError::ExpectedArrayOrSlice);
            };
            current = Rc::make_mut(buffer)
                .get_mut(step.index)
                .ok_or(VmError::IndexOutOfBounds(step.index))?;
            let suffix = module
                .constants
                .get(step.suffix.0 as usize)
                .and_then(|c| {
                    tempra_bytecode::owned_layout::indexed_projection_suffix(
                        c,
                        &module.owned_struct_layouts,
                    )
                })
                .ok_or(VmError::InvalidConstant(step.suffix.0))?;
            if let Some((_, suffix)) = suffix.split_first() {
                current = fields(current, suffix)?;
            }
        }
        let VmValue::Array(buffer) = current else {
            return Err(VmError::ExpectedArrayOrSlice);
        };
        Ok(buffer)
    }

    /// Byte views resolve the original immutable UTF-8 storage on each access.
    /// They never allocate a parallel Vec<VmValue> or retain a String clone.
    fn read_byte_loan_bounds(
        &self,
        handle: VmBorrow,
    ) -> Result<Option<BorrowedByteRange<'_>>, VmError> {
        if !handle.byte_view {
            return Ok(None);
        }
        if handle.mutable {
            return Err(VmError::Message("read loan cannot authorize writes".into()));
        }
        let owner = self
            .call_stack
            .iter()
            .find(|frame| frame.token == handle.owner_frame)
            .ok_or_else(|| VmError::Message("read loan owner frame is no longer alive".into()))?;
        let value = self.projection_value(owner, handle)?;
        let VmValue::String(text) = value else {
            return Err(VmError::Message("byte view terminal is not String".into()));
        };
        if handle.element.is_some() {
            return Err(VmError::Message("invalid byte view descriptor".into()));
        }
        let (start, end) = handle
            .range
            .ok_or_else(|| VmError::Message("read loan requires bounds".into()))?;
        if start > end || end > text.len() {
            return Err(VmError::InvalidSliceRange {
                start,
                end,
                len: text.len(),
            });
        }
        Ok(Some((text.as_bytes(), start, end)))
    }

    fn read_view_interval(&self, handle: VmBorrow) -> Result<(usize, usize), VmError> {
        if let Some((_, start, end)) = self.read_byte_loan_bounds(handle)? {
            return Ok((start, end));
        }
        let (_, start, end) = self.read_loan_bounds(handle)?;
        Ok((start, end))
    }

    fn read_loan_bounds(&self, handle: VmBorrow) -> Result<(&[VmValue], usize, usize), VmError> {
        if handle.mutable {
            return Err(VmError::Message("read loan cannot authorize writes".into()));
        }
        let (start, end) = handle
            .range
            .ok_or_else(|| VmError::Message("read loan requires bounds".into()))?;
        let owner = self
            .call_stack
            .iter()
            .find(|frame| frame.token == handle.owner_frame)
            .ok_or_else(|| VmError::Message("read loan owner frame is no longer alive".into()))?;
        let buffer = self.projection_buffer(owner, handle)?;
        if start > end || end > buffer.len() {
            return Err(VmError::InvalidSliceRange {
                start,
                end,
                len: buffer.len(),
            });
        }
        Ok((buffer, start, end))
    }

    /// Dead SSA temporaries may still occupy locals; use CFG liveness rather
    /// than retaining a physical loan until the enclosing frame returns.
    fn ensure_no_live_read_loan(&self, key: (u64, u32)) -> Result<(), VmError> {
        if !self.has_read_loans {
            return Ok(());
        }
        let matches_owner = |value: &VmValue| {
            matches!(value,
            VmValue::ReadLoan(handle) if (handle.owner_frame, handle.local_id.0) == key)
        };
        for frame in &self.call_stack {
            let func = &self.module.functions[frame.function_id.0 as usize];
            if frame.stack.iter().any(matches_owner)
                || frame.locals.iter().enumerate().any(|(i, value)| {
                    value.as_ref().is_some_and(matches_owner)
                        && local_value_is_live(
                            func,
                            frame.ip,
                            tempra_bytecode::function::LocalId(i as u32),
                        )
                })
            {
                return Err(VmError::Message(
                    "conflicting write or exclusive borrow while a frame read loan is live".into(),
                ));
            }
        }
        Ok(())
    }

    fn allocate_frame_token(&mut self) -> Result<u64, VmError> {
        self.next_frame_token = self
            .next_frame_token
            .checked_add(1)
            .ok_or_else(|| VmError::Message("VM frame token space exhausted".into()))?;
        Ok(self.next_frame_token)
    }

    fn slice_owner(&self, handle: VmBorrow) -> Result<&[VmValue], VmError> {
        if !handle.mutable
            || !self
                .exclusive_sources
                .contains(&(handle.owner_frame, handle.local_id.0))
        {
            return Err(VmError::Message(
                "exclusive slice loan is not active".into(),
            ));
        }
        let owner = self
            .call_stack
            .iter()
            .find(|frame| frame.token == handle.owner_frame)
            .ok_or_else(|| VmError::Message("exclusive slice owner is no longer alive".into()))?;
        self.projection_buffer(owner, handle)
    }

    /// Resolve an incoming whole-array exclusive parameter without cloning
    /// the array or creating a second exclusive-loan-table entry.
    fn whole_array_parameter_handle(
        &self,
        local: tempra_bytecode::function::LocalId,
    ) -> Result<VmBorrow, VmError> {
        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
        let func = &self.module.functions[frame.function_id.0 as usize];
        let index = local.0 as usize;
        let Some(Some(VmValue::BorrowedLocal(handle))) = frame.locals.get(index) else {
            return Err(VmError::ExpectedArrayOrSlice);
        };
        if func.params.get(index) != Some(&BytecodeType::Any)
            || func.inout_params.get(index) != Some(&true)
            || !handle.mutable
            || handle.range.is_some()
            || handle.owner_frame == frame.token
            || !self
                .borrowed_sources
                .contains(&(handle.owner_frame, handle.local_id.0))
        {
            return Err(VmError::Message(
                "array reborrow requires a live exclusive whole-place parameter".into(),
            ));
        }
        // Also validates the active exclusive key, original owner and value.
        self.slice_owner(*handle)?;
        Ok(*handle)
    }

    /// Check whole-place values against the verified parameter's exact leaf or owned shape.
    fn matches_whole_place(
        &self,
        func: &tempra_bytecode::function::BytecodeFunction,
        index: usize,
        value: &VmValue,
    ) -> bool {
        if let Some(shape) = func.whole_place_contracts.get(&(index as u32)) {
            return matches_owned_shape(
                value,
                shape,
                &self.module.owned_struct_layouts,
                &self.module.owned_enum_layouts,
                0,
            );
        }
        matches!(
            (func.params.get(index), value),
            (Some(BytecodeType::Bool), VmValue::Bool(_))
                | (Some(BytecodeType::Int64), VmValue::Int64(_))
                | (Some(BytecodeType::UInt64), VmValue::UInt64(_))
                | (Some(BytecodeType::UInt8), VmValue::UInt8(_))
                | (Some(BytecodeType::Float64), VmValue::Float64(_))
                | (Some(BytecodeType::String), VmValue::String(_))
        )
    }

    fn validate_whole_place(
        &self,
        func: &tempra_bytecode::function::BytecodeFunction,
        index: usize,
        handle: VmBorrow,
    ) -> Result<(), VmError> {
        let owner = self
            .call_stack
            .iter()
            .find(|frame| frame.token == handle.owner_frame)
            .ok_or_else(|| VmError::Message("whole-place owner is no longer alive".into()))?;
        let value = owner
            .locals
            .get(handle.local_id.0 as usize)
            .and_then(Option::as_ref)
            .ok_or(VmError::LocalNotInitialized(handle.local_id.0))?;
        if matches!(
            func.whole_place_contracts.get(&(index as u32)),
            Some(OwnedReadShape::Array(_))
        ) && !matches!(value, VmValue::Array(_))
        {
            return Err(VmError::ExpectedArrayOrSlice);
        }
        if !self.matches_whole_place(func, index, value) {
            return Err(VmError::Message(
                "whole-place owner violates type contract".into(),
            ));
        }
        Ok(())
    }

    fn exclusive_element_shape(&self, key: Option<(FunctionId, u32)>) -> Option<&OwnedReadShape> {
        let (function, parameter) = key?;
        self.module
            .functions
            .get(function.0 as usize)?
            .exclusive_slice_elements
            .get(&parameter)
    }

    fn matches_exclusive_element(&self, value: &VmValue, key: Option<(FunctionId, u32)>) -> bool {
        self.exclusive_element_shape(key).is_some_and(|shape| {
            matches_owned_shape(
                value,
                shape,
                &self.module.owned_struct_layouts,
                &self.module.owned_enum_layouts,
                0,
            )
        })
    }

    fn exclusive_slice_handle(
        &self,
        local: tempra_bytecode::function::LocalId,
    ) -> Result<(VmBorrow, usize, usize), VmError> {
        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
        let Some(Some(VmValue::BorrowedLocal(handle))) = frame.locals.get(local.0 as usize) else {
            return Err(VmError::Message(
                "exclusive slice parameter requires a live handle".into(),
            ));
        };
        let Some((start, end)) = handle.range else {
            return Err(VmError::Message("expected exclusive slice range".into()));
        };
        let func = &self.module.functions[frame.function_id.0 as usize];
        if handle.element.is_none()
            || func.exclusive_slice_elements.get(&local.0)
                != self.exclusive_element_shape(handle.element)
        {
            return Err(VmError::Message(
                "exclusive slice handle violates parameter element contract".into(),
            ));
        }
        if start > end || end > self.slice_owner(*handle)?.len() {
            return Err(VmError::Message(
                "invalid exclusive slice owner bounds".into(),
            ));
        }
        Ok((*handle, start, end))
    }

    fn borrow_slice_mut(
        &mut self,
        local: tempra_bytecode::function::LocalId,
        start: usize,
        end: usize,
    ) -> Result<VmBorrow, VmError> {
        let frame = self.call_stack.last().ok_or(VmError::MissingReturn)?;
        let value = frame
            .locals
            .get(local.0 as usize)
            .ok_or(VmError::LocalOutOfBounds(local.0))?
            .as_ref()
            .ok_or(VmError::LocalNotInitialized(local.0))?;
        if let VmValue::BorrowedLocal(source) = value {
            let (mut handle, parent_start, parent_end) = if source.range.is_some() {
                self.exclusive_slice_handle(local)?
            } else {
                let handle = self.whole_array_parameter_handle(local)?;
                (handle, 0, self.slice_owner(handle)?.len())
            };
            let len = parent_end - parent_start;
            if start > end || end > len {
                return Err(VmError::InvalidSliceRange { start, end, len });
            }
            self.ensure_no_live_read_loan((handle.owner_frame, handle.local_id.0))?;
            handle.range = Some((parent_start + start, parent_start + end));
            return Ok(handle);
        }
        let VmValue::Array(buffer) = value else {
            return Err(VmError::ExpectedArrayOrSlice);
        };
        let len = buffer.len();
        if start > end || end > len {
            return Err(VmError::InvalidSliceRange { start, end, len });
        }
        let token = frame.token;
        let key = (token, local.0);
        self.ensure_no_live_read_loan(key)?;
        if self.borrowed_sources.contains(&key) || self.exclusive_sources.contains(&key) {
            return Err(VmError::Message(
                "conflicting exclusive slice borrow of local".into(),
            ));
        }
        self.exclusive_sources.insert(key);
        self.borrowed_sources.insert(key);
        Ok(VmBorrow {
            owner_frame: token,
            local_id: local,
            mutable: true,
            byte_view: false,
            range: Some((start, end)),
            element: None,
            field: None,
            indexed: None,
        })
    }

    /// Read a borrowed place as a value, never as another transferable handle.
    fn resolve_borrowed_value(&self, value: VmValue) -> Result<VmValue, VmError> {
        let VmValue::BorrowedLocal(handle) = value else {
            return Ok(value);
        };
        if handle.range.is_some() {
            return Err(VmError::Message(
                "exclusive slice descriptor cannot be materialized".into(),
            ));
        }
        let key = (handle.owner_frame, handle.local_id.0);
        if !self.borrowed_sources.contains(&key)
            || (handle.mutable && !self.exclusive_sources.contains(&key))
        {
            return Err(VmError::Message(
                "borrowed owner loan is no longer active".into(),
            ));
        }
        let frame = self
            .call_stack
            .iter()
            .find(|frame| frame.token == handle.owner_frame)
            .ok_or_else(|| VmError::Message("borrowed owner frame is no longer alive".into()))?;
        let value = frame
            .locals
            .get(handle.local_id.0 as usize)
            .ok_or(VmError::LocalOutOfBounds(handle.local_id.0))?
            .as_ref()
            .ok_or(VmError::LocalNotInitialized(handle.local_id.0))?;
        if matches!(value, VmValue::BorrowedLocal(_)) {
            return Err(VmError::Message(
                "borrowed handle must name an original owner".into(),
            ));
        }
        Ok(value.clone())
    }

    #[inline(always)]
    fn pop_raw(&mut self) -> Result<VmValue, VmError> {
        self.call_stack
            .last_mut()
            .ok_or(VmError::MissingReturn)?
            .stack
            .pop()
            .ok_or(VmError::StackUnderflow)
    }

    #[inline(always)]
    fn pop(&mut self) -> Result<VmValue, VmError> {
        let value = self.pop_raw()?;
        if matches!(&value, VmValue::BorrowedLocal(_)) {
            return Err(VmError::Message(
                "raw borrow handle used as an ordinary operand".into(),
            ));
        }
        if matches!(&value, VmValue::ReadLoan(_) | VmValue::StaticView { .. }) {
            self.validate_read_slice(&value)?;
        }
        Ok(value)
    }

    #[inline(always)]
    fn pop_i64(&mut self) -> Result<i64, VmError> {
        match self.pop()? {
            VmValue::Int64(i) => Ok(i),
            other => Err(VmError::TypeMismatch {
                expected: "Int64".into(),
                found: other.type_name().into(),
            }),
        }
    }

    #[inline(always)]
    fn pop_u64(&mut self) -> Result<u64, VmError> {
        match self.pop()? {
            VmValue::UInt64(u) => Ok(u),
            other => Err(VmError::TypeMismatch {
                expected: "UInt64".into(),
                found: other.type_name().into(),
            }),
        }
    }

    #[inline(always)]
    fn pop_f64(&mut self) -> Result<f64, VmError> {
        match self.pop()? {
            VmValue::Float64(f) => Ok(f),
            other => Err(VmError::TypeMismatch {
                expected: "Float64".into(),
                found: other.type_name().into(),
            }),
        }
    }

    #[inline(always)]
    fn pop_bool(&mut self) -> Result<bool, VmError> {
        match self.pop()? {
            VmValue::Bool(b) => Ok(b),
            other => Err(VmError::TypeMismatch {
                expected: "Bool".into(),
                found: other.type_name().into(),
            }),
        }
    }
}

pub fn run_function(
    module: &BytecodeModule,
    name: &str,
    args: Vec<VmValue>,
) -> Result<VmValue, VmError> {
    let id = module
        .functions
        .iter()
        .position(|f| f.name == name)
        .ok_or_else(|| VmError::UnknownFunction(name.to_string()))?;
    let mut interp = Interpreter::new(module);
    interp.run_function_id(FunctionId(id as u32), args)
}

pub fn run_function_id(
    module: &BytecodeModule,
    id: FunctionId,
    args: Vec<VmValue>,
) -> Result<VmValue, VmError> {
    let mut interp = Interpreter::new(module);
    interp.run_function_id(id, args)
}

pub fn run_function_profiled(
    module: &BytecodeModule,
    name: &str,
    args: Vec<VmValue>,
    options: VmOptions,
) -> Result<(VmValue, VmProfile), VmError> {
    Interpreter::run_function_profiled(module, name, args, options)
}

pub fn run_function_with_options(
    module: &BytecodeModule,
    name: &str,
    args: Vec<VmValue>,
    options: VmOptions,
) -> Result<VmValue, VmError> {
    run_function_with_resolver(module, name, args, options, None)
}

pub fn run_function_with_resolver(
    module: &BytecodeModule,
    name: &str,
    args: Vec<VmValue>,
    options: VmOptions,
    resolver: Option<NativeResolver>,
) -> Result<VmValue, VmError> {
    let id = module
        .functions
        .iter()
        .position(|f| f.name == name)
        .ok_or_else(|| VmError::UnknownFunction(name.to_string()))?;
    let mut interp = Interpreter::with_options(module, options);
    interp.native_resolver = resolver;
    interp.run_function_id(FunctionId(id as u32), args)
}

fn is_slice_scalar(value: &VmValue) -> bool {
    matches!(
        value,
        VmValue::Int64(_)
            | VmValue::UInt64(_)
            | VmValue::UInt8(_)
            | VmValue::Float64(_)
            | VmValue::Bool(_)
    )
}

/// Check the actual value before copying it out of a frame loan. Erased Any
/// values are untrusted: nominal elements require a complete certified layout.
fn is_owned_read_element(
    value: &VmValue,
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
) -> bool {
    is_owned_value(value, layouts, enums, 0)
}

fn is_owned_value(
    value: &VmValue,
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
    depth: usize,
) -> bool {
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return false;
    }
    match value {
        VmValue::Unit | VmValue::String(_) => true,
        VmValue::Array(values) => values
            .iter()
            .all(|v| is_owned_value(v, layouts, enums, depth + 1)),
        VmValue::Tuple(values) => values
            .iter()
            .all(|v| is_owned_value(v, layouts, enums, depth + 1)),
        VmValue::Enum(name, variant, values) => {
            let valid_variant = match (name.as_str(), variant.as_str()) {
                ("Option", "None") => values.is_empty(),
                ("Option", "Some") | ("Result", "Ok" | "Err") => values.len() == 1,
                _ => return matches_owned_enum(name, variant, values, layouts, enums, depth),
            };
            valid_variant
                && values
                    .iter()
                    .all(|v| is_owned_value(v, layouts, enums, depth + 1))
        }
        VmValue::Struct { name, fields } => {
            matches_owned_struct(name, fields, layouts, enums, depth)
        }
        _ => is_slice_scalar(value),
    }
}

fn matches_owned_struct(
    name: &str,
    fields: &[(String, VmValue)],
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
    depth: usize,
) -> bool {
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return false;
    }
    let Some(layout) = layouts.get(name) else {
        return false;
    };
    if fields.len() != layout.len() {
        return false;
    }
    layout.iter().all(|(field, shape)| {
        let mut matching = fields.iter().filter(|(name, _)| name == field);
        let Some((_, value)) = matching.next() else {
            return false;
        };
        matching.next().is_none() && matches_owned_shape(value, shape, layouts, enums, depth + 1)
    })
}

fn matches_owned_enum(
    name: &str,
    variant: &str,
    values: &[VmValue],
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
    depth: usize,
) -> bool {
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return false;
    }
    enums
        .get(name)
        .and_then(|variants| variants.get(variant))
        .is_some_and(|payloads| {
            values.len() == payloads.len()
                && values.iter().zip(payloads).all(|(value, shape)| {
                    matches_owned_shape(value, shape, layouts, enums, depth + 1)
                })
        })
}

fn matches_owned_shape(
    value: &VmValue,
    shape: &OwnedReadShape,
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
    depth: usize,
) -> bool {
    use OwnedReadShape as Shape;
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return false;
    }
    match (value, shape) {
        (VmValue::Unit, Shape::Unit)
        | (VmValue::Bool(_), Shape::Bool)
        | (VmValue::Int64(_), Shape::Int64)
        | (VmValue::UInt64(_), Shape::UInt64)
        | (VmValue::UInt8(_), Shape::UInt8)
        | (VmValue::Float64(_), Shape::Float64)
        | (VmValue::String(_), Shape::String) => true,
        (VmValue::Array(values), Shape::Array(inner)) => values
            .iter()
            .all(|v| matches_owned_shape(v, inner, layouts, enums, depth + 1)),
        (VmValue::Tuple(values), Shape::Tuple(elements)) => {
            values.len() == elements.len()
                && values
                    .iter()
                    .zip(elements)
                    .all(|(v, ty)| matches_owned_shape(v, ty, layouts, enums, depth + 1))
        }
        (VmValue::Enum(name, variant, values), Shape::Option(inner)) if name == "Option" => {
            match (variant.as_str(), values.as_slice()) {
                ("None", []) => true,
                ("Some", [value]) => matches_owned_shape(value, inner, layouts, enums, depth + 1),
                _ => false,
            }
        }
        (VmValue::Enum(name, variant, values), Shape::Result(ok, err)) if name == "Result" => {
            match (variant.as_str(), values.as_slice()) {
                ("Ok", [value]) => matches_owned_shape(value, ok, layouts, enums, depth + 1),
                ("Err", [value]) => matches_owned_shape(value, err, layouts, enums, depth + 1),
                _ => false,
            }
        }
        (VmValue::Struct { name, fields }, Shape::Struct(expected)) if name == expected => {
            matches_owned_struct(name, fields, layouts, enums, depth)
        }
        (VmValue::Enum(name, variant, values), Shape::Enum(expected)) if name == expected => {
            matches_owned_enum(name, variant, values, layouts, enums, depth)
        }
        _ => false,
    }
}

/// External values have no authority over an active VM frame, regardless
/// of descriptor kind, nesting, access mode, or coincidental token identity.
/// Keep this distinct from the internal read-loan check: verified closures
/// legitimately carry BorrowedLocal captures between interpreter frames.
fn validate_external_value(value: &VmValue, message: &'static str) -> Result<(), VmError> {
    fn visit(
        value: &VmValue,
        message: &'static str,
        seen: &mut HashSet<*const Vec<VmValue>>,
        depth: usize,
    ) -> Result<(), VmError> {
        if depth >= 128 {
            return Err(VmError::Message(
                "external VM value nesting exceeds limit".into(),
            ));
        }
        let next = depth + 1;
        match value {
            VmValue::ReadLoan(_) | VmValue::StaticView { .. } | VmValue::BorrowedLocal(_) => {
                return Err(VmError::Message(message.into()))
            }
            VmValue::Array(values) => {
                if seen.insert(std::rc::Rc::as_ptr(values)) {
                    for value in values.iter() {
                        visit(value, message, seen, next)?;
                    }
                }
            }
            VmValue::Tuple(values) | VmValue::Enum(_, _, values) => {
                for value in values {
                    visit(value, message, seen, next)?;
                }
            }
            VmValue::Struct { fields, .. } => {
                for (_, value) in fields {
                    visit(value, message, seen, next)?;
                }
            }
            VmValue::Closure(closure) => {
                for value in &closure.captures {
                    visit(value, message, seen, next)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    visit(value, message, &mut HashSet::new(), 0)
}

/// Detect a read loan at an internal aggregate boundary.
fn contains_read_loan(value: &VmValue) -> bool {
    match value {
        VmValue::ReadLoan(_) | VmValue::StaticView { .. } => true,
        VmValue::Array(values) => values.iter().any(contains_read_loan),
        VmValue::Tuple(values) | VmValue::Enum(_, _, values) => {
            values.iter().any(contains_read_loan)
        }
        VmValue::Struct { fields, .. } => fields.iter().any(|(_, value)| contains_read_loan(value)),
        VmValue::Closure(closure) => closure.captures.iter().any(contains_read_loan),
        _ => false,
    }
}

#[cfg(test)]
mod projection_arena_tests {
    use super::*;
    use tempra_bytecode::function::LocalId;

    #[test]
    fn a4_1c_arena_reclaims_dead_paths_and_preserves_retained_ancestors() {
        let mut frame = Frame {
            token: 1,
            function_id: FunctionId(0),
            ip: 0,
            locals: vec![],
            stack: vec![],
            inout_loans: vec![],
            projections: ProjectionArena::default(),
        };
        let parent = Interpreter::append_projection(&mut frame, None, 10, ConstId(0)).unwrap();
        let child =
            Interpreter::append_projection(&mut frame, Some(parent), 20, ConstId(1)).unwrap();
        frame.locals.push(Some(VmValue::ReadLoan(VmBorrow {
            owner_frame: 1,
            local_id: LocalId(0),
            mutable: false,
            byte_view: false,
            range: Some((0, 1)),
            element: None,
            field: None,
            indexed: Some(child),
        })));
        for i in 0..1000 {
            let temporary =
                Interpreter::append_projection(&mut frame, None, i, ConstId(0)).unwrap();
            let _ =
                Interpreter::append_projection(&mut frame, Some(temporary), i, ConstId(1)).unwrap();
            let (path, depth) = frame.projections.path(Some(child)).unwrap();
            assert_eq!(depth, 2);
            assert_eq!(path[0].unwrap().index, 10);
            assert_eq!(path[1].unwrap().index, 20);
        }
        assert!(frame.projections.steps.len() <= 4);
        frame.locals.clear();
        let _ = Interpreter::append_projection(&mut frame, None, 99, ConstId(0)).unwrap();
        assert!(frame.projections.steps.len() <= 4);
    }
}

#[cfg(test)]
mod external_boundary_tests {
    use super::*;
    use tempra_bytecode::function::LocalId;

    #[test]
    fn a4_1df_internal_owned_certification_rejects_nested_descriptors() {
        let handle = VmBorrow {
            owner_frame: 1,
            local_id: LocalId(0),
            mutable: false,
            byte_view: false,
            range: Some((0, 1)),
            element: None,
            field: None,
            indexed: None,
        };
        let layouts = OwnedStructLayouts::from([(
            "Point".into(),
            [("x".into(), OwnedReadShape::Int64)].into(),
        )]);
        let enums = OwnedEnumLayouts::from([(
            "Choice".into(),
            [("Value".into(), vec![OwnedReadShape::Struct("Point".into())])].into(),
        )]);
        for loan in [VmValue::BorrowedLocal(handle), VmValue::ReadLoan(handle)] {
            let point = VmValue::Struct {
                name: "Point".into(),
                fields: vec![("x".into(), loan.clone())],
            };
            for value in [
                loan.clone(),
                VmValue::Array(std::rc::Rc::new(vec![loan.clone()])),
                VmValue::Tuple(vec![loan.clone()]),
                VmValue::Enum("Option".into(), "Some".into(), vec![loan]),
                point.clone(),
                VmValue::Enum("Choice".into(), "Value".into(), vec![point]),
            ] {
                assert!(!is_owned_read_element(&value, &layouts, &enums));
            }
        }
        let point = VmValue::Struct {
            name: "Point".into(),
            fields: vec![("x".into(), VmValue::Int64(7))],
        };
        assert!(is_owned_read_element(
            &VmValue::Enum("Choice".into(), "Value".into(), vec![point]),
            &layouts,
            &enums
        ));
    }
}
