# MIR 前置实验 · v0.5.0 如何表示同一位置的不同路径

**已复测，Windows x64，v0.5.0@2bbf492。** 使用现有 LiteLang 检查器、Rust 参考程序和原生种子。这里测的是类型事件 v1 及运行结果。新 [MIR 数据模型](../design/v0.6.0/mir.md)仍为候选。

## 一次输出涉及两个资源

从仓库根分别对两端运行以下命令。需要明细，故未指定 `--count-only`。

```powershell
.\selfhost\.lite\checker\checker.exe --project selfhost/lite.toml --target lexer --no-gc
.\target\release\checker-reference.exe --project selfhost/lite.toml --target lexer --no-gc
```

在 [cmd.lexer](../../selfhost/src/cmd/lexer/main.lite) 的原始 UTF-8 文件中按左闭右开区间筛选。`WriteJsonValue` 占 [2174,2792)，该范围内两端各有 114 行明细，包括 51 条 Expression、32 条 Access、2 条 Cleanup。行数只适用于这份输入。

| 区间 | 源码或事件 | 意义 |
| --- | --- | --- |
| [2260,2317) | `pos < value.ByteLength && !NeedsEscape(value.ByteAt(pos))` | 左侧为假时，跳过 [2299,2316) 的字节读取 |
| [2747,2783) | `io.Write(string.From(move builder))?` | 调用可失败。返回上层函数之前仍须处理本调用创建的临时值 |
| [2773,2780) | `Access(move)` | 移交的是 [2523,2530) 声明的 `builder` |
| [2756,2781) | `Cleanup(transfer, callee)` | `string.From` 接管构建器 |
| [2747,2782) | `Cleanup(drop, caller)` | 调用方负责清理由 [2756,2781) 产生的临时字符串 |

核对现有 `selfhost/.lite/lexer/program.ll`。短路分支先判定长度，再进入包含 `lite_byte_at` 的块。输出路径先清空构建器槽，调用 `lite_finish` 和写出函数，在判断写出结果前对字符串执行一次 `lite_release`。退出时对已清空槽的清理不会再次释放原资源。MIR 可以分别在两条边上描述同一个清理义务，后端可在保持可观察顺序时合并。

## 预留、激活与撤销

对 `tests/checker/hand/reserve_cancel/main.lite` 中的 `b.Add(Stop()?)`，接收者 [133,134) 有三条 Access。两端的 `ordinal` 依次为 0 的 `reserve`、1 的 `cancel`、2 的 `activate`。撤销关联 [139,146) 的 `Stop()?`。

这三个序号区分同位置记录。运行时，`Stop` 在此用例必定抛出错误，撤销预留后离开 `Push`。成功时才需要激活。调用者处理错误后继续追加一个元素，最终返回 42。把事件文件当作逐条执行的指令序列会错误地同时执行撤销和激活。

## 对照方法和结果

将下表各组的 `tests/checker/hand/<名称>/main.lite` 原样复制到独立临时目录。用上面两端的绝对路径分别执行 `main.lite --no-gc`，在同一副本上用 `lite build main.lite --no-gc --test-runtime --json` 构建正例并运行。表中的打印内容按行列出。

| 语料 | 实测 |
| --- | --- |
| `fields_split`、`fields_alias` | `Add(mut p.A, mut p.B)` 返回 42。把后者换为 `p.A`，两端在 [159,162) 报 E0204 |
| `reserve`、`reserve_cancel` | 均返回 42。后一例仅打印 `stop` |
| `reserve_explicit`、`reserve_move` | 显式可写实参后读取、准备期移交接收者分别在 [211,218)、[138,139) 报 E0204 |
| `loop_backedge`、`loop_reset` | 重复移交在 [163,164) 报 E0205。整体重新初始化后打印 20、22，返回 42 |
| `cleanup_all` | 依次打印 `step / take / 42 / step / argument / step / take / callee`，返回 0。第二个实参失败时不进入 `Take` |

词法器目标和九份单文件输入的两端退出状态一致。按事件全部字段及重复次数比较了明细，忽略对象键序，不比较 Summary 内部统计。另行核对预留样例的序号和关联位置。五份单文件正例均报告 `live=0`，这不能单独证明逐条释放次序或所有路径均正确。本次没有测量 MIR 本身的耗时和内存。

[决策 0041](../decisions/0041-mir-and-backends.md) · [文档索引](../README.md)
