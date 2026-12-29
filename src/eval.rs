//! Interpret checked scalar operations only. Globals are already literals.
use crate::analysis::{Function, Op};
use crate::types::{Literal, Operator};

pub const BUDGET: usize = 1_000_000;
const MAX_CALLS: usize = 64;

pub fn evaluate(
    ops: &[Op],
    locals: usize,
    functions: &[Function],
    fuel: &mut usize,
) -> Option<Literal> {
    frame(ops, locals, &[], functions, fuel, 0)
}

fn frame(
    ops: &[Op],
    local_count: usize,
    params: &[Literal],
    functions: &[Function],
    fuel: &mut usize,
    depth: usize,
) -> Option<Literal> {
    if depth > MAX_CALLS {
        return None;
    }
    // Charge before allocation, including the work of scanning skipped arms.
    *fuel = fuel.checked_sub(ops.len() + local_count)?;
    let mut locals = vec![None; local_count];
    let mut stack = Vec::new();
    let mut skip = 0;
    for op in ops {
        if skip > 0 {
            match op {
                Op::If(_) => skip += 1,
                Op::Else if skip == 1 => skip = 0,
                Op::End => skip -= 1,
                _ => {}
            }
            continue;
        }
        match *op {
            Op::Literal(value) => stack.push(value),
            Op::Parameter(i) => stack.push(params[i as usize]),
            Op::Bind(i) => locals[i as usize] = Some(stack.pop()?),
            Op::Read(i) => stack.push(locals[i as usize]?),
            Op::Binary(op, _) => {
                let right = stack.pop()?;
                let left = stack.pop()?;
                stack.push(binary(op, left, right));
            }
            Op::If(_) => {
                if stack.pop()? == Literal::Bool(false) {
                    skip = 1;
                }
            }
            Op::Else => skip = 1,
            Op::End => {}
            Op::Call(i) => {
                let f = &functions[i as usize];
                f.signature.result?;
                let base = stack.len() - f.signature.params.len();
                let result = frame(
                    &f.ops,
                    f.locals.len(),
                    &stack[base..],
                    functions,
                    fuel,
                    depth + 1,
                )?;
                stack.truncate(base);
                stack.push(result);
            }
            Op::Whisper(_) => return None,
        }
    }
    debug_assert_eq!(stack.len(), 1);
    stack.pop()
}

fn binary(op: Operator, left: Literal, right: Literal) -> Literal {
    use Literal::*;
    use Operator::*;
    // Operands have the same checked type. Sign-extend for ordering and
    // truncate arithmetic back to the original width after wrapping.
    let number = |value| match value {
        Int32(n) => i64::from(n),
        Int64(n) => n,
        Bool(b) => i64::from(b),
    };
    let (a, b) = (number(left), number(right));
    match op {
        Add | Sub => {
            let n = if op == Add {
                a.wrapping_add(b)
            } else {
                a.wrapping_sub(b)
            };
            if matches!(left, Int32(_)) {
                Int32(n as i32)
            } else {
                Int64(n)
            }
        }
        Eq => Bool(a == b),
        Ne => Bool(a != b),
        Lt => Bool(a < b),
        Le => Bool(a <= b),
        Gt => Bool(a > b),
        Ge => Bool(a >= b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check;
    use crate::diagnostic::Error;
    use crate::types::{Literal::*, Type};

    #[test]
    fn signed_comparisons_and_wrapping_match_both_widths() {
        use Operator::*;
        for (low, high, one) in [
            (Int32(i32::MIN), Int32(i32::MAX), Int32(1)),
            (Int64(i64::MIN), Int64(i64::MAX), Int64(1)),
        ] {
            assert_eq!(binary(Add, high, one), low);
            assert_eq!(binary(Sub, low, one), high);
            for (op, less, equal, greater) in [
                (Eq, false, true, false),
                (Ne, true, false, true),
                (Lt, true, false, false),
                (Le, true, true, false),
                (Gt, false, false, true),
                (Ge, false, true, true),
            ] {
                assert_eq!(binary(op, low, high), Bool(less));
                assert_eq!(binary(op, low, low), Bool(equal));
                assert_eq!(binary(op, high, low), Bool(greater));
            }
        }
        assert_eq!(binary(Eq, Bool(true), Bool(false)), Bool(false));
        assert_eq!(binary(Ne, Bool(true), Bool(false)), Bool(true));
    }

    #[test]
    fn globals_run_checked_calls_and_only_the_selected_arm() {
        let program = check(
            "const base:int32=int32(2147483647)+int32(1);
             func sub(a:int32,b:int32)->int32{a-b}
             func choose(flag:bool,n:int32)->int32{
                 const x:int32=sub(n,base);
                 if flag {const x:int32=sub(x,int32(1)); x} else {base}
             }
             const flag:bool={const base:int32=base-int32(1); base>int32(0)};
             const n:int32=if false {if flag {base} else {int32(0)}}
                           else {choose(flag,base+int32(9))};
             const m:int64=if n==int32(8) {-int64(-9223372036854775808)}
                           else {if false {int64(0)} else {int64(1)}};
             func main()->unit{whisper(base);whisper(n);whisper(m);}",
        )
        .unwrap();
        assert!(program.main.locals.is_empty());
        assert_eq!(
            program.main.ops,
            [
                Op::Literal(Int32(i32::MIN)),
                Op::Whisper(Type::Int32),
                Op::Literal(Int32(8)),
                Op::Whisper(Type::Int32),
                Op::Literal(Int64(i64::MIN)),
                Op::Whisper(Type::Int64),
            ]
        );
    }

    #[test]
    fn depth_and_shared_work_limits_stop_long_and_exponential_calls() {
        for (count, double) in [(10_000, false), (40, true)] {
            let mut source = String::from("func f0()->int32{int32(1)}");
            for i in 1..=count {
                let call = format!("f{}()", i - 1);
                let extra = if double {
                    format!("+{call}")
                } else {
                    String::new()
                };
                source.push_str(&format!("func f{i}()->int32{{{call}{extra}}}"));
            }
            let call = format!("f{count}()");
            let program = |value: &str| {
                format!(
                    "{source} const result:int32={value}; func main()->unit{{whisper(result);}}"
                )
            };
            let bad = program(&call);
            let errors = check(&bad).unwrap_err();
            assert_eq!(errors[0].error, Error::GlobalLimit);
            let span = errors[0].span;
            assert_eq!(&bad[span.start..span.end], call);
            // Dead branches are checked and count for usage, but never called.
            check(&program(&format!("if true {{int32(0)}} else {{{call}}}"))).unwrap();
        }
        let mut fuel = 3;
        let ops = [Op::Literal(Bool(true)), Op::Bind(0), Op::Read(0)];
        assert_eq!(evaluate(&ops, 1, &[], &mut fuel), None);
        let one = [Op::Literal(Bool(true))];
        for _ in 0..3 {
            assert_eq!(evaluate(&one, 0, &[], &mut fuel), Some(Bool(true)));
        }
        assert_eq!(evaluate(&one, 0, &[], &mut fuel), None);
    }

    #[test]
    fn evaluator_has_no_host_dispatch() {
        let ops = [Op::Literal(Bool(true)), Op::Whisper(Type::Bool)];
        let mut fuel = BUDGET;
        assert_eq!(evaluate(&ops, 0, &[], &mut fuel), None);
    }
}
