# 自举前置试验 · 同版本的两代编译器能否共用锁

**实测，Windows x64，v0.6.0@5593cf4。** 本页记录 v0.7.0 规划依据。正式的 v0.6.0 独立验收范围仍为[从源码重建词法器](v0.6.0-windows-x64.md)。试验没有修改正式包或仓库里的编译器实现。

## 输入和阶段

使用本地 `lite-0.6.0-windows-x64.zip`，SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。每次在独立目录解出原始自举工程，提供上一代生成器、同一套 LLVM 原生工具、LLD、MSVC 14.52.37025 的 CRT 及 Windows SDK 10.0.26100.0 的库。只构建清单的 `native` 目标。用 A、B、C 表示这次试验的三份生成器，避免与将来对整个工具链的阶段编号混淆。

上一轮未锁定的先行试验中，A 生成的解析器在 release 下通过语法 v3 全部 362 项。新生成的 resolver 和 checker 在 dev 下分别通过五目标的 `--count-only` 汇总，含 135 份输入、16,964 处待补全或已补全的位置，checker 无错误、受阻或截断。后两项未逐条对照明细。以下另验锁文件与实际换代。

## 同一把锁的正反例

在单独的制锁目录中，显式设置 `LITE_NATIVE` 为经核对的本代程序，使用包内 Rust 编写的 `lite.exe` 制锁。把生成的 `lite.toolchain.lock` 复制到将要编译的工程清单旁。随后在该代构建目录用 `native.exe` 直接编译，外部脚本只负责准备、启动和核对。

```powershell
lite.exe toolchain lock --linker lld --json
native.exe build --project selfhost/lite.toml --target native --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

| 构建者 | 所用锁 | 观察 |
| --- | --- | --- |
| A，包内生成器 | A 的锁 | 成功，得到 B |
| B | 未改的 A 的锁 | 退出 2，在 `toolchain` 阶段报告 `toolchain mismatch for native`。工具阶段记录为零，`not_published`，锁内容未变 |
| B | 重新制出的 B 的锁 | 成功，得到 C。两份锁的键集合相同，值仅 `native` 不同 |
| C | B 的锁 | 可以编译下方的小程序。B 与 C 的 exe 摘要相同 |

A 和 B 都输出 `native 0.6.0`。A 的 exe 摘要开头为 `65b4d4d68762`，B 和 C 都是 `50873faf294b75f54011fa4c99b1b40790a804faf5ea91304e78b5eac3c2f71f`。本次核对了两代程序的 SHA-256。上轮未加锁的同配置试验还核对了 IR、程序对象、实例清单与 map 的摘要。现有 [ReadLock](../../selfhost/src/driver/lock.lite) 逐项核对运行中程序和内嵌标准库，锁拒绝不匹配的 B 符合预期。

## 改变编译器后能否观察到新行为

只在临时源码副本中，把 [LlPredicate](../../selfhost/src/backend/mir_emit_ops.lite) 对 `<` 的映射从 `slt` 改为 `sle`。使用 B 和同一份 B 锁编译这份副本，得到试验程序 D。另制 D 锁，相比 B 锁仍然只有 `native` 不同。C 和 D 也都报告 `native 0.6.0`。让两者各自构建同一份 `test.lite`，使用相同配置和各自的锁。

```csharp
int Main(List<string> args) {
    if (args.Count < 1) { print("inside"); }
    return 42;
}
```

| 参数 | C 生成的程序 | D 生成的程序 |
| --- | --- | --- |
| 无 | 输出一行 `inside` | 输出一行 `inside` |
| 一个 x | 无输出 | 输出一行 `inside` |
| 两个 x | 无输出 | 无输出 |

六次都退出 42。只有等于边界的输入出现预设差异。D 仅用于检验生成路径，不用于后续自举。这个试验表明版本号相同的程序可以产生不同的行为，阶段选择必须绑定实际构建者。相同版本号或通过一次检查都不足以让旧的修改计划授权新版写入。

## 结论边界

本次仍用旧版 Rust CLI 制锁、Python 编排，没有完整进程和文件访问审计。此处只测同版本的单一目标、平台和配置。直接观察能说明旧锁拒绝了新程序，以及换代和预设的行为变化可以重放。尚未证明完整 `lite` 跨版升级、全部命令与两代回归均通过。见[自举设计讨论稿](../design/v0.7.0/bootstrap.md)。
