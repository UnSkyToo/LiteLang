# 解析器对照协议与人工样例

**v0.3.0 已实现的测试协议。** 这是独立解析器的输出，区别于 [lexer 事件 v1](../v0.2.0/lexer.md)和 [CLI 诊断 JSON](diagnostics.md)。协议词汇与人工样例在 M0 固定，恢复节点细则在集成时补充。

## 输入、输出与退出码

`parser.exe` 和 `parser-reference.exe` 从 stdin 读一份文件，逻辑文件名为 `<stdin>`。驱动负责把实际文件名与测试样例关联。保留 UTF-8 BOM、CRLF、中文、补充平面字符、零字节和 `0x1A` 的原始字节位置。输入上限 64 MiB，沿用[标准流故障规则](../v0.2.0/io-stdlib.md)。文件可为空，语法阶段不要求入口、文件系统上的依赖或类型正确。

stdout 为 UTF-8 JSON Lines，逐行 LF，无 BOM 和日志。内容中的换行与控制字符必须转义。先写规范化节点，再写有序诊断，最后恰好一条 `Summary` 并检查刷新。按解析后的字段比较，忽略 JSON 键顺序和等价字符串转义。

| 退出 | 稳定结果 |
| --- | --- |
| 0 | 成功，完整的文件根，无错误，`status="ok"` |
| 1 | 源码有错。允许部分树，`status="error"`。无效 UTF-8 只写 `E0000` 诊断及汇总，不输出伪造的树。词法致命错误停止当前文件，不合成成功 EOF |
| 2 | I/O、超限或工具故障。错误信息尽力写到 stderr，禁止把日志放入 stdout。失败优先于先前诊断。已输出的前缀不重发，调用方丢弃本次结果 |

## 规范化方法

1. 从文件根开始，按源码顺序深度优先，先输出父节点。记录 `event="Node"`、`kind`、相对父节点的 `role`、`start`、`end`、直接 `children` 数量。下标是从零开始的原始字节半开区间。根覆盖 `[0,N)`。同一列表角色按声明顺序连续出现。每个节点的子树由数量界定，无需暴露内部 ID、容量、哈希顺序或地址。
2. 仅在需要时添加 `text`、`op`、`mode`、`flags`、`value`、`code`。名字、路径和十进制原文写 `text`，解码字符串和布尔值写 `value`，字节和字符写无符号整数。`flags` 按固定顺序 `pub,unique,mutable,mut` 只列存在项。参数和实参的 `mode` 固定为 `read/mut/move`。无可选子项时省去对应角色，空块和空列表仍保留外层节点。
3. 序列化未降级的源语法。声明保留源码次序，限定名、泛型实参、分支、显式忽略、`throws`、`mut`、`move`、作用域和赋值目标都可观察。多余圆括号可以并入外层表达式范围，名称词本身的位置仍能从独立子项或 `text` 对照。操作符使用原文拼写。作用于不同操作数的树必须能区分。
4. `ErrorExpr / ErrorStmt / ErrorDecl / ErrorType` 是结构节点，`code` 指向错误类别，范围对应被跳过的源码或零宽缺口。另用 `event="Diagnostic"` 编码 `code,start,end,recovery` 和必要的 `expected,found,related`。诊断按起点、编号、终点稳定排序。`recovery` 取 `insert_missing_token`、`error_node`、`synchronize` 或 `stop`。跳过范围和虚拟符号通过诊断中的 `skipped` 或 `inserted` 保留。比较编号、位置、预期、恢复动作和关联来源，消息措辞及会话内 ID 不参与等价判定。
5. `Summary` 包括 `version=1`、`status`、`bytes`、`nodes`、`errors`、`truncated`。统计实际发出的节点和错误，截断后结果必为错误。检查未闭合的子树、重复结束、越界、无进展、异常退出或额外输出。嵌套节点的区间可以重叠，不能套用词法事件相邻区间不重叠的断言。

损坏的导入仍占据 `import` 角色，使用 `ErrorDecl`，后续导入保持原顺序。连续逗号之间缺失的形参用 `param` 角色的零宽 `ErrorType` 表示。无效 UTF-8 的 `Summary.bytes` 统计完整原始输入，包括首个故障之后的字节。

### 节点表

下表给出规范化词汇与关键角色。完整细则存放在 `tests/v03_protocol/nodes.txt`，包括标签、必填字段、子项顺序和可选性，由两端分别实现，不能从任一解析器的输出反推期望。

| 结构 | 节点与子项 |
| --- | --- |
| 文件与声明 | `File` 下按 `import / decl` 排序。`Import, TypeDecl, EnumDecl, Variant, Field, Constructor, Function, Parameter`，保留类型参数、名、返回、错误、函数体和可见性。标准库私有无体声明可以被语法解析，平台授权留给检查器 |
| 类型 | `Type` 的 `text` 为路径，`arg` 子项递归保存实参，`OptionalType` 包裹元素类型。保留源码写出的 `T?` 与 `Option<T>` 的拼写差异 |
| 语句 | `Block` 按 `stmt` 保存语句。`Bind, Destructure, FieldBind, Assign, ExprStmt, Return, Throw, Yield, If, While, Foreach, Break, Continue, MatchStmt`。`Return` 有零或一个 `value` |
| 表达式 | `Name, Integer, Boolean, Byte, Char, String, Null, Interpolate, Unary, Binary, Call, Argument, Member, OptionalMember, Propagate, Shared, With, FieldUpdate, List, Index, Slice, FromEnd, BlockExpr, MatchExpr`。二元子项按 `left,right`，调用按 `target,arg…`，切片按 `target,start?,end?` 输出，传播另有可选映射路径 |
| 匹配 | `Arm, Pattern` 按 `pattern,binding?,body` 的关系保留绑定，忽略写 `_`。块体和表达式体沿用各自的节点 |

## 手工编写的预期输出

输入 `int Main() { return 1; }` 无末尾换行，共 24 字节。以下七个节点与汇总可直接用作测试数据。

```jsonl
{"event":"Node","kind":"File","role":"root","start":0,"end":24,"children":1}
{"event":"Node","kind":"Function","role":"decl","start":0,"end":24,"children":3}
{"event":"Node","kind":"Type","role":"return","start":0,"end":3,"children":0,"text":"int"}
{"event":"Node","kind":"Name","role":"name","start":4,"end":8,"children":0,"text":"Main"}
{"event":"Node","kind":"Block","role":"body","start":11,"end":24,"children":1}
{"event":"Node","kind":"Return","role":"stmt","start":13,"end":22,"children":1}
{"event":"Node","kind":"Integer","role":"value","start":20,"end":21,"children":0,"text":"1"}
{"event":"Summary","version":1,"status":"ok","bytes":24,"nodes":7,"errors":0,"truncated":false}
```

反例 `int Main() { return 1 + ; }` 共 27 字节，缺少右操作数。关键结构和诊断如下，节选仅列两行。分号保留给外层语句，不能被恢复过程吃掉。完整协议仍须输出其他节点与错误汇总。

```jsonl
{"event":"Node","kind":"ErrorExpr","role":"right","start":24,"end":24,"children":0,"code":"E0005"}
{"event":"Diagnostic","code":"E0005","start":24,"end":25,"expected":["expression"],"found":";","recovery":"error_node"}
```

## 比较与裁决

- 先核对人工样例，再对比 Rust 与 LiteLang。分别比较 `a + b * c` 和 `(a + b) * c`、`F(a,G(b,c),d)`、`List<Arm<ExprId>>`、`(Read()?).Size`、`user?.Name ?? fallback`，再覆盖插值内的块、泛型、切片与控制流。
- 合法输入必须完整一致，损坏输入对比首个根因、其他独立诊断、恢复后有效声明、错误节点和汇总。共同遗漏由人工期望和隐藏语料发现。不得将同一错误改成一串无关诊断后按“都失败了”判定通过。
- 在测试端限制每份输入的时间、事件数和输出大小，记录可重放的原始字节、首个差异、节点路径、两端附近事件和退出码。固定种子生成输入，最小化失败后加入手写回归。允许两端内部构建次序不同，不允许按任意重排源码来消除差异。

[解析器设计](parser.md) · [诊断](diagnostics.md) · [验收](acceptance.md)
