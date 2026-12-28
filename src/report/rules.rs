//! Offline rule descriptions. Examples are fragments in the context specified
//! by the rule. They illustrate trade-offs and confer no edit permission.
use serde_json::{Value, json};

struct Rule {
    code: &'static str,
    name: &'static str,
    description: &'static str,
    valid: &'static str,
    invalid: &'static str,
    cost: &'static str,
}

macro_rules! rules {
    ($($code:literal, $name:literal, $rule:literal, $ok:literal, $bad:literal, $cost:literal;)*) => {
        const RULES: &[Rule] = &[$(Rule {
            code: $code, name: $name, description: $rule,
            valid: $ok, invalid: $bad, cost: $cost,
        }),*];
    };
}

rules! {
    "E0000", "invalid_utf8", "源码必须是有效的 UTF-8，位置按原始字节计。",
        "中 (E4 B8 AD)", "E4 B8", "先确认原编码。替换无效字节可能损坏文本并改变偏移。";
    "E0001", "invalid_character", "源码含无法识别的字符。检查运算符、空白和引号。",
        "let x = 1;", "let x = @;", "核对相邻词法单元，删除字符可能改变分词。";
    "E0002", "unterminated_string", "字符串需要在同一行用双引号闭合。",
        "\"abc\"", "\"abc", "检查转义和闭合位置，避免把后续代码并入文本。";
    "E0003", "invalid_interpolation", "插值表达式需要成对花括号。字面花括号写两次。",
        "$\"{{}}\"", "$\"}\"", "插值会计算表达式，转义只输出文本。";
    "E0004", "invalid_escape", "转义序列必须符合当前字面量的种类和长度。",
        r"b'\x41'", r"b'\x4G'", "核实预期字节或字符，避免改变数据。";
    "E0005", "syntax_error", "当前词不能完成语法结构。结合预期词和恢复区间检查分隔符。",
        "let x = 1;", "let x = ;", "插入标点可能改变嵌套关系，不能替用户补数据。";
    "E0006", "syntax_depth_limit", "语法嵌套超过解析器的深度上限。",
        "let t = a + b; return t + c;", "超过深度上限的嵌套表达式", "提取子表达式时保持求值次数、短路和借用顺序。";
    "E0007", "integer_literal_overflow", "整数文字过大，无法解析为受支持的整数。",
        "42", "999999999999999999999999", "检查单位和位数，截断会改变数值。";
    "E0008", "text_index", "字符串没有下标操作。明确选择字节、标量或字节区间。",
        "s.ByteAt(0)", "s[0]", "一个标量可能有多个字节。按标量计数需要扫描文本。";
    "E0009", "invalid_character_literal", "单引号内须恰有一个字符或一个字节，并在本行闭合。",
        "'中'", "'ab'", "改为字符串会改变类型和长度单位。";
    "E0010", "non_ascii_byte", "字节字面量只允许直接书写可打印 ASCII，其余字节用转义。",
        r"b'\x41'", "b'中'", "单个字节无法表示多字节 UTF-8 字符的全部内容。";
    "E0101", "duplicate_declaration", "同一作用域内的声明名称必须唯一。",
        "let a = 1; let b = 2;", "let a = 1; let a = 2;", "改名时逐个核对引用，避免误改同名声明。";
    "E0102", "invalid_entry_point", "可执行目标需要一个非泛型 int Main() 或 int Main(List<string> args)。",
        "int Main(){ return 0; }", "void Main(){}", "参数和返回值决定命令行输入和进程退出码。";
    "E0103", "unresolved_name", "名称必须已声明、可见，并可在此位置用作相应的值或类型。",
        "let n = 1; return n;", "return missing;", "检查作用域和模块，避免引入同名但语义不同的值。";
    "E0104", "type_mismatch", "实际类型必须符合当前位置的要求。普通值允许 byte 提升为 int，bool 不能隐式转为 string。",
        "var b = ListBuilder<string>(); b.Add(\"yes\");", "var b = ListBuilder<string>(); b.Add(true);",
        "选用已有字符串或显式格式化会产生不同数据。格式化可能增加分配，修改容器元素类型会影响所有调用者。";
    "E0105", "recursive_layout", "按值保存的字段不能形成无限递归布局。",
        "type A { int N; }", "type A { A Next; }", "引入索引需要维护有效性，引入共享句柄会影响别名与 GC。";
    "E0106", "mutable_storage", "不可变类型不能直接或间接包含可变状态。",
        "type A { int N; }", "mutable type B { mut int N; } type A { B Value; }", "改为可变类型会影响可复制性及泛型约束。";
    "E0107", "invalid_return", "非 void 函数的正常退出路径必须提供返回值。",
        "int F(){ return 1; }", "int F(){ return; }", "由业务决定每条路径的结果，默认值可能掩盖失败。";
    "E0108", "invalid_member", "成员必须属于接收者且支持当前读取、调用或更新操作。",
        "s.ByteLength", "s.Length", "对于字符串，字节数和 Unicode 标量数可不同，后者需扫描。";
    "E0109", "argument_count", "调用的实参数量须与函数、方法、构造或枚举分支的签名一致。",
        "int F(int x){return x;} int Main(){return F(1);}", "int F(int x){return x;} int Main(){return F();}",
        "增删实参会改变输入，也可能改变副作用和移交顺序。";
    "E0201", "write_permission", "显式可写借用需要可写的绑定和调用方授权。设 Put 接受 mut int。",
        "var n = 0; Put(mut n);", "let n = 0; Put(mut n);", "开放写权限会让调用者观察到变化，修改副本只影响副本。";
    "E0202", "readonly_path", "写入目标、接收者和所经字段必须允许写入。",
        "var b = ListBuilder<int>(); b.Add(1);", "let b = ListBuilder<int>(); b.Add(1);", "核对写入对象。修改绑定或方法权限会扩大可变范围。";
    "E0203", "invalid_move", "独占值不能按值复制。移交要满足类型、所有者和保存位置的限制。",
        "var b = StringBuilder(); let s = string.From(move b);", "var b = StringBuilder(); let c = b;",
        "移交转移清理责任，快照需要额外存储并可能复制数据。";
    "E0204", "borrow_conflict", "重叠路径不能同时持有冲突借用。隐式可写接收者在激活前可读取独立值，显式 mut 实参立即独占。设 Put 接受 mut int 和 int。",
        "var n = 1; let old = n; Put(mut n, old);", "var n = 1; Put(mut n, n);",
        "提前读取改变取值时刻。复制集合可能增加分配，移动会使原绑定失效。";
    "E0205", "use_after_move", "到达使用点的每条可达路径都必须持有该值。上一轮移交后，循环回边可把失效状态带到本轮。",
        "var b = StringBuilder(); let s = string.From(move b); print(s);",
        "var b = StringBuilder(); let s = string.From(move b); b.Append(\"x\");",
        "重新初始化不会恢复原数据，复制快照可能分配。提前 break 会漏处理输入，须先核对循环意图。";
    "E0206", "argument_mode", "实参的普通读取、mut 或 move 模式须与形参一致。设 Put 接受 mut int。",
        "var n = 0; Put(mut n);", "var n = 0; Put(n);", "mut 允许写回，move 转移所有权，均需调用方明确同意。";
    "E0301", "integer_overflow", "整数常量和常量运算结果须在有符号 32 位范围内。",
        "2147483647", "2147483647 + 1", "缩放或截断数值会改变运算结果。";
    "E0302", "division_by_zero", "除法和取余的除数不能为零。",
        "42 / 2", "42 % 0", "为零值定义错误路径或回退结果，不能默认替换分母。";
    "E0401", "invalid_handle_type", "共享句柄的目标类型和可空性须匹配，null 需要可空句柄上下文。",
        "let x: Shared<Node>? = null;", "let x: Shared<Node> = null;", "允许空值后，调用方需处理缺失分支。";
    "E0402", "invalid_shared_construction", "共享对象要满足可共享的类型要求。含共享字段的记录须通过 shared 构造。",
        "mutable type P {} int Main(){let p = shared P(); return 0;}", "type P {} int Main(){let p = shared P(); return 0;}", "共享存储引入别名、分配和 GC 依赖。";
    "E0403", "nullable_handle_access", "可空共享句柄必须先用 if let 取得非空只读视图。设 link 是可空句柄。",
        "if (let n = link) { return n.Id; }", "return link.Id;", "明确空分支的处理，不能凭空假定非空。";
    "E0404", "readonly_handle", "复制或重新绑定只读共享句柄不能恢复写权限。设 a 是可写句柄。",
        "a.Id = 3;", "let b = a; var c = b; c.Id = 3;", "扩大写权限可能改变其他别名观察到的数据。";
    "E0405", "shared_path_borrow", "共享路径不能作为普通独占借用或方法接收者。设 t 是共享句柄。",
        "var p = t.Player; Hit(mut p);", "Hit(mut t.Player);", "修改副本不会写回共享对象，显式写回需重新核对别名。";
    "E0501", "gc_dependency", "使用 --no-gc 时，入口的可达调用和所需代码必须能证明不依赖追踪 GC。",
        "int Main(){ return 0; }", "mutable type P {} int Main(){let p = shared P(); return 0;}", "核对 gc_path。启用 GC 会改变部署体积和运行成本。";
    "E0601", "unresolved_module", "导入路径和限定访问须指向可加载的直接依赖模块。",
        "import std.io;", "import missing;", "核对清单、大小写和模块来源，换用依赖后需重查所有目标。";
    "E0602", "import_conflict", "导入限定名和别名不得重复或与所在作用域的声明冲突。",
        "import std.io as streams;", "import std.io; import std.io;", "改别名后同步更新当前文件的限定访问。";
    "E0603", "import_cycle", "直接和间接模块依赖必须无环。",
        "a → b → c", "a → b → a", "抽取公共声明可能改变模块身份和可见性。";
    "E0604", "private_declaration", "跨模块访问须有公开授权，公开签名不能泄露私有类型或约束。",
        "pub type X {} pub X Make(){ return X(); }", "type X {} pub X Make(){ return X(); }", "公开构造和字段可能绕过工厂验证。";
    "E0701", "non_exhaustive_match", "match 必须逐一处理所有分支。设 K 有 A 和 B 两项。",
        "match(k){ K.A => 1, K.B => 2 }", "match(k){ K.A => 1 }", "补全分支要明确结果和载荷用途，丢弃载荷可能触发清理。";
    "E0702", "invalid_pattern", "匹配对象和模式必须对应，每个分支只能出现一次，载荷绑定须与声明一致。",
        "match(k){ K.A => 1, K.B => 2 }", "match(k){ K.A => 1, K.A => 2 }", "合并重复分支前核对各自的结果和副作用。";
    "E0703", "incompatible_results", "match 分支和 yield 出口须能产生共同的非 void 结果。",
        "match(k){ K.A => 1, K.B => 2 }", "match(k){ K.A => 1, K.B => true }", "转换或包装结果会改变后续类型及数据含义。";
    "E0704", "invalid_yield", "yield 只退出最近的块表达式，所有正常出口都要给出结果。",
        "let n = { yield 1; };", "let n = { let x = 1; };", "return 会退出函数，改变控制流和清理时机。";
    "E0801", "unhandled_error", "可失败调用需就地匹配或显式传播。设 Read() 的错误类型与当前 throws 一致。",
        "let n = Read()?;", "let n = Read();", "传播失败会提前退出，之前完成的写入不会回滚。";
    "E0802", "error_contract", "throw 或 ? 的错误类型须与当前 throws 一致，Main 须就地处理错误。",
        "void F() throws Fault { throw Fault.Busy; }", "void F(){ throw Fault.Busy; }", "扩大错误契约需同步核对所有调用者的失败路径。";
    "E0803", "invalid_error_mapping", "跨错误类型传播需用目标错误分支包装源错误，载荷类型须精确匹配。",
        "Read()?(Outer.Source)", "Read()?()", "映射改变调用方收到的错误，不能吞掉原始载荷。";
    "E0901", "unstable_view_source", "借用视图需要稳定的只读来源和只读绑定。",
        "let xs = [1]; let view = xs[..];", "var xs = [1]; let view = xs[..];", "保存快照延长存储寿命，独立副本可能增加分配。";
    "E0902", "view_escape", "视图不能超出来源的有效范围，不能作为返回值逃逸。",
        "string F(string s){ return s; }", "StringView F(string s){ return s.ViewBytes(0, 0); }",
        "ToOwned() 复制选区并可能分配。返回区间要求调用者保留来源。";
    "E0903", "text_boundary", "文本区间和字符读取须满足字节范围与 UTF-8 标量边界。",
        "\"中\".ViewBytes(0, 3)", "\"中\".ViewBytes(0, 1)", "字节偏移与字符序号不同，调整范围可能改变选取内容。";
    "E1001", "invalid_type_argument", "类型参数及实参数量、位置和存储能力须符合声明。",
        "List<int>()", "List<int, byte>()", "换用元素类型会影响实例、存储布局和复制成本。";
    "E1002", "type_argument_inference", "先从已知实参精确推导类型参数。证据冲突或不足时需显式给全类型实参，不能只靠返回目标或 where 反推。设 T Pick<T>(T a, T b) 返回 a。",
        "Pick<int>(b'A', 66)", "Pick(b'A', 66)",
        "显式选择 int 后允许 byte 提升。Pick(b'A', b'B') 则选择 byte。两者都可返回 65，只有 int 能保存 300。更换实例可能改变布局和后续调用。";
    "E1003", "type_expansion_limit", "泛型替换、实例和具体布局须能在编译器限制内完成展开。",
        "void F<T>(T x){if (false) { F<T>(x); }}", "void F<T>(T x){F<List<T>>([x]);}", "固定递归实参或拆分类型会改变实例数、代码体积和布局。";
    "E1101", "optional_type", "普通可选值须显式包装或解包。None 需要足够的类型依据。",
        "let n: int? = None;", "let n = None;", "Some 和 None 表达不同数据，回退表达式只在缺失时求值。";
    "E1102", "propagation_member_access", "要在错误传播成功后访问成员，请先用括号确定传播边界。",
        "(Read()?).Size", "Read()?.Size", "区分错误早退和可选短路，两者的失败路径不同。";
    "E1201", "duplicate_constructor", "同一记录只能声明一次公开顺序构造。",
        "pub type A { pub constructor; }", "pub type A { pub constructor; pub constructor; }", "公开构造意味着调用方依赖字段顺序。";
    "E1202", "invalid_destructure", "解构必须逐一列出全部字段，字段与绑定都不可重复。",
        "let Pair { A: a, B: _ } = p;", "let Pair { A: a } = p;", "忽略字段会丢弃数据并可能释放资源。";
    "E1301", "invalid_list_operation", "列表操作需要匹配的接收者和元素类型，空列表需要上下文。",
        "let xs: List<int> = [];", "let xs = [];", "标注明确元素类型，已有列表不会逐项隐式转换。";
    "E1302", "list_bounds", "下标、区间、容量及移除操作必须满足已知的列表边界。",
        "[1][0]", "[1][1]", "先检查长度或显式处理缺失，截断下标会选中不同数据。";
    "E1303", "loop_target", "break 和 continue 只能作用于当前函数或 Lambda 内部的循环。",
        "while (true) { break; }", "break;", "提前跳出会改变处理次数及退出清理。";
    "E1401", "shadowed_binding", "局部声明不得遮蔽已有外层绑定。",
        "let a = 1; { let b = 2; }", "let a = 1; { let a = 2; }", "改名后核对捕获列表及体内的引用身份。";
    "E1501", "missing_capability", "结构相等须沿字段和载荷证明。Key 蕴含 Equatable，反向不成立。",
        "Set<int>()", "Set<List<int>>()", "换键会改变相等性、冲突行为和存储成本。";
    "E1502", "interface_contract", "接口要求显式实现，类型实参、接收者、参数模式、返回及 throws 须精确匹配。设 S 仅实现 Sink<int>。",
        "where S : Sink<int>", "where S : Sink<byte>", "改动契约要复核所有实现与调用，调整约束顺序不能消除冲突。";
    "E1503", "borrow_parameter", "借用类型参数只能在允许的借用位置使用，不能假设可复制或保存。",
        "void Read<borrow T>(T x){}", "T Save<borrow T>(T x){return x;}", "保存借用值可能超出来源寿命，改为拥有值需明确复制或移交成本。";
    "E1601", "collection_operation", "集合的元素、键值、展开来源和读写操作须与集合种类一致。",
        "let xs = [1]; let ys = [..xs];", "let ys = [..1];", "展开会写入新集合，可能复制元素并分配存储。";
    "E1602", "duplicate_key", "字典初始化中不能重复指定同一个已知键。",
        "Dictionary { 1: 2, 3: 4 }", "Dictionary { 1: 2, 1: 4 }", "保留首值和覆盖旧值会产生不同结果，须明确冲突策略。";
    "E1701", "function_signature", "Lambda 需要明确的目标函数类型。参数模式、返回类型和 throws 须匹配。泛型函数值须显式实例化。",
        "let next: fn(int) -> int = x => x + 1;", "let next = x => x + 1;",
        "标注固定调用签名，改变类型或错误契约要复查使用点。";
    "E1702", "invalid_capture", "外层局部变量和参数须显式捕获。只读捕获不能写入，写入需要可写来源、mut 捕获及 borrow mut fn 目标。设 Count 接受只读借用谓词。",
        "Count([limit] (x) => x >= limit)", "Count(x => x >= limit)",
        "捕获延长借用到调用结束。扩大写权限可能使后续实参冲突，错误退出也不会回滚已完成的写入。";
    "E1703", "callback_escape", "借用回调只能在借用期内同步调用或转借，不能保存、返回或转为普通函数值。",
        "int Run(borrow fn(int) -> int f){return f(1);}", "fn(int) -> int Keep(borrow fn(int) -> int f){return f;}",
        "返回函数必须独立于借用环境，改为显式传参会改变调用者的责任。";
    "E9001", "tool_failure", "参数、清单、文件读写或工具链故障。按具体消息核对输入和命令。",
        "lite check main.lite", "lite check --unknown", "工具失败时不能信任旧产物，应在相同输入上重新检查。";
    "E9002", "fix_failure", "修复计划或写入复核失败。核对快照、权限、计划和回滚状态。",
        "重新预览当前源码", "套用过期计划", "保留并发改动，复核实际磁盘内容后再决定是否应用。";
}

fn lookup(code: &str) -> Option<&'static Rule> {
    RULES.iter().find(|rule| rule.code == code)
}

pub(super) fn name(code: &str) -> &'static str {
    lookup(code).map_or("unclassified", |rule| rule.name)
}

pub fn explain(code: &str) -> Result<Value, String> {
    let rule = lookup(code).ok_or_else(|| format!("未知诊断编号 {code}"))?;
    Ok(json!({
        "code": rule.code, "reason": rule.name, "rule": rule.description,
        "examples": {"valid": rule.valid, "invalid": rule.invalid},
        "cost": rule.cost
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_rules_have_distinct_names_examples_and_costs() {
        let mut names = std::collections::BTreeSet::new();
        for r in RULES {
            let result = explain(r.code).unwrap();
            assert!(names.insert(r.name));
            assert_eq!(result["reason"], r.name);
            assert_eq!(result["rule"], r.description);
            assert_eq!(result["examples"]["valid"], r.valid);
            assert_eq!(result["examples"]["invalid"], r.invalid);
            assert_ne!(r.valid, r.invalid);
            assert!(!r.cost.is_empty());
            assert!(result.get("snapshot").is_none());
            assert!(result.get("diagnostic_ref").is_none());
        }
        for invalid in ["", "E9999", "E1002 ", "E1002.1", "1"] {
            assert!(explain(invalid).is_err());
        }
    }

    #[test]
    fn documented_examples_reproduce_their_codes() {
        let body = "int Main(){@ return 0;}";
        for (code, context) in [
            ("E0104", body),
            (
                "E0204",
                "void Put(mut int x, int y){} int Main(){@ return 0;}",
            ),
            ("E0205", body),
            (
                "E1002",
                "T Pick<T>(T a, T b){return a;} int Main(){return @;}",
            ),
            ("E1003", "@ int Main(){F(42); return 0;}"),
            ("E1101", body),
            ("E1303", body),
            (
                "E1502",
                "interface Sink<T>{void Put(T x);} type Out:Sink<int>{pub void Put(int x){}} void F<S>(S s) @ {} int Main(){F(Out());return 0;}",
            ),
            ("E1701", body),
            (
                "E1702",
                "int Count(borrow fn(int) -> bool f){return 1;} int Main(){let limit=5;return @;}",
            ),
            ("E1703", "@ int Main(){return 0;}"),
        ] {
            let r = lookup(code).unwrap();
            crate::check(&context.replace('@', r.valid), true).unwrap();
            let errors = crate::check(&context.replace('@', r.invalid), true).unwrap_err();
            assert!(errors.iter().any(|d| d.code == code), "{code} {errors:?}");
        }
    }
}
