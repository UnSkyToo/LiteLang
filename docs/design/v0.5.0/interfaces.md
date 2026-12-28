# v0.5.0 · 泛型接口、能力检查与静态分派

**[决策 0036](../../decisions/0036-generic-interfaces.md)已采纳。** 已选方向见[显式接口](../../decisions/0030-static-interfaces.md)、[借用泛型](../../decisions/0031-borrow-generics.md)、[类型身份](../../decisions/0033-type-identity-and-interning.md)、[局部推导](../../decisions/0034-local-type-inference.md)和[方法与实例](../../decisions/0035-members-and-instances.md)。v0.4.0 仅支持非泛型接口。

## 从自举工程的两个用例出发

**诊断接收者。** `selfhost/src/syntax/ast/ast.lite` 已有 `DiagnosticSink`、`Counter`、`Builder` 和 `ReportAll`。一旦名称、类型和语法阶段要分别保留各自的诊断载荷，批量报告算法可以共用，接收者仍只接受自己支持的载荷类型。若只有一种载荷，保留专用接口即可。

```csharp
pub interface Sink<T> {
    mut void Report(T item);
}

pub mutable type Counter : Sink<Diagnostic> {
    pub mut int Count;
    pub constructor;

    pub mut void Report(Diagnostic item) {
        this.Count += 1;
    }
}

pub void ReportAll<T, borrow S>(mut S sink, ListView<T> items)
    where S : Sink<T>
{
    foreach (let item in items) {
        sink.Report(item);
    }
}
```

假设 `items` 是稳定的 `List<Diagnostic>`，`counter` 是可写的 `Counter`。`ReportAll(mut counter, items[..])` 从实参得到 `S = Counter` 和 `T = Diagnostic`，再检查 `Counter : Sink<Diagnostic>`、接收者权限和视图来源。换成 `List<string>` 后，诊断应指向所需的 `Sink<string>` 和实际声明的 `Sink<Diagnostic>`。不得通过自动转文本、复制构建器或丢弃诊断来通过检查。

**查表。** `semantics.resolve.Index` 现在用不同的字典保存绑定、声明头和引用。可以让只需要按键查询的算法独立于存储实现。以下示例不把作用域向父层查找的语义隐藏在普通字典访问中。

```csharp
interface Lookup<K, V> {
    V? Find(K id);
}

type HashIndex<K, V> : Lookup<K, V>
    where K : Key
{
    Dictionary<K, V> Entries;

    pub V? Find(K id) {
        return this.Entries.TryGet(id);
    }
}
```

接口只要求按键查询。哈希实现需要 `Key`，逐项比较的实现可能只需要 `Equatable`。除非接口签名本身要求，不把某个实现的存储约束加给所有实现。普通接口形参先沿用值泛型，独占接收者可用 `<borrow S>` 传入，接收者是否可写另由 `mut` 决定。

## 三门语言给出的不同答案

设 `Head<R,T>(R r)` 返回 `T`，唯一联系是 `R` 必须实现 `Reader<T>`。实参是有一个整数读取实现的 `IntReader`。

| 模型 | `Head(reader)` 如何得到 `T` |
| --- | --- |
| C# | 普通泛型调用不能只凭约束或返回目标推导。用 `Head<IntReader,int>(reader)`，或将形参改为 `IReader<T>` 使 `T` 直接出现在形参中。后者涉及接口值语义，值类型实参可能装箱。[泛型方法](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/generics/generic-methods) · [约束调用](https://learn.microsoft.com/en-us/dotnet/api/system.reflection.emit.opcodes.constrained) |
| Rust | 单一适用的 `Reader<i32>` 实现可帮助求解。再实现 `Reader<String>` 后，缺少其他依据时需要消歧。若每个实现只需确定一种输出，可以用关联类型 `R::Item`。[泛型 trait 与关联类型](https://doc.rust-lang.org/book/ch20-02-advanced-traits.html) · [trait 求解](https://rustc-dev-guide.rust-lang.org/traits/resolution.html) |
| Go | 结构化方法集满足接口。自 Go 1.21 起，已知实参类型的方法签名能与约束中的方法匹配，补出返回类型参数。[推导规则](https://go.dev/doc/go1.21) · [泛型接口](https://go.dev/blog/generic-interfaces) |

本机 Roslyn 5.12 对仅凭约束的调用报 `CS0411`，加 `int` 返回目标也报错。显式给出全部实参和直接接受 `IReader<T>` 的两份调用都返回 42。另测显式实现两种封闭接口的类型，分别返回 42 与 `"text"`。rustc 1.100.1 的单实现例得到 `i32`，补第二个实现后报 `E0283`，加 `i32` 目标或显式选择 `String` 后分别通过。Go 依据规范及 [types2 实现](https://go.dev/src/cmd/compile/internal/types2/infer.go)推演，本机未安装 Go。

## 已选定的规则

1. **约束可以带类型实参。** 支持 `interface Sink<T>`、`interface Lookup<K,V>`、显式 `: Sink<Diagnostic>` 和 `where S : Sink<T>`。接口本身可按需写 `where`。使用 [`TypeArgsId`](type-identity.md) 表达有序实参，按规范化后的精确类型匹配。即使允许 `byte → int`，也不能把 `Sink<int>` 当作 `Sink<byte>`。对某个已知 `Sink<int>` 调用 `Report(b'A')` 时，按普通参数规则检查提升。
2. **每个具体接收者对同一接口定义只允许一组实参。** 泛型类型可声明 `Buffer<T> : Sink<T>`，`Buffer<int>` 与 `Buffer<string>` 是不同接收者。一个类型同时声明 `Reader<int>` 与 `Reader<string>` 先拒绝，避免引入按返回类型重载或依赖调用点选择实现。确有两种含义可显式提供两个适配类型。不同接口同名方法仍按决策 0035，在代入各自实参后核对完整契约并保留所有来源。
3. **约束负责验证。** 沿用[局部推导](inference.md)，只从调用实参或显式类型实参确定替换。`Head<borrow R,T>(R reader) where R : Reader<T>` 的调用先要求 `Head<IntReader,int>(reader)`。单靠 `where`、返回目标和扫描实现列表均不选定 `T`。将来若普遍需要从输入类型推出唯一输出，再独立评估关联类型或受限的约束推导。
4. **小接口按操作组合。** 使用 `where P : DirectoryLister, SourceReader` 表达同时要求两项能力。暂缓接口继承、默认方法、协变与逆变、独立实现块、条件实现、接口方法自带类型参数和静态抽象成员。泛型接口的 `T` 由接口实例确定。具体类型的方法仍按决策 0035 单独声明方法形参。
5. **静态分派沿用已有边界。** 接口只在实现列表和约束中使用，暂不引入普通接口值、`dyn` 或隐式装箱。调用 `sink.Report(item)` 仍使用接收者。实例化后选择实际实现，按调用边传播副作用和 GC 依赖。暂缓共享不同类型的机器码，先测实例数、体积与构建成本。

## 能力检查与可复核证据

`src/ast.rs` 中 `Interface` 还没有自己的形参，`Constraint.bounds` 和实现列表是名称序列。`src/sema/abilities.rs` 对用户接口按名称匹配。若只扩展语法，省略实参检查，`Sink<Diagnostic>` 就可能误满足 `Sink<string>`。

- 语法保留接口路径、实参、声明和约束各自的区间。语义层的要求可表示为内置能力，或 `(接口声明 SymbolId, 实参 TypeArgsId)`。接口约束有专门的角色，不因可驻留就允许把接口当值保存。
- 定义处检查接口的约束和可见性，按实现声明代入接口形参，逐项核对接收者权限、参数模式与类型、返回、可选层级和 `throws`。实现不得额外要求调用者提供未声明的前提。泛型体只能使用当前已知的约束，即使尚无调用方也要检查。
- 调用处先确定类型实参，再验证三件事。类型能否按该泛型参数的规则借用或保存，是否具备声明要求的行为能力，当前值是否允许所请求的访问。`Key` 蕴含 `Equatable`，反向不成立。普通方法名相同不能自行取得接口或内置能力。
- 建议返回“已满足、未满足、暂时无法判断”以及所需证据。已满足时记录内置规则、声明约束或显式实现和替换结果。失败时保留相应字段及声明路径。前序类型错误导致的受阻结果不得成为成功证明。缓存要包含快照、约束环境、被检查类型与完整要求，不能仅以接口名索引。
- 在 `ReportAll` 的泛型体内，`S : Sink<T>` 足以验证 `Report` 调用。实例化时按具体接收者、接口实参和已验证的成员映射选择目标，把调用边绑定到 `InstanceId`。`definition` 展示契约，`implementations` 区分可用实现与实际实例，`context` 展示约束依据，`impact` 复查实现、权限和实际效果变化。跨进程输出仍使用声明位置和快照。

## v0.4.0 自举实验和验收反例

以下均使用 Windows x64 的 `v0.4.0@dd9983c`，没有修改自举工程原件。

- **拆分能力。** 在临时副本将 `SourceProvider` 拆为 `DirectoryLister.ListFiles` 和 `SourceReader.ReadSource`。`Disk` 与 `Memory` 显式实现二者。`Index/Members` 只要求列目录，`Read/Configuration` 只要求读源码，`Discover/Reach/SnapshotOf/LoadFrom` 同时要求两项。两版全目标检查通过，解析器用 `--no-gc --test-runtime` 构建，均为 281 个可达实例，外部操作标签一致。正常入口、未定义名称、缺失导入和重复声明四个输入的退出码和 stdout 字节一致，四次运行均无存活分配。未比较两版全部行为。
- **转调失败。** 仅从 `Discover` 删去 `SourceReader`，向 `Read` 转交 `P` 时得到 `E1502`。另从 `Memory` 的实现列表移除 `SourceReader` 并保留同名方法，新增一个未被调用的函数把它传给 `LoadFrom`，定义处仍报 `E1502`。
- **权限与内置能力。** 只读 `sink` 调用 `mut Report` 报 `E0202`。只有 `Equatable` 的形参用作集合键报 `E1501`。`Wrapper<List<int>>` 被要求满足 `Equatable` 时，现有诊断沿 `Data` 字段指出原因。用 `Key` 约束做相等比较的正例返回 42。
- **静态调用。** `tests/v04_language/report.lite` 的两个 `ReportAll` 实例在生成的 LLVM IR 中分别直调 `Builder.Report`、`Counter.Report`。程序退出 42，测试运行库记录分配 6 次、存活 0。静态分派没有替方法体消除列表和字符串分配。
- **待实现。** `interface Reader<T>` 当前在 `<` 处报 `E0005`。新语法落地后需补齐泛型接口的正反例、同一接口不同实参的隔离、转调中的约束替换、冲突声明重排、仅改变 `mut` 或 `throws` 的错误路径，以及坏程序中的部分查询。对照两端的证明来源、实例目标和副作用。

[函数类型与闭包](functions.md) · [成员调用与实例](members.md) · [类型推导](inference.md) · [文档索引](../../README.md)
