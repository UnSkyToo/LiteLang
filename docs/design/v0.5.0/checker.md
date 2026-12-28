# 独立检查器与类型事件 v1

**已批准。** 本页规定程序名、接口边界、比较单位和首批事件。分析模型见[检查器与中间表示](typed-ir.md)。旧版[名称事件 v1](../v0.4.0/events.md)继续只回答名称阶段能确认的问题。

## 三个程序的分工

| 程序 | 输入、责任和输出 |
| --- | --- |
| `checker.exe` | LiteLang 编写，接受源文件入口或项目清单。读取源码、同版内嵌标准库和目标，直接导入语法、名称、类型、权限与实例分析模块。输出逐行 JSON 或仅汇总 |
| `checker-reference.exe` | Rust 测试专用程序。运行 Rust 种子相同的分析入口，独立投影为类型事件。禁止把任一实现的结果作为另一实现的输入 |
| `lite.exe` | Rust 种子支持本版所有新语法、检查和原生构建。CLI 从同一份 Rust 分析快照提供公开查询、诊断、候选复查和写入保护。无需调用外部 checker 才能工作 |

让 `checker.exe` 在只有源码、清单和它自身的隔离目录工作。不能调用 `lite.exe`、其他自举程序、Rust、Python、LLVM 或参考程序，也不能携带预计算的语法树、声明索引、绑定或答案。允许沿用受信任的平台操作、通用集合存储和标准库原文。原生工具的 `--no-gc` 构建与检查用户程序时是否指定 `--no-gc` 是两件事。工具自身可以在无追踪 GC 的情况下检查使用 `Shared<T>` 的程序。

## 从现有工程接入

`resolve.Build` 依次执行 `Headers / Imports / Bodies`。名称驱动输出名称事件，检查器则在同一进程中接收独占索引，通过受检的只读方法查找源文件、声明和使用。两条路径分别从项目输入开始。

```text
selfhost/
  lite.toml                    新增 checker = "cmd.checker"
  src/cmd/checker/             参数、输出、错误和退出状态
  src/semantics/source/        现有项目快照与标准库来源
  src/semantics/resolve/       构建和只读访问名称结果，保留旧事件驱动
  src/semantics/merge/         共享稳定归并，比较器仅限借用期
  src/semantics/check/
    driver.lite, model.lite    调度与私有表
    pool*.lite, decl*.lite     定义、类型池、签名与规范化
    body*.lite, call*.lite     正文、约束、表达式、调用与捕获
    flow*.lite                 控制流、借用和各条退出边的清理责任
    inst*.lite                 可达实例、具体分派与依赖摘要
    report*.lite               稳定的语义事件投影
```

实现把检查阶段按文件拆分到同一私有模块 `semantics.check`，仅对驱动公开 `Run`，避免跨模块暴露可写索引。下列分层描述依赖关系。各模块以无环依赖组织。公共 ID、只读记录和事件所需的定位信息由较低层提供，不能为了访问一个私有字段开放所有内部构造。`resolve` 可在模块内整体移交独占索引或提供受检只读访问器。`checker` 在本进程内直接读取带标签的 AST 及精确区间，避免把 JSON 重新解析成业务对象。

1. **声明。** 先收集所有可见定义、方法签名、接口和约束，解析开放类型，再核对签名与布局。不同目标共享同一声明环境时才能复用规范类型。错误声明只阻断真正依赖它的结论。
2. **正文。** 按 `BodyId` 处理函数、方法和 Lambda。保留类型、期望、转换、候选、绑定、约束证据、访问路径和诊断。Lambda 单独检查返回和错误出口，保留来自父正文的捕获环境。先检查开放泛型体，未被调用的错误函数也要报告。
3. **安全与执行。** 按需生成有类型的操作和轻量 CFG。明确求值次序、条件求值、借用结束、所有权移交和清理边。执行[所有权检查](ownership-flow.md)后释放不再需要的临时数据。留下支持诊断和查询的证据。
4. **实例与依赖。** 从各入口单独收集实例，按具体实现计算 I/O、文件与进程操作和 GC 路径。区分传递函数值和实际调用。泛型函数未绑定的能力、尚未确定的间接调用都不能被解释成没有效果。
5. **交付。** Rust 侧的 `src/sema.rs` 将有效事实与错误一并返回。`src/analysis.rs` 逐目标合并局部结果，保留各自的可靠性。只有目标完整合法才能取得用于构建的 `CheckedProgram`。不要通过删除诊断、清空受阻项或复用旧快照来取得成功。

## 运行方式

以下命令针对开发构建，从仓库根执行。参考程序由 Cargo 提供，发行包无需携带。

```powershell
$lite = ".\target\release\lite.exe"
& $lite build --project selfhost/lite.toml --target checker --no-gc
if ($LASTEXITCODE -ne 0) { throw "checker build failed" }
$checker = ".\selfhost\.lite\checker\checker.exe"
& $checker --project selfhost/lite.toml --all-targets --no-gc --count-only
& $checker --project selfhost/lite.toml --target checker --no-gc
& .\target\release\checker-reference.exe --project selfhost/lite.toml --target checker --no-gc
```

另支持 `checker.exe main.lite`。在文件模式中增加 `--library` 可按 `lite api` 检查无 Main 的公开入口，覆盖不能证明间接目标安全的回调。`--count-only` 只抑制明细，不跳过类型、权限、可达实例或依赖检查。两种输出的汇总计数和退出码一致。保留旧版的文件模式、清单目标选择、精确大小写、读入上限、原始字节、标准流及失败规则。

## 对照协议

默认输出无 BOM 的 UTF-8 JSON Lines，逐行 LF，stdout 只含协议。恰好一个 `Summary` 收尾。工具错误写 stderr，消费者丢弃不完整输出。退出 0 表示所选范围已完成且通过。退出 1 表示源码错误，附可确认事实、受阻原因和截断状态。退出 2 表示参数、清单、I/O、协议或内部工具故障。未实现的检查必须使验收失败，不能作为普通延后项取得成功。

| 事件族 | 最小可比内容 |
| --- | --- |
| `Declaration / Body` | 所属声明、所在目标、语义签名、形参类别、约束、成员权限、正文范围和状态 |
| `Expression / Conversion` | 来源、角色、原始类型或上下文补全、期望类型、成功类型、转换及依据 |
| `Binding / Call` | 每个待定使用位置的最终声明、内置操作或受阻信息，接收者、契约来源集合、实参模式、具体替换、错误传播与调用合法性 |
| `Capture / Access / Cleanup` | Lambda、外部声明、访问模式、使用路径、关键移交与借用边界、退出类型、资源责任与必要的循环证据 |
| `Instance / CallEdge / Effects` | 可达实例、来源位置、具体分派、间接调用目标集合或未知原因、外部操作、GC 依赖与根路径 |
| `Diagnostic / Summary` | 诊断编号、原因、主位置、相关来源与受阻关系。汇总含 `version=1`、`phase="check"`、目标、各类计数、错误、受阻数、`truncated` 和 `status` |

**比较规则。** 各实现独立输出相同的可观察事实。来源使用根相对路径和半开 UTF-8 字节区间，内置操作使用固定标识。声明使用模块、种类和声明位置。类型使用原始定义和有序规范实参，泛型形参带所属声明和序号。语义实例带所属具体类型及方法或函数实参。隐式操作以来源、角色和必要的同位置序号区分。多目标相同事实可合并，比较时按目标展开。稳定排序，禁止用本地整数 ID、物理地址、生成符号后缀、哈希顺序或诊断自然语言对齐。

不要求两端的 CFG 编号、临时值分配或内部布局相同。比较影响行为的事件次序、成功与失败路径和资源归属，禁止把两条执行次序不同的路径排序后视为相同。字段、顺序、空值、合并和错误恢复见[类型事件表](../../../tests/checker/protocol.md)。此协议用于编译器验收，外部工具消费[查询 JSON v2](type-queries.md)。

### 首份手写期望

使用[完整 161 字节程序](../../experiments/type-facts-v0.4.0.md)。以下为两条事件的字段节选，调用和转换可以具有相同的源码范围。

```jsonl
{"event":"Call","file":"main.lite","start":148,"end":157,"declaration":{"file":"main.lite","start":33,"end":36,"kind":"method"},"receiver_type":"Box<byte>","receiver_mode":"read","result_type":"byte","valid":true}
{"event":"Conversion","file":"main.lite","start":148,"end":157,"role":"return","from":"byte","to":"int","kind":"numeric_widening"}
```

只把 `Other` 中的 `4200` 改为 `true`，两条事实仍成立，汇总失败并在 [85,89) 报 `E0104`。改为 `box.Get(1)` 时，方法签名仍可见，调用必须标为非法，不能拿它生成有效调用边。再改变接收者类型，检查旧目标确实失效。对照失败要保存可重放输入、命令、首个差异和双方邻近事件。

[版本首页](README.md) · [实施计划](implementation.md) · [验收](acceptance.md)
