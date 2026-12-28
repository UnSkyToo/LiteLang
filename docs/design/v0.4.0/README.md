# LiteLang v0.4.0 · 让编译器找到每个名字的声明

**方案及补充选项已批准并实施。** 起点为 [v0.3.0](../v0.3.0/README.md) 的 `main@b9da20f`。已选方向见[决策 0022–0031](../../README.md)，实际取舍见[决策 0032](../../decisions/0032-resolver-integration.md)，逐项结果与原始数据见[验收记录](../../experiments/v0.4.0-windows-x64.md)。[前置实验](../../experiments/resolver-v0.3.0-baseline.md)只验证旧版行为。

## 这一版做成什么

**用 LiteLang 编写一个能读取自己整个项目的名称解析器，并让开发者能从一次调用查到声明、审查改动影响、验证重命名。**

v0.3.0 的解析器知道 `scanner.Next(source, mut cursor)` 是一次调用。v0.4.0 需要知道 `scanner` 来自当前文件的哪条导入、`Next` 指向哪个声明、另外哪些文件也在调用它，以及改动会影响哪些程序。

| 交付物 | v0.4.0 完成条件 |
| --- | --- |
| `lexer.exe`、`parser.exe` | 继续独立运行，能读新增语法，保留损坏输入的原始位置和可用结构 |
| **`resolver.exe`** | 由扩展后的 Rust 种子以 `--no-gc` 构建的 Windows x64 原生程序。直接读取自己的清单、源码和标准库，完成模块、作用域、声明、可见性和可静态确定的引用绑定 |
| `lite` | Rust 默认编译路径支持本版语言与项目，完成类型、权限、调用图、副作用、GC 和 LLVM 原生生成。提供同源的查询、修改预览和受限应用 |
| 测试与发布 | 独立 Rust 对照、人工期望、真实项目和 AI 修改实验共同验收。保留旧例，解压复测编译器包与七个独立程序 |

需要先推断接收者类型的成员由独立解析器标为 `deferred`，Rust 后续阶段补全，并明确标出来源。本版到达[自举路线](../self-hosting.md)中语义检查的第一步。完整类型检查、后端迁移和脱离 Rust 重建另行验收。

## 先看一次真实的改动

把扫描器的 `Next` 改为 `Advance`。旧版实测有一处声明、两处直接调用，分别位于 `lexer.ScanCode` 和 `parse.Read`。前者映射错误，后者匹配失败并保留源码区间。`identity.Next` 是另一个声明。只改声明和词法器调用会让词法器通过、解析器失败。详见[旧版双入口实验](context.md)。

迁移后的自举项目有 `lexer`、`parser`、`resolver` 三个目标。即使调用源码只写了一次，也可能被多个目标使用。新增的 `semantics.resolve.HoleAt` 也调用了 `Next`。以下命令在仓库根执行。

```powershell
lite build --project selfhost/lite.toml --target resolver --no-gc
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets

lite context --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --intent change-signature --max-bytes 16384 --json
lite impact --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
lite rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --json
```

最后一条只给预览。它找到一处声明和三处真实调用，排除 `identity.Next`、`NextStringPart`、注释与普通字符串，显示受影响目标和外部兼容风险。若改名为已经存在的 `Offset`，报告冲突并拒绝写入。若在预览后改了导入或增加同模块文件，旧计划失效。

再把一个只在函数体中加入 `print("trace");` 的候选交给 `lite impact --patch`。即使签名和退出码不变，报告也要指出新增 stdout 影响。是否破坏事件流由独立运行验证。**工具须同时说明查到了什么、分析覆盖了哪里、还有多少结果没展示。**

## 从一个小程序看语言变化

以下是原生验收的单文件程序。为了便于阅读，用整数和字符串表示作用域与名字。正式解析器使用带来源校验的 `ScopeId` 和 `NameId`。

```csharp
key type LookupKey {
    int Scope;
    string Name;
}

int Main() {
    let left = LookupKey(1, "Score");
    let right = LookupKey(2, "Score");
    var entries = DictionaryBuilder {
        left: 20,
        right: 22,
    };

    let duplicate = entries.Insert(LookupKey(1, "Score"), 99);
    let table = Dictionary<LookupKey, int>.From(move entries);
    return match (duplicate) {
        InsertResult<int>.Inserted => 1,
        InsertResult<int>.Existing(first) => {
            if (table[left] != first) { yield 2; }
            yield first + table[right];
        }
    };
}
```

同一拼写在两个作用域各有记录。重复插入应保留 20，原生程序退出 **42**。去掉 `key` 仍可比较两个 `LookupKey`，用作字典键则拒绝。在 `From(move entries)` 后使用原构建器应被拒绝。表可分配堆存储，移交应复用原表。需要保留可写构建器时改用 `ToDictionary()`，承担独立快照成本。

## 版本范围与阅读顺序

| 问题 | 已交付能力 | 详读 |
| --- | --- | --- |
| 如何用普通类型构建符号表 | 同类型结构相等，显式 `key`，编译器保证哈希一致。`interface`、`where`、静态实例与 `<borrow T>` | [语言与调用权限](language.md) |
| 如何登记声明、去重且保序 | 不可变 `Dictionary/Set` 和独占构建器、`Insert/InsertView/Upsert`、视图查询、初始化与 `..` 展开 | [集合和成本](collections.md) |
| 如何从真实目录读取工程 | 入口参数、`std.path`、`std.env`、`std.fs`、只读文件、目录枚举、自动推导副作用、清单多目标、文件级别名 | [路径和 I/O](files.md) · [目录模块](modules.md) |
| 如何区分同名与同一声明 | 每份快照共享名称表，临时强类型 ID，外部可重新定位。禁止局部遮蔽和用户重载，顶层名称统一 | [身份管理](identity.md) · [名称解析](resolution.md) |
| 如何独立验证自举 | 读原始项目，先登记后绑定，规范化事件。对照完整数据、受阻状态和原始位置 | [resolver 与协议](resolver.md) |
| AI 如何查询并安全修改 | 定义、引用、检索、依赖、显式实现、查找解释。按意图取上下文，分析修改前后影响，受限重命名与统一 `ChangeSet` | [查询 JSON](queries.md) · [上下文、影响与改名](context.md) |
| 旧代码怎么迁移，怎样判定完成 | 兼容旧入口，迁移自举工程。M0–M6 分阶段集成，A01–A21 逐项交证据 | [迁移](migration.md) · [实施与分工](implementation.md) · [验收](acceptance.md) |

## 随版本批准的细节

1. **项目选择。** 首版使用显式 `--project lite.toml`、`--target` 和 `--all-targets`。清单只用可在 LiteLang 直接解析的有限 TOML 子集。原有文件入口不搜索清单。
2. **语言边界。** 本版接口只描述实例方法，`borrow` 先放在顶层函数上。可提前确定的字典重复键给出两处位置，动态重复按契约失败，集合重复保留第一次。新增关键字、内置名和首批标准库签名按专题表实施。
3. **协议。** 保留词法事件 v1，解析事件升到 v2。名称对照事件和 CLI 查询分别从 v1 开始。旧 `check/api/fix` 的既有字段保留。候选补丁先用带快照的 JSON，查询和预览可完全离线执行。
4. **写入。** `rename` 限局部、形参和可完整绑定的普通顶层函数，默认预览。应用须指定预览计划，项目内重查所有目标。公开函数额外确认外部风险，文件模式仅允许预览公开改名。外部候选可分析，不能借此直接写盘。`fix --apply` 保留原有调用方式和自动修复边界，项目模式写入前也复查其他目标。
5. **自举与交付。** 真实自举代码迁入 `selfhost/lite.toml` 的三目标工程。Rust 路径仍用作默认编译器和语义查询提供者。先完成原生能力，再用 LiteLang 实现独立名称解析。首版平台维持 Windows x64。

## 实施和暂缓项

`M0` 固定基线与手工期望 → `M1` 语法与项目 → `M2` 绑定和类型 → `M3` 原生种子 → `M4` 自举名称解析与 `M5` 查询、修改并行合验 → `M6` 干净构建和发布验证。实际分工见[实施记录](implementation.md)。验收通过、Git 提交和对外发布分别进行。

暂缓 `dyn`、独占泛型、通用返回借用、用户哈希与比较器、长期持有可写槽位的 Entry、文件写入及流句柄、包管理、增量服务、LSP/MCP、自动改签名、成员与跨项目重命名。先让真实编译器证明静态能力、一次性分析和受限修改的收益与成本。

[文档索引](../../README.md) · [旧版验收](../../experiments/v0.3.0-windows-x64.md) · [本版放行条件](acceptance.md)
