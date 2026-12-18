use crate::value::{BorrowPlace, OwnerSlot, Value};
#[cfg(test)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

type Slot = Rc<OwnerSlot>;

#[derive(Clone, Default)]
struct Scope {
    bindings: HashMap<String, Slot>,
    // Lexical roots own evaluated rvalues. Views only hold weak descriptors.
    temporaries: Vec<Slot>,
}

#[derive(Clone)]
pub struct RuntimeEnv {
    scopes: Vec<Scope>,
}

impl RuntimeEnv {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            scopes: vec![Scope::default()],
        }
    }

    pub fn push_scope(&mut self) {
        self.scopes.push(Scope::default());
    }

    pub fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    pub fn insert(&mut self, name: String, value: Value) {
        let scope = self.scopes.last_mut().unwrap();
        if let Some(previous) = scope.bindings.insert(name, Rc::new(OwnerSlot::new(value))) {
            // Shadowing introduces a new declaration, not a mutation of the
            // previous owner. Existing loans may still use that declaration.
            scope.temporaries.push(previous);
        }
    }

    pub fn insert_var(&mut self, name: String, value: Value) {
        self.insert(name, Value::Cell(Rc::new(OwnerSlot::new(value))));
    }

    pub fn update(&mut self, name: &str, value: Value) -> bool {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(slot) = scope.bindings.get_mut(name) {
                let cell = match &*slot.borrow() {
                    Value::Cell(cell) => Some(cell.clone()),
                    _ => None,
                };
                if let Some(cell) = cell {
                    cell.replace(value);
                } else {
                    // Preserve the existing environment clone semantics: replacing
                    // an ordinary binding does not update a second environment.
                    *slot = Rc::new(OwnerSlot::new(value));
                }
                return true;
            }
        }
        false
    }

    fn slot(&self, name: &str) -> Option<&Slot> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.bindings.get(name))
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        let slot = self.slot(name)?;
        let value = slot.borrow();
        Some(match &*value {
            Value::Cell(cell) => cell.borrow().clone(),
            value => value.clone(),
        })
    }

    pub fn get_raw(&self, name: &str) -> Option<Value> {
        self.slot(name).map(|slot| slot.borrow().clone())
    }

    /// Use the original mutable cell, including across an inout call.
    pub(crate) fn borrow_place(&self, name: &str) -> Option<BorrowPlace> {
        let slot = self.slot(name)?;
        let value = slot.borrow();
        Some(BorrowPlace::new(match &*value {
            Value::Cell(cell) => cell,
            _ => slot,
        }))
    }

    /// A temporary root is owned by the current lexical scope, not by a view.
    pub(crate) fn temporary_place(&mut self, value: Value) -> BorrowPlace {
        let slot = Rc::new(OwnerSlot::new(value));
        let place = BorrowPlace::new(&slot);
        self.scopes.last_mut().unwrap().temporaries.push(slot);
        place
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use crate::value::{SliceParent, SliceValue, StructInstance};

    #[test]
    fn a4_1df_hir_weak_array_view_does_not_keep_owner_alive() {
        let mut env = RuntimeEnv::new();
        env.push_scope();
        let buffer = Rc::new(RefCell::new(vec![Value::Int64(17)]));
        let weak_buffer = Rc::downgrade(&buffer);
        env.insert("data".into(), Value::Array(buffer));
        let view = SliceValue {
            parent: SliceParent::Values(env.borrow_place("data").unwrap()),
            start: 0,
            end: 1,
        };
        let copy = view.clone();
        assert_eq!(view.get(0), Some(Value::Int64(17)));
        env.pop_scope();
        assert!(weak_buffer.upgrade().is_none());
        assert!(!view.is_live());
        assert_eq!(copy.get(0), None);
        assert_eq!(copy.to_vec(), None);
    }

    #[test]
    fn a4_1df_hir_projected_bytes_resolve_original_buffer_and_expire() {
        let mut env = RuntimeEnv::new();
        env.push_scope();
        let text = "hé".to_owned();
        let address = text.as_ptr();
        let fields = HashMap::from([("text".into(), Value::String(text))]);
        let root = env.temporary_place(Value::Array(Rc::new(RefCell::new(vec![Value::Struct(
            StructInstance {
                name: "Record".into(),
                fields,
            },
        )]))));
        let terminal = root.index(0).field("text".into());
        assert_eq!(
            terminal.with_value(|value| match value {
                Value::String(text) => text.as_ptr(),
                _ => unreachable!(),
            }),
            Some(address)
        );
        let view = SliceValue {
            parent: SliceParent::Bytes(terminal),
            start: 1,
            end: 3,
        };
        assert_eq!(
            view.to_vec(),
            Some(vec![Value::UInt8(0xc3), Value::UInt8(0xa9)])
        );
        env.pop_scope();
        assert!(!view.is_live());
        assert_eq!(view.to_vec(), None);
    }

    #[test]
    fn a4_1df_hir_shadowed_owner_is_distinct_until_scope_exit() {
        let mut env = RuntimeEnv::new();
        env.push_scope();
        env.insert("text".into(), Value::String("A".into()));
        let before = SliceValue {
            parent: SliceParent::Bytes(env.borrow_place("text").unwrap()),
            start: 0,
            end: 1,
        };
        env.insert("text".into(), Value::String("B".into()));
        let after = SliceValue {
            parent: SliceParent::Bytes(env.borrow_place("text").unwrap()),
            start: 0,
            end: 1,
        };
        assert_eq!(before.get(0), Some(Value::UInt8(65)));
        assert_eq!(after.get(0), Some(Value::UInt8(66)));
        env.pop_scope();
        assert!(!before.is_live() && !after.is_live());
    }

    #[test]
    fn a4_1df_hir_empty_and_forged_view_ranges_fail_closed() {
        let mut env = RuntimeEnv::new();
        env.insert("text".into(), Value::String("A".into()));
        let parent = SliceParent::Bytes(env.borrow_place("text").unwrap());
        let empty = SliceValue {
            parent: parent.clone(),
            start: 1,
            end: 1,
        };
        assert_eq!(empty.to_vec(), Some(vec![]));
        for (start, end) in [(2, 2), (1, 0), (0, usize::MAX)] {
            let view = SliceValue {
                parent: parent.clone(),
                start,
                end,
            };
            assert!(!view.is_live());
            assert_eq!(view.get(0), None);
            assert_eq!(view.to_vec(), None);
            assert_eq!(Value::Slice(view).to_string(), "<expired slice>");
        }
        drop(env);
        assert_eq!(empty.to_vec(), None);
    }

    #[test]
    fn a4_1df_hir_mutable_slot_replacement_invalidates_old_generation() {
        let mut env = RuntimeEnv::new();
        env.insert_var("text".into(), Value::String("A".into()));
        let old = SliceValue {
            parent: SliceParent::Bytes(env.borrow_place("text").unwrap()),
            start: 0,
            end: 1,
        };
        let alias = env.clone(); // the original mutable cell remains alive
        assert!(env.update("text", Value::String("B".into())));
        let fresh = SliceValue {
            parent: SliceParent::Bytes(alias.borrow_place("text").unwrap()),
            start: 0,
            end: 1,
        };
        assert!(!old.is_live());
        assert_eq!(old.get(0), None);
        assert_eq!(fresh.get(0), Some(Value::UInt8(66)));
        assert!(env.update("text", Value::String("A".into())));
        assert!(!old.is_live() && !fresh.is_live());
    }

    #[test]
    fn a4_1df_hir_projected_cow_detaches_every_array_edge() {
        let mut env = RuntimeEnv::new();
        let inner = Value::Array(Rc::new(RefCell::new(vec![
            Value::Int64(1),
            Value::Int64(2),
        ])));
        let root = Value::Array(Rc::new(RefCell::new(vec![inner])));
        env.insert_var("root".into(), root.clone());
        env.insert("snapshot".into(), root);
        let place = env.borrow_place("root").unwrap().index(0);
        let view = SliceValue {
            parent: SliceParent::Values(place.clone()),
            start: 0,
            end: 2,
        };
        assert!(place
            .mutate_array(false, |values| {
                values[0] = Value::Int64(7);
                Some(())
            })
            .is_some());
        assert_eq!(view.get(0), Some(Value::Int64(7)));
        let snapshot = env.borrow_place("snapshot").unwrap().index(0);
        assert_eq!(snapshot.array().unwrap().borrow()[0], Value::Int64(1));
        assert!(place
            .mutate_array(true, |values| {
                values[1] = Value::Int64(9);
                Some(())
            })
            .is_some());
        assert!(!view.is_live());
        let fresh = env.borrow_place("root").unwrap().index(0);
        assert_eq!(fresh.array().unwrap().borrow()[1], Value::Int64(9));
        assert_eq!(snapshot.array().unwrap().borrow()[1], Value::Int64(2));
    }
}
