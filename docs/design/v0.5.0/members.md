# v0.5.0 · 成员解析、方法调用与泛型实例化

**[决策 0035](../../decisions/0035-members-and-instances.md)已采纳。** 现行规则见[名称唯一与作用域](../../decisions/0026-scope-and-name-resolution.md)、[静态接口](../../decisions/0030-static-interfaces.md)和[借用泛型](../../decisions/0031-borrow-generics.md)。下一阶段沿用已选定的[类型身份](../../decisions/0033-type-identity-and-interning.md)与[局部类型推导](../../decisions/0034-local-type-inference.md)。以下把 v0.4.0 的实测结果、建议的自举实现和待定语言变化分开。

## 一处调用，三种问题

`selfhost/src/semantics/source/load.lite` 的 `Read<borrow P>` 带有 `where P : SourceProvider`。它对 `provider.ReadSource(name)` 做穷尽匹配。这个调用必须保留三层信息。

| 问题 | 本例中的答案 |
| --- | --- |
| 为什么允许这个调用 | `P` 的约束公开了 `SourceProvider.ReadSource`。接收者只读，参数为 `string`，返回 `string?`，失败类型为 `SourceError` |
| 哪些类型提供了实现 | `Disk` 和 `Memory` 都显式实现该接口 |
| 这个项目的哪些实例会走到它 | 在原始三目标工程里，`Read<Disk>` 和 `Configuration<Disk>` 的两个调用点都选中 `Disk.ReadSource`。`Memory.ReadSource` 未出现在这里的可达实例中 |

### v0.4.0 原始工程复查

从 `dd9983c` 仓库根执行，位置使用原始 UTF-8 字节。独立 `resolver.exe` 的名称事件与 Rust CLI 的完整检查结果属于不同阶段。

```powershell
$lite = ".\target\release\lite.exe"
& $lite definition --project selfhost/lite.toml --all-targets --no-gc --file src/semantics/source/load.lite --offset 2773 --json
& $lite implementations --project selfhost/lite.toml --all-targets --no-gc --symbol semantics.source.SourceProvider.ReadSource --json
```

`definition` 指向 `source.lite` 的 [517,527)。`implementations` 分列两个实现者与两条调用边，后者的起点分别为 2764、5725。另查 `syntax.ast.DiagnosticSink.Report`，有 `Counter` 和 `Builder` 两个实现，原工程没有可达的该接口分派实例。直接调用具体方法和通过约束调用要分开统计。

独立名称解析器在三目标工程中延后 2,407 处依赖接收者类型的使用，包括 1,288 处读、1,015 处调用、67 处写和 37 处 `field` 角色。`inputs.Add(arg)`、`provider.ReadSource(name)`、`sink.Report(item)` 都在其中。仅按 `Add` 搜索会得到 71 个同拼写的待处理调用，无法判定接收者和参数权限。

## 值得借鉴的机制

| 工具链 | 对 LiteLang 的启发 |
| --- | --- |
| C# | [成员查找与重载解析](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions#125-member-lookup)先确定可用声明。[扩展方法](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions#128103-extension-method-invocations)在普通调用没有适用方法时才参与。[虚方法](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/classes#1564-virtual-methods)还需区分被选择的声明和实际实现 |
| Rust | [接收者候选](https://doc.rust-lang.org/reference/expressions/method-call-expr.html)有确定顺序。rustc 将[试探与确认](https://rustc-dev-guide.rust-lang.org/hir-typeck/method-lookup.html)分开，[单态化收集](https://rustc-dev-guide.rust-lang.org/backend/monomorph.html)从实际需要的实例出发 |
| Go | [选择器](https://go.dev/ref/spec#Selectors)和[方法集](https://go.dev/ref/spec#Method_sets)有明确规则。[Go 1.27](https://go.dev/doc/go1.27)允许具体类型的方法自带类型参数，接口方法仍不支持。官方编译器可按[类型形状和字典](https://go.googlesource.com/proposal/+/master/design/generics-implementation-dictionaries-go1.18.md)共享部分机器码 |

### 名字相同，顺序是否应该影响工具结果

以下是用 v0.4.0、`--no-gc --test-runtime` 编译的完整反例。两次仅交换 `where` 的约束顺序，换行均为 LF。`definition` 查询 `x.Read()` 的方法名，`implementations` 分别按两条接口方法的声明位置查询。

```csharp
interface A { int Read(); }
interface B { int Read(); }
type X : A, B { pub int Read() { return 42; } }
int Run<T>(T x) where T : A, B { return x.Read(); }
int Main() { return Run(X()); }
```

| 约束顺序 | `definition` | 分别查 A、B 时的实例记录数 | 原生返回 |
| --- | --- | --- | ---: |
| `A, B` | `main.A.Read` | 1、0 | 42 |
| `B, A` | `main.B.Read` | 0、1 | 42 |

两次都是 `X.Read`。`src/sema/interfaces.rs` 的 `contract` 按约束顺序取首个同名方法，`src/query/relations.rs` 又按这一来源筛选实例。若把 `B.Read` 改成 `mut`，两个契约冲突，类型和约束声明处均报 `E1502`。

本机 Roslyn 5.12 和 rustc 1.100.1 在对应的无继承关系双接口或双 trait 示例中分别报 `CS0121` 和 `E0034`，指定 A 后均返回 42。Go 依[嵌入接口规范](https://go.dev/ref/spec#Embedded_interfaces)可合并相同签名，签名不同时拒绝。本机没有 Go 编译器。

**已选定同契约共用实现，保留全部来源。** 记录所有匹配的接口成员，按稳定位置排序。方法名称、接收者权限、参数类型及模式、返回类型、可选层级和 `throws` 必须一致。查询任一契约都能追到此次使用，汇总具体调用时按调用位置、调用方实例与实际目标去重。接口声明仍有各自的 `SymbolId`。查询若需要唯一声明，应返回候选或要求进一步选择，避免批量编辑默选第一个。新旧协议用显式版本或可兼容的附加字段区分。

## 建议的检查顺序

1. **先判定点号左侧。** `io.WriteLine` 走文件导入，`SourceError.Failure` 走枚举分支，`List<int>.From` 走内置类型操作，`file.Path` 和 `inputs.Add` 走实例成员。按绑定身份判定，不能看首字母大小写。接收者本身有错误时保留根因。
2. **在静态类型上选名。** 具体记录查所属声明的字段或方法。类型参数只查声明约束。内置集合和标准操作也应能查询有效签名、接收者权限和来源。保持同一类型内名字唯一。暂缓用户重载、扩展方法、自动展开内嵌成员和多级自动解引用。
3. **代入类型。** `Box<int>.Get` 的所属类型已给出 `T = int`，应将它代入参数、返回值和错误类型。若未来支持方法独立声明 `U`，再从方法实参推导或显式提供 `U`。类型参数按声明区分，禁止重复绑定。不得用实参重新推导已确定的所属类型参数。
4. **核对调用。** 先检查成员种类、访问权限和接收者可写性，再检查实参、借用冲突、移交与错误处理。接收者求值一次，按源码顺序求值实参。选中成员后发生错误就地报告，禁止换到无关函数。`?.` 沿用已有短路条件，缺失时不求值参数。共享路径的方法限制继续生效。
5. **对具体实例解析实际目标。** 在泛型定义处验证全部方法体，未使用的错误也要报告。对选中入口可达的调用代入具体实参，按已声明的接口实现关系绑定。按调用边传播 I/O、GC 和失败信息。避免用所有实现的并集描述某次调用。

## 实例身份和原生生成

候选表示如下，独立名称事件 v1 继续保留类型阶段之前的状态。

```text
调用位置      = 所属快照内的 UseId 与调用区间
成员查询      = 接收者 TypeId、NameId、操作种类、可见范围及约束环境
函数实例      = 具体声明 SymbolId、所属类型 TypeId（可无）、方法或函数的 TypeArgsId
实际调用边    = 构建目标、调用方实例、调用位置、被调用实例
```

内置操作用受信任的操作标识承载，可直接降为指令，不要求伪造声明或独立函数。多个同名成员、多个调用点和多个具体实例不能共用一个按名称索引的槽。不要把调用点加入实例去重键，否则同一函数会在不同调用点被重复生成。

- 延续 v0.4.0 的可达单态化。用 `InstanceId` 标识同一快照内的具体语义实例。先登记实例再入队，复用同实例递归，保留不断扩张的泛型递归、深度与实例数限制。统计语义实例、实际生成函数、原生代码段和构建时间，不能从实例数推断最终机器码份数。
- LiteLang 自举端先独立产出声明绑定、替换后签名、实例清单和调用边，按规范化定义与实参对照 Rust。暂由 Rust 生成 LLVM。若体积测量暴露大量重复，再评审按形状共享实现，保留调用者可查的具体语义和副作用。

## 方法独立声明类型参数

v0.4.0 允许方法使用所属类型的参数。v0.5.0 已选定开放记录上的泛型实例方法，继续静态分派。接口方法暂不引入自己的类型参数。以下是候选语法，`Attach` 这一行在 v0.4.0 报 `E1001`。

```csharp
type Pair<K, V> { K Left; V Right; }
type Box<T> {
    T Value;
    Pair<T, U> Attach<U>(U other) {
        return Pair<T, U>(this.Value, other);
    }
}
int Main() {
    let box = Box<string>("name");
    let pair = box.Attach(42);
    return pair.Right;
}
```

先由 `Box<string>` 固定 `T = string`，再从 `42` 得到 `U = int`，返回 `Pair<string, int>`。显式调用拟写作 `box.Attach<int>(42)`。方法形参不得遮蔽所属类型形参。静态检查器要区分两组替换，并把实例登记、递归检查和查询证据接到同一条调用边上。

本机把方法移为顶层 `Pair<T, U> Attach<T, U>(Box<T> box, U other)` 并调用 `Attach(box, 42)`，v0.4.0 无 GC 原生程序退出 42。新能力的收益在于能从接收者找到操作，并将所属类型实参和本次调用引入的实参分别展示。自举端可用批量诊断的 `batch.ReportTo(mut sink)` 检验独立的借用形参。现有顶层 `ReportAll` 仍可用。

## 复核与 AI 反馈

- `tests/v04_language/report.lite` 中同一处 `sink.Report(item)` 选中 `Builder.Report` 和 `Counter.Report`。`ReportAll<Counter>` 经直接调用和 `Forward` 到达，实例仍只登记一次。程序退出 42、`live=0`。
- 给 `tests/v04_language/providers.lite` 分别追加调用 `Both()` 或 `FromMemory()` 的 `int Main()`，在工作目录准备无末尾换行的 UTF-8 文本 `中!` 作为 `input.txt`。两版都返回 42。前者的 `Load<Disk>` 带 `fs.read`，`Load<Memory>` 不读盘。后者没有 `Load<Disk>` 的可达实例，仍能查到两种显式实现。
- 对 `Box<int>` 调用两次 `Get`，对 `Box<string>` 调用一次。v0.4.0 的实例清单只含两种 `Box.Get`。另测只读接收者调用可写方法报 `E0202`，无约束的 `T` 调方法报 `E1502`，方法名只命中同名字段时报 `E0108`。
- 建议由 `definition` 给出声明来源，`implementations` 区分全部显式实现和选定目标的实际分派，`context` 补充所属类型实参、方法实参、具体签名、实参转换和权限。`impact` 比较改动前后的真实调用边及副作用。公开结果带快照、目标和原始字节位置，不能让 AI 依赖内部数字编号。

[泛型接口与能力检查](interfaces.md) · [局部推导](inference.md) · [类型身份](type-identity.md) · [自举路线](../self-hosting.md) · [文档索引](../../README.md)
