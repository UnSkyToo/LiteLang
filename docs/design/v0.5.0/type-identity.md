# v0.5.0 · 类型身份与类型驻留

**[决策 0033](../../decisions/0033-type-identity-and-interning.md)已采纳。** 实现可调整存储布局，外部行为以[整合规则](language.md)为准。已发布的 v0.4.0 行为见[语言规则](../v0.4.0/language.md)和[名称解析](../v0.4.0/resolver.md)。延续[编译器优先](../../decisions/0003-compiler-first.md)与[面向 AI 的接口](../../decisions/0001-ai-first.md)，用自举工程检验方案。

## 从自举工程的一行代码开始

```csharp
var inputs = ListBuilder<string>();
// 循环中 arg 为 string
inputs.Add(arg);
```

在 `selfhost/src/cmd/resolver/main.lite` 中把 `arg` 这一实参改成 `true`，独立名称阶段仍能通过，Rust 检查器在 [584,588) 报 `E0104`，需要 `string`，实际为 `bool`。类型阶段应从接收者推导出 `ListBuilder<string>`，选中对应的 `Add`，把元素类型代入参数，再核对实参。此次改动没有改变任何名称声明。

`v0.4.0` 的 Rust 种子在 `src/ast.rs` 中用递归 `Ty` 表示类型，`TypeRef` 另带源码位置。`src/analysis.rs` 通过成功目标的检查事实补全依赖接收者类型的名字。直接把 `Ty::Param(String)` 这样的局部表示拿来做项目级索引会丢失形参所属声明。已有名义类型与泛型规则继续适用，优先在独立 LiteLang 路径试验新的内部表示。

## 三套工具链的取舍

| 工具链 | 可借鉴的做法 |
| --- | --- |
| C# / Roslyn | [具名类型符号](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.inamedtypesymbol?view=roslyn-dotnet-4.14.0)保留原始定义与类型实参。[TypeInfo](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.typeinfo?view=roslyn-dotnet-4.14.0)区分表达式本身的类型与转换后的类型。[符号比较器](https://github.com/dotnet/roslyn/blob/main/src/Compilers/Core/Portable/Symbols/SymbolEqualityComparer.cs)可显式决定是否比较可空引用标注 |
| Rust / rustc | [区分语法与语义类型](https://rustc-dev-guide.rust-lang.org/ty.html)，在[编译上下文中驻留类型和实参序列](https://rustc-dev-guide.rust-lang.org/memory.html)。比较驻留表示与推导时尝试统一分别处理 |
| Go / types2 | [语言规范](https://go.dev/ref/spec#Type_identity)区分定义类型、结构相同及赋值规则。[Identical](https://go.dev/src/cmd/compile/internal/types2/predicates.go)按定义来源和实参等判定。[Context](https://go.dev/src/cmd/compile/internal/types2/context.go)复用部分实例，未保证全部相同实例唯一化 |

## 已选定的身份边界

| 身份 | 例子 | 有效期 |
| --- | --- | --- |
| `TypeSyntaxId` | 源码中某一个 `List<int>`，保留拼写和区间 | 所属语法树 |
| `NameId` | 文本 `P` | 本次名称表 |
| `SymbolId` | 某个函数声明的形参 `P`，或某个用户类型声明 | 项目快照 |
| `TypeId` | 已确定的 `List<int>`，也可表示带声明形参的开放类型 `List<P>` | 本次类型池 |
| `TypeArgsId` | 有序的类型实参序列，可供多个类型或函数实例复用 | 同一类型池 |

同池内按规范类型分配 `TypeId`，按有序类型实参序列分配 `TypeArgsId`。例如 `Box<int>` 与 `List<int>` 可以共享 `[int]` 的 `TypeArgsId`，两者的定义不同，`TypeId` 也不同。尚未求解的推导变量如何表示留给推导规则讨论。

1. **名义身份。** 用户类型与枚举按声明身份区分，内置项用固定种类或受信任定义。泛型实例使用同一原始定义和逐项相同的有序实参。形参按其声明 `SymbolId` 区分。不要用同名、布局、相同字段或显示字符串推断类型相同。对普通 `T?` 归一为 `Option<T>`，保留嵌套层级。`Shared<T>?` 保留共享句柄的可空位。
2. **类型与使用方式。** 读、`mut`、`move` 属于调用契约，`let/var` 属于绑定权限。类型声明上的 `unique/mutable`、泛型参数的 `borrow` 及 `where` 约束通过声明查得。`List<T>`、`ListBuilder<T>`、`ListView<T>` 分别有独立身份。视图来源和借用期限仍随表达式跟踪。同一个 `TypeId` 不表示同一份存储或相同权限。
3. **项目快照。** 每份项目分析快照共用一个类型池。共享类型的目标可能有不同的调用和权限检查结果。跨快照先拒绝旧 ID，再根据原始定位重新绑定。沿用[名称身份](../../decisions/0023-name-and-symbol-identity.md)的来源与边界检查。

## 候选的类型检查接口

1. **分开回答问题。** `SameType` 比较同池规范类型。`CanAssign` 考虑方向、位置和允许的转换。`Satisfies` 判断接口与内置能力。`CanPass` 再看实参模式、写权限、借用与已移交状态。`byte` 可按值提升至 `int`，两种类型仍各自保留。`List<byte>` 不自动转成 `List<int>`。相同类型也可能不支持值的 `==`。
2. **错误和未定项。** 具名形参已知，尚未推导完的调用变量仍待求解。缺失上下文、受阻和错误分别保留状态、原因和位置，禁止把两个错误当成已证明相同的合法类型。错误传播可抑制派生诊断，不能给构建或写入提供成功证明。

## 用 v0.4.0 已有能力实现

以下为候选存储布局。建议将 ID 构造限制在类型池模块内，表达式类型、约束满足与成员绑定按目标和必要的泛型替换环境保存。

```text
TypeKey    = Builtin(kind) | Parameter(symbol)
           | Named(definition, arguments) | Shared(target, nullable)
Definition = User(symbol) | Builtin(constructor)
ArgKey     = (prefix: TypeArgsId, last: TypeId)
TypeId     = (owner, index)
```

先登记声明头，再解析字段和签名，避免在键内递归展开整个记录。对循环布局和无界泛型增长单独诊断。单态化实例还要考虑函数或方法声明及实际替换，不能单以返回类型作键。

- 使用 `DictionaryBuilder<TypeKey, TypeId>` 去重，以 `ListBuilder<TypeKey>` 反查。按完整键解决哈希碰撞。先归一子类型，再构造外层。相同类型的多次出现分别在侧表关联位置，不把某一处的区间写进共享键。
- v0.4.0 的 `List<TypeId>` 不满足 `Key`。可从空序列开始逐项登记 `(已有前缀, 新实参)`，为前缀分配 `TypeArgsId`。同前缀可以复用，参数数量不限于一项和两项。首版不必为此开放列表深度哈希，也不用复制类型名字符串做键。
- 已驻留且同池的规范类型相等检查只需比较定长身份。首次构造仍需要验证实参、查表并可能扩容。长度为 n 的参数列表需要 n 次前缀查表，反向读取时也有遍历代价。以[现有语言原型](../../experiments/type-pool-v0.4.0.md)验证基本路径，另测缓存命中、全唯一类型、深层嵌套和多目标峰值。
- 外部 CLI 先展示源码拼写、规范类型、定义位置、实参、实际与期望类型、转换或失败原因。包含快照、目标和字节区间。若需压缩单次响应可提供响应内局部索引，不将池下标、地址或哈希作为跨进程身份。仅用于编译器，无需给普通原生程序附加类型注册表。

## 待讨论与验证

- [推导、兼容性与隐式转换](inference.md)讨论哪些位置提供期望类型。比较直接传入 `byte` 与传入 `List<byte>` 的现有行为，复核错误位置和转换方向。
- 用本项目两个 `Diagnostic`、八个不同的 `P` 和同一声明的不同限定写法核对身份。比较递归值表示、按文件驻留和项目驻留的成本，分别记录已命中、唯一输入、构建耗时和总内存。
- 外部查询如何同时展示原始类型、期望类型和转换依据。对同一接收者上的合法调用、错误实参、只读写入、跨快照等长替换，核对 AI 能否分清类型、权限及版本原因。
- [成员解析与实例化](members.md)复用独立 resolver 目前延后的 2,407 处使用位置，按角色比较成员声明或内置操作、实参替换、转换和诊断。名称事件 v1 继续描述类型检查前的状态，类型阶段另作对照。借用检查迁移按[决策 0039](../../decisions/0039-ownership-and-flow.md)纳入本版。暂缓反射、持久类型号和后端改写。

[旧版验收](../../experiments/v0.4.0-windows-x64.md) · [自举路线](../self-hosting.md) · [文档索引](../../README.md)
