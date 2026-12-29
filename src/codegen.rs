use crate::analysis::{Op, Program};

/// One imported function (index 0) and one defined function (index 1).
pub fn emit(program: &Program) -> Vec<u8> {
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    // Type 0: (i32) -> (), type 1: () -> ().
    section(&mut module, 1, &[2, 0x60, 1, 0x7f, 0, 0x60, 0, 0]);
    section(&mut module, 2, b"\x01\x03env\x07whisper\x00\x00");
    section(&mut module, 3, &[1, 1]); // main has type 1
    section(&mut module, 7, b"\x01\x04main\x00\x01");

    let mut body = Vec::new();
    if program.locals == 0 {
        body.push(0);
    } else {
        body.push(1); // one group of i32 locals
        unsigned(&mut body, program.locals);
        body.push(0x7f);
    }
    for op in &program.ops {
        match *op {
            Op::Integer(n) => {
                body.push(0x41); // i32.const
                signed(&mut body, n);
            }
            Op::Read(i) => {
                body.push(0x20); // local.get
                unsigned(&mut body, i);
            }
            Op::Bind(i) => {
                body.push(0x21); // local.set
                unsigned(&mut body, i);
            }
            Op::Add => body.push(0x6a),
            Op::Sub => body.push(0x6b),
            Op::Whisper => body.extend([0x10, 0]), // call 0
        }
    }
    body.push(0x0b); // end
    let mut code = vec![1]; // one function body
    unsigned(&mut code, body.len() as u32);
    code.extend(body);
    section(&mut module, 10, &code);
    module
}

fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
    module.push(id);
    unsigned(module, data.len() as u32);
    module.extend_from_slice(data);
}

// WebAssembly uses unsigned LEB128 for lengths and indices, signed for i32.const.
fn unsigned(out: &mut Vec<u8>, mut n: u32) {
    while n >= 128 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn signed(out: &mut Vec<u8>, mut n: i32) {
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
    fn module_encodes_the_abi_locals_and_instruction_stream() {
        use Op::*;
        // const a = -65; whisper(a + 2 - 1);
        let program = Program {
            locals: 1,
            ops: vec![
                Integer(-65),
                Bind(0),
                Read(0),
                Integer(2),
                Add,
                Integer(1),
                Sub,
                Whisper,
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
            (i32::MIN, &[0x80, 0x80, 0x80, 0x80, 0x78][..]),
            (-65, &[0xbf, 0x7f]),
            (-64, &[0x40]),
            (-1, &[0x7f]),
            (0, &[0]),
            (63, &[0x3f]),
            (64, &[0xc0, 0]),
            (i32::MAX, &[0xff, 0xff, 0xff, 0xff, 0x07]),
        ] {
            let mut bytes = Vec::new();
            signed(&mut bytes, n);
            assert_eq!(bytes, expected, "signed {n}");
        }
    }
}
