# LiteLang

LiteLang 是一门原生编译型语言。目标是让 AI 能在有限上下文中编写、检查和修改代码，让人能从接口和改动本身判断程序行为。

我们喜欢 C# 的表达能力，也看重原生程序的执行速度和部署体积。第一条设计原则是**函数内部尽量简洁，函数和模块的边界行为明确**。

## 运行 v0.1.0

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

## 验证和打包

```powershell
cargo test --locked
cargo test --locked --test native -- --ignored
.\tools\verify.ps1 -Release
```

第一条命令可在没有 LLVM 的环境运行。第二条显式运行 Windows 原生测试。最后一条包含格式、Clippy、全部 Rust 测试和 C 测试，并打包、解压重建、独立重链接和采样。需要 Rust 的 rustfmt、Clippy 和 rust-docs 组件。完整输出位于 `dist/`，包括编译器包、独立示例包和 `baseline.json`。详见[验收记录](docs/experiments/v0.1.0-windows-x64.md)。

## 从哪里开始

- [v0.1.0 语言与工具](docs/design/v0.1.0/README.md) 用两个完整示例说明首版行为和验收目标。
- [设计进度与文档索引](docs/README.md) 列出已达成的共识、开放问题和下一步实验。
- [AI 协作指南](AGENTS.md) 说明如何在本仓库查找依据、修改和验证。
- [内存管理讨论](docs/design/memory.md) 从一个缓冲区被重复使用的例子开始。

首版只面向单文件、单线程的 Windows x64 程序。模块、通用集合、跨函数传递共享句柄和其他目标平台尚未支持。

## 项目历史

2019 年的 C# 脚本解释器保留在 [`master` 分支](https://github.com/UnSkyToo/LiteLang/tree/6c4c18acee7992000ee0b2e334315c36f127e6bb)。
