//! Cult Host Interface. Source types and effects are checked before Wasm lowering.
use crate::types::{Effects, Signature, Type};
use std::rc::Rc;

#[derive(Debug, PartialEq, Eq)]
pub struct HostFunction {
    pub module: &'static str,
    pub field: &'static str,
    pub signature: Rc<Signature>,
}

const CONSOLE: &str = "cult_console_v1";
const OUTPUTS: &[(&str, Type)] = &[
    ("whisper_int32", Type::Int32),
    ("whisper_int64", Type::Int64),
    ("whisper_bool", Type::Bool),
];

pub fn lookup(module: &str, field: &str) -> Option<HostFunction> {
    if module != CONSOLE {
        return None;
    }
    let (field, input) = OUTPUTS.iter().find(|(name, _)| *name == field)?;
    Some(HostFunction {
        module: CONSOLE,
        field,
        signature: Rc::new(Signature {
            captures: vec![],
            params: vec![input.clone()],
            result: None,
            effects: Effects::Console,
        }),
    })
}
