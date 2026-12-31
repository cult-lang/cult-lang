//! Cult Host Interface. Source types and effects are checked before Wasm lowering.
use crate::types::Type::{Bool, Int32, Int64};
use crate::types::{Effects, Signature, Type};
use std::rc::Rc;

#[derive(Debug, PartialEq, Eq)]
pub struct HostFunction {
    pub module: &'static str,
    pub field: &'static str,
    pub signature: Rc<Signature>,
}

// Each v1 module has one exact effect. The result is None for unit.
type Field = (&'static str, &'static [Type], Option<Type>);
const CONSOLE: &[Field] = &[
    ("whisper_int32", &[Int32], None),
    ("whisper_int64", &[Int64], None),
    ("whisper_bool", &[Bool], None),
];
const GRAPHICS: &[Field] = &[
    ("clear", &[Int32], None),
    ("fill_rect", &[Int32, Int32, Int32, Int32, Int32], None),
    ("get_width", &[], Some(Int32)),
    ("get_height", &[], Some(Int32)),
];

pub fn lookup(module: &str, field: &str) -> Option<HostFunction> {
    let (module, effects, fields) = [
        ("cult_console_v1", Effects::CONSOLE, CONSOLE),
        ("cult_graphics_v1", Effects::GRAPHICS, GRAPHICS),
    ]
    .into_iter()
    .find(|(name, ..)| *name == module)?;
    let (field, params, result) = fields.iter().find(|(name, ..)| *name == field)?;
    Some(HostFunction {
        module,
        field,
        signature: Rc::new(Signature {
            captures: vec![],
            params: params.to_vec(),
            result: result.clone(),
            effects,
        }),
    })
}
