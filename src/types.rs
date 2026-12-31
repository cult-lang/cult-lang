use std::fmt;
use std::rc::Rc;

/// Source-level set. Declaration order never enters signature equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects(u8);

impl Effects {
    pub const EMPTY: Self = Self(0);
    pub const CONSOLE: Self = Self(1);
    pub const GRAPHICS: Self = Self(2);

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn names(self) -> &'static str {
        match self {
            Self::EMPTY => "",
            Self::CONSOLE => "console",
            Self::GRAPHICS => "graphics",
            _ => "console, graphics",
        }
    }
}

impl fmt::Display for Effects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "effects({})", self.names())
    }
}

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
    /// `None` is the explicit `unit` result.
    pub result: Option<Type>,
    pub effects: Effects,
}

impl Type {
    pub fn is_host_scalar(&self) -> bool {
        matches!(self, Self::Int32 | Self::Int64 | Self::Bool)
    }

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
                match &sig.result {
                    Some(ty) => write!(f, ") -> {ty}")?,
                    None => f.write_str(") -> unit")?,
                }
                write!(f, " {}", sig.effects)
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
    fn effect_inclusion_is_distinct_from_nested_signature_equality() {
        use super::Effects;
        let (empty, console, graphics) = (Effects::EMPTY, Effects::CONSOLE, Effects::GRAPHICS);
        let both = console.union(graphics);
        assert_eq!(both, graphics.union(console));
        assert_eq!(both.to_string(), "effects(console, graphics)");
        for set in [empty, console, graphics, both] {
            assert_eq!(set.without(both), empty);
            assert_eq!(set.without(set), empty);
            assert_eq!(set.without(empty), set);
        }
        assert_eq!(both.without(console), graphics);
        assert_eq!(both.without(graphics), console);
        let callable = |effects, captures| {
            Func(
                Signature {
                    effects,
                    captures,
                    params: vec![],
                    result: None,
                }
                .into(),
            )
        };
        let pure = callable(empty, vec![]);
        let output = callable(console, vec![]);
        assert_ne!(pure, output);
        assert_eq!(output.to_string(), "func() -> unit effects(console)");
        assert_ne!(callable(empty, vec![pure]), callable(empty, vec![output]));
        assert_ne!(callable(graphics, vec![Bool]), callable(both, vec![Bool]));
    }

    #[test]
    fn closure_layout_is_ordered_and_compared_before_lowering() {
        let callable = |captures| {
            Func(
                Signature {
                    effects: crate::types::Effects::EMPTY,
                    captures,
                    params: vec![Bool],
                    result: Some(Int64),
                }
                .into(),
            )
        };
        let ty = callable(vec![Int32, Bool, callable(vec![])]);
        assert!([Int32, Int64, Bool].iter().all(super::Type::is_host_scalar));
        assert!(!callable(vec![]).is_host_scalar());
        assert!(!ty.is_host_scalar());
        assert_eq!(ty.width(), 4);
        assert_eq!(
            ty.to_string(),
            "closure(int32, bool, func(bool) -> int64 effects()) func(bool) -> int64 effects()"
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
            effects: crate::types::Effects::EMPTY,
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
                    effects: crate::types::Effects::EMPTY,
                    captures: vec![],
                    params: vec![arg],
                    result: Some(Int64),
                }
                .into(),
            );
            Func(
                Signature {
                    effects: crate::types::Effects::EMPTY,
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
            "func(func(int32) -> int64 effects(), bool) -> func(int32) -> int64 effects() effects()"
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
