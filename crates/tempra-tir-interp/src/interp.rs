use std::collections::HashMap;
use std::rc::{Rc, Weak};
use tempra_tir::ir::*;
use tempra_tir::verifier::verify_module;

use crate::error::TirInterpError;
use crate::value::TirRuntimeValue;

/// Interpret a function by name within a TIR module.
///
/// Verifies the module first, then executes the named function
/// with the given arguments. Returns the function's return value.
pub fn interpret_function(
    module: &TirModule,
    function_name: &str,
    args: Vec<TirRuntimeValue>,
) -> Result<TirRuntimeValue, TirInterpError> {
    // Verify module before executing
    if let Err(errs) = verify_module(module) {
        let msgs: Vec<String> = errs.iter().map(|e| format!("{:?}", e)).collect();
        return Err(TirInterpError::VerifierFailed(msgs.join("; ")));
    }

    let func = module
        .functions
        .iter()
        .find(|f| f.name == function_name)
        .ok_or_else(|| TirInterpError::UnknownFunction(function_name.to_string()))?;

    if func.inout_params.iter().any(|access| *access) {
        return Err(TirInterpError::UnsupportedInstr(
            "inout entry requires the ownership-aware VM".into(),
        ));
    }

    if func.params.len() != args.len() {
        return Err(TirInterpError::WrongArity {
            name: function_name.to_string(),
            expected: func.params.len(),
            found: args.len(),
        });
    }

    if func
        .params
        .iter()
        .any(|(_, ty)| matches!(ty, TirType::Slice(_)))
    {
        return Err(TirInterpError::UnsupportedInstr(
            "public TIR entry cannot receive a frame loan".into(),
        ));
    }

    let mut frame = Frame::new(func, module);

    // Bind parameters
    for ((param_id, _ty), arg_val) in func.params.iter().zip(args) {
        frame.set_value(*param_id, arg_val);
    }

    match frame.execute()? {
        FrameValue::Owned(value) => Ok(value),
        FrameValue::ByteView(_) | FrameValue::StaticArrayView(_) => {
            Err(TirInterpError::InvalidByteView(
                "a frame loan or static view cannot cross the public interpreter boundary".into(),
            ))
        }
    }
}

#[derive(Debug, Clone)]
enum FrameValue {
    Owned(TirRuntimeValue),
    ByteView(ReadByteView),
    StaticArrayView(ReadStaticArrayView),
}

type Slot = Rc<FrameValue>;

/// Private interpreter descriptor: only BorrowReadBytes can construct it.
/// The slot, not the descriptor or an SSA copy, owns the String buffer.
#[derive(Debug, Clone)]
enum ByteOwner {
    Frame(Weak<FrameValue>),
    Module {
        function: TirFunctionId,
        block: usize,
        instruction: usize,
    },
}

#[derive(Debug, Clone)]
struct ReadByteView {
    owner: ByteOwner,
    start: usize,
    end: usize,
}

impl ReadByteView {
    fn with_bytes<T>(
        &self,
        module: &TirModule,
        f: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, TirInterpError> {
        let observe = |text: &str| {
            text.as_bytes()
                .get(self.start..self.end)
                .map(f)
                .ok_or_else(|| TirInterpError::InvalidByteView("range outside owner".into()))
        };
        match &self.owner {
            ByteOwner::Frame(owner) => {
                let owner = owner
                    .upgrade()
                    .ok_or_else(|| TirInterpError::InvalidByteView("owner slot expired".into()))?;
                let FrameValue::Owned(TirRuntimeValue::String(text)) = &*owner else {
                    return Err(TirInterpError::InvalidByteView(
                        "owner slot is not String".into(),
                    ));
                };
                observe(text)
            }
            ByteOwner::Module {
                function,
                block,
                instruction,
            } => {
                let source = module
                    .functions
                    .iter()
                    .find(|f| f.id == *function)
                    .and_then(|f| f.blocks.get(*block))
                    .and_then(|b| b.instrs.get(*instruction));
                let Some(TirInstr::Const(_, TirConst::StaticBytes(text))) = source else {
                    return Err(TirInterpError::InvalidByteView(
                        "invalid static byte storage identity".into(),
                    ));
                };
                observe(text)
            }
        }
    }

    fn subview(
        &self,
        module: &TirModule,
        start: usize,
        end: usize,
    ) -> Result<Self, TirInterpError> {
        self.with_bytes(module, |bytes| bytes.get(start..end).is_some())?
            .then(|| Self {
                owner: self.owner.clone(),
                start: self.start + start,
                end: self.start + end,
            })
            .ok_or_else(|| TirInterpError::InvalidByteView("subview range outside source".into()))
    }
}

/// Module-relative array descriptor. The immutable TIR module owns storage.
#[derive(Debug, Clone)]
struct ReadStaticArrayView {
    function: TirFunctionId,
    block: usize,
    instruction: usize,
    start: usize,
    end: usize,
}

impl ReadStaticArrayView {
    fn storage<'a>(&self, module: &'a TirModule) -> Result<&'a TirStaticArray, TirInterpError> {
        let source = module
            .functions
            .iter()
            .find(|f| f.id == self.function)
            .and_then(|f| f.blocks.get(self.block))
            .and_then(|b| b.instrs.get(self.instruction));
        let Some(TirInstr::Const(_, TirConst::StaticArray(array))) = source else {
            return Err(TirInterpError::InvalidByteView(
                "invalid static array identity".into(),
            ));
        };
        if self.start > self.end || self.end > array.len() {
            return Err(TirInterpError::InvalidByteView(
                "static array range outside storage".into(),
            ));
        }
        Ok(array)
    }

    fn len(&self, module: &TirModule) -> Result<usize, TirInterpError> {
        self.storage(module)?;
        Ok(self.end - self.start)
    }

    fn subview(
        &self,
        module: &TirModule,
        start: usize,
        end: usize,
    ) -> Result<Self, TirInterpError> {
        if start > end || end > self.len(module)? {
            return Err(TirInterpError::InvalidByteView(
                "static array subview outside source".into(),
            ));
        }
        Ok(Self {
            start: self.start + start,
            end: self.start + end,
            ..self.clone()
        })
    }

    fn element(&self, module: &TirModule, index: usize) -> Result<TirRuntimeValue, TirInterpError> {
        if index >= self.len(module)? {
            return Err(TirInterpError::InvalidByteView(
                "static array index outside view".into(),
            ));
        }
        let index = self.start + index;
        let value = match self.storage(module)? {
            TirStaticArray::Bool(v) => v.get(index).copied().map(TirRuntimeValue::Bool),
            TirStaticArray::Int64(v) => v.get(index).copied().map(TirRuntimeValue::Int64),
            TirStaticArray::UInt64(v) => v.get(index).copied().map(TirRuntimeValue::UInt64),
            TirStaticArray::UInt8(v) => v.get(index).copied().map(TirRuntimeValue::UInt8),
            TirStaticArray::Float64(v) => v.get(index).copied().map(TirRuntimeValue::Float64),
        };
        value.ok_or_else(|| {
            TirInterpError::InvalidByteView("static array index outside storage".into())
        })
    }
}

struct Frame<'a> {
    func: &'a TirFunction,
    module: &'a TirModule,
    values: HashMap<TirValueId, FrameValue>,
    slots: HashMap<TirSlotId, Slot>,
    current_block: usize,
}

impl<'a> Frame<'a> {
    fn new(func: &'a TirFunction, module: &'a TirModule) -> Self {
        Self {
            func,
            module,
            values: HashMap::new(),
            slots: HashMap::new(),
            current_block: 0,
        }
    }

    fn execute(&mut self) -> Result<FrameValue, TirInterpError> {
        if self.func.blocks.is_empty() {
            return Err(TirInterpError::NoEntryBlock);
        }

        loop {
            let block = &self.func.blocks[self.current_block];

            // Execute instructions
            for (index, instr) in block.instrs.iter().enumerate() {
                self.exec_instr(index, instr)?;
            }

            // Execute terminator
            let term = block
                .terminator
                .as_ref()
                .ok_or(TirInterpError::MissingTerminator(block.id))?;

            match term {
                TirTerminator::Ret(Some(val_id)) => {
                    let val = self.get_frame_value(*val_id)?;
                    return Ok(val);
                }
                TirTerminator::Ret(None) => {
                    return Ok(FrameValue::Owned(TirRuntimeValue::Unit));
                }
                TirTerminator::Br(target) => {
                    self.current_block = self.find_block_index(*target)?;
                }
                TirTerminator::CondBr(cond_id, t_target, f_target) => {
                    let cond = self.get_value(*cond_id)?;
                    match cond {
                        TirRuntimeValue::Bool(true) => {
                            self.current_block = self.find_block_index(*t_target)?;
                        }
                        TirRuntimeValue::Bool(false) => {
                            self.current_block = self.find_block_index(*f_target)?;
                        }
                        _ => {
                            return Err(TirInterpError::TypeMismatch(format!(
                                "condbr condition must be Bool, got {:?}",
                                cond
                            )));
                        }
                    }
                }
                TirTerminator::Unreachable => {
                    return Err(TirInterpError::UnreachableExecuted);
                }
            }
        }
    }

    fn exec_instr(&mut self, index: usize, instr: &TirInstr) -> Result<(), TirInterpError> {
        match instr {
            TirInstr::Const(res, val) => {
                let rv = match val {
                    TirConst::Unit => TirRuntimeValue::Unit,
                    TirConst::Bool(b) => TirRuntimeValue::Bool(*b),
                    TirConst::Int64(i) => TirRuntimeValue::Int64(*i),
                    TirConst::UInt64(u) => TirRuntimeValue::UInt64(*u),
                    TirConst::Float64(f) => TirRuntimeValue::Float64(*f),
                    TirConst::String(s) => TirRuntimeValue::String(s.clone()),
                    TirConst::StaticArray(array) => {
                        self.values.insert(
                            *res,
                            FrameValue::StaticArrayView(ReadStaticArrayView {
                                function: self.func.id,
                                block: self.current_block,
                                instruction: index,
                                start: 0,
                                end: array.len(),
                            }),
                        );
                        return Ok(());
                    }
                    TirConst::StaticBytes(text) => {
                        self.values.insert(
                            *res,
                            FrameValue::ByteView(ReadByteView {
                                owner: ByteOwner::Module {
                                    function: self.func.id,
                                    block: self.current_block,
                                    instruction: index,
                                },
                                start: 0,
                                end: text.len(),
                            }),
                        );
                        return Ok(());
                    }
                };
                self.set_value(*res, rv);
            }
            TirInstr::Slot(slot_id, _ty) => {
                // Initialize slot with Unit as placeholder
                self.slots
                    .insert(*slot_id, Rc::new(FrameValue::Owned(TirRuntimeValue::Unit)));
            }
            TirInstr::Load(res, slot_id) => {
                let val = self
                    .slots
                    .get(slot_id)
                    .ok_or(TirInterpError::MissingSlot(*slot_id))?
                    .as_ref()
                    .clone();
                self.values.insert(*res, val);
            }
            TirInstr::Store(slot_id, val_id) => {
                let val = self.get_frame_value(*val_id)?;
                // Replacing a slot retires its previous owner identity. Live
                // loans across such a store are already rejected by verifier.
                self.slots.insert(*slot_id, Rc::new(val));
            }
            TirInstr::BorrowReadBytes(res, slot_id) => {
                let slot = self
                    .slots
                    .get(slot_id)
                    .ok_or(TirInterpError::MissingSlot(*slot_id))?;
                let length = match slot.as_ref() {
                    FrameValue::Owned(TirRuntimeValue::String(text)) => text.len(),
                    _ => {
                        return Err(TirInterpError::InvalidByteView(
                            "byte view requires String slot".into(),
                        ))
                    }
                };
                self.values.insert(
                    *res,
                    FrameValue::ByteView(ReadByteView {
                        owner: ByteOwner::Frame(Rc::downgrade(slot)),
                        start: 0,
                        end: length,
                    }),
                );
            }
            TirInstr::Slice(res, source, start, end) => {
                let view = self.get_frame_value(*source)?;
                let start = self.byte_index(*start)?;
                let end = self.byte_index(*end)?;
                let value = match view {
                    FrameValue::ByteView(view) => {
                        FrameValue::ByteView(view.subview(self.module, start, end)?)
                    }
                    FrameValue::StaticArrayView(view) => {
                        FrameValue::StaticArrayView(view.subview(self.module, start, end)?)
                    }
                    _ => {
                        return Err(TirInterpError::UnsupportedInstr(
                            "TIR interpreter Slice requires a supported read view".into(),
                        ))
                    }
                };
                self.values.insert(*res, value);
            }
            TirInstr::GetIndex(res, source, index) => {
                let view = self.get_frame_value(*source)?;
                let index = self.byte_index(*index)?;
                let value = match view {
                    FrameValue::ByteView(view) => TirRuntimeValue::UInt8(
                        view.with_bytes(self.module, |bytes| bytes.get(index).copied())?
                            .ok_or_else(|| {
                                TirInterpError::InvalidByteView("index outside view".into())
                            })?,
                    ),
                    FrameValue::StaticArrayView(view) => view.element(self.module, index)?,
                    _ => {
                        return Err(TirInterpError::UnsupportedInstr(
                            "TIR interpreter GetIndex requires a supported read view".into(),
                        ))
                    }
                };
                self.set_value(*res, value);
            }
            TirInstr::Len(res, source) => {
                let length = match self.get_frame_value(*source)? {
                    FrameValue::ByteView(view) => {
                        view.with_bytes(self.module, |bytes| bytes.len())?
                    }
                    FrameValue::StaticArrayView(view) => view.len(self.module)?,
                    FrameValue::Owned(TirRuntimeValue::String(text)) => text.chars().count(),
                    _ => {
                        return Err(TirInterpError::UnsupportedInstr(
                            "TIR interpreter Len requires String or byte view".into(),
                        ))
                    }
                };
                self.set_value(*res, TirRuntimeValue::Int64(length as i64));
            }
            TirInstr::StringScalarAt(res, object, index) => {
                let TirRuntimeValue::String(text) = self.get_value(*object)? else {
                    return Err(TirInterpError::TypeMismatch(
                        "StringScalarAt requires String".into(),
                    ));
                };
                let TirRuntimeValue::Int64(index) = self.get_value(*index)? else {
                    return Err(TirInterpError::TypeMismatch(
                        "StringScalarAt requires Int64 offset".into(),
                    ));
                };
                let scalar = usize::try_from(index)
                    .ok()
                    .and_then(|offset| text.get(offset..))
                    .and_then(|tail| tail.chars().next())
                    .ok_or_else(|| {
                        TirInterpError::TypeMismatch("invalid UTF-8 cursor offset".into())
                    })?;
                self.set_value(*res, TirRuntimeValue::String(scalar.to_string()));
            }
            TirInstr::Size(res, object) => {
                let TirRuntimeValue::String(text) = self.get_value(*object)? else {
                    return Err(TirInterpError::TypeMismatch("size requires String".into()));
                };
                self.set_value(*res, TirRuntimeValue::Int64(text.len() as i64));
            }
            TirInstr::Add(res, a, b) => {
                let result = self.arith_op(
                    *a,
                    *b,
                    "add",
                    tempra_runtime::add_i64,
                    tempra_runtime::add_u64,
                    |l, r| l + r,
                )?;
                self.set_value(*res, result);
            }
            TirInstr::Sub(res, a, b) => {
                let result = self.arith_op(
                    *a,
                    *b,
                    "sub",
                    tempra_runtime::sub_i64,
                    tempra_runtime::sub_u64,
                    |l, r| l - r,
                )?;
                self.set_value(*res, result);
            }
            TirInstr::Mul(res, a, b) => {
                let result = self.arith_op(
                    *a,
                    *b,
                    "mul",
                    tempra_runtime::mul_i64,
                    tempra_runtime::mul_u64,
                    |l, r| l * r,
                )?;
                self.set_value(*res, result);
            }
            TirInstr::Div(res, a, b) => {
                let result = self.arith_op(
                    *a,
                    *b,
                    "div",
                    tempra_runtime::div_i64,
                    tempra_runtime::div_u64,
                    |l, r| l / r,
                )?;
                self.set_value(*res, result);
            }
            TirInstr::Eq(res, a, b) => {
                let lhs = self.get_value(*a)?;
                let rhs = self.get_value(*b)?;
                let result = lhs == rhs;
                self.set_value(*res, TirRuntimeValue::Bool(result));
            }
            TirInstr::Lt(res, a, b) => {
                let result = self.cmp_op(
                    *a,
                    *b,
                    "lt",
                    |l, r| l < r,
                    |l, r| l < r,
                    |l: f64, r: f64| l < r,
                )?;
                self.set_value(*res, TirRuntimeValue::Bool(result));
            }
            TirInstr::Gt(res, a, b) => {
                let result = self.cmp_op(
                    *a,
                    *b,
                    "gt",
                    |l, r| l > r,
                    |l, r| l > r,
                    |l: f64, r: f64| l > r,
                )?;
                self.set_value(*res, TirRuntimeValue::Bool(result));
            }
            TirInstr::And(res, a, b) => {
                let lhs = self.get_bool(*a)?;
                let rhs = self.get_bool(*b)?;
                self.set_value(*res, TirRuntimeValue::Bool(lhs && rhs));
            }
            TirInstr::Or(res, a, b) => {
                let lhs = self.get_bool(*a)?;
                let rhs = self.get_bool(*b)?;
                self.set_value(*res, TirRuntimeValue::Bool(lhs || rhs));
            }
            TirInstr::Not(res, a) => {
                let val = self.get_bool(*a)?;
                self.set_value(*res, TirRuntimeValue::Bool(!val));
            }
            TirInstr::Call(res, func_id, arg_ids) => {
                let callee = self
                    .module
                    .functions
                    .iter()
                    .find(|f| f.id == *func_id)
                    .ok_or_else(|| TirInterpError::UnknownFunction(format!("@{}", func_id.0)))?;

                if callee.inout_params.iter().any(|access| *access) {
                    return Err(TirInterpError::UnsupportedInstr(
                        "inout calls require the ownership-aware VM".into(),
                    ));
                }

                let mut call_args = Vec::new();
                for arg_id in arg_ids {
                    call_args.push(self.get_frame_value(*arg_id)?);
                }

                if callee.params.len() != call_args.len() {
                    return Err(TirInterpError::WrongArity {
                        name: callee.name.clone(),
                        expected: callee.params.len(),
                        found: call_args.len(),
                    });
                }

                // Recursive call via new frame — skip verification (already done at top level)
                let mut child_frame = Frame::new(callee, self.module);
                for ((param_id, _ty), arg_val) in callee.params.iter().zip(call_args) {
                    child_frame.values.insert(*param_id, arg_val);
                }
                let result = child_frame.execute()?;
                self.values.insert(*res, result);
            }
            _ => {
                return Err(TirInterpError::UnsupportedInstr(format!("{:?}", instr)));
            }
        }
        Ok(())
    }

    fn set_value(&mut self, id: TirValueId, value: TirRuntimeValue) {
        self.values.insert(id, FrameValue::Owned(value));
    }

    fn get_frame_value(&self, id: TirValueId) -> Result<FrameValue, TirInterpError> {
        self.values
            .get(&id)
            .cloned()
            .ok_or(TirInterpError::MissingValue(id))
    }

    fn get_value(&self, id: TirValueId) -> Result<TirRuntimeValue, TirInterpError> {
        match self.get_frame_value(id)? {
            FrameValue::Owned(value) => Ok(value),
            FrameValue::ByteView(_) | FrameValue::StaticArrayView(_) => {
                Err(TirInterpError::InvalidByteView(
                    "view cannot be materialized as an ordinary value".into(),
                ))
            }
        }
    }

    fn byte_index(&self, id: TirValueId) -> Result<usize, TirInterpError> {
        match self.get_value(id)? {
            TirRuntimeValue::Int64(value) => usize::try_from(value).map_err(|_| {
                TirInterpError::InvalidByteView("negative or unrepresentable bound".into())
            }),
            _ => Err(TirInterpError::TypeMismatch(
                "byte view bound requires Int64".into(),
            )),
        }
    }

    fn get_bool(&self, id: TirValueId) -> Result<bool, TirInterpError> {
        match self.get_value(id)? {
            TirRuntimeValue::Bool(b) => Ok(b),
            other => Err(TirInterpError::TypeMismatch(format!(
                "expected Bool, got {:?}",
                other
            ))),
        }
    }

    fn find_block_index(&self, target: TirBlockId) -> Result<usize, TirInterpError> {
        self.func
            .blocks
            .iter()
            .position(|b| b.id == target)
            .ok_or(TirInterpError::MissingBlock(target))
    }

    fn arith_op(
        &self,
        a: TirValueId,
        b: TirValueId,
        name: &str,
        i64_op: impl Fn(i64, i64) -> Result<i64, tempra_runtime::Int64ArithmeticError>,
        u64_op: impl Fn(u64, u64) -> Result<u64, tempra_runtime::UInt64ArithmeticError>,
        f64_op: impl Fn(f64, f64) -> f64,
    ) -> Result<TirRuntimeValue, TirInterpError> {
        let lhs = self.get_value(a)?;
        let rhs = self.get_value(b)?;
        match (&lhs, &rhs) {
            (TirRuntimeValue::Int64(l), TirRuntimeValue::Int64(r)) => {
                Ok(TirRuntimeValue::Int64(i64_op(*l, *r)?))
            }
            (TirRuntimeValue::UInt64(l), TirRuntimeValue::UInt64(r)) => {
                Ok(TirRuntimeValue::UInt64(u64_op(*l, *r)?))
            }
            (TirRuntimeValue::Float64(l), TirRuntimeValue::Float64(r)) => {
                Ok(TirRuntimeValue::Float64(f64_op(*l, *r)))
            }
            _ => Err(TirInterpError::TypeMismatch(format!(
                "{}: incompatible types {:?} and {:?}",
                name, lhs, rhs
            ))),
        }
    }

    fn cmp_op(
        &self,
        a: TirValueId,
        b: TirValueId,
        name: &str,
        i64_op: impl Fn(i64, i64) -> bool,
        u64_op: impl Fn(u64, u64) -> bool,
        f64_op: impl Fn(f64, f64) -> bool,
    ) -> Result<bool, TirInterpError> {
        let lhs = self.get_value(a)?;
        let rhs = self.get_value(b)?;
        match (&lhs, &rhs) {
            (TirRuntimeValue::Int64(l), TirRuntimeValue::Int64(r)) => Ok(i64_op(*l, *r)),
            (TirRuntimeValue::UInt64(l), TirRuntimeValue::UInt64(r)) => Ok(u64_op(*l, *r)),
            (TirRuntimeValue::Float64(l), TirRuntimeValue::Float64(r)) => Ok(f64_op(*l, *r)),
            _ => Err(TirInterpError::TypeMismatch(format!(
                "{}: incompatible types {:?} and {:?}",
                name, lhs, rhs
            ))),
        }
    }
}

#[cfg(test)]
mod byte_view_lifetime_tests {
    use super::*;

    #[test]
    fn a4_1df_tir_byte_view_does_not_retain_slot_and_subview() {
        let owner = Rc::new(FrameValue::Owned(TirRuntimeValue::String("hé".into())));
        let module = TirModule::default();
        let view = ReadByteView {
            owner: ByteOwner::Frame(Rc::downgrade(&owner)),
            start: 0,
            end: 3,
        };
        let sub = view.subview(&module, 1, 3).unwrap();
        assert_eq!(Rc::strong_count(&owner), 1);
        assert_eq!(sub.with_bytes(&module, |bytes| bytes[1]).unwrap(), 0xa9);
        drop(owner);
        assert!(matches!(
            view.with_bytes(&module, |bytes| bytes.len()),
            Err(TirInterpError::InvalidByteView(_))
        ));
        assert!(matches!(
            sub.with_bytes(&module, |bytes| bytes.len()),
            Err(TirInterpError::InvalidByteView(_))
        ));
    }
}
