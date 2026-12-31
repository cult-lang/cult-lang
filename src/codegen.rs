use crate::analysis::{FunctionId, Op, Program};
use crate::types::{Literal, Operator, Signature, Type};
use std::collections::HashMap;

fn wasm_type(ty: &Type) -> u8 {
    match ty {
        Type::Int32 | Type::Bool | Type::Func(_) => 0x7f,
        Type::Int64 => 0x7e,
    }
}

pub fn emit(program: &Program) -> Vec<u8> {
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    let indices = interface(&mut module, program);
    let mut code = Vec::new();
    unsigned(&mut code, 1 + program.functions.len() as u32);
    for function in std::iter::once(&program.start).chain(&program.functions) {
        encode_body(
            &mut code,
            &function.ops,
            &indices,
            &function.locals,
            function.signature.inputs().count() as u32,
        );
    }
    section(&mut module, 10, &code);
    module
}

fn encode_body(code: &mut Vec<u8>, ops: &[Op], indices: &Indices, locals: &[Type], params: u32) {
    let mut body = Vec::new();
    let locals = encode_locals(&mut body, locals, params);
    instructions(&mut body, ops, indices, &locals);
    body.push(0x0b); // end
    unsigned(code, body.len() as u32);
    code.extend(body);
}

#[derive(Hash, PartialEq, Eq)]
struct WasmSignature {
    params: Vec<u8>,
    results: Vec<u8>,
}

impl From<&Signature> for WasmSignature {
    fn from(sig: &Signature) -> Self {
        Self {
            params: sig.inputs().map(wasm_type).collect(),
            results: sig
                .result
                .iter()
                .flat_map(Type::components)
                .map(wasm_type)
                .collect(),
        }
    }
}

impl WasmSignature {
    fn block(result: &Type) -> Self {
        Self {
            params: Vec::new(),
            results: result.components().map(wasm_type).collect(),
        }
    }
}

#[derive(Default)]
struct Indices {
    start_index: u32,
    slots: HashMap<FunctionId, u32>,
    types: HashMap<WasmSignature, u32>,
}

impl Indices {
    fn function(&self, id: FunctionId) -> u32 {
        match id {
            FunctionId::Import(i) => i,
            FunctionId::Defined(i) => self.start_index + 1 + i,
        }
    }
}

fn interface(module: &mut Vec<u8>, program: &Program) -> Indices {
    // Assign indices in first-use order, sharing signatures only after lowering.
    let mut indices = Indices::default();
    let mut entries = Vec::new();
    let mut intern = |signature: WasmSignature| {
        let next = indices.types.len() as u32;
        *indices.types.entry(signature).or_insert_with_key(|sig| {
            entries.push(0x60);
            unsigned(&mut entries, sig.params.len() as u32);
            entries.extend_from_slice(&sig.params);
            unsigned(&mut entries, sig.results.len() as u32);
            entries.extend_from_slice(&sig.results);
            next
        })
    };
    // Keep helper-first order for table slots.
    let mut targets = Vec::new();
    let mut indirect = Vec::new();
    let mut blocks = Vec::new();
    for op in program
        .functions
        .iter()
        .chain([&program.start])
        .flat_map(|f| &f.ops)
    {
        match op {
            Op::FunctionRef(i) => {
                indices.slots.entry(*i).or_insert_with(|| {
                    let slot = targets.len() as u32;
                    targets.push(*i);
                    slot
                });
            }
            Op::Invoke(sig) => indirect.push(sig.as_ref()),
            Op::If(ty) if ty.width() > 1 => blocks.push(ty),
            _ => {}
        }
    }
    let start_index = program.imports.len() as u32;
    indices.start_index = start_index;
    let mut data = Vec::new();
    unsigned(&mut data, start_index);
    for import in &program.imports {
        for name in [import.module, import.field] {
            unsigned(&mut data, name.len() as u32);
            data.extend(name.as_bytes());
        }
        data.push(0); // function import
        unsigned(&mut data, intern(import.signature.as_ref().into()));
    }
    let mut functions = Vec::new();
    unsigned(&mut functions, 1 + program.functions.len() as u32);
    for function in std::iter::once(&program.start).chain(&program.functions) {
        unsigned(&mut functions, intern(function.signature.as_ref().into()));
    }
    // An invoke may occur in a helper used only during global evaluation.
    // Even with no runtime targets it needs a valid table and type index.
    let needs_table = !targets.is_empty() || !indirect.is_empty();
    for sig in indirect {
        intern(sig.into());
    }
    for ty in blocks {
        intern(WasmSignature::block(ty));
    }
    let mut types = Vec::new();
    unsigned(&mut types, indices.types.len() as u32);
    types.extend(entries);
    section(module, 1, &types);
    if !program.imports.is_empty() {
        section(module, 2, &data);
    }
    section(module, 3, &functions);
    if needs_table {
        let mut table = vec![1, 0x70, 0]; // one private funcref table
        unsigned(&mut table, targets.len() as u32);
        section(module, 4, &table);
    }
    let mut export = Vec::new();
    unsigned(&mut export, program.exports.len() as u32);
    for (name, index) in &program.exports {
        unsigned(&mut export, name.len() as u32);
        export.extend(name.as_bytes());
        export.push(0); // function
        unsigned(&mut export, start_index + index);
    }
    section(module, 7, &export);
    if !targets.is_empty() {
        let mut elements = vec![1, 0, 0x41, 0, 0x0b]; // active segment at offset 0
        unsigned(&mut elements, targets.len() as u32);
        for i in targets {
            unsigned(&mut elements, indices.function(i));
        }
        section(module, 9, &elements);
    }
    indices
}

fn instructions(body: &mut Vec<u8>, ops: &[Op], indices: &Indices, locals: &[u32]) {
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
            Op::Parameter(i) => {
                body.push(0x20); // Parameters already have their Wasm local indices.
                unsigned(body, i);
            }
            Op::Call(i) => {
                body.push(0x10); // call
                unsigned(body, indices.function(i));
            }
            Op::FunctionRef(i) => {
                body.push(0x41);
                signed(body, i64::from(indices.slots[&i] as i32));
            }
            Op::Invoke(ref sig) => {
                body.push(0x11); // call_indirect
                unsigned(body, indices.types[&WasmSignature::from(sig.as_ref())]);
                body.push(0); // table 0
            }
            Op::Bind(i) => {
                body.push(0x21); // local.set
                unsigned(body, locals[i as usize]);
            }
            Op::Binary(op, ref ty) => body.push(binary_opcode(op, ty)),
            Op::If(ref result) => {
                body.push(0x04);
                if result.width() == 1 {
                    body.push(wasm_type(result));
                } else {
                    // A multi-value block type is a signed s33 type index.
                    signed(
                        body,
                        i64::from(indices.types[&WasmSignature::block(result)]),
                    );
                }
            }
            Op::Else => body.push(0x05),
            Op::End => body.push(0x0b),
        }
    }
}

/// Group non-parameter locals by Wasm width after the fixed parameter slots.
fn encode_locals(body: &mut Vec<u8>, locals: &[Type], params: u32) -> Vec<u32> {
    let mut indices = vec![0; locals.len()];
    let mut next = params;
    body.push(0);
    for width in [0x7f, 0x7e] {
        let start = next;
        for (i, ty) in locals.iter().enumerate() {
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

fn binary_opcode(op: Operator, ty: &Type) -> u8 {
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
    if *ty == Type::Int64 { wide } else { narrow }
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
    fn imported_relics_share_slots_and_keep_declaration_order_without_wrappers() {
        let p = crate::check(
            "require func say(b:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             expose func helper(n:int32)->int32 effects(){n}
             require func show(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func alias(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             expose func start()->unit effects(console){
                 invoke(show,invoke(helper,int32(1)));
                 invoke(say,true);
                 invoke(alias,false);
             }",
        )
        .unwrap();
        let mut sections = Vec::new();
        interface(&mut sections, &p);
        let expected: &[&[u8]] = &[
            &[
                1, 13, 3, 0x60, 1, 0x7f, 0, 0x60, 0, 0, 0x60, 1, 0x7f, 1, 0x7f,
            ],
            b"\x02\x40\x02\x0fcult_console_v1\x0cwhisper_bool\0\0",
            b"\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 3, 2, 1, 2], // just start and helper
            &[4, 4, 1, 0x70, 0, 3],
            b"\x07\x12\x02\x06helper\0\x03\x05start\0\x02",
            &[9, 9, 1, 0, 0x41, 0, 0x0b, 3, 1, 3, 0], // show, helper, say/alias
        ];
        assert_eq!(sections, expected.concat());
    }

    #[test]
    fn exports_use_exact_names_and_indices_after_imports() {
        let p = crate::check(
            "func id(n:int64)->int64 effects(){n}
            expose func Pick(x:bool,y:int64,z:int32)->int64 effects(){
                if x {id(y)} else {if z==int32(0){y}else{-y}}
            }
            require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(true);}",
        )
        .unwrap();
        let mut sections = Vec::new();
        interface(&mut sections, &p);
        let expected: &[&[u8]] = &[
            &[
                1, 20, 4, 0x60, 1, 0x7f, 0, 0x60, 0, 0, 0x60, 1, 0x7e, 1, 0x7e, 0x60, 3, 0x7f,
                0x7e, 0x7f, 1, 0x7e,
            ],
            b"\x02\x20\x01\x0fcult_console_v1\x0cwhisper_bool\0\0",
            &[3, 4, 3, 1, 2, 3],
            b"\x07\x10\x02\x04Pick\0\x03\x05start\0\x01",
        ];
        assert_eq!(sections, expected.concat());
    }

    #[test]
    fn graphics_imports_share_lowered_types_and_deduplicate_only_identical_targets() {
        let p = crate::check(
            "require func w()->int32 effects(graphics) from cult_graphics_v1.get_width;
             require func h()->int32 effects(graphics) from cult_graphics_v1.get_height;
             require func rect(x:int32,y:int32,w:int32,h:int32,c:int32)->unit effects(graphics) from cult_graphics_v1.fill_rect;
             require func clear(c:int32)->unit effects(graphics) from cult_graphics_v1.clear;
             require func log(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func alias()->int32 effects(graphics) from cult_graphics_v1.get_width;
             expose func start()->unit effects(console,graphics){
                 log(alias()); clear(int32(-1)); rect(int32(1),int32(2),w(),h(),int32(3));
             }",
        ).unwrap();
        let mut sections = Vec::new();
        interface(&mut sections, &p);
        let expected: &[&[u8]] = &[
            &[
                1, 20, 4, 0x60, 0, 1, 0x7f, 0x60, 5, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0, 0x60, 1,
                0x7f, 0, 0x60, 0, 0,
            ],
            b"\x02\x92\x01\x05\x10cult_graphics_v1\x09get_width\0\0",
            b"\x10cult_graphics_v1\x0aget_height\0\0",
            b"\x10cult_graphics_v1\x09fill_rect\0\x01",
            b"\x10cult_graphics_v1\x05clear\0\x02",
            b"\x0fcult_console_v1\x0dwhisper_int32\0\x02",
            &[3, 2, 1, 3],
            b"\x07\x09\x01\x05start\0\x05",
        ];
        assert_eq!(sections, expected.concat());
    }

    #[test]
    fn source_effects_are_erased_including_indirect_calls() {
        let source = "func f()->bool effects(){true}
                      require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(invoke(f));}";
        let annotated = source.replace("effects()", "effects(console)");
        assert_eq!(
            emit(&crate::check(source).unwrap()),
            emit(&crate::check(&annotated).unwrap())
        );
        let empty = "expose func start()->unit effects(){}";
        for effects in [
            "effects(console)",
            "effects(graphics)",
            "effects(graphics,console)",
        ] {
            assert_eq!(
                emit(&crate::check(empty).unwrap()),
                emit(&crate::check(&empty.replace("effects()", effects)).unwrap())
            );
        }
    }

    #[test]
    fn multi_value_blocks_use_signed_type_indices_and_ordered_results() {
        let p = crate::check(
            "require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){
            const x:int64=int64(1); const b:bool=true;
            whisper(invoke(if b{closure(x:int64,b:bool)func()->int64 effects(){if b{x}else{-x}}}
                           else{closure(x:int64,b:bool)func()->int64 effects(){if b{-x}else{x}}}));
        }",
        )
        .unwrap();
        let ty = &p.start.locals[2];
        let block = WasmSignature::block(ty);
        assert_eq!(block.results, [0x7f, 0x7e, 0x7f]);
        let mut indices = interface(&mut Vec::new(), &p);
        assert_eq!(indices.types[&block], 3);
        for (index, expected) in [
            (64, &[4, 0xc0, 0][..]),
            (128, &[4, 0x80, 1]),
            (8192, &[4, 0x80, 0xc0, 0]),
        ] {
            indices.types.insert(WasmSignature::block(ty), index);
            let mut bytes = vec![];
            instructions(&mut bytes, &[Op::If(ty.clone())], &indices, &[]);
            assert_eq!(bytes, expected);
        }
    }

    #[test]
    fn closures_example_has_expected_bytes() {
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[
                1, 20, 4, 96, 1, 127, 0, 96, 0, 0, 96, 1, 127, 2, 127, 127, 96, 2, 127, 127, 1, 127,
            ],
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 4, 3, 1, 2, 3, 4, 4, 1, 112, 0, 1],
            b"\x07\x09\x01\x05start\0\x01",
            &[9, 7, 1, 0, 65, 0, 11, 1, 3, 10, 48, 3],
            &[
                31, 1, 4, 127, 65, 10, 16, 2, 33, 1, 33, 0, 32, 0, 32, 1, 33, 3, 33, 2, 32, 3, 65,
                32, 32, 2, 17, 3, 0, 16, 0, 11,
            ],
            &[6, 0, 65, 0, 32, 0, 11, 7, 0, 32, 0, 32, 1, 106, 11],
        ];
        let program = crate::check(include_str!("../examples/closures.cult")).unwrap();
        assert_eq!(emit(&program), expected.concat());
    }

    #[test]
    fn noncapturing_example_has_expected_bytes() {
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[
                1, 26, 5, 96, 1, 127, 0, 96, 0, 0, 96, 2, 127, 127, 1, 127, 96, 1, 127, 1, 127, 96,
                3, 127, 127, 127, 1, 127,
            ],
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 6, 5, 1, 2, 2, 3, 4, 4, 4, 1, 0x70, 0, 2],
            b"\x07\x09\x01\x05start\0\x01",
            &[9, 8, 1, 0, 0x41, 0, 0x0b, 2, 2, 3, 10, 69, 5],
            &[
                20, 1, 1, 127, 0x41, 1, 0x10, 4, 0x21, 0, 0x20, 0, 0x41, 2, 0x41, 3, 0x10, 5, 0x10,
                0, 0x0b,
            ],
            &[
                7, 0, 0x20, 0, 0x20, 1, 0x6a, 0x0b, 7, 0, 0x20, 0, 0x20, 1, 0x6b, 0x0b,
            ],
            &[12, 0, 0x20, 0, 4, 127, 0x41, 0, 5, 0x41, 1, 0x0b, 0x0b],
            &[
                17, 1, 1, 127, 0x20, 0, 0x21, 3, 0x20, 1, 0x20, 2, 0x20, 3, 0x11, 2, 0, 0x0b,
            ],
        ];
        assert_eq!(
            emit(&crate::check(include_str!("../examples/relics.cult")).unwrap()),
            expected.concat()
        );
    }

    #[test]
    fn table_is_dense_private_and_uses_lowered_signature_indices() {
        let program = crate::check(
            "func direct()->int32 effects(){int32(7)}
             func b(x:bool)->bool effects(){x}
             func n(x:int32)->int32 effects(){x}
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             expose func start()->unit effects(console){
                whisper(invoke(n,direct()));whisper_bool(invoke(b,true));whisper(invoke(n,int32(1)));
             }",
        )
        .unwrap();
        let mut bytes = Vec::new();
        let indices = interface(&mut bytes, &program);
        assert_eq!(indices.types.len(), 4); // whisper(s), start, direct, b/n
        assert_eq!(
            indices.slots,
            HashMap::from([(FunctionId::Defined(2), 0), (FunctionId::Defined(1), 1)])
        );
        let expected: &[&[u8]] = &[
            &[3, 5, 4, 1, 2, 3, 3],
            &[4, 4, 1, 0x70, 0, 2],
            b"\x07\x09\x01\x05start\0\x02",
            &[9, 8, 1, 0, 0x41, 0, 0x0b, 2, 5, 4],
        ];
        assert!(bytes.ends_with(&expected.concat()));
        let mut body = Vec::new();
        instructions(&mut body, &program.start.ops, &indices, &[0, 1, 2]);
        assert_eq!(
            body,
            [
                0x41, 0, 0x21, 0, 0x10, 3, 0x20, 0, 0x11, 3, 0, 0x10, 0, 0x41, 1, 0x21, 1, 0x41, 1,
                0x20, 1, 0x11, 3, 0, 0x10, 1, 0x41, 0, 0x21, 2, 0x41, 1, 0x20, 2, 0x11, 3, 0, 0x10,
                0,
            ]
        );
    }

    #[test]
    fn compile_time_only_references_need_no_table_or_runtime_initializer() {
        let build = |value| {
            emit(&crate::check(&format!(
            "func answer()->bool effects(){{true}} const ok:bool={value};require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(ok);}}"
        )).unwrap())
        };
        assert_eq!(build("invoke(answer)"), build("answer()"));
    }

    #[test]
    fn global_blocks_emit_only_literals_and_unit_calls_have_no_result() {
        let source = "const n:int32={const a:int32=int32(40);a+int32(2)};
                      require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; func show()->unit effects(console){whisper(n);}
                      expose func start()->unit effects(console){show();}";
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 8, 2, 0x60, 1, 0x7f, 0, 0x60, 0, 0],
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 3, 2, 1, 1], // start and show share () -> ()
            b"\x07\x09\x01\x05start\0\x01",
            &[10, 13, 2],
            &[4, 0, 0x10, 2, 0x0b],
            &[6, 0, 0x41, 42, 0x10, 0, 0x0b],
        ];
        assert_eq!(emit(&crate::check(source).unwrap()), expected.concat());
    }

    #[test]
    fn function_locals_follow_parameters_and_only_locals_are_grouped() {
        let program = crate::check(
            "func f(a:int64,b:bool,c:int32)->int64 effects(){
                const x:int64=a;
                const y:int32=c;
                const z:bool=b;
                if z {const w:int64=x; w} else {if y==int32(0){x}else{-x}}
             }
             require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(f(int64(1),true,int32(2)));}",
        )
        .unwrap();
        let expected: &[&[u8]] = &[
            &[2, 2, 0x7f, 2, 0x7e], // y, z, x, w at indices 3..=6
            &[0x20, 0, 0x21, 5, 0x20, 2, 0x21, 3, 0x20, 1, 0x21, 4],
            &[0x20, 4, 0x04, 0x7e, 0x20, 5, 0x21, 6, 0x20, 6, 0x05],
            &[0x20, 3, 0x41, 0, 0x46, 0x04, 0x7e, 0x20, 5, 0x05],
            &[0x42, 0, 0x20, 5, 0x7d, 0x0b, 0x0b, 0x0b],
        ];
        assert!(emit(&program).ends_with(&expected.concat()));

        let mut body = Vec::new();
        let indices = encode_locals(&mut body, &[Type::Int64, Type::Bool], 127);
        instructions(
            &mut body,
            &[Op::Bind(0), Op::Read(1)],
            &Indices::default(),
            &indices,
        );
        assert_eq!(body, [2, 1, 0x7f, 1, 0x7e, 0x21, 0x80, 1, 0x20, 127]);
    }

    #[test]
    fn blocks_preserve_existing_example_modules_byte_for_byte() {
        let header = b"\0asm\x01\0\0\0";
        let whisper = b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0";
        let start = b"\x07\x09\x01\x05start\0\x01";
        let add: &[&[u8]] = &[
            header,
            &[
                1, 14, 3, 0x60, 1, 0x7f, 0, 0x60, 0, 0, 0x60, 2, 0x7f, 0x7f, 1, 0x7f,
            ],
            whisper,
            &[3, 3, 2, 1, 2],
            start,
            &[10, 20, 2, 10, 0, 0x41, 10, 0x41, 20, 0x10, 2, 0x10, 0, 0x0b],
            &[7, 0, 0x20, 0, 0x20, 1, 0x6a, 0x0b],
        ];
        let hello: &[&[u8]] = &[
            header,
            &[1, 8, 2, 0x60, 1, 0x7f, 0, 0x60, 0, 0],
            whisper,
            &[3, 2, 1, 1],
            start,
            &[10, 24, 1, 22, 1, 2, 0x7f, 0x41, 10, 0x21, 0],
            &[
                0x20, 0, 0x41, 5, 0x6a, 0x21, 1, 0x20, 1, 0x41, 3, 0x6b, 0x10, 0, 0x0b,
            ],
        ];
        let typed: &[&[u8]] = &[
            header,
            &[1, 12, 3, 0x60, 1, 0x7e, 0, 0x60, 1, 0x7f, 0, 0x60, 0, 0],
            b"\x02\x40\x02\x0fcult_console_v1\x0dwhisper_int64\0\0\x0fcult_console_v1\x0cwhisper_bool\0\x01",
            &[3, 2, 1, 2],
            b"\x07\x09\x01\x05start\0\x02",
            &[10, 55, 1, 53, 2, 2, 0x7f, 2, 0x7e, 0x41, 12, 0x21, 0, 0x42],
            &[0xff; 9],
            &[0, 0x21, 2, 0x20, 0, 0x41, 10, 0x4e, 0x21, 1],
            &[
                0x20, 1, 0x04, 0x7e, 0x20, 2, 0x42, 1, 0x7c, 0x05, 0x42, 0, 0x0b,
            ],
            &[0x21, 3, 0x20, 3, 0x10, 0, 0x20, 1, 0x10, 1, 0x0b],
        ];
        for (source, expected) in [
            (include_str!("../examples/add.cult"), add),
            (include_str!("../examples/hello.cult"), hello),
            (include_str!("../examples/typed.cult"), typed),
        ] {
            assert_eq!(emit(&crate::check(source).unwrap()), expected.concat());
        }
        // Both share add's interface and differ only in their code sections.
        for (source, code) in [
            (
                include_str!("../examples/calculate.cult"),
                [
                    10, 29, 2, 10, 0, 0x41, 10, 0x41, 20, 0x10, 2, 0x10, 0, 0x0b, 16, 1, 1, 0x7f,
                    0x20, 0, 0x20, 1, 0x6a, 0x21, 2, 0x20, 2, 0x41, 10, 0x6a, 0x0b,
                ],
            ),
            (
                include_str!("../examples/offset.cult"),
                [
                    10, 29, 2, 16, 1, 1, 0x7f, 0x41, 10, 0x41, 20, 0x10, 2, 0x21, 0, 0x20, 0, 0x10,
                    0, 0x0b, 10, 0, 0x20, 0, 0x20, 1, 0x6a, 0x41, 10, 0x6a, 0x0b,
                ],
            ),
        ] {
            let mut expected = add[..5].concat();
            expected.extend(code);
            assert_eq!(emit(&crate::check(source).unwrap()), expected);
        }
    }

    #[test]
    fn mixed_parameters_use_source_indices_without_local_declarations() {
        let program = crate::check(
            "func choose(a:int64,b:bool,c:int64)->int64 effects(){if b{a}else{c}}
             require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(choose(int64(4),false,int64(6)));}",
        )
        .unwrap();
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 15, 3, 0x60, 1, 0x7e, 0, 0x60, 0, 0],
            &[0x60, 3, 0x7e, 0x7f, 0x7e, 1, 0x7e],
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int64\0\0",
            &[3, 3, 2, 1, 2],
            b"\x07\x09\x01\x05start\0\x01",
            &[10, 27, 2],
            &[12, 0, 0x42, 4, 0x41, 0, 0x42, 6, 0x10, 2, 0x10, 0, 0x0b],
            &[
                12, 0, 0x20, 1, 0x04, 0x7e, 0x20, 0, 0x05, 0x20, 2, 0x0b, 0x0b,
            ],
        ];
        assert_eq!(emit(&program), expected.concat());
    }

    #[test]
    fn sharing_depends_on_ordered_lowered_parameters_and_result() {
        let program = crate::check(
            "func a(x:bool,y:int64)->bool effects(){if x{true}else{y==int64(1)}}
             func b(x:int32,y:int64)->int32 effects(){if y==int64(1){x}else{-x}}
             func c(y:int64,x:int32)->int32 effects(){b(x,y)}
             func d(x:int32,y:int64)->int64 effects(){if x==int32(0){y}else{-y}}
             require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(a(b(int32(1),int64(2))==c(int64(3),int32(4)),d(int32(5),int64(6))));}",
        )
        .unwrap();
        let mut bytes = Vec::new();
        interface(&mut bytes, &program);
        let expected: &[&[u8]] = &[
            &[1, 26, 5, 0x60, 1, 0x7f, 0, 0x60, 0, 0],
            &[0x60, 2, 0x7f, 0x7e, 1, 0x7f],
            &[0x60, 2, 0x7e, 0x7f, 1, 0x7f],
            &[0x60, 2, 0x7f, 0x7e, 1, 0x7e],
            b"\x02\x20\x01\x0fcult_console_v1\x0cwhisper_bool\0\0",
            &[3, 6, 5, 1, 2, 2, 3, 4],
            b"\x07\x09\x01\x05start\0\x01",
        ];
        assert_eq!(bytes, expected.concat());
    }

    #[test]
    fn signature_counts_indices_and_parameter_counts_cross_127() {
        use crate::analysis::Function;
        use crate::types::Signature;
        let mut program = crate::check("expose func start()->unit effects(console){}").unwrap();
        for n in (1..=128).chain([128]) {
            program.functions.push(Function {
                signature: Signature {
                    effects: crate::types::Effects::EMPTY,
                    captures: vec![],
                    params: vec![Type::Int32; n],
                    result: Some(Type::Int32),
                }
                .into(),
                locals: Vec::new(),
                ops: vec![Op::Parameter(0)],
            });
        }
        let mut bytes = Vec::new();
        interface(&mut bytes, &program);
        let mut expected = vec![1, 0xc6, 0x44, 0x81, 1, 0x60, 0, 0]; // 129 types including start
        for n in 1..=128 {
            expected.extend([0x60, n]);
            if n == 128 {
                expected.push(1);
            }
            expected.extend(vec![0x7f; n as usize]);
            expected.extend([1, 0x7f]);
        }
        expected.extend([3, 0x86, 1, 0x82, 1]); // 130 functions
        expected.extend(0..=127);
        expected.extend([0x80, 1, 0x80, 1]); // type 128 twice
        expected.extend(b"\x07\x09\x01\x05start\0\0");
        assert_eq!(bytes, expected);
        let mut body = Vec::new();
        instructions(
            &mut body,
            &[Op::Parameter(127), Op::Parameter(128)],
            &Indices::default(),
            &[],
        );
        assert_eq!(body, [0x20, 0x7f, 0x20, 0x80, 1]);
    }

    #[test]
    fn func_preserves_the_answer_module_byte_for_byte() {
        let program = crate::check(include_str!("../examples/answer.cult")).unwrap();
        // Output of the same example before the declaration keyword changed.
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 12, 3, 0x60, 1, 0x7f, 0, 0x60, 0, 0, 0x60, 0, 1, 0x7f],
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 3, 2, 1, 2],
            b"\x07\x09\x01\x05start\0\x01",
            &[10, 13, 2],
            &[6, 0, 0x10, 2, 0x10, 0, 0x0b], // start: call answer; call whisper
            &[4, 0, 0x41, 42, 0x0b],         // answer: i32.const 42
        ];
        assert_eq!(emit(&program), expected.concat());
    }

    #[test]
    fn private_results_share_signatures_and_calls_follow_imports_and_start() {
        let program = crate::check(
            "func n()->int64 effects(){int64(1)}
             func ok()->bool effects(){n()==int64(1)}
             func answer()->int32 effects(){if ok() {int32(42)} else {int32(0)}}
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(answer());}",
        )
        .unwrap();
        let mut interface_bytes = Vec::new();
        let indices = interface(&mut interface_bytes, &program);
        assert_eq!(indices.start_index, 1);
        let expected: &[&[u8]] = &[
            &[1, 16, 4, 0x60, 1, 0x7f, 0, 0x60, 0, 0], // whisper, start
            &[0x60, 0, 1, 0x7e, 0x60, 0, 1, 0x7f],     // () -> i64, () -> i32
            b"\x02\x21\x01\x0fcult_console_v1\x0dwhisper_int32\0\0",
            &[3, 5, 4, 1, 2, 3, 3], // start, n, ok, answer
            b"\x07\x09\x01\x05start\0\x01",
        ];
        assert_eq!(interface_bytes, expected.concat());
        let mut body = Vec::new();
        encode_body(&mut body, &program.start.ops, &indices, &[], 0);
        assert_eq!(body, [6, 0, 0x10, 4, 0x10, 0, 0x0b]); // call answer; call whisper
    }

    #[test]
    fn module_encodes_the_abi_locals_and_instruction_stream() {
        use crate::types::{Literal::Int32, Type};
        use Op::*;
        let mut program = crate::check("require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(int32(1));}").unwrap();
        program.start.locals = vec![Type::Int32];
        program.start.ops = vec![
            Literal(Int32(-65)),
            Bind(0),
            Read(0),
            Literal(Int32(2)),
            Binary(Operator::Add, Type::Int32),
            Literal(Int32(1)),
            Binary(Operator::Sub, Type::Int32),
            Call(FunctionId::Import(0)),
        ];
        // Hand-encoded Wasm, including section and body lengths. No encoder helpers.
        let expected: &[&[u8]] = &[
            b"\0asm\x01\0\0\0",
            &[1, 8, 2, 0x60, 1, 0x7f, 0, 0x60, 0, 0], // (i32)->(), ()->()
            &[2, 33, 1, 15],
            b"cult_console_v1",
            &[13],
            b"whisper_int32",
            &[0, 0],       // import function 0
            &[3, 2, 1, 1], // one defined function of type 1
            &[7, 9, 1, 5],
            b"start",
            &[0, 1],                         // expose function 1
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
            "require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(if int64(-1) < int64(0) { int64(3)+int64(4) } else { int64(5)-int64(6) });}",
        )
        .unwrap();
        let mut body = Vec::new();
        let indices = interface(&mut Vec::new(), &program);
        instructions(&mut body, &program.start.ops, &indices, &[]);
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
        let indices = encode_locals(&mut body, &[Int64, Bool, Int64, Int32, Bool], 0);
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
