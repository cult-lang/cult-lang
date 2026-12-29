use std::fmt;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Int32,
    Int64,
    Bool,
    /// Structural source signature, including the ordered environment.
    Func(Rc<Signature>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Signature {
    pub captures: Vec<Type>,
    pub params: Vec<Type>,
    /// `None` is the explicit `unit` result, allowed only on declarations.
    pub result: Option<Type>,
}

impl Type {
    pub fn captures(&self) -> &[Type] {
        match self {
            Type::Func(sig) => &sig.captures,
            _ => &[],
        }
    }

    /// First the scalar or callable slot, then one component per capture.
    pub fn components(&self) -> impl Iterator<Item = &Type> {
        std::iter::once(self).chain(self.captures())
    }

    pub fn width(&self) -> u32 {
        1 + self.captures().len() as u32
    }
}

impl Signature {
    pub const MAX_INPUTS: u32 = 1000;

    pub fn inputs(&self) -> impl Iterator<Item = &Type> {
        self.captures
            .iter()
            .chain(self.params.iter().flat_map(Type::components))
    }
}

fn type_list(f: &mut fmt::Formatter<'_>, types: &[Type]) -> fmt::Result {
    for (i, ty) in types.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{ty}")?;
    }
    Ok(())
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int32 => f.write_str("int32"),
            Self::Int64 => f.write_str("int64"),
            Self::Bool => f.write_str("bool"),
            Self::Func(sig) => {
                if !sig.captures.is_empty() {
                    f.write_str("closure(")?;
                    type_list(f, &sig.captures)?;
                    f.write_str(") ")?;
                }
                f.write_str("func(")?;
                type_list(f, &sig.params)?;
                write!(f, ") -> {}", sig.result.as_ref().expect("pure signature"))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Literal {
    Int32(i32),
    Int64(i64),
    Bool(bool),
}

impl Literal {
    pub fn ty(self) -> Type {
        match self {
            Self::Int32(_) => Type::Int32,
            Self::Int64(_) => Type::Int64,
            Self::Bool(_) => Type::Bool,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Add,
    Sub,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Operator {
    /// Both operands must have this exact type. Only equality accepts bool.
    pub fn result(self, operand: &Type) -> Option<Type> {
        if matches!(operand, Type::Func(_)) {
            return None;
        }
        match self {
            Self::Eq | Self::Ne => Some(Type::Bool),
            _ if *operand == Type::Bool => None,
            Self::Add | Self::Sub => Some(operand.clone()),
            Self::Lt | Self::Le | Self::Gt | Self::Ge => Some(Type::Bool),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Literal, Operator::*, Signature, Type::*};

    #[test]
    fn closure_layout_is_ordered_and_compared_before_lowering() {
        let callable = |captures| {
            Func(
                Signature {
                    captures,
                    params: vec![Bool],
                    result: Some(Int64),
                }
                .into(),
            )
        };
        let ty = callable(vec![Int32, Bool, callable(vec![])]);
        assert_eq!(ty.width(), 4);
        assert_eq!(
            ty.to_string(),
            "closure(int32, bool, func(bool) -> int64) func(bool) -> int64"
        );
        assert_eq!(ty, callable(vec![Int32, Bool, callable(vec![])]));
        assert_ne!(ty, callable(vec![Bool, Int32, callable(vec![])]));
        assert_ne!(ty, callable(vec![Int32, Bool, Int32]));
        assert_ne!(ty, callable(vec![]));
        assert_eq!(Eq.result(&ty), None);
    }

    #[test]
    fn signatures_distinguish_source_types_order_arity_and_result() {
        let signature = |params, result| Signature {
            captures: vec![],
            params,
            result,
        };
        let original = signature(vec![Bool, Int32], Some(Bool));
        assert_ne!(original, signature(vec![Int32, Bool], Some(Bool)));
        assert_ne!(original, signature(vec![Bool], Some(Bool)));
        assert_ne!(original, signature(vec![Bool, Int32], Some(Int32)));
        assert_ne!(original, signature(vec![Bool, Int32], None));
    }

    #[test]
    fn callable_types_compare_structurally_and_have_no_operators() {
        let nested = |arg| {
            let inner = Func(
                Signature {
                    captures: vec![],
                    params: vec![arg],
                    result: Some(Int64),
                }
                .into(),
            );
            Func(
                Signature {
                    captures: vec![],
                    params: vec![inner.clone(), Bool],
                    result: Some(inner),
                }
                .into(),
            )
        };
        let ty = nested(Int32);
        assert_eq!(ty, nested(Int32));
        assert_ne!(ty, nested(Bool));
        assert_eq!(
            ty.to_string(),
            "func(func(int32) -> int64, bool) -> func(int32) -> int64"
        );
        for op in [Add, Sub, Eq, Ne, Lt, Le, Gt, Ge] {
            assert_eq!(op.result(&ty), None);
        }
    }

    #[test]
    fn literal_result_types_have_distinct_source_names() {
        for (value, result, name) in [
            (Literal::Int32(1), Int32, "int32"),
            (Literal::Int64(1), Int64, "int64"),
            (Literal::Bool(true), Bool, "bool"),
        ] {
            assert_eq!(value.ty(), result);
            assert_eq!(result.to_string(), name);
        }
    }

    #[test]
    fn operator_results_preserve_width_or_produce_bool() {
        for ty in [Int32, Int64, Bool] {
            for op in [Eq, Ne] {
                assert_eq!(op.result(&ty), Some(Bool));
            }
            for op in [Lt, Le, Gt, Ge] {
                assert_eq!(op.result(&ty), (ty != Bool).then_some(Bool));
            }
            for op in [Add, Sub] {
                assert_eq!(op.result(&ty), (ty != Bool).then_some(ty.clone()));
            }
        }
    }
}
