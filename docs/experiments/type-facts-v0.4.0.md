# v0.4.0 前置实验 · 一处类型错误会影响多少查询

**已在 Windows x64 复核。** 基线 `v0.4.0@dd9983c`，使用现有 `lite.exe`、`resolver.exe` 和 Rust 库。只操作临时副本和内存覆盖。结果用于评审[类型检查器与中间表示](../design/v0.5.0/typed-ir.md)，未修改编译器。

## 无关函数出错，方法定义还能找到吗

以下 `main.lite` 为 UTF-8、无 BOM、LF，含末尾换行，共 161 字节。所有区间左闭右开。

```csharp
type Box<T> {
    T Value;
    T Get() { return this.Value; }
}
int Other() { return 4200; }
int Main() {
    let box = Box<byte>(b'*');
    return box.Get();
}
```

```powershell
lite definition main.lite --offset 152 --no-gc --json
lite references main.lite --offset 33 --no-gc --json
lite definition main.lite --offset 148 --no-gc --json
lite build main.lite --no-gc --test-runtime --json
```

原版构建后运行返回 42，`calls=0 live=0`。生成的 LLVM IR 中有返回 `i8` 的 `Box.Get` 调用和后续的 `zext i8 … to i32`。两个操作对应同一处返回表达式。只把 `Other` 里的 `4200` 换成等长的 `true` 后复跑三个查询。

| 位置和请求 | 原版 | 仅改变 `Other` |
| --- | --- | --- |
| [152,155) `Get`，查定义 | `resolved`，`main.Box.Get` | `deferred`，没有目标 |
| [33,36) `Get` 声明，查引用 | [152,155) 一处 | 仍能选定声明，引用列表空，`coverage.complete=false` |
| [148,151) `box`，查定义 | `resolved`，`main.Main.box` | 仍能找到同一局部声明 |

错误版三个查询均退出 1，`E0104` 指向 [85,89)。不能把此时的空列表理解为没有引用。另做一份反例，保持 `Other` 正确，只把 `box.Get()` 换为 `box.Get(1)`。`E0109` 指向错误调用，查询同一方法名也得到 `deferred`。后者适合检验能否同时表达“已选中方法”和“调用不合法”。

## 三目标工程

给 `selfhost/src/cmd/resolver/main.lite` 的末尾追加以下内容，前后各一个 LF。保留其余文件和所有已有字节位置。

```csharp
int UnrelatedError() { return true; }
```

先后使用 `--project selfhost/lite.toml --all-targets` 和 `--project selfhost/lite.toml --target resolver`。Rust 侧采用 `--no-gc`。用同版 Rust 库的 `workspace::Request`、`Overlay` 和 `analysis::analyze` 获取结果。下表统计使用位置，按同一分析快照中的 `Usage` 行计数。共享位置在合并索引中只计一次，不能把单目标结果相加。

| 分析范围 | 修改 | 名称阶段待解析 | `typed` 已补全 | 最后仍待解析 | 完整检查成功的目标 |
| --- | --- | ---: | ---: | ---: | --- |
| 全部 | 无 | 2,407 | 2,407 | 0 | lexer、parser、resolver |
| 全部 | 追加错误 | 2,407 | 1,412 | 995 | lexer、parser |
| 仅 resolver | 无 | 2,279 | 2,279 | 0 | resolver |
| 仅 resolver | 追加错误 | 2,279 | 0 | 2,279 | 无 |

复算时在 `names::bind(&analysis.snapshot).uses` 统计 `state == "deferred"`，在 `analysis.index.uses` 分别统计 `typed` 与 `state == "deferred"`，并取 `analysis.checked` 的键。完整工程正常时，2,407 处中有 1,916 处落到声明，491 处落到内置操作。错误版仅报告一条 `E0104`。这是 v0.4.0 返回给查询层的结果，不能据此推断出错前检查器做了多少内部工作。

在磁盘临时副本上独立运行 `resolver.exe --count-only`，全目标修改前后均为 2,407 个延后项、0 个名称错误。新函数多出一个类型名使用。用 `lite definition --file … --offset … --json` 对照如下。

| 查询位置 | 改前 | 改后全目标 | 改后仅 resolver |
| --- | --- | --- | --- |
| `src/cmd/resolver/main.lite`，580 | `ListBuilder<string>.Add` | 延后 | 延后 |
| `src/semantics/source/load.lite`，2773 | `SourceProvider.ReadSource` | 延后 | 延后 |
| `src/syntax/ast/ast.lite`，15380 | `DiagnosticSink.Report` | 仍能定位 | 延后 |

后一个位置也由 parser 目标使用。全目标查询的覆盖仍不完整。v0.5.0 应能指明哪些目标提供了证据。

## 另一条实现路径的对照

- 本机 Roslyn 5.12.0，.NET 11.0.1。用 `CSharpCompilation` 和 `SemanticModel` 查询同构的 C# 样例 `static int Run(Box<byte> box) { return box.Get(); }`。独立的 `Other` 加入 `CS0029` 后，`GetSymbolInfo` 仍返回 `Box<byte>.Get()`。两版 `GetTypeInfo` 均为 `byte → int`，`GetOperation` 的调用节点上方均为隐式转换节点。只验证这个样例，不能推广到所有损坏代码。
- 本机 rustc 1.100.1，`--edition=2021 --crate-type=lib --emit=mir -Copt-level=0`。对 `pub fn next(x: Option<u8>) -> Option<i32> { let y = x?; Some(i32::from(y) + 1) }` 的输出观察到 `Try::branch`、分支选择、提前返回和成功路径上的显式转换。本例的 Rust `?` 可传播可选值缺失，LiteLang `?` 仍只传播 `throws` 错误。比较的是表示控制流的办法。
- 本机没有 Go 工具链，Go 部分仅按[官方实现](https://go.dev/src/cmd/compile/README)比较。

[类型检查器草案](../design/v0.5.0/typed-ir.md) · [文档索引](../README.md)
