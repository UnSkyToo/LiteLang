# 语法事件 v4

从标准输入读取一个原始字节流。沿用[语法事件约定](../../../docs/design/v0.3.0/protocol.md)的坐标、恢复和退出码。[v4 表](../../../tests/v08/syntax-events/nodes-v4.txt)列出相对 [v3](../../../tests/v03_protocol/nodes-v3.txt) 的增量。

| parser.exe 调用 | 旧输入 | 包含 v4 事件的输入 |
|---|---|---|
| 无参数 | v3 | v4 |
| `--events-version 3` | v3 | 退出 2，stdout 为空，stderr 提示改用 v4 |
| `--events-version 4` | v4 | v4 |

参数必须恰好是上表一种。重复选项、缺值、未知值和其他参数在读取 stdin 前退出 2。v2 到 v3 的历史投影由原有对照工具检验，命令行不接受版本 2。

版本由实际输出的树和诊断决定。模块或局部 `Const`、`Annotation`、`Case`、测试或基准声明标志、新整数拼写、位操作以及数字词法诊断 E0011–E0015 需要 v4。类型和普通标识符沿用名称原文。字符串、注释中出现相同文字不触发升级。无效 UTF-8 保留 E0000、完整字节数和零节点，默认版本为 3，显式请求 4 时版本为 4。

默认流式输出只走一次树。显式请求 3 时，编码器先检查所有可达节点，防止文件末尾的常量导致调用方收到半棵树。预检不复制语法树或缓存整段 JSON。显式请求 4 时旧树只改变末条 Summary 的版本。调用方要等到进程退出并读完唯一的 Summary 才能接受结果。

## 手写输入与投影

- [声明输入](../../../tests/v08/syntax-events/declarations.lite)的前 35 字节是含中文和注解字样的文档注释。第一个函数从字节 35 开始，先投影两个注解，再投影两行 case，随后是返回类型、名称、参数和函数体。[完整期望](../../../tests/v08/syntax-events/declarations.json)保留 47 个节点与末条汇总。测试文件以 JSON 数组存储，进程实际输出 JSON Lines。
- [错误输入](../../../tests/v08/syntax-events/recovery.lite)缺少常量初始值。[完整期望](../../../tests/v08/syntax-events/recovery.json)在 [16,16) 保留缺口，诊断定位分号 [16,17)，下一条函数完整保留。退出 1，Summary 标明 v4 和一个错误。
- [旧输入](../../../tests/v08/syntax-events/legacy.lite)含名为 case 的返回类型、局部类型标注、嵌套泛型、切片、尾部索引和类似新语法的注释与字符串。逐项核对正式 v0.7.0 的输出。

## 从仓库根复验

PowerShell 7.4 或更高版本。两个参数分别指向候选与正式旧版的 parser.exe，输出目录必须尚不存在。运行器直接重定向原始文件，独立生成无效 UTF-8、CRLF 和文件末尾出现新声明的输入。

```powershell
$out = 'target/v08/N/syntax-check/' + [guid]::NewGuid().ToString('N')
./tools/v08/syntax-events/verify.ps1 -Parser C:/kits/candidate/parser.exe -Previous C:/kits/v0.7.0/parser.exe -Out $out
```

历史对照可单独使用 [parser_conformance.py](../../parser_conformance.py) 和旧版 Rust 参考。以下命令复核同一 v2 输入上借用方法类型参数的 v3 投影。参考程序不参与日常解析或构建。

```powershell
python -I tools/parser_conformance.py --protocol 3 --case v2/borrow-on-method --reference target/debug/parser-reference.exe --parser C:/kits/candidate/parser.exe --out "$out/legacy.json"
```
