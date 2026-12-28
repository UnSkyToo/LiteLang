# LiteLang

LiteLang 是一门原生编译型语言。目标是让 AI 能在有限上下文中编写、检查和修改代码，让人能从接口和改动本身判断程序行为。

我们喜欢 C# 的表达能力，也看重原生程序的执行速度和部署体积。第一条设计原则是**函数内部尽量简洁，函数和模块的边界行为明确**。

LiteLang 编译器将成为这门语言的第一个大型项目。我们会沿着[自举路线](docs/design/self-hosting.md)逐步用 LiteLang 重写编译器，用实际开发中遇到的问题决定优先加入哪些语言特性。

## 运行 v0.3.0

[v0.3.0](docs/design/v0.3.0/README.md) 在 Windows x64 上用 Rust 种子编译器生成了独立的原生解析器。它直接导入 [scanner](selfhost/scanner.lite)，用 LiteLang [解析](selfhost/parse.lite)、[建树](selfhost/ast.lite)和[编码](selfhost/encode.lite)。编译器的默认前端仍在 Rust 中。

在 Windows x64 PowerShell 7 中准备 Rust MSVC 工具链、MSVC Build Tools、Windows SDK 和 x64 CPython 3.11。以下命令把原文件直接送进标准输入，避免 PowerShell 文本管道改变字节。

```powershell
.\tools\setup-llvm.ps1
cargo build --locked --release --bins
$lite = ".\target\release\lite.exe"
& $lite api selfhost/ast.lite --json
& $lite check selfhost/parser.lite --no-gc --json
& $lite build selfhost/parser.lite --no-gc
cmd.exe /d /c "selfhost\parser.exe < selfhost\parser.lite > target\parser.jsonl"
$LASTEXITCODE
Get-Content target\parser.jsonl -Tail 1
```

成功时退出 0，最后一行是 `Summary`。传入 `int Main(){return 1 + ;}` 时退出 1，树中保留左操作数和右边的空缺。不可读、超出 64 MiB 或刷新失败时退出 2。程序独立运行，不需要编译器或 LLVM。比较契约见[解析协议](docs/design/v0.3.0/protocol.md)。

### 迁移与修复

`lite fix main.lite --json` 只预览。检查计划后，`lite fix main.lite --apply --no-gc` 才能改动项目中的用户源码。应用时重新读取并验证整张导入图，修复前后都保持相同的 GC 约束。工具可插入唯一确定的分号，不能替你决定缺失的除数、是否复制、如何移交或公开哪个字段。

从上版迁移时，原来先传播再取成员的 `Read()?.Size` 应写成 `(Read()?).Size`。`?.` 现在专指可选访问。跨模块的字段、方法和顺序构造分别需要公开。详见[迁移清单](docs/design/v0.3.0/migration.md)、[列表与借用成本](docs/design/v0.3.0/collections.md)和[实际验收](docs/experiments/v0.3.0-windows-x64.md)。

常规回归运行 `cargo test --locked`。完整验证运行 `.\tools\verify.ps1 -Release`，需 rustfmt、Clippy、rust-docs 及本地 Git 历史中的 `df1bae6`。工具在独立目录创建临时硬链接来验证越界保护，需允许测试进程创建这些夹具。发布包、独立的六个样例及分项报告生成在 `dist/`。

## 继续使用独立词法器

[v0.2.0](docs/design/v0.2.0/README.md) 的 Rust 种子编译器可以把 [lexer.lite](selfhost/lexer.lite) 和 [scanner.lite](selfhost/scanner.lite) 编译成一个独立的 Windows x64 词法器。扫描、转义、插值和 JSON Lines 编码都用 LiteLang 编写。编译器本身仍使用 Rust 前端。

在 PowerShell 7 中使用 Rust MSVC 工具链、x64 CPython 3.11、MSVC x64 Build Tools 和 Windows SDK。检查和查询不启动 Python 或 LLVM。构建使用项目内固定版本的 LLVM 和内嵌 C 运行库。

```powershell
.\tools\setup-llvm.ps1
cargo build --locked --release --bins
$lite = ".\target\release\lite.exe"
& $lite api std.io --json
& $lite api selfhost/scanner.lite --json
& $lite check selfhost/lexer.lite --no-gc --json
& $lite build selfhost/lexer.lite --no-gc
cmd.exe /d /c "selfhost\lexer.exe < selfhost\scanner.lite > target\scanner.jsonl"
$LASTEXITCODE
Get-Content target\scanner.jsonl -Tail 1
```

最后一行应为唯一的 `Eof`，两个偏移都等于原文件字节长度。使用二进制管道或文件重定向，文本管道可能改变换行和编码。输入上限为 64 MiB。源码错误以一条 `Error` 结束，退出 1。输入超限、读写或刷新故障走 stderr，退出 2。运行生成的程序无需安装编译器和 LLVM。

导入同目录模块使用 `import scanner;`，标准库使用 `import std.io;`。公开函数的签名和错误类型可用 `api` 查询。把 `scanner.Next(source, mut cursor)?(RunError.Lexical)` 改成没有传播后缀的调用，会改变匹配对象并产生诊断。显式映射在失败时包装一次，保留原始区间。

执行 `cargo test --locked` 可运行常规测试。`.\tools\verify.ps1 -Release` 会运行所有原生测试、C 故障注入、独立语料对照和 AI 修复回放，用干净源码构建并解压验证两个新包。输出位于 `dist/`。详见[验收记录](docs/experiments/v0.2.0-windows-x64.md)。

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

第一条命令可在没有 LLVM 的环境运行。第二条显式运行首版 Windows 原生测试。最后一条验证当前版本。需要 Rust 的 rustfmt、Clippy 和 rust-docs 组件。原来的性能数据见 [v0.1.0 验收记录](docs/experiments/v0.1.0-windows-x64.md)。

## 从哪里开始

- [v0.1.0 语言与工具](docs/design/v0.1.0/README.md) 用两个完整示例说明首版行为和验收目标。
- [设计进度与文档索引](docs/README.md) 列出已达成的共识、开放问题和下一步实验。
- [AI 协作指南](AGENTS.md) 说明如何在本仓库查找依据、修改和验证。
- [内存管理讨论](docs/design/memory.md) 从一个缓冲区被重复使用的例子开始。

v0.2.0 支持同目录模块，仍限定单线程 Windows x64。通用集合、跨函数传递共享句柄和其他目标平台尚未支持。

## 项目历史

2019 年的 C# 脚本解释器保留在 [`master` 分支](https://github.com/UnSkyToo/LiteLang/tree/6c4c18acee7992000ee0b2e334315c36f127e6bb)。
