# 开工前对照 · 用一次词法规则变更检验源码重建

**Windows x64，v0.5.0@2bbf492，已实测。** 使用仓库的 `target/release/lite.exe`、独立 checker 和 Rust 参考。所有改动在空目录中的工程副本里，真实清单和发布包保持原样。以下结果只验证旧工具、夹具和手写预期。新后端还要在隔离种子后重新做一遍，见[开工方案](../design/v0.6.0/README.md)。

## 1. 直接从源码重建词法器

每次只复制 [lite.toml](../../selfhost/lite.toml) 和 `selfhost/src` 内的 67 份源码，保留相对路径。三个目录起始都没有 `.lite`、IR、对象或程序。分别在清单所在目录运行，工具用工作区的绝对路径。

```powershell
checker.exe --project lite.toml --target lexer --no-gc --count-only
lite build --project lite.toml --target lexer --no-gc --json
```

原始目标实际读取 [入口](../../selfhost/src/cmd/lexer/main.lite)、[扫描器](../../selfhost/src/syntax/scanner/scan.lite)、[std.io](../../std/io.lite) 和 [std.ascii](../../std/ascii.lite)，共 19,916 字节。独立检查器汇总含 47 个正文、50 个实例、102 条调用边、0 个错误和 0 个受阻项。这些计数仅适用于冻结输入，不是新编译器的内部表大小约束。

在扫描器 `SymbolPair` 中找到唯一的 `(first == b'=' || first == b'-')`，原始 UTF-8 区间 [2399,2431)。第二份工程只把它换成 `(first == b'=')`，第三份重新复制未改源码。三次检查和构建成功。将以下字节直接送到各自 `.lite/lexer/lexer.exe` 的 stdin，再关闭输入。无行末换行。逐项核对 stdout 原始字节、空 stderr 和退出码。

| 输入 | 原始与恢复 | 去掉减号分支后 |
| --- | --- | --- |
| `->` | `Symbol [0,2)` | `Symbol [0,1)` 和 `Symbol [1,2)` |
| `=>` | `Symbol [0,2)` | 不变 |
| 空输入 | 仅 `Eof [0,0)` | 不变 |
| `"x"` | `StringStart`、`Text [1,2)` 值 x、`StringEnd` | 不变 |
| `"中\n"`，十六进制 `22 e4 b8 ad 5c 6e 22` | `StringStart`、`Text [1,6)` 和 `StringEnd`，文本值为中加换行 | 不变 |
| `@` | `Error E0001 [0,1)`，退出 1 | 不变 |
| 单字节 `ff` | `Error E0000 [0,1)`，退出 1 | 不变 |

正常输入都在末尾输出 `Eof [长度,长度)` 并退出 0，错误输入没有 Eof。21 次执行与手工预期一致。最初独立对照用通用 JSON 编码器把换行写成 `\n`，这个程序实际用 `\u000a`。查看 `AppendJsonChar` 后按程序自己的小写十六进制输出补齐原始字节断言，再重跑全部输入。跨实现核对词法协议时另比较事件含义，不能把 JSON 序列化差别误判成语义差异。

| 输入工程 | `program.ll` 字节 | SHA-256 前 16 位 |
| --- | ---: | --- |
| 原始 | 173,941 | `dd6d02a51907c4d5` |
| 修改 | 173,413 | `31126542dea12af3` |
| 恢复 | 173,941 | `dd6d02a51907c4d5` |

这里只用摘要协助定位。新的 LLVM 文本允许采用不同布局或命名。新路径的验收依据是隔离、输入来源、真实调用记录和可观察的词法变化。独立的两目录复现试验另验新路径自身的确定性。

## 2. 先验证首页程序能找出哪类差异

把 [591 字节样例](../design/v0.6.0/README.md)写到独立目录的 `main.lite`，SHA-256 前 16 位为 `09eaec13679517c0`。逐份运行 `checker.exe main.lite --no-gc`、`checker-reference.exe main.lite --no-gc` 及 `lite build main.lite --no-gc --json`。探针版增加 `--test-runtime`。每次只运行本次成功构建出的程序。

- 原始、探针、放宽门槛三版各运行无参数、一个 x、两个 x。原例分别退出 0、13、42，探针记录 `calls=5/7/12`，三次均 `live=0`。普通版本 stderr 为空。探针总数只作为旧版观测。
- `n > 0 && Visit(n)` 位于 [245,262)，`b.Add(Step(n)?)` 在 [274,289)，`move b` 在 [329,335)。只把 `>` 改为 `>=` 后，无参数程序依次打印 `visit 0` 和 `ok 42`，退出 42。其他输入不受影响。
- 将 `values[0]` 换成 `b.Count`，两端均拒绝，种子未生成 exe。独立检查器报 E0205 [390,397)，Rust 参考报 [390,391)，均关联 [334,335)。可复现[已知的位置分歧](resources-v0.5.0.md)，尚未修复。

## 3. 试接第五个入口

在另一份副本的 `[targets]` 末尾追加 `native = "cmd.native"`，把同一份 591 字节样例放到 `src/cmd/native/main.lite`。用 `lite check` 和 `checker.exe --count-only` 分别检查单目标及全工程，均加 `--project lite.toml --no-gc`。五目标合并读取 74 份输入，独立检查器报告零错误、零受阻。种子单独构建这个入口，三种参数下均符合预期。

这里的第五个入口仅包含测试程序。该试验验证现有工程格式与命名兼容，无法说明未来 `native.exe` 的编译能力、资源开销或最终文件数。

[整合与迁移](../design/v0.6.0/integration.md) · [验收清单](../design/v0.6.0/acceptance.md) · [文档索引](../README.md)
