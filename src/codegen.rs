use crate::analysis::{Op, Program};
use crate::types::{Literal, Operator, Type};

fn wasm_type(ty: Type) -> u8 {
    match ty {
        Type::Int32 | Type::Bool => 0x7f,
        Type::Int64 => 0x7e,
    }
}

fn import_name(ty: Type) -> &'static str {
    match ty {
        Type::Int32 => "whisper",
        Type::Int64 => "whisper_int64",
        Type::Bool => "whisper_bool",
    }
}

pub fn emit(program: &Program) -> Vec<u8> {
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    let imports = interface(&mut module, program);
    let mut code = Vec::new();
    unsigned(&mut code, 1 + program.functions.len() as u32);
    encode_body(&mut code, &program.ops, &imports, &program.locals);
    for function in &program.functions {
        encode_body(&mut code, &function.ops, &imports, &[]);
    }
    section(&mut module, 10, &code);
    module
}

fn encode_body(code: &mut Vec<u8>, ops: &[Op], imports: &[Type], locals: &[Type]) {
    let mut body = Vec::new();
    let locals = encode_locals(&mut body, locals);
    instructions(&mut body, ops, imports, &locals);
    body.push(0x0b); // end
    unsigned(code, body.len() as u32);
    code.extend(body);
}

fn interface(module: &mut Vec<u8>, program: &Program) -> Vec<Type> {
    // Import in first-use order. Bool and int32 share one Wasm signature.
    let mut imports = Vec::new();
    let mut params = Vec::new();
    for op in &program.ops {
        if let Op::Whisper(ty) = *op
            && !imports.contains(&ty)
        {
            imports.push(ty);
            if !params.contains(&wasm_type(ty)) {
                params.push(wasm_type(ty));
            }
        }
    }
    // Imports, main, then private functions. At most five distinct signatures.
    let main_type = params.len() as u8;
    let main_index = imports.len() as u8;
    let mut functions = Vec::new();
    unsigned(&mut functions, 1 + program.functions.len() as u32);
    functions.push(main_type);
    let mut results = Vec::new();
    for function in &program.functions {
        let result = wasm_type(function.result);
        let index = results
            .iter()
            .position(|&r| r == result)
            .unwrap_or_else(|| {
                results.push(result);
                results.len() - 1
            });
        functions.push(main_type + 1 + index as u8);
    }
    let mut types = vec![main_type + 1 + results.len() as u8];
    for &param in &params {
        types.extend([0x60, 1, param, 0]);
    }
    types.extend([0x60, 0, 0]); // main: () -> ()
    for result in results {
        types.extend([0x60, 0, 1, result]);
    }
    section(module, 1, &types);
    if !imports.is_empty() {
        let mut data = vec![main_index];
        for &ty in &imports {
            let name = import_name(ty);
            data.extend(b"\x03env");
            data.push(name.len() as u8);
            data.extend(name.as_bytes());
            let signature = params.iter().position(|&p| p == wasm_type(ty)).unwrap();
            data.extend([0, signature as u8]);
        }
        section(module, 2, &data);
    }
    section(module, 3, &functions);
    let mut export = b"\x01\x04main\x00".to_vec();
    export.push(main_index);
    section(module, 7, &export);
    imports
}

fn instructions(body: &mut Vec<u8>, ops: &[Op], imports: &[Type], locals: &[u32]) {
    for op in ops {
        match *op {
            Op::Literal(value) => {
                let (opcode, n) = match value {
                    Literal::Int32(n) => (0x41, i64::from(n)),
                    Literal::Int64(n) => (0x42, n),
                    Literal::Bool(b) => (0x41, i64::from(b)),
                };
                body.push(opcode);
                signed(body, n);
            }
            Op::Read(i) => {
                body.push(0x20); // local.get
                unsigned(body, locals[i as usize]);
            }
            Op::Call(i) => {
                body.push(0x10); // call, skipping all imports and main
                unsigned(body, imports.len() as u32 + 1 + i);
            }
            Op::Bind(i) => {
                body.push(0x21); // local.set
                unsigned(body, locals[i as usize]);
            }
            Op::Binary(op, ty) => body.push(binary_opcode(op, ty)),
            Op::If(result) => body.extend([0x04, wasm_type(result)]),
            Op::Else => body.push(0x05),
            Op::End => body.push(0x0b),
            Op::Whisper(ty) => {
                let index = imports.iter().position(|&t| t == ty).unwrap();
                body.extend([0x10, index as u8]);
            }
        }
    }
}

/// Group locals by Wasm width and map declaration order to physical indices.
fn encode_locals(body: &mut Vec<u8>, locals: &[Type]) -> Vec<u32> {
    let mut indices = vec![0; locals.len()];
    let mut next = 0;
    body.push(0);
    for width in [0x7f, 0x7e] {
        let start = next;
        for (i, &ty) in locals.iter().enumerate() {
            if wasm_type(ty) == width {
                indices[i] = next;
                next += 1;
            }
        }
        if next > start {
            body[0] += 1;
            unsigned(body, next - start);
            body.push(width);
        }
    }
    indices
}

fn binary_opcode(op: Operator, ty: Type) -> u8 {
    // (i32, i64) opcodes; ordering is always signed.
    let (narrow, wide) = match op {
        Operator::Add => (0x6a, 0x7c),
        Operator::Sub => (0x6b, 0x7d),
        Operator::Eq => (0x46, 0x51),
        Operator::Ne => (0x47, 0x52),
        Operator::Lt => (0x48, 0x53),
        Operator::Gt => (0x4a, 0x55),
        Operator::Le => (0x4c, 0x57),
        Operator::Ge => (0x4e, 0x59),
    };
    if ty == Type::Int64 { wide } else { narrow }
}

fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
    module.push(id);
    unsigned(module, data.len() as u32);
    module.extend_from_slice(data);
}

// WebAssembly uses unsigned LEB128 for lengths and indices, signed for constants.
fn unsigned(out: &mut Vec<u8>, mut n: u32) {
    while n >= 128 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn signed(out: &mut Vec<u8>, mut n: i64) {
    while !(-64..=63).contains(&n) {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8 & 0x7f);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn func_preserves_the_answer_module_byte_for_byte() {
        let program = crate::check(include_str!("../examples/answer.cult")).unwrap();
        // Output of the same example before the declaration keyword changed.
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 12, 3, 0x60, 1, 0x7f, 0, 0x60, 0, 0, 0x60, 0, 1, 0x7f],
            b"\x02\x0f\x01\x03env\x07whisper\0\0",
            &[3, 3, 2, 1, 2],
            b"\x07\x08\x01\x04main\0\x01",
            &[10, 13, 2],
            &[6, 0, 0x10, 2, 0x10, 0, 0x0b], // main: call answer; call whisper
            &[4, 0, 0x41, 42, 0x0b],         // answer: i32.const 42
        ];
        assert_eq!(emit(&program), expected.concat());
    }

    #[test]
    fn private_results_share_signatures_and_calls_follow_imports_and_main() {
        let program = crate::check(
            "func n()->int64{int64(1)}
             func ok()->bool{n()==int64(1)}
             func answer()->int32{if ok() {int32(42)} else {int32(0)}}
             whisper(answer());",
        )
        .unwrap();
        let mut interface_bytes = Vec::new();
        assert_eq!(interface(&mut interface_bytes, &program), [Type::Int32]);
        let expected: &[&[u8]] = &[
            &[1, 16, 4, 0x60, 1, 0x7f, 0, 0x60, 0, 0], // whisper, main
            &[0x60, 0, 1, 0x7e, 0x60, 0, 1, 0x7f],     // () -> i64, () -> i32
            b"\x02\x0f\x01\x03env\x07whisper\0\0",
            &[3, 5, 4, 1, 2, 3, 3], // main, n, ok, answer
            b"\x07\x08\x01\x04main\0\x01",
        ];
        assert_eq!(interface_bytes, expected.concat());
        let mut body = Vec::new();
        encode_body(&mut body, &program.ops, &[Type::Int32], &[]);
        assert_eq!(body, [6, 0, 0x10, 4, 0x10, 0, 0x0b]); // call answer; call whisper
    }

    #[test]
    fn module_encodes_the_abi_locals_and_instruction_stream() {
        use crate::types::{Literal::Int32, Type};
        use Op::*;
        let program = Program {
            functions: vec![],
            locals: vec![Type::Int32],
            ops: vec![
                Literal(Int32(-65)),
                Bind(0),
                Read(0),
                Literal(Int32(2)),
                Binary(Operator::Add, Type::Int32),
                Literal(Int32(1)),
                Binary(Operator::Sub, Type::Int32),
                Whisper(Type::Int32),
            ],
        };
        // Hand-encoded Wasm, including section and body lengths. No encoder helpers.
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 8, 2, 0x60, 1, 0x7f, 0, 0x60, 0, 0], // (i32)->(), ()->()
            &[2, 15, 1, 3],
            b"env",
            &[7],
            b"whisper",
            &[0, 0],       // import function 0
            &[3, 2, 1, 1], // one defined function of type 1
            &[7, 8, 1, 4],
            b"main",
            &[0, 1],                         // export function 1
            &[10, 21, 1, 19],                // one 19-byte body
            &[1, 1, 0x7f],                   // one i32 local
            &[0x41, 0xbf, 0x7f, 0x21, 0],    // i32.const -65; local.set 0
            &[0x20, 0, 0x41, 2, 0x6a],       // local.get 0; i32.const 2; i32.add
            &[0x41, 1, 0x6b, 0x10, 0, 0x0b], // i32.const 1; i32.sub; call 0; end
        ];
        assert_eq!(emit(&program), expected.concat());
    }

    #[test]
    fn signed_i64_condition_and_result_use_native_block_instructions() {
        let program = crate::check(
            "whisper(if int64(-1) < int64(0) { int64(3)+int64(4) } else { int64(5)-int64(6) });",
        )
        .unwrap();
        let mut body = Vec::new();
        instructions(&mut body, &program.ops, &[Type::Int64], &[]);
        assert_eq!(
            body,
            [
                0x42, 0x7f, 0x42, 0, 0x53, // i64.const -1; i64.const 0; i64.lt_s
                0x04, 0x7e, // if (result i64)
                0x42, 3, 0x42, 4, 0x7c, // i64.add
                0x05, // else
                0x42, 5, 0x42, 6, 0x7d, // i64.sub
                0x0b, 0x10, 0, // end; call 0
            ]
        );
    }

    #[test]
    fn mixed_locals_use_two_groups_with_remapped_indices() {
        use Type::*;
        let mut body = Vec::new();
        let indices = encode_locals(&mut body, &[Int64, Bool, Int64, Int32, Bool]);
        assert_eq!(body, [2, 3, 0x7f, 2, 0x7e]);
        assert_eq!(indices, [3, 0, 4, 1, 2]);
    }

    #[test]
    fn leb128_boundaries() {
        for (n, expected) in [
            (0, &[0][..]),
            (127, &[0x7f]),
            (128, &[0x80, 1]),
            (16384, &[0x80, 0x80, 1]),
            (u32::MAX, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
        ] {
            let mut bytes = Vec::new();
            unsigned(&mut bytes, n);
            assert_eq!(bytes, expected, "unsigned {n}");
        }
        for (n, expected) in [
            (
                i64::MIN,
                &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x7f][..],
            ),
            (i64::from(i32::MIN), &[0x80, 0x80, 0x80, 0x80, 0x78]),
            (-65, &[0xbf, 0x7f]),
            (-64, &[0x40]),
            (-1, &[0x7f]),
            (0, &[0]),
            (63, &[0x3f]),
            (64, &[0xc0, 0]),
            (i64::from(i32::MAX), &[0xff, 0xff, 0xff, 0xff, 0x07]),
            (
                i64::MAX,
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00],
            ),
        ] {
            let mut bytes = Vec::new();
            signed(&mut bytes, n);
            assert_eq!(bytes, expected, "signed {n}");
        }
    }
}
