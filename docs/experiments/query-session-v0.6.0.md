# 查询复用前置实验 · 同一批问题与两次失效

**Windows x64，v0.6.0@5593cf4，已实测。** 使用正式开发包和样例包。实验在临时副本中运行。产品源码和原包保持原样。以下测试重复分析和共享一份现有分析的开销，未实现[增量查询讨论稿](../design/v0.7.0/incremental-queries.md)中的跨快照缓存或常驻服务。

## 1. 相同程序和输入，改变复用边界

对 [WriteJsonValue](../../selfhost/src/cmd/lexer/main.lite) 问三个问题。`NeedsEscape(value.ByteAt(pos))` 在 [2287,2317)，声明从 1547 开始，结果类型为 bool。实参 `value.ByteAt(pos)` 在 [2299,2316)，类型为 byte。每次都验证完整 stdout 依次为 `1547`、`bool`、`byte` 三行，含末尾 LF，stderr 为空，退出 0。

在用于编译探针的工程副本中向 `[targets]` 追加 `probe = "cmd.probe"`，加入下方两份文件。测量的输入为**另一份未加入探针的原始五目标工程**，含 127 份工程源码，五目标合并检查共读入 135 份文件。单独选择 lexer 时读入 4 份。所有模式使用同一个探针 exe。

| 模式 | 每组三个问题的进程数 | `source.Load` 次数 | `Analyze` 次数 | lexer 中位数，毫秒 | 五目标中位数，毫秒 |
| --- | ---: | ---: | ---: | ---: | ---: |
| separate | 3 | 3 | 3 | 39.96 | 1,659.22 |
| reload | 1 | 3 | 3 | 29.05 | 1,687.30 |
| recheck | 1 | 1 | 3 | 22.66 | 1,308.86 |
| batch | 1 | 1 | 1 | 13.31 | 562.23 |

`separate` 按顺序以 `definition`、`type` 和 `argument` 分别启动探针，累加在同一组墙钟时间里。其余模式一次输出三行。`recheck` 共享已加载的 Project 和语法树，仍重做名称、声明、正文、控制流及实例分析。`batch` 直接在同一个 `World` 上查三处事实，三次查询互不依赖，也不需要缓存输出文本。

计时包括进程、文件读取、计算和标准流。每个目标和模式预热一次，再各测八轮。按表中顺序每轮起点循环左移一位，操作系统文件缓存未清空。每列按八次的中间两个样本取平均。五目标上 batch 与 separate 的中位数相差约 1.10 秒，reload 与 separate 的区间重叠。单目标与五目标的收益来源可能不同。

**限制。** 这是现有 LiteLang 分析实现的定制探针，省略完整 CLI 的协议编码、覆盖计算与分页。没有模拟多轮编辑、缓存回收、取消、跨进程通信或服务内存占用。不能据此推断实际 AI 工具或未来服务的加速倍数。

### 可复测的临时输入

`selfhost/src/semantics/check/probe.lite` 的内容如下。

```csharp
import semantics.source;

void AnswerProbe(World w, string q) {
    if (w.Errors.Count != 0 || w.Truncated) { print("invalid"); return; }
    var i = 0;
    foreach (let item in w.Project.Files) {
        if (item.Path == "src/cmd/lexer/main.lite") {
            let at = Site(i, 2287, 2317);
            if (let call = w.Calls.TryGet(at)) {
                if (q == "definition") { print($"{w.Location(call.Def).Start}"); }
                if (q == "type") { print(Display(w, w.TypeOf(at))); }
                if (q == "argument") { print(Display(w, w.TypeOf(Site(i, 2299, 2316)))); }
                return;
            }
        }
        i += 1;
    }
    print("missing");
}

pub void RunProbe(source.Project project, List<string> queries) {
    let w = Analyze(project, true, false);
    foreach (let q in queries) { AnswerProbe(w, q); }
}
```

`selfhost/src/cmd/probe/main.lite` 的内容如下。

```csharp
import semantics.source;
import semantics.check;

int RunQueries(string mode, List<string> inputs) throws source.SourceError {
    let questions = ["definition", "type", "argument"];
    if (mode == "reload") {
        foreach (let q in questions) {
            check.RunProbe(source.Load(inputs)?, [q]);
        }
        return 0;
    }
    let project = source.Load(inputs)?;
    if (mode == "recheck") {
        foreach (let q in questions) { check.RunProbe(project, [q]); }
    } else if (mode == "batch") {
        check.RunProbe(project, questions);
    } else {
        check.RunProbe(project, [mode]);
    }
    return 0;
}

int Main(List<string> args) {
    let single = ["--project", "lite.toml", "--target", "lexer"];
    let all = ["--project", "lite.toml", "--all-targets"];
    var selected = all;
    if (args[0] == "lexer") { selected = single; }
    return match (RunQueries(args[1], selected)) {
        Ok(code) => code,
        Err(_) => 2
    };
}
```

从编译副本的父目录运行包内生成器。用返回的 `output` 作为探针，运行时工作目录切换到原始五目标的清单目录。第一个参数是 `lexer` 或 `all`，第二个参数选择上述问题或模式。

```powershell
native.exe build --project selfhost/lite.toml --target probe --profile release --linker lld --no-cache --no-gc --debug none --json --json-version 2
```

原始计时换算为毫秒，保留三位小数。

| 输入 | 轮次 | separate | reload | recheck | batch |
| --- | ---: | ---: | ---: | ---: | ---: |
| lexer | 1 | 40.260 | 27.623 | 22.292 | 13.162 |
| lexer | 2 | 38.386 | 27.860 | 22.600 | 12.754 |
| lexer | 3 | 39.658 | 29.855 | 22.538 | 13.262 |
| lexer | 4 | 38.832 | 28.632 | 22.714 | 13.117 |
| lexer | 5 | 39.103 | 28.564 | 22.190 | 14.432 |
| lexer | 6 | 64.284 | 29.477 | 24.200 | 13.364 |
| lexer | 7 | 42.188 | 29.860 | 24.212 | 14.272 |
| lexer | 8 | 45.447 | 31.178 | 24.427 | 13.885 |
| all | 1 | 1661.594 | 1811.801 | 1356.825 | 571.957 |
| all | 2 | 1668.558 | 1810.334 | 1369.410 | 588.989 |
| all | 3 | 1573.621 | 1904.791 | 1291.612 | 532.948 |
| all | 4 | 1586.337 | 1523.863 | 1210.849 | 566.170 |
| all | 5 | 1542.219 | 1533.298 | 1247.627 | 513.893 |
| all | 6 | 1810.637 | 1582.937 | 1262.927 | 497.444 |
| all | 7 | 1787.005 | 1698.123 | 1332.561 | 568.200 |
| all | 8 | 1656.851 | 1676.485 | 1326.113 | 558.297 |

## 2. 只改实现与新增同名声明

在独立临时工程创建两个入口。全部文件为 UTF-8、无 BOM、LF、含末尾换行。

```toml
[project]
name = "probe"
source = "src"

[targets]
app = "app"
other = "other"
```

`src/app/main.lite` 先写 `import lib;`，下一行写 `int Main() { return lib.Answer(); }`。`src/other/main.lite` 仅有 `int Main() { return 7; }`。`src/lib/common.lite` 如下。

```csharp
mutable type Cell { int Value; }
pub int Answer() { return 42; }
```

对两个入口分别执行下列三种检查。先从允许 GC 的种子结果读取依赖，再核对种子与独立 checker 的无 GC 结论。记录错误编号来自种子明细，checker 另看退出和错误数量。

```powershell
lite.exe check --project lite.toml --target app --json
lite.exe check --project lite.toml --target app --no-gc --json --json-version 2
checker.exe --project lite.toml --target app --no-gc --count-only
```

| 顺序 | 本次输入 | app 允许 GC | app 禁用 GC | other |
| --- | --- | --- | --- | --- |
| A | 原始 | 成功，无 GC 依赖 | 成功 | 成功 |
| B | 仅将 lib 中的 `return 42;` 换成 `let box = shared Cell(42); return box.Value;` | 成功，有 GC 依赖 | 拒绝，E0501 | 成功 |
| C | 恢复 A | 成功，无 GC 依赖 | 成功 | 成功 |
| D | 另加 `src/lib/more.lite`，只写 `pub int Answer() { return 99; }` | 拒绝 | 拒绝，E0101 | 成功 |

共 24 次执行。两端无 GC 结论一致，other 的选中范围快照在四步中不变。B 保留了原签名，却改变了调用方的 GC 契约与生成需求。D 没有改动旧声明和调用点，查找却不能再视为唯一。应跟踪可见候选和目录成员。上述结果是每次从原始输入计算的对照期望，不代表 v0.6.0 已命中语义缓存。

[编译器核心](../design/v0.7.0/compiler-core.md) · [增量查询](../design/v0.7.0/incremental-queries.md) · [文档索引](../README.md)
