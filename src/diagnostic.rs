use crate::source::Span;
use crate::types::{Effects, Type};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unused {
        name: String,
        declaration: Span,
    },
    UnusedLocal {
        name: String,
        declaration: Span,
    },
    InvalidToken(char),
    ExpectedSymbol(char),
    ExpectedSeparator,
    TrailingComma,
    ExpectedName,
    ExpectedStatement,
    ExpectedOperand,
    Undefined(String),
    UndefinedParameter(String),
    UndefinedFunction(String),
    Duplicate(String),
    InvalidInteger,
    OutOfRange(Type),
    TooDeep,
    TypeTooDeep,
    CaptureLimit,
    LayoutLimit,
    ExpectedFunc,
    EmptyCapture,
    CaptureClosure,
    InvalidCapture(String),
    CaptureRequired(String),
    DuplicateCapture(String),
    CaptureMismatch {
        name: String,
        expected: Type,
        found: Type,
    },
    UnusedCapture(String),
    MissingAnnotation,
    ExpectedType,
    BareInteger,
    ExpectedDecimal,
    ChainedComparison,
    DeclarationMismatch {
        expected: Type,
        found: Type,
    },
    OperandMismatch {
        expected: Type,
        found: Type,
    },
    ExpectedInteger,
    IfCondition(Type),
    BranchMismatch {
        expected: Type,
        found: Type,
    },
    MissingElse,
    ExpectedBoolLiteral,
    UnusedFunction {
        name: String,
        declaration: Span,
    },
    MissingReturnType,
    ReturnMismatch {
        expected: Type,
        found: Type,
    },
    NotCallable(String),
    ParameterNotCallable(String),
    DirectRelicCall,
    MissingEffects,
    UnknownEffect(String),
    ExpectedEffect,
    DuplicateEffect(&'static str),
    UndeclaredEffect(Effects),
    UnusedEffectfulLocal(String),
    UnusedEffectfulFunction(String),
    StartReference,
    ExpectedRequireFunc,
    ExpectedFrom,
    ReservedImport,
    UnknownHost(String),
    HostSignature {
        expected: Type,
        found: Type,
    },
    UnusedRequirement {
        name: String,
        declaration: Span,
    },
    MissingTarget,
    InvalidTarget(Type),
    RelicOperand,
    MissingParameterType,
    DuplicateParameter(String),
    ArgumentCount {
        name: String,
        expected: usize,
        found: usize,
    },
    ArgumentMismatch {
        name: String,
        position: usize,
        expected: Type,
        found: Type,
    },
    UnusedParameter(String),
    MissingStart,
    PrivateStart,
    ReservedStart,
    ExpectedExposeFunc,
    ReservedExport,
    ExportParameter(Type),
    ExportResult(Type),
    StartSignature,
    DuplicateStart,
    StartCall,
    TopLevelStatement,
    UnitType,
    StatementInExpression,
    ExpectedUnitStatement,
    DiscardedResult,
    GlobalEffect,
    GlobalLimit,
    UnusedUnitFunction(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub error: Error,
}

impl Diagnostic {
    pub fn render(&self, path: &Path, source: &str) -> String {
        let (code, message, help) = match &self.error {
            Error::Unused { name, .. } => (
                "E0001",
                format!("unused constant `{name}`"),
                "use the value or remove the declaration with `cult fix`",
            ),
            Error::UnusedLocal { name, .. } => (
                "E0001",
                format!("unused local constant `{name}`"),
                "use the value in a result or statement, or remove the declaration with `cult fix`",
            ),
            Error::InvalidToken(c) => (
                "E0002",
                format!("unexpected character `{}`", c.escape_debug()),
                "use ASCII names, decimal digits, or Cult punctuation: = ; : , ( ) { } -> + - == != < <= > >=",
            ),
            Error::ExpectedSymbol(symbol) => (
                "E0003",
                format!("expected `{symbol}`"),
                match symbol {
                    ';' => "end constants and call statements with a semicolon",
                    '=' => "use `const name: type = expression;`",
                    '{' | '}' => "enclose the body or block in braces",
                    _ => "balance parentheses around parameters, arguments and grouped expressions",
                },
            ),
            Error::ExpectedSeparator => (
                "E0003",
                "expected `,` or `)`".into(),
                "separate parameters or arguments with commas and end the list with `)`",
            ),
            Error::TrailingComma => (
                "E0003",
                "trailing comma".into(),
                "remove the comma before `)` or supply another item",
            ),
            Error::ExpectedName => (
                "E0003",
                "expected a declaration name".into(),
                "choose a non-reserved name starting with a letter or `_`",
            ),
            Error::ExpectedStatement => (
                "E0003",
                "expected `const`, `func`, `expose func` or `require func`".into(),
                "end constants and requirements with `;` and function bodies with `}`",
            ),
            Error::ExpectedOperand => (
                "E0003",
                "expected an expression".into(),
                "provide a value such as `true`, `int64(1)` or `a + int32(5)`",
            ),
            Error::Undefined(name) => (
                "E0004",
                format!("undefined constant `{name}`"),
                "check the spelling or declare the constant before this use",
            ),
            Error::UndefinedParameter(name) => (
                "E0004",
                format!("undefined parameter or constant `{name}`"),
                "check the spelling and scope or declare the name before this use",
            ),
            Error::UndefinedFunction(name) => (
                "E0004",
                format!("undefined function `{name}`"),
                "declare the function before this call; use `require func` for host functions",
            ),
            Error::Duplicate(name) => (
                "E0005",
                format!("duplicate name `{name}`"),
                "choose a unique name within this scope; parameters share the function body scope",
            ),
            Error::InvalidInteger => (
                "E0006",
                "invalid integer literal".into(),
                "use decimal digits without separators or suffixes",
            ),
            Error::OutOfRange(ty) => (
                "E0007",
                format!("integer literal outside the {ty} range"),
                match ty {
                    Type::Int32 => "use a value from -2147483648 to 2147483647",
                    Type::Int64 => "use a value from -9223372036854775808 to 9223372036854775807",
                    Type::Bool | Type::Func(_) => unreachable!(),
                },
            ),
            Error::TooDeep => (
                "E0008",
                "expression nested too deeply".into(),
                "split the expression into smaller declarations",
            ),
            Error::TypeTooDeep => (
                "E0008",
                "function type nested too deeply".into(),
                "use at most 64 nested function types in an annotation",
            ),
            Error::CaptureLimit => (
                "E0008",
                "closure environment too large".into(),
                "use at most 256 captures per closure",
            ),
            Error::LayoutLimit => (
                "E0008",
                "function layout too large".into(),
                "use at most 1000 parameter components and 50000 total local slots including parameters",
            ),
            Error::ExpectedFunc => (
                "E0003",
                "expected `func` after closure captures".into(),
                "write `closure(...) func(...) -> result`",
            ),
            Error::EmptyCapture => (
                "E0047",
                "a closure requires at least one capture".into(),
                "use a named helper and a plain `func` type for an empty environment",
            ),
            Error::CaptureClosure => (
                "E0047",
                "cannot capture a closure".into(),
                "capture a scalar or a noncapturing function by value",
            ),
            Error::InvalidCapture(name) => (
                "E0047",
                format!("cannot capture `{name}`: expected a visible local or parameter"),
                "capture an existing local binding by value; use earlier globals and functions directly",
            ),
            Error::DuplicateCapture(name) => (
                "E0047",
                format!("duplicate capture `{name}`"),
                "list each captured name exactly once",
            ),
            Error::CaptureRequired(name) => (
                "E0048",
                format!("outer binding `{name}` requires an explicit capture"),
                "list the name and type in each intervening closure's capture list",
            ),
            Error::CaptureMismatch {
                name,
                expected,
                found,
            } => (
                "E0049",
                format!(
                    "capture `{name}` declared as `{expected}` but outer binding has type `{found}`"
                ),
                "match the type of the nearest binding exactly",
            ),
            Error::UnusedCapture(name) => (
                "E0050",
                format!("unused capture `{name}`"),
                "use the capture in the result or update the capture list and closure types manually",
            ),
            Error::MissingAnnotation => (
                "E0009",
                "missing constant type annotation".into(),
                "declare the type after the name, e.g. `const n: int64 = int64(10);`",
            ),
            Error::ExpectedType => (
                "E0010",
                "expected a supported type".into(),
                "use `int32`, `int64`, `bool` or an explicit function type such as `func(bool) -> bool effects()`",
            ),
            Error::BareInteger => (
                "E0011",
                "integer literal needs an explicit width".into(),
                "write `int32(123)` or `int64(123)` even when the declaration has a type",
            ),
            Error::ExpectedDecimal => (
                "E0012",
                "expected a single signed decimal literal".into(),
                "use `int32(123)` or `int64(-123)`; casts and expressions inside literals are forbidden",
            ),
            Error::ChainedComparison => (
                "E0013",
                "chained comparison".into(),
                "parenthesize separate comparisons or bind their bool results to constants",
            ),
            Error::DeclarationMismatch { expected, found } => (
                "E0014",
                format!("constant declared as `{expected}` but initializer has type `{found}`"),
                "match the declaration and initializer types exactly; there are no implicit conversions",
            ),
            Error::OperandMismatch { expected, found } => (
                "E0015",
                format!("expected operand of type `{expected}`, found `{found}`"),
                "use operands of the same type and integer width",
            ),
            Error::ExpectedInteger => (
                "E0016",
                "expected an integer operand, found `bool`".into(),
                "use `int32` or `int64` for arithmetic and ordering; bool supports only `==` and `!=`",
            ),
            Error::IfCondition(found) => (
                "E0017",
                format!("expected a `bool` condition, found `{found}`"),
                "use a boolean or an explicit comparison such as `n != int32(0)`",
            ),
            Error::BranchMismatch { expected, found } => (
                "E0018",
                format!("`if` branch has type `{expected}` but `else` branch has type `{found}`"),
                "make both branches produce the same type and integer width",
            ),
            Error::MissingElse => (
                "E0019",
                "expected `else` after `if` branch".into(),
                "provide both values: `if condition { value } else { other }`",
            ),
            Error::ExpectedBoolLiteral => (
                "E0020",
                "expected a boolean literal".into(),
                "write `true` or `false`; `bool` is a declaration type",
            ),
            Error::UnusedFunction { name, .. } => (
                "E0021",
                format!("unused function `{name}`"),
                "use the result or remove the declaration with `cult fix`",
            ),
            Error::MissingReturnType => (
                "E0022",
                "missing explicit function return type".into(),
                "write `->` followed by the result type after the parameter list",
            ),
            Error::ReturnMismatch { expected, found } => (
                "E0023",
                format!("function declares `{expected}` but its body has type `{found}`"),
                "match the body and return types exactly; there are no implicit conversions",
            ),
            Error::NotCallable(name) => (
                "E0024",
                format!("constant `{name}` cannot be called"),
                "read the constant without parentheses or rename it if it hides a function",
            ),
            Error::ParameterNotCallable(name) => (
                "E0024",
                format!("parameter `{name}` cannot be called"),
                "read the parameter without parentheses or rename it if it hides a function",
            ),
            Error::DirectRelicCall => (
                "E0024",
                "only named functions can be called directly".into(),
                "use `invoke(target, arguments...)` for a function relic, or `invoke(target)` for zero arguments",
            ),
            Error::MissingEffects => (
                "E0051",
                "missing effect declaration".into(),
                "write `effects()` or list the allowed effects, e.g. `effects(console, graphics)`, after the result type",
            ),
            Error::UnknownEffect(name) => (
                "E0052",
                format!("unknown effect `{name}`"),
                "supported effects are `console` and `graphics`",
            ),
            Error::ExpectedEffect => (
                "E0052",
                "expected an effect name".into(),
                "supported effects are `console` and `graphics`",
            ),
            Error::DuplicateEffect(name) => (
                "E0053",
                format!("duplicate effect `{name}`"),
                "list each effect only once",
            ),
            Error::UndeclaredEffect(missing) => (
                "E0054",
                match *missing {
                    Effects::CONSOLE | Effects::GRAPHICS => {
                        format!("operation requires undeclared effect `{}`", missing.names())
                    }
                    _ => "operation requires undeclared effects `console` and `graphics`".into(),
                },
                "add the missing effects to the enclosing function or closure",
            ),
            Error::UnusedEffectfulLocal(name) => (
                "E0001",
                format!("unused local constant `{name}`"),
                "review manually; the initializer may have effects",
            ),
            Error::StartReference => (
                "E0025",
                "entry function `start` cannot be used as a function relic".into(),
                "only the host can call `start`; use a helper as the target",
            ),
            Error::ExpectedRequireFunc => (
                "E0003",
                "expected `func` after `require`".into(),
                "only top-level host functions can be required",
            ),
            Error::ExpectedFrom => (
                "E0003",
                "expected `from` after the host signature".into(),
                "end the requirement with `from module.field;`",
            ),
            Error::ReservedImport => (
                "E0059",
                "`import` is reserved for future Cult modules".into(),
                "use `require func` to request a host function",
            ),
            Error::UnknownHost(target) => (
                "E0060",
                format!("unsupported host function `{target}`"),
                "check the versioned module and field in the Cult Host Interface",
            ),
            Error::HostSignature { expected, found } => (
                "E0061",
                format!("host signature mismatch: expected `{expected}`, found `{found}`"),
                "match the host parameter types, result and effects exactly",
            ),
            Error::UnusedRequirement { name, .. } => (
                "E0062",
                format!("unused requirement `{name}`"),
                "use the host function or remove the requirement with `cult fix`",
            ),
            Error::MissingTarget => (
                "E0045",
                "`invoke` needs a target".into(),
                "supply a function relic followed by its arguments",
            ),
            Error::InvalidTarget(ty) => (
                "E0045",
                format!("`invoke` expects a function relic as its target, found `{ty}`"),
                "use a function name or an expression with a function type",
            ),
            Error::RelicOperand => (
                "E0046",
                "operators cannot be applied to function relics".into(),
                "use `invoke` to obtain a scalar operand",
            ),
            Error::MissingParameterType => (
                "E0029",
                "missing parameter type annotation".into(),
                "declare each parameter as `name: type`, for example `n: int32`",
            ),
            Error::DuplicateParameter(name) => (
                "E0030",
                format!("duplicate parameter `{name}`"),
                "choose a unique name for each parameter of this function",
            ),
            Error::ArgumentCount {
                name,
                expected,
                found,
            } => (
                "E0031",
                format!("wrong argument count for `{name}`: expected {expected}, found {found}"),
                "supply one argument per parameter in declaration order",
            ),
            Error::ArgumentMismatch {
                name,
                position,
                expected,
                found,
            } => (
                "E0032",
                format!("argument {position} to `{name}` expects `{expected}`, found `{found}`"),
                "match the parameter type exactly; there are no implicit conversions",
            ),
            Error::UnusedParameter(name) => (
                "E0033",
                format!("unused parameter `{name}`"),
                "use the parameter in the body or update the declaration and all calls manually",
            ),
            Error::UnusedEffectfulFunction(name) => (
                "E0021",
                format!("unused function `{name}`"),
                "review functions declaring effects manually before removal",
            ),
            Error::UnusedUnitFunction(name) => (
                "E0021",
                format!("unused function `{name}`"),
                "call this unit helper from a reachable unit body or remove it manually",
            ),
            Error::MissingStart => (
                "E0034",
                "missing entry function `start`".into(),
                "declare `expose func start() -> unit effects(console) { ... }`; migrate `func main` to `expose func start`",
            ),
            Error::PrivateStart => (
                "E0055",
                "entry function `start` requires `expose`".into(),
                "write `expose func start` so the host can call it",
            ),
            Error::ReservedStart => (
                "E0056",
                "`start` is reserved for the entry function".into(),
                "choose another name for this binding",
            ),
            Error::ExpectedExposeFunc => (
                "E0057",
                "expected `func` after `expose`".into(),
                "only top-level functions can be exposed",
            ),
            Error::ReservedExport => (
                "E0059",
                "`export` is reserved for future Cult modules".into(),
                "use `expose func` to make a function available to the host",
            ),
            Error::ExportParameter(ty) => (
                "E0058",
                format!("export parameter type `{ty}` has no stable host ABI yet"),
                "use `int32`, `int64` or `bool`, or keep the function private",
            ),
            Error::ExportResult(ty) => (
                "E0058",
                format!("export result type `{ty}` has no stable host ABI yet"),
                "return `int32`, `int64`, `bool` or `unit`, or keep the function private",
            ),
            Error::StartSignature => (
                "E0035",
                "invalid signature for `start`".into(),
                "use `expose func start() -> unit effects(console) { ... }` with no parameters",
            ),
            Error::DuplicateStart => (
                "E0036",
                "multiple entry functions named `start`".into(),
                "keep exactly one `expose func start() -> unit effects(console)` and rename other helpers",
            ),
            Error::StartCall => (
                "E0037",
                "only the host can call `start`".into(),
                "move shared statements into an earlier unit helper",
            ),
            Error::TopLevelStatement => (
                "E0038",
                "executable statement at top level".into(),
                "move this statement into `expose func start() -> unit effects(console) { ... }`",
            ),
            Error::UnitType => (
                "E0039",
                "`unit` is only a function return type".into(),
                "use a scalar or function type for values",
            ),
            Error::StatementInExpression => (
                "E0040",
                "statement where a value expression is required".into(),
                "use unit calls only as statements in a `unit` body",
            ),
            Error::ExpectedUnitStatement => (
                "E0041",
                "expected a statement in a `unit` body".into(),
                "use `const` or a unit call, each ending in `;`",
            ),
            Error::DiscardedResult => (
                "E0042",
                "cannot discard a function result".into(),
                "use the result in an expression",
            ),
            Error::GlobalEffect => (
                "E0043",
                "global initializer must be a pure expression".into(),
                "only call value functions with `effects()`; move effectful calls into a function declaring those effects",
            ),
            Error::GlobalLimit => (
                "E0044",
                "global evaluation limit exceeded".into(),
                "simplify the initializer or move the computation into `start`",
            ),
        };
        let (line, column) = self.span.line_column(source);
        let (text, marker) = self.span.snippet(source);
        let gutter = " ".repeat(line.to_string().len());
        format!(
            "error[{code}]: {message}\n --> {}:{line}:{column}\n{gutter} |\n{line} | {text}\n{gutter} | {marker}\n{gutter} = help: {help}",
            path.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_diagnostics_name_the_duplicate_or_missing_effects() {
        for (effects, message) in [
            (
                "graphics,console,graphics",
                "E0053]: duplicate effect `graphics`",
            ),
            (
                "console",
                "E0054]: operation requires undeclared effect `graphics`",
            ),
            (
                "graphics",
                "E0054]: operation requires undeclared effect `console`",
            ),
            (
                "",
                "E0054]: operation requires undeclared effects `console` and `graphics`",
            ),
        ] {
            let source = format!(
                "func f()->unit effects(graphics,console){{}}
                expose func start()->unit effects({effects}){{f();}}"
            );
            let d = &crate::check(&source).unwrap_err()[0];
            assert!(d.render(Path::new("test.cult"), &source).contains(message));
        }
    }

    #[test]
    fn higher_order_argument_diagnostic_names_the_source_signatures() {
        let source = "func b(f:func(bool)->bool effects())->bool effects(){invoke(f,true)}
                      func accept(g:func(func(int32)->int32 effects())->bool effects())->bool effects(){true}
                      require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(invoke(accept,b));}";
        let errors = crate::check(source).unwrap_err();
        let text = errors[0].render(Path::new("test.cult"), source);
        assert!(text.starts_with("error[E0032]: argument 1 to `invoke` expects `func(func(int32) -> int32 effects()) -> bool effects()`, found `func(func(bool) -> bool effects()) -> bool effects()`"));
        assert_eq!(errors[0].span.start, source.rfind("b)").unwrap());
        assert_eq!(errors[0].span.end, errors[0].span.start + 1);
    }

    #[test]
    fn unused_local_points_at_the_name_and_suggests_a_pure_result() {
        let source = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({\r\n\tconst old:bool=true;\r\n\tfalse\r\n});}";
        let errors = crate::check(source).unwrap_err();
        assert_eq!(
            errors[0].render(Path::new("test.cult"), source),
            concat!(
                "error[E0001]: unused local constant `old`\n",
                " --> test.cult:2:8\n",
                "  |\n",
                "2 | \tconst old:bool=true;\n",
                "  | \t      ^^^\n",
                "  = help: use the value in a result or statement, or remove the declaration with `cult fix`"
            )
        );
    }

    #[test]
    fn missing_result_highlights_the_closing_brace_or_eof() {
        for tail in ["}", ""] {
            let source = format!("func f()->bool effects(){{const x:bool=true;\n  {tail}");
            let errors = crate::check(&source).unwrap_err();
            let text = errors[0].render(Path::new("test.cult"), &source);
            assert!(text.starts_with("error[E0003]: expected an expression\n --> test.cult:2:3\n"));
            assert!(text.contains(&format!("2 |   {tail}\n  |   ^\n")));
        }
    }

    #[test]
    fn typed_errors_keep_their_public_codes() {
        use Error::*;
        let span = Span { start: 0, end: 1 };
        for (error, code) in [
            (
                Unused {
                    name: "x".into(),
                    declaration: span,
                },
                "E0001",
            ),
            (InvalidToken('*'), "E0002"),
            (ExpectedSymbol(';'), "E0003"),
            (ExpectedSeparator, "E0003"),
            (TrailingComma, "E0003"),
            (ExpectedName, "E0003"),
            (ExpectedStatement, "E0003"),
            (ExpectedOperand, "E0003"),
            (Undefined("x".into()), "E0004"),
            (UndefinedParameter("x".into()), "E0004"),
            (UndefinedFunction("x".into()), "E0004"),
            (Duplicate("x".into()), "E0005"),
            (InvalidInteger, "E0006"),
            (OutOfRange(Type::Int32), "E0007"),
            (OutOfRange(Type::Int64), "E0007"),
            (TooDeep, "E0008"),
            (MissingAnnotation, "E0009"),
            (ExpectedType, "E0010"),
            (BareInteger, "E0011"),
            (ExpectedDecimal, "E0012"),
            (ChainedComparison, "E0013"),
            (
                DeclarationMismatch {
                    expected: Type::Bool,
                    found: Type::Int32,
                },
                "E0014",
            ),
            (
                OperandMismatch {
                    expected: Type::Int32,
                    found: Type::Int64,
                },
                "E0015",
            ),
            (ExpectedInteger, "E0016"),
            (IfCondition(Type::Int64), "E0017"),
            (
                BranchMismatch {
                    expected: Type::Int64,
                    found: Type::Bool,
                },
                "E0018",
            ),
            (MissingElse, "E0019"),
            (ExpectedBoolLiteral, "E0020"),
            (
                UnusedFunction {
                    name: "x".into(),
                    declaration: span,
                },
                "E0021",
            ),
            (MissingReturnType, "E0022"),
            (
                ReturnMismatch {
                    expected: Type::Bool,
                    found: Type::Int32,
                },
                "E0023",
            ),
            (NotCallable("x".into()), "E0024"),
            (ParameterNotCallable("x".into()), "E0024"),
            (TypeTooDeep, "E0008"),
            (DirectRelicCall, "E0024"),
            (MissingEffects, "E0051"),
            (UnknownEffect("x".into()), "E0052"),
            (ExpectedEffect, "E0052"),
            (DuplicateEffect("graphics"), "E0053"),
            (UndeclaredEffect(Effects::GRAPHICS), "E0054"),
            (UnusedEffectfulLocal("x".into()), "E0001"),
            (UnusedEffectfulFunction("x".into()), "E0021"),
            (StartReference, "E0025"),
            (ReservedImport, "E0059"),
            (ExpectedRequireFunc, "E0003"),
            (ExpectedFrom, "E0003"),
            (UnknownHost("a.b".into()), "E0060"),
            (
                HostSignature {
                    expected: Type::Bool,
                    found: Type::Int32,
                },
                "E0061",
            ),
            (
                UnusedRequirement {
                    name: "x".into(),
                    declaration: Span { start: 0, end: 1 },
                },
                "E0062",
            ),
            (MissingTarget, "E0045"),
            (InvalidTarget(Type::Int32), "E0045"),
            (RelicOperand, "E0046"),
            (MissingParameterType, "E0029"),
            (DuplicateParameter("x".into()), "E0030"),
            (
                ArgumentCount {
                    name: "f".into(),
                    expected: 2,
                    found: 1,
                },
                "E0031",
            ),
            (
                ArgumentMismatch {
                    name: "f".into(),
                    position: 1,
                    expected: Type::Int32,
                    found: Type::Bool,
                },
                "E0032",
            ),
            (UnusedParameter("_x".into()), "E0033"),
            (UnusedUnitFunction("x".into()), "E0021"),
            (MissingStart, "E0034"),
            (PrivateStart, "E0055"),
            (ReservedStart, "E0056"),
            (ExpectedExposeFunc, "E0057"),
            (ExportParameter(Type::Bool), "E0058"),
            (ExportResult(Type::Bool), "E0058"),
            (ReservedExport, "E0059"),
            (StartSignature, "E0035"),
            (DuplicateStart, "E0036"),
            (StartCall, "E0037"),
            (TopLevelStatement, "E0038"),
            (UnitType, "E0039"),
            (StatementInExpression, "E0040"),
            (ExpectedUnitStatement, "E0041"),
            (DiscardedResult, "E0042"),
            (GlobalEffect, "E0043"),
            (GlobalLimit, "E0044"),
        ] {
            let text = Diagnostic { span, error }.render(Path::new("test.cult"), "x");
            assert!(text.starts_with(&format!("error[{code}]: ")), "{text}");
            assert!(text.contains("= help: "));
        }
    }

    #[test]
    fn mismatch_highlights_the_whole_argument_and_names_its_position() {
        let source = "func f(a:bool,b:int64)->int64 effects(){if a{b}else{-b}} require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){\nwhisper(f(true, (int32(3) + int32(4))));\n}";
        let errors = crate::check(source).unwrap_err();
        assert_eq!(
            errors[0].render(Path::new("test.cult"), source),
            concat!(
                "error[E0032]: argument 2 to `f` expects `int64`, found `int32`\n",
                " --> test.cult:2:17\n",
                "  |\n",
                "2 | whisper(f(true, (int32(3) + int32(4))));\n",
                "  |                 ^^^^^^^^^^^^^^^^^^^^^\n",
                "  = help: match the parameter type exactly; there are no implicit conversions"
            )
        );
    }

    #[test]
    fn unused_function_highlights_only_the_name_and_suggests_fix() {
        let source =
            "func old() -> bool effects() { false }\nexpose func start()->unit effects(console){}";
        let errors = crate::check(source).unwrap_err();
        assert_eq!(
            errors[0].render(Path::new("test.cult"), source),
            concat!(
                "error[E0021]: unused function `old`\n",
                " --> test.cult:1:6\n",
                "  |\n",
                "1 | func old() -> bool effects() { false }\n",
                "  |      ^^^\n",
                "  = help: use the result or remove the declaration with `cult fix`"
            )
        );
    }

    #[test]
    fn render_aligns_tabs_and_two_digit_line_numbers_on_crlf_input() {
        let source = "expose func start()->unit effects(console){".to_string()
            + &"\r\n".repeat(9)
            + "\twhisper(missing);\r\n}";
        let diagnostic = Diagnostic {
            span: Span { start: 70, end: 77 },
            error: Error::Undefined("missing".into()),
        };
        assert_eq!(
            diagnostic.render(Path::new("test.cult"), &source),
            concat!(
                "error[E0004]: undefined constant `missing`\n",
                " --> test.cult:10:10\n",
                "   |\n",
                "10 | \twhisper(missing);\n",
                "   | \t        ^^^^^^^\n",
                "   = help: check the spelling or declare the constant before this use"
            )
        );
    }
}
