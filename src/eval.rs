//! Interpret checked pure operations. Function IDs are independent of Wasm slots.
use crate::analysis::{Function, FunctionId, Op};
use crate::types::{Effects, Literal, Operator};

pub const BUDGET: usize = 1_000_000;
const MAX_CALLS: usize = 64;

/// One stack component. A closure is a function ID followed by its environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Scalar(Literal),
    Function(FunctionId),
}

pub fn evaluate(
    ops: &[Op],
    locals: usize,
    functions: &[Function],
    fuel: &mut usize,
) -> Option<Vec<Value>> {
    frame(ops, locals, &[], functions, fuel, 0)
}

fn frame(
    ops: &[Op],
    local_count: usize,
    params: &[Value],
    functions: &[Function],
    fuel: &mut usize,
    depth: usize,
) -> Option<Vec<Value>> {
    if depth > MAX_CALLS {
        return None;
    }
    // Charge before allocation, including the work of scanning skipped arms.
    *fuel = fuel.checked_sub(ops.len() + local_count)?;
    let mut locals = vec![None; local_count];
    let mut stack = Vec::new();
    let mut call = |target, stack: &mut Vec<Value>| {
        let FunctionId::Defined(i) = target else {
            return None;
        };
        let f = &functions[i as usize];
        if f.signature.effects != Effects::EMPTY {
            return None;
        }
        let ty = f.signature.result.as_ref()?;
        // The call operation pays for one result. Charge the additional
        // components copied back to the caller, even through relay calls.
        *fuel = fuel.checked_sub(ty.captures().len())?;
        let base = stack.len() - f.signature.inputs().count();
        let result = frame(
            &f.ops,
            f.locals.len(),
            &stack[base..],
            functions,
            fuel,
            depth + 1,
        )?;
        stack.truncate(base);
        debug_assert_eq!(result.len(), ty.width() as usize);
        stack.extend(result);
        Some(())
    };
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
            Op::Literal(value) => stack.push(Value::Scalar(value)),
            Op::FunctionRef(i) => stack.push(Value::Function(i)),
            Op::Parameter(i) => stack.push(params[i as usize]),
            Op::Bind(i) => locals[i as usize] = Some(stack.pop()?),
            Op::Read(i) => stack.push(locals[i as usize]?),
            Op::Binary(op, _) => {
                let Value::Scalar(right) = stack.pop()? else {
                    return None;
                };
                let Value::Scalar(left) = stack.pop()? else {
                    return None;
                };
                stack.push(Value::Scalar(binary(op, left, right)));
            }
            Op::If(_) => {
                if stack.pop()? == Value::Scalar(Literal::Bool(false)) {
                    skip = 1;
                }
            }
            Op::Else => skip = 1,
            Op::End => {}
            Op::Call(i) => call(i, &mut stack)?,
            Op::Invoke(_) => {
                let Value::Function(i) = stack.pop()? else {
                    return None;
                };
                call(i, &mut stack)?;
            }
        }
    }
    Some(stack)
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
    use crate::types::Literal::*;
    use FunctionId::{Defined, Import};

    #[test]
    fn nested_closure_calls_share_the_global_depth_limit() {
        let mut body = "x".to_string();
        for depth in 1..=64 {
            body = format!(
                "const c:closure(bool)func()->bool effects()=closure(x:bool)func()->bool effects(){{{body}}};invoke(c)"
            );
            if depth >= 63 {
                let src = format!(
                    "func run(x:bool)->bool effects(){{{body}}}
                    const ok:bool=run(true);require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(ok);}}"
                );
                if depth == 63 {
                    check(&src).unwrap();
                } else {
                    assert_eq!(check(&src).unwrap_err()[0].error, Error::GlobalLimit);
                }
            }
        }
    }

    #[test]
    fn closure_results_charge_for_each_component_and_preserve_function_ids() {
        let p = check(
            "func make(x:int64,b:bool)->closure(int64,bool)func()->int64 effects() effects(){
                            closure(x:int64,b:bool)func()->int64 effects(){if b{x}else{-x}}
                       }
                       const chosen:closure(int64,bool)func()->int64 effects()=make(int64(42),false);
                       const folded:int64=invoke(chosen);
                       require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(folded);whisper(invoke(make(int64(42),false)));}",
        )
        .unwrap();
        assert_eq!(p.start.ops[0], Op::Literal(Int64(-42)));
        let init = &p.start.ops[2..5];
        let mut fuel = 7;
        assert_eq!(evaluate(init, 0, &p.functions, &mut fuel), None);
        let mut fuel = 8;
        assert_eq!(
            evaluate(init, 0, &p.functions, &mut fuel),
            Some(vec![
                Value::Function(Defined(1)),
                Value::Scalar(Int64(42)),
                Value::Scalar(Bool(false))
            ])
        );
        assert_eq!(fuel, 0);
    }

    #[test]
    fn callable_globals_fold_to_function_ids_and_pure_results() {
        let p = check(
            "func inc(x:int64)->int64 effects(){x+int64(1)}
             func dec(x:int64)->int64 effects(){x-int64(1)}
             func pick(b:bool)->func(int64)->int64 effects() effects(){if b{inc}else{dec}}
             const chosen:func(int64)->int64 effects()=invoke(pick,false);
             const answer:int64={const f:func(int64)->int64 effects()=chosen;invoke(f,invoke(inc,int64(42)))};
             require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(answer);whisper(invoke(chosen,int64(1)));}",
        )
        .unwrap();
        assert_eq!(
            &p.start.ops[..3],
            &[
                Op::Literal(Int64(42)),
                Op::Call(Import(0)),
                Op::FunctionRef(Defined(1))
            ]
        );
    }

    #[test]
    fn indirect_calls_share_fuel_and_depth_even_for_a_cyclic_instruction_stream() {
        let mut p =
            check("func one()->bool effects(){true} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(invoke(one));}").unwrap();
        let init = &p.start.ops[..2];
        let mut fuel = 3;
        assert_eq!(
            evaluate(init, 0, &p.functions, &mut fuel),
            Some(vec![Value::Scalar(Bool(true))])
        );
        assert_eq!(fuel, 0);
        // A self-reference cannot be written in Cult. Exercise the evaluator
        // independently of that restriction.
        p.functions[0].ops = vec![
            Op::FunctionRef(Defined(0)),
            Op::Invoke(p.functions[0].signature.clone()),
        ];
        for budget in [8, BUDGET] {
            let mut fuel = budget;
            assert_eq!(evaluate(init, 0, &p.functions, &mut fuel), None);
            assert_eq!(budget - fuel, budget.min(2 * (MAX_CALLS + 1)));
        }
    }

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
             func sub(a:int32,b:int32)->int32 effects(){a-b}
             func choose(flag:bool,n:int32)->int32 effects(){
                 const x:int32=sub(n,base);
                 if flag {const x:int32=sub(x,int32(1)); x} else {base}
             }
             const flag:bool={const base:int32=base-int32(1); base>int32(0)};
             const n:int32=if false {if flag {base} else {int32(0)}}
                           else {choose(flag,base+int32(9))};
             const m:int64=if n==int32(8) {-int64(-9223372036854775808)}
                           else {if false {int64(0)} else {int64(1)}};
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
             expose func start()->unit effects(console){whisper(base);whisper(n);whisper64(m);}",
        )
        .unwrap();
        assert!(program.start.locals.is_empty());
        assert_eq!(
            program.start.ops,
            [
                Op::Literal(Int32(i32::MIN)),
                Op::Call(Import(0)),
                Op::Literal(Int32(8)),
                Op::Call(Import(0)),
                Op::Literal(Int64(i64::MIN)),
                Op::Call(Import(1)),
            ]
        );
    }

    #[test]
    fn depth_and_shared_work_limits_stop_long_and_exponential_calls() {
        for (count, double) in [(10_000, false), (40, true)] {
            let mut source = String::from("func f0()->int32 effects(){int32(1)}");
            for i in 1..=count {
                let call = format!("f{}()", i - 1);
                let extra = if double {
                    format!("+{call}")
                } else {
                    String::new()
                };
                source.push_str(&format!("func f{i}()->int32 effects(){{{call}{extra}}}"));
            }
            let call = format!("f{count}()");
            let program = |value: &str| {
                format!(
                    "{source} const result:int32={value}; require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){{whisper(result);}}"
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
            assert_eq!(
                evaluate(&one, 0, &[], &mut fuel),
                Some(vec![Value::Scalar(Bool(true))])
            );
        }
        assert_eq!(evaluate(&one, 0, &[], &mut fuel), None);
    }

    #[test]
    fn evaluator_cannot_dispatch_an_overdeclared_function() {
        let p = check(
            "func f()->bool effects(console){true}
                       require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(f());}",
        )
        .unwrap();
        let indirect = [
            Op::FunctionRef(Defined(0)),
            Op::Invoke(p.functions[0].signature.clone()),
        ];
        let mut fuel = BUDGET;
        for ops in [&[Op::Call(Defined(0))][..], &indirect] {
            assert_eq!(evaluate(ops, 0, &p.functions, &mut fuel), None);
        }
    }

    #[test]
    fn evaluator_has_no_host_dispatch() {
        let ops = [Op::Literal(Bool(true)), Op::Call(Import(0))];
        let mut fuel = BUDGET;
        assert_eq!(evaluate(&ops, 0, &[], &mut fuel), None);
    }
}
