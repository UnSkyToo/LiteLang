//! Structural operations borrow slots, including the C table callbacks.
//! Only read declared fields and the payload selected by the current tag.
use super::*;

// Each case returns directly. Variants without a payload share %done.
fn payload_switch<'a>(ir: &mut String, decl: &'a EnumDecl) -> Vec<(usize, &'a Ty)> {
    let mut cases = Vec::new();
    ir.push_str("  switch i32 %tag, label %done [\n");
    for (i, variant) in decl.variants.iter().enumerate() {
        if let Some(payload) = &variant.payload {
            writeln!(ir, "    i32 {i}, label %case{i}").unwrap();
            cases.push((i, &payload.ty));
        }
    }
    ir.push_str("  ]\n");
    cases
}

fn field_ptr(ir: &mut String, name: &str, base: &str, index: usize, id: usize) {
    writeln!(
        ir,
        "  %{base}{id} = getelementptr %T.{name}, ptr %{base}, i32 0, i32 {index}"
    )
    .unwrap();
}

impl Module<'_> {
    pub(super) fn key_ops(&mut self, ty: &Ty) -> (String, String) {
        (self.key_hash(ty), self.equality(ty))
    }

    // Keep the two caches independent. Comparing a record with strings must
    // not pull the table runtime into a program that never hashes a key.
    pub(super) fn equality(&mut self, ty: &Ty) -> String {
        if let Some(symbol) = self.comparisons.get(ty) {
            return symbol.clone();
        }
        let symbol = format!("@equal.{}", self.comparisons.len());
        self.comparisons.insert(ty.clone(), symbol.clone());
        let mut ir = format!("\ndefine internal i32 {symbol}(ptr %a, ptr %b) {{\nentry:\n");
        if let Ty::Named(name) = ty {
            if let Some(&decl) = self.enums.get(name.as_str()) {
                ir.push_str("  %tag = load i32, ptr %a\n  %other = load i32, ptr %b\n");
                ir.push_str("  %same = icmp eq i32 %tag, %other\n");
                ir.push_str("  br i1 %same, label %dispatch, label %different\ndispatch:\n");
                for (i, payload) in payload_switch(&mut ir, decl) {
                    writeln!(ir, "case{i}:").unwrap();
                    field_ptr(&mut ir, name, "a", 1, i);
                    field_ptr(&mut ir, name, "b", 1, i);
                    self.compare_slots(&mut ir, payload, &i.to_string());
                    writeln!(
                        ir,
                        "  %result{i} = zext i1 %same{i} to i32\n  ret i32 %result{i}"
                    )
                    .unwrap();
                }
                ir.push_str("done:\n");
            } else {
                let decl = self.types[name.as_str()];
                for (i, field) in decl.fields.iter().enumerate() {
                    field_ptr(&mut ir, name, "a", i, i);
                    field_ptr(&mut ir, name, "b", i, i);
                    self.compare_slots(&mut ir, &field.ty.ty, &i.to_string());
                    writeln!(
                        ir,
                        "  br i1 %same{i}, label %next{i}, label %different\nnext{i}:"
                    )
                    .unwrap();
                }
            }
            ir.push_str("  ret i32 1\ndifferent:\n  ret i32 0\n");
        } else {
            self.compare_slots(&mut ir, ty, "");
            ir.push_str("  %result = zext i1 %same to i32\n  ret i32 %result\n");
        }
        ir.push_str("}\n");
        self.globals.push_str(&ir);
        symbol
    }

    // Inline scalar fields for common keys like (origin, index). Only recurse
    // through named types, sharing the helper for repeated substructures.
    fn compare_slots(&mut self, ir: &mut String, ty: &Ty, id: &str) {
        match ty {
            Ty::Named(_) => {
                let equal = self.equality(ty);
                writeln!(ir, "  %eq{id} = call i32 {equal}(ptr %a{id}, ptr %b{id})").unwrap();
                writeln!(ir, "  %same{id} = icmp ne i32 %eq{id}, 0").unwrap();
            }
            Ty::String | Ty::Byte | Ty::Bool | Ty::Int | Ty::Char => {
                let t = llvm(ty);
                writeln!(ir, "  %x{id} = load {t}, ptr %a{id}").unwrap();
                writeln!(ir, "  %y{id} = load {t}, ptr %b{id}").unwrap();
                if *ty == Ty::String {
                    writeln!(
                        ir,
                        "  %eq{id} = call i32 @lite_equal(ptr %x{id}, ptr %y{id})"
                    )
                    .unwrap();
                    writeln!(ir, "  %same{id} = icmp ne i32 %eq{id}, 0").unwrap();
                } else {
                    writeln!(ir, "  %same{id} = icmp eq {t} %x{id}, %y{id}").unwrap();
                }
            }
            _ => unreachable!("expected a concrete Equatable type, got {ty}"),
        }
    }

    fn key_hash(&mut self, ty: &Ty) -> String {
        if let Some(symbol) = self.hashes.get(ty) {
            return symbol.clone();
        }
        let symbol = format!("@hash.{}", self.hashes.len());
        self.hashes.insert(ty.clone(), symbol.clone());
        let mut ir = format!("\ndefine internal i64 {symbol}(ptr %a) {{\nentry:\n");
        match ty {
            Ty::Named(name) => {
                if let Some(&decl) = self.enums.get(name.as_str()) {
                    ir.push_str("  %tag = load i32, ptr %a\n  %vtag = zext i32 %tag to i64\n");
                    mix(&mut ir, "tag", SEED);
                    for (i, payload) in payload_switch(&mut ir, decl) {
                        writeln!(ir, "case{i}:").unwrap();
                        field_ptr(&mut ir, name, "a", 1, i);
                        self.hash_slot(&mut ir, payload, &i.to_string(), "%htag");
                        writeln!(ir, "  ret i64 %h{i}").unwrap();
                    }
                    ir.push_str("done:\n  ret i64 %htag\n");
                } else {
                    let decl = self.types[name.as_str()];
                    let mut acc = SEED.to_owned();
                    for (i, field) in decl.fields.iter().enumerate() {
                        field_ptr(&mut ir, name, "a", i, i);
                        self.hash_slot(&mut ir, &field.ty.ty, &i.to_string(), &acc);
                        acc = format!("%h{i}");
                    }
                    writeln!(ir, "  ret i64 {acc}").unwrap();
                }
            }
            Ty::String => {
                // Keep the raw runtime hash so view lookups use the same buckets.
                self.globals
                    .push_str("declare i64 @lite_hash_string(ptr)\n");
                ir.push_str("  %s = load ptr, ptr %a\n  %h = call i64 @lite_hash_string(ptr %s)\n  ret i64 %h\n");
            }
            _ => {
                self.hash_slot(&mut ir, ty, "", SEED);
                ir.push_str("  ret i64 %h\n");
            }
        }
        ir.push_str("}\n");
        self.globals.push_str(&ir);
        symbol
    }

    fn hash_slot(&mut self, ir: &mut String, ty: &Ty, id: &str, acc: &str) {
        match ty {
            Ty::Named(_) | Ty::String => {
                let hash = self.key_hash(ty);
                writeln!(ir, "  %v{id} = call i64 {hash}(ptr %a{id})").unwrap();
            }
            Ty::Byte | Ty::Bool | Ty::Int | Ty::Char => {
                let t = llvm(ty);
                writeln!(ir, "  %x{id} = load {t}, ptr %a{id}").unwrap();
                writeln!(ir, "  %v{id} = zext {t} %x{id} to i64").unwrap();
            }
            _ => unreachable!("expected a concrete Key type, got {ty}"),
        }
        mix(ir, id, acc);
    }
}

// Wrapping multiplicative hash for table indexing. Fold high bits into the
// low half so aligned integer keys spread across power-of-two capacities.
const SEED: &str = "14695981039346656037";

fn mix(ir: &mut String, id: &str, acc: &str) {
    writeln!(ir, "  %sum{id} = add i64 {acc}, %v{id}").unwrap();
    writeln!(ir, "  %m{id} = mul i64 %sum{id}, 11400714819323198485").unwrap();
    writeln!(ir, "  %hi{id} = lshr i64 %m{id}, 32").unwrap();
    writeln!(ir, "  %h{id} = xor i64 %m{id}, %hi{id}").unwrap();
}

#[test]
fn nested_helpers_are_shared_and_hashing_is_lazy() {
    fn compile(tail: &str) -> String {
        let source = format!(
            r#"
            key type Id {{ string Text; }}
            key type Pair {{ Id Left; Id Right; }}
            int Main() {{
                let p = Pair(Id("a"), Id("b"));
                if (p != Pair(Id("a"), Id("b"))) {{ return 1; }}
                {tail}
            }}"#
        );
        let program = crate::parser::parse(&source).unwrap();
        let facts = crate::sema::check(&program).unwrap();
        let plan = crate::mono::prepare(&program, &facts).unwrap();
        super::emit(&plan.program, &plan.facts, &plan.reachable, &source, false).unwrap()
    }

    let plain = compile("return 0;");
    assert!(plain.contains("call i32 @lite_equal("));
    assert!(!plain.contains("@lite_hash_string"));
    assert!(!plain.contains("@hash."));
    let keyed = compile(r#"return Set { p }.Count + Set { Id("a") }.Count;"#);
    assert_eq!(keyed.matches("declare i64 @lite_hash_string(").count(), 1);
    for ir in [plain, keyed] {
        assert_eq!(ir.matches("define internal i32 @equal.").count(), 2);
    }
}
