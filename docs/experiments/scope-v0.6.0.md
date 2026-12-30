# 版本范围前测 · 五目标连续重建与默认入口的缺口

**Windows x64，v0.6.0@5593cf4 实测。** 在项目外层用 Python 编排，用同包 Rust 编写的 lite.exe 分别准备两份临时工具链锁。原件和仓库编译器源码未修改。只测同版五目标、一个配置和有限行为，未构建 v0.7.0 或完整 cmd.lite。正式 v0.6.0 结论仍以[原验收](v0.6.0-windows-x64.md)为准。用于[版本拆分](../design/v0.7.0/scope.md)。

## 输入与方法

- 正式开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。逐字节确认 [selfhost/lite.toml](../../selfhost/lite.toml) 和 127 份工程源码与本地版本相同。自举包中没有现成的 .lock 文件。平台为随包 LLVM、LLD、MSVC 14.52.37025 与 Windows SDK 10.0.26100.0 的 x64 库。
- A 为发布包的 native.exe。两轮分别在新目录展开同名源码和当轮编译器，PATH 仅保留系统目录，显式提供 LITE_TOOLCHAIN 和 LIB。构建目录不放 Rust lite.exe。外层在独立控制目录以 LITE_NATIVE 指向已经核验的本轮构建者，用 Rust CLI 制锁，再把锁复制到该轮 selfhost 目录。命令如下，工具使用完整路径。只对照前版已记录的 B 摘要后才交接。
- 第一轮由 A 逐目标生成五个程序，第二轮由第一轮刚生成的 native 程序 B 编译相同的五个目标。每轮按 lexer、parser、resolver、checker、native 顺序单独调用，全部要求从源码构建、禁用缓存、只执行工具返回的当轮产物。锁在各次构建后保持不变。另在独立目录让 B 尝试沿用 A 的锁。没有尝试让两个不同的编译器共享授权。
- 外层的 Python 和 Rust 制锁程序属于本实验的实际依赖。没有进程树与文件访问的独立审计。没有从干净机器验证冷启动，没有运行新版默认命令、比较 release 全部产物、重建正式归档或完成跨版本交接。

```powershell
lite.exe toolchain lock --linker lld --json
native.exe build --project selfhost/lite.toml --target native --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

## 连续两轮结果

表中仅列 EXE 摘要前 12 位。每个目标分别比较 exe、LLVM IR、程序对象、实例清单和 map 的**原始文件完整 SHA-256**。两轮的锁不同，构建者不同，未比较 PDB。详见[逐项摘要与输入记录](scope-five-targets-v0.6.0.json)。

| 目标 | A 生成 | B 生成 | 五类产物摘要相同 | 额外执行 |
| --- | --- | --- | --- | --- |
| lexer | `5a1a62e3fc07` | `5a1a62e3fc07` | 5/5 | 26 字节输入，检查 Digits 与 Eof |
| parser | `ae5543356f7e` | `ae5543356f7e` | 5/5 | 相同输入，语法 v3，7 个节点 |
| resolver | `b40cfc8eb43b` | `b40cfc8eb43b` | 5/5 | 五目标名称汇总 |
| checker | `6f1ad01a9e49` | `6f1ad01a9e49` | 5/5 | 五目标类型汇总，禁用 GC |
| native | `50873faf294b` | `50873faf294b` | 5/5 | 自报版本，第一轮产物还用于第二轮构建 |

两轮构建各 5 次，25 对原始产物摘要全部相同。两轮的五组探针输出逐字节相同、退出 0、stderr 为空。lexer 与 parser 输入为下方一行，UTF-8 无 BOM、末尾一个 LF。resolver 与 checker 的汇总涉及 135 份文件、11611 处声明和 16964 处延后或已补全的位置，checker 无错误、受阻或截断。汇总一致不能代替明细、独立正确性用例与全部入口等价性。

```lite
int Main() { return 42; }
```

```powershell
resolver.exe --project selfhost/lite.toml --all-targets --count-only
checker.exe --project selfhost/lite.toml --all-targets --no-gc --count-only
native.exe --version
```

## 单独检查入口与交接限制

除了常规单目标调用，直接把下列请求交给旧版 native.exe。六次退出码均为 2，均未发布产物。

| 请求或输入 | 阶段 | 观察 |
| --- | --- | --- |
| `check --project selfhost/lite.toml --all-targets --json` | arguments | 预期 build 或 mir |
| `toolchain lock --linker lld --json` | arguments | 预期 build 或 mir |
| `build --project selfhost/lite.toml --all-targets --plan --json` | arguments | 不接受 --all-targets |
| `build --project selfhost/lite.toml --target lite --plan --json` | configuration | 清单里没有 lite |
| A 使用 --locked 构建 lexer，缺锁 | toolchain | 拒绝缺失的工具链锁 |
| B 使用 --locked 构建 lexer，放入 A 的锁 | toolchain | toolchain mismatch for native |

`native.exe` 是最小驱动。现有 [check 与查询](../design/v0.6.0/integration.md)等职责仍在默认 Rust 入口。独立 checker 能跑多目标汇总与默认 lite 完成多目标分析、计划、缓存、写入和发布是不同能力。

JSON 中输入摘要按路径排序，以 Python 默认 JSON 分隔格式编码包内 selfhost 文件相对路径到内容 SHA-256 的映射后再求 SHA-256。仅用于本实验标识，不定义产品格式。缺锁消息中的临时目录已替换为占位符。原始本地记录为 `dist/planning/v0.7.0/scope-five-targets.json`。两代 native 自编译的结果也与[前次单目标换代实验](seed-handoff-v0.6.0.md)相同。

[启动锁演练](kickoff-v0.6.0.md) · [版本范围](../design/v0.7.0/scope.md) · [文档索引](../README.md)
