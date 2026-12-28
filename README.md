# LiteLang

LiteLang 是一门原生编译型语言。目标是让 AI 能在有限上下文中编写、检查和修改代码，让人能从接口和改动本身判断程序行为。

我们喜欢 C# 的表达能力，也看重原生程序的执行速度和部署体积。第一条设计原则是**函数内部尽量简洁，函数和模块的边界行为明确**。

LiteLang 编译器将成为这门语言的第一个大型项目。我们会沿着[自举路线](docs/design/self-hosting.md)逐步用 LiteLang 重写编译器，用实际开发中遇到的问题决定优先加入哪些语言特性。

## 运行 v0.4.0

[v0.4.0](docs/design/v0.4.0/README.md) 提供 Windows x64 原生编译器、可独立运行的词法器、解析器和名称解析器。三个程序都用 LiteLang 编写，按[同一份清单](selfhost/lite.toml)分别构建。Rust 种子继续负责类型、权限、调用图和 LLVM 原生生成。

在 PowerShell 7 中准备 Rust MSVC 工具链、x64 CPython 3.11、MSVC x64 Build Tools 和 Windows SDK。第一条命令将固定版本的 LLVM 安装在 `target/llvm`。已解压工具包时，可直接按包内 README 操作。

```powershell
.\tools\setup-llvm.ps1
cargo build --locked --release --bins
$lite = ".\target\release\lite.exe"
& $lite check --project selfhost/lite.toml --all-targets --no-gc --json
foreach ($name in "lexer","parser","resolver") {
    & $lite build --project selfhost/lite.toml --target $name --no-gc
    if ($LASTEXITCODE) { throw "build failed" }
}
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets --count-only
```

去掉 `--count-only` 会输出[名称绑定事件](docs/design/v0.4.0/events.md)。程序读取实际清单和可达的目录成员，从嵌入的同版标准库原文加载所需模块。它会标出等待类型检查的成员，完整语义检查使用 `lite check`。无 GC 程序仍会为列表、字典和字符串分配内存。

### 找到一个声明和所有调用

```powershell
& $lite definition --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 4479 --json
& $lite references --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
& $lite context --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --intent change-signature --max-bytes 16384 --json
& $lite impact --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
& $lite rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --json
```

第一条从词法器的调用找到[扫描器声明](selfhost/src/syntax/scanner/scan.lite)。按项目查询能看到三个调用点，分别负责词法错误映射、语法错误区间和损坏插值的关联位置。仅选 lexer 会遗漏后两处。以上命令可只用 `lite.exe` 离线运行。更多用法见[九个语义命令](docs/design/v0.4.0/queries.md)。

改名默认预览。先复核 `coverage`、完整编辑列表和仓库外的公开调用者，再用同一组选项加上 `--apply --plan-id <预览标识>`。改公开函数还需 `--allow-public`。依赖、目录成员或清单改变后必须重新查询。将新名换成已占用的 `Offset` 会报错并保留原文件。项目 `fix --apply` 写入前也会复查全部目标。见[写入保护与边界](docs/design/v0.4.0/context.md)。

### 处理原始字节

```powershell
cmd.exe /d /c "selfhost\.lite\lexer\lexer.exe < selfhost\src\syntax\scanner\scan.lite > target\scanner.jsonl"
Get-Content target\scanner.jsonl -Tail 1
cmd.exe /d /c "selfhost\.lite\parser\parser.exe < selfhost\src\cmd\parser\main.lite > target\parser.jsonl"
Get-Content target\parser.jsonl -Tail 1
```

用文件重定向保留原始字节。词法器成功时以 v1 `Eof` 结束，解析器以 v2 `Summary` 结束。标准输入最多 64 MiB，名称解析器对每个源码文件采用相同上限。源码错误退出 1，命令、读取、容量或刷新失败退出 2。使用期间无需安装编译器、Python 或 LLVM。

### 从旧版迁移

文件模式继续使用 `lite check main.lite`，不搜索相邻清单。多文件目录模块须显式使用 `--project`。局部变量不能与可见的参数或局部变量同名。`lite fix main.lite --json` 只预览，`--apply` 可应用已验证的分号等修复，无法替你选择新的绑定。参见[迁移清单](docs/design/v0.4.0/migration.md)、[接口与借用泛型](docs/design/v0.4.0/language.md)和[有序集合](docs/design/v0.4.0/collections.md)。

```powershell
& $lite build tests/v04_language/lookup.lite --no-gc
.\tests\v04_language\lookup.exe
$LASTEXITCODE
```

[字典示例](tests/v04_language/lookup.lite) 把两个不同作用域的同名键分别映射到 20 和 22。重复插入保留首值，程序退出 42。构建器移交后再使用会被拒绝，改用独立快照会复制表项。

## v0.1.0 兼容示例

首版将单个 UTF-8 `.lite` 文件编译成独立的 Windows x64 程序。检查和接口查询只需要编译器。原生构建使用 LLVM 和 MSVC，程序运行时不需要安装 LiteLang、Rust、Python 或 LLVM。

从源码构建时，在 Windows x64 的 PowerShell 7 中准备 Rust MSVC 工具链、MSVC x64 Build Tools 和 Windows SDK。下面的 LLVM 安装步骤使用 x64 CPython 3.11 和 pip，只写入项目的 `target/llvm`。已解压编译器包的用户可以直接按包内 README 操作。

```powershell
cargo build --locked --release
$lite = "$PWD\target\release\lite.exe"
& $lite check examples\player.lite --json
& $lite api examples\player.lite --json
.\tools\setup-llvm.ps1
& $lite build examples\player.lite --no-gc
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
cargo test --locked
cargo test --locked --test native -- --ignored
.\tools\verify.ps1 -Release
```

第一条命令可在没有 LLVM 的环境运行。第二条显式运行首版 Windows 原生测试。最后一条验证当前版本。需要 Rust 的 rustfmt、Clippy 和 rust-docs 组件、本地 Git 历史中的 `df1bae6` 及创建临时硬链接与目录连接的权限。验证包含故障注入、三组独立协议、修改重放、离线构建和两个包的解压复测。工具包、七个独立原生样例及分项报告在 `dist/`，见[本版实测](docs/experiments/v0.4.0-windows-x64.md)。原来的性能数据见 [v0.1.0 验收记录](docs/experiments/v0.1.0-windows-x64.md)。

## 从哪里开始

- [v0.1.0 语言与工具](docs/design/v0.1.0/README.md) 用两个完整示例说明首版行为和验收目标。
- [设计进度与文档索引](docs/README.md) 列出已达成的共识、开放问题和下一步实验。
- [AI 协作指南](AGENTS.md) 说明如何在本仓库查找依据、修改和验证。
- [内存管理讨论](docs/design/memory.md) 从一个缓冲区被重复使用的例子开始。

本版限定单线程 Windows x64。跨函数传递共享句柄、动态分派、跨项目重命名和无 Rust 重建仍在范围外。

## 项目历史

2019 年的 C# 脚本解释器保留在 [`master` 分支](https://github.com/UnSkyToo/LiteLang/tree/6c4c18acee7992000ee0b2e334315c36f127e6bb)。
