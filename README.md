# LiteLang

LiteLang 是一门原生编译型语言。目标是让 AI 能在有限上下文中编写、检查和修改代码，让人能从接口和改动本身判断程序行为。

我们喜欢 C# 的表达能力，也看重原生程序的执行速度和部署体积。第一条设计原则是**函数内部尽量简洁，函数和模块的边界行为明确**。

LiteLang 编译器将成为这门语言的第一个大型项目。我们会沿着[自举路线](docs/design/self-hosting.md)逐步用 LiteLang 重写编译器，用实际开发中遇到的问题决定优先加入哪些语言特性。

## v0.8.0 正在开发

**[TODO · 换机后由独立 AI 完成 M6 盲测](TODO.md)**。正式评测尚未启动（0/24），待新环境就绪后单独执行。

**编译工具体积决策**　已接受 S04 四个编译工具的体积增长。今后增长 10% 作为复查触发线，触发后核对增长来源和部署成本。保留原始测量和复查标记，用户程序与 SDK 的预算分别核对。

[整版方案](docs/design/v0.8.0/README.md)已批准。[集成记录](docs/experiments/v0.8.0-integration.md)列出基线、换代预演和当前缺口。开发期新增的整数、数据模块、测试与维护命令由新版编译器验证。Rust 程序保留为 v0.7.0 共同子集的独立参考。下文仍说明正式版的安装和使用。

## 运行 v0.7.0

[v0.7.0](docs/design/v0.7.0/README.md) 已实现 Windows x64 六目标工具链。见[交接记录](docs/experiments/v0.7.0-windows-x64.md)。第六个自举目标是 `cmd.lite`。它在同一进程中检查程序、回答查询和验证候选，驱动原生构建。保留最小的 `cmd.native` 以及四个独立前端。旧包和原锁单独存放。整版切换须通过[放行清单](docs/design/v0.7.0/acceptance.md)。

在 PowerShell 7 中把核验过的开发包解压至 `dist/preview-0.7.0`，或将下方路径改为本次解压目录。在仓库根运行下列命令。检查和查询无需安装 LLVM。原生构建使用随开发包提供的 LLVM 20.1.8 和运行库，需要 x64 开发者环境中的 MSVC CRT 和 Windows SDK。日常命令和自举都不需要 Rust、Cargo 或 Python。详见[使用说明](tools/USAGE.md)及[工具链选择与回退](docs/design/v0.7.0/migration.md)。

```powershell
$kit = (Resolve-Path .\dist\preview-0.7.0).Path
$lite = Join-Path $kit "lite.exe"
& $lite --version
& $lite check examples/batch.lite --no-gc --json
& $lite build examples/batch.lite --no-gc
if ($LASTEXITCODE) { throw "batch build failed" }
.\examples\batch.exe
$LASTEXITCODE
```

从原始源码开始时，先核验 [v0.6.0 发行物及 L0](docs/experiments/kickoff-v0.6.0.md)，再按[自举步骤](docs/design/v0.7.0/rebuild.md)构建。历史 `native.exe` 由 Rust 生成，首次启动只需要这一个旧编译入口。Cargo 构建出的 `target/release/lite.exe` 是测试侧参考程序。

### 从一次调用看类型与权限

[batch.lite](examples/batch.lite) 的预期退出码是 **42**。回调依次检查 1、20、22，只把后两项加到 `total.Sum`。把 `>=` 换成 `>` 仍能通过类型检查，退出码却变为 22。

```csharp
interface Sink<T> {
    mut void Report(T item);
}

mutable type Total : Sink<int> {
    mut int Sum;

    pub mut void Report(int item) {
        this.Sum += item;
    }
}

type Batch<T> {
    List<T> Items;

    void ReportTo<borrow S>(mut S sink, borrow fn(T) -> bool include)
        where S : Sink<T>
    {
        foreach (let item in this.Items) {
            if (include(item)) {
                sink.Report(item);
            }
        }
    }
}

int Main() {
    let values: List<int> = [1, 20, 22];
    let limit = 20;
    let batch = Batch<int>(values);
    var total = Total(0);
    batch.ReportTo(mut total, [limit] (x) => x >= limit);
    return total.Sum;
}
```

```powershell
& $lite type examples/batch.lite --span 596..648 --why --max-bytes 4096 --json
& $lite ownership examples/batch.lite --offset 615 --json
& $lite rename examples/batch.lite --offset 518 --to minimum --json
```

1. `type --why` 选中整个调用。`Batch<int>` 给出 `T = int`，实参 `total` 给出方法形参 `S = Total`。实例中 `sink.Report` 静态调用 `Total.Report`。传入只实现 `Sink<string>` 的接收者会触发 `E1502`，因为此处需要 `Sink<int>`。
2. `ownership` 选中 `mut total` 中的名字。调用期间 `total` 独占可写，`limit` 只读借用，回调不得保存或返回。列表可分配内存，借用环境本身无需堆分配。将 `var total` 改成 `let total` 会触发 `E0201`，漏写 `[limit]` 会触发 `E1702`。
3. `rename` 预览阈值改名，需同时覆盖声明、捕获列表和回调体。

### 构建六个自举目标

```powershell
& $lite check --project selfhost/lite.toml --all-targets --no-gc --json
if ($LASTEXITCODE) { throw "project check failed" }
foreach ($name in "lexer","parser","resolver","checker","native","lite") {
    & $lite build --project selfhost/lite.toml --target $name --no-gc
    if ($LASTEXITCODE) { throw "$name build failed" }
}
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets --count-only
$checker = ".\selfhost\.lite\checker\checker.exe"
& $checker examples/batch.lite --no-gc
& $checker --project selfhost/lite.toml --target checker --no-gc --count-only
& $checker --project selfhost/lite.toml --all-targets --no-gc --count-only
```

[自举清单](selfhost/lite.toml) 支持独立目标和整组构建。`resolver` 输出[名称事件 v1](docs/design/v0.4.0/events.md)，需要类型才能确定的成员保留为 `deferred`。`checker` 从原始文件或清单、可达源码及内嵌的同版标准库直接分析类型、调用、借用、控制流和实例，输出[类型事件 v1](tests/checker/protocol.md)。两者默认输出 UTF-8 JSON Lines，`--count-only` 只保留末行 `Summary`，不减少检查。检查器本身用 `--no-gc` 构建，执行时再加此选项才要求被检查的目标也不依赖追踪 GC。无 GC 程序仍会为列表、字典和字符串分配内存。

[独立检查器](docs/design/v0.5.0/checker.md) 无需其他前端、预生成分析结果或开发工具。`lite check` 和查询共用 LiteLang 语义分析，运行时无需 `checker.exe`。`checker-reference.exe` 仅用于开发对照，两端分别读取同一批源码。

### 同一份源码上的查询与构建

```powershell
& $lite query --batch examples/questions.json --json --json-version 2 --max-bytes 4096
& $lite toolchain show --linker lld --json
& $lite build --project selfhost/lite.toml --all-targets --jobs 2 --profile dev --plan --why --json
& $lite mir --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 2305 --why --max-bytes 4096 --json
& $lite verify --mir --json
```

[批量请求](examples/questions.json)在同一份输入上查声明、类型和权限。`work` 显示实际读取、解析和检查次数。4 KiB 首屏可能只展示部分事实。保留原命令，追加 `--cursor` 和 `page.next_cursor` 继续。把 `x >= limit` 改成 `x > limit` 后旧游标会失效。

显式配置的构建从本次成功报告中取 `output` 或各项 `outputs`。错误时核对 `publication` 和 `cleanup`。显式 `--backend selfhost` 仅委托同版单目标入口。首个 MIR 查询解释 `ByteAt` 的短路条件，换成偏移 2750 可查看临时字符串清理。

### 从诊断查到原因

```powershell
& $lite explain E0501
$report = & $lite check examples/cycle.lite --no-gc --json --json-version 2 | ConvertFrom-Json
if ($LASTEXITCODE -ne 1 -or $report.diagnostics[0].code -ne "E0501") { throw "expected E0501" }
$ref = $report.diagnostics[0].diagnostic_ref
& $lite explain examples/cycle.lite --no-gc --diagnostic $ref --json
& $lite context examples/cycle.lite --no-gc --intent fix --diagnostic $ref --max-bytes 8192 --json
```

通用规则可离线查看。后三条故意要求共享环程序禁用 GC，预期都退出 1。`diagnostic_ref` 指向这次检查的具体诊断。工具版本、输入、目标或 `--no-gc` 改变后应重新检查，不能按旧数字 `id` 继续。`type`、`ownership`、`explain`、`context --intent fix` 的 JSON 使用 v2，旧入口 `--json` 默认 v1，显式加 `--json-version 2` 切换。

[查询 v2](docs/design/v0.5.0/type-queries.md) 分开报告选中结果 `resolution`、分析范围 `coverage`、单项事实 `known / error / blocked / unchecked` 和本页展示量 `page`。按原始 UTF-8 字节从 0 定位，`--span` 左闭右开，与 `--offset` 互斥。`--max-bytes` 含输出末尾 LF。有 `page.next_cursor` 时保留原命令、预算与输入，追加 `--cursor` 和该值续查。正常分页不改变退出码。完整成功退出 0，源码错误或所需事实不完整退出 1，参数、陈旧引用、预算不足或工具故障退出 2。

### 找到一个声明和所有调用

```powershell
& $lite definition --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 4479 --json
& $lite references --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
& $lite context --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --intent change-signature --max-bytes 16384 --json
& $lite impact --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
& $lite rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --json
```

`--file` 相对于清单所在目录。第一条从词法器的调用找到[扫描器声明](selfhost/src/syntax/scanner/scan.lite)。合并六个目标后还要检查语法、名称、MIR、查询和修改模块中的调用。仅选 lexer 会遗漏这些调用。以上命令可只用 `lite.exe` 离线运行。更多用法见[原有九个语义命令](docs/design/v0.4.0/queries.md)。

改名默认预览。先复核 `coverage`、完整编辑列表和仓库外的公开调用者，再用同一组选项加上 `--apply --plan-id <预览标识>`。改公开函数还需 `--allow-public`。依赖、目录成员、清单或协议版本改变后必须重新预览。将新名换成已占用的 `Offset` 会报错并保留原文件。项目 `fix --apply` 写入前也会复查全部目标。`impact --patch` 只在内存中对比 ChangeSet v1 前后的检查状态、类型、权限、成本和未知差异。候选通过检查后仍需运行行为测试。分页结果与外部补丁均无写权限。见[写入保护与边界](docs/design/v0.4.0/context.md)。

### 处理原始字节

```powershell
cmd.exe /d /c "selfhost\.lite\lexer\lexer.exe < selfhost\src\syntax\scanner\scan.lite > target\scanner.jsonl"
Get-Content target\scanner.jsonl -Tail 1
cmd.exe /d /c "selfhost\.lite\parser\parser.exe < selfhost\src\cmd\parser\main.lite > target\parser.jsonl"
Get-Content target\parser.jsonl -Tail 1
```

用文件重定向保留原始字节。词法器成功时以 v1 `Eof` 结束，相邻 `->` 是一个符号。解析器以 v3 `Summary` 结束，新增节点见[语法事件表](tests/v03_protocol/nodes-v3.txt)，旧 [v2](tests/v03_protocol/nodes-v2.txt) 保留作回归对照。标准输入最多 64 MiB，名称解析器与检查器对每个源码文件采用相同上限。源码错误退出 1，命令、读取、容量或刷新失败退出 2。工具故障时丢弃未完成的输出。使用期间无需安装编译器、Python 或 LLVM。

### 从旧版迁移

参见 [v0.5.0 迁移清单](docs/design/v0.5.0/migration.md)和[语言整合规则](docs/design/v0.5.0/language.md)。用户清单无需添加 `checker`。

| v0.4.0 写法 | v0.5.0 的调用约定 |
| --- | --- |
| `let xs = List<int>();` | 仍可用，也可写 `let xs: List<int> = [];`。不从后续语句推导孤立的 `[]`。`fn` 仍可作变量名 |
| `Pick(b'A', 66)` | 仍因 `byte` 与 `int` 推导冲突报 `E1002`。显式选 `Pick<int>` 后才允许提升 |
| `b.Add(b.Count)` | 稳定的隐式可写接收者可先预留，读完长度再激活写入。显式 `mut` 实参后读取同一路径、准备时移交接收者仍拒绝 |
| 具体接口和借用泛型函数 | 接口和具体方法可各带类型参数，接口成员暂不自带方法形参。约束只验证已确定的实参。同契约保留全部来源，具体调用边去重 |

文件模式如 `& $lite check examples/add.lite`，不搜索相邻清单。多文件目录模块须显式使用 `--project`。局部变量不能与可见的参数或局部变量同名。`& $lite fix examples/batch.lite --json` 只预览，`--apply` 可应用已验证的分号等修复，无法替你选择新的绑定。参见[上版迁移清单](docs/design/v0.4.0/migration.md)、[接口与借用泛型](docs/design/v0.4.0/language.md)和[有序集合](docs/design/v0.4.0/collections.md)。

```powershell
& $lite build tests/v04_language/lookup.lite --no-gc
if ($LASTEXITCODE) { throw "lookup build failed" }
.\tests\v04_language\lookup.exe
$LASTEXITCODE
```

[字典示例](tests/v04_language/lookup.lite) 把两个不同作用域的同名键分别映射到 20 和 22。重复插入保留首值，程序退出 42。构建器移交后再使用会被拒绝，改用独立快照会复制表项。

## v0.1.0 兼容示例

首版将单个 UTF-8 `.lite` 文件编译成独立的 Windows x64 程序。检查和接口查询只需要编译器。原生构建使用 LLVM 和 MSVC，程序运行时不需要安装 LiteLang、Rust、Python 或 LLVM。

从源码构建时，先按上文准备原生工具和预编译库。已解压编译器包的用户可以直接按包内 README 操作。

```powershell
& $lite check examples\player.lite --json
& $lite api examples\player.lite --json
& $lite build examples\player.lite --no-gc
if ($LASTEXITCODE) { throw "player build failed" }
.\examples\player.exe
```

程序打印 `阿青 100 -> 90`。把 `examples/player.lite` 中的 `var player` 改成 `let player`，再次检查会得到 `E0201`，同时指出调用和只读声明。修改副本会让原玩家保持 100 点生命值，因此编译器不会代选修法。

| 示例 | 构建与运行结果 |
| --- | --- |
| [add.lite](examples/add.lite) | 退出码 42，可用 `$LASTEXITCODE` 查看 |
| [player.lite](examples/player.lite) | 默认与 `--no-gc` 构建都保留受伤前的快照 |
| [builder.lite](examples/builder.lite) | 转移构建器后打印 `LiteLang`。移动后再使用会得到 `E0205` |
| [cycle.lite](examples/cycle.lite) | 默认构建静默返回 0。`--no-gc` 会在后端前拒绝 `Main → MakeCycle → shared Node` |

产物与源文件同目录，`.lite/<文件主名>/` 保存 `program.ll`、`program.obj`、`program.map` 和运行库中间文件。请先检查构建退出码，失败不会替换上次的 exe。无 GC 构建仍可为动态字符串和构建器分配内存。

## 验证与历史基线

```powershell
$env:CARGO_BUILD_JOBS = "2"
$env:RUST_TEST_THREADS = "2"
cargo test --locked
cargo test --locked --test native -- --ignored
cargo test --locked --all-targets -- --include-ignored
.\tools\verify.ps1 -Release
python -I tools/check_delivery.py --packages
```

第二条 Cargo 命令单跑首版 Windows 原生测试，第三条包含全部原生测试。发布验证会重跑测试，需要 Python 3.11、rustfmt、Clippy、rust-docs、已缓存的 Cargo 依赖、已准备的原生工具链、本地历史 `df1bae6`、`dd9983c`、`2bbf492`、旧包与版本化报告，以及创建临时硬链接和目录连接的权限。请在没有设置个人工具覆盖变量的新开发者 PowerShell 中运行。

验收在空目录复建整套工具，收齐[全部证据](docs/design/v0.7.0/acceptance.md)后才可交接 `dist/lite-0.7.0-windows-x64.zip`、`dist/lite-samples-0.7.0-windows-x64.zip` 和 `dist/reports-0.7.0/`。第二个包包含 add、player、builder、cycle 和五个自举程序。见[本版复核步骤](docs/design/v0.7.0/rebuild.md)和[前版验收](docs/experiments/v0.6.0-windows-x64.md)。更早的历史见 [v0.4.0 实测](docs/experiments/v0.4.0-windows-x64.md)与 [v0.1.0 验收记录](docs/experiments/v0.1.0-windows-x64.md)。

审查前用 `git status --short --untracked-files=all` 清点新增文件，分别查看 `git diff` 与 `git diff --cached`，运行 `git diff --check`、`git diff --cached --check` 和 `python -I tools/check_delivery.py`。两次 Git 检查均不覆盖未跟踪文件。按[提交规范](docs/git-commit-convention.md)准备英文主题与正文，提交、标签和推送另行安排。

## 从哪里开始

- [v0.1.0 语言与工具](docs/design/v0.1.0/README.md) 用两个完整示例说明首版行为和验收目标。
- [设计进度与文档索引](docs/README.md) 列出已达成的共识、开放问题和下一步实验。
- [AI 协作指南](AGENTS.md) 说明如何在本仓库查找依据、修改和验证。
- [内存管理讨论](docs/design/memory.md) 从一个缓冲区被重复使用的例子开始。

本版用户程序限定在 Windows x64 上单线程执行。项目构建可并行调度多个进程。跨函数传递共享句柄、动态分派和跨项目重命名仍在范围外。

## 项目历史

2019 年的 C# 脚本解释器保留在 [`master` 分支](https://github.com/UnSkyToo/LiteLang/tree/6c4c18acee7992000ee0b2e334315c36f127e6bb)。
