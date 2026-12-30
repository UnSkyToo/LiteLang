# 相同覆盖数字、测试失效和性能对照

**Windows x64，v0.6.0@5593cf4 实测。** 使用正式包的 native.exe 和 lite.exe，临时目录隔离每次构建。候选覆盖、增量选测和基准命令见[质量讨论稿](../design/v0.7.0/quality.md)。本轮由外部 Python 3.11.9 控制实验，未修改产品源码。所有故意改变的版本均为单独副本。

## 1. ReportLess 的十个用例

取[诊断排序](../../selfhost/src/semantics/check/report_order.lite)的 ReportKey、ReportBefore、ReportLess 原文。按文件名、起点、代码、终点四项的字典序独立判断，Row 不参加比较。字符串仅使用下方 ASCII 样例。分别运行原版、last（将最后的 `a.End < b.End` 改为 `a.End <= b.End`）、helper（把 ReportBefore 中的字节小于改为大于）。每版都有不带标记和手工标记的副本。两个编译入口合计 12 份 release 产物，均通过 `--no-gc`。输出包含 1 代表真、0 代表假。

```powershell
native.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
```

```csharp
type ReportKey { string File; int Start; string Code; int End; int Row; }

bool ReportBefore(string a, string b) {
    var i = 0;
    while (i < a.ByteLength && i < b.ByteLength) {
        if (a.ByteAt(i) != b.ByteAt(i)) { return a.ByteAt(i) < b.ByteAt(i); }
        i += 1;
    }
    return a.ByteLength < b.ByteLength;
}

bool ReportLess(ReportKey a, ReportKey b) {
    if (a.File != b.File) { return ReportBefore(a.File, b.File); }
    if (a.Start != b.Start) { return a.Start < b.Start; }
    if (a.Code != b.Code) { return ReportBefore(a.Code, b.Code); }
    return a.End < b.End;
}

void Compare(ReportKey a, ReportKey b) {
    if (ReportLess(a, b)) { print("1"); }
    else { print("0"); }
}

int Main() {
    Compare(ReportKey("a", 1, "E1", 2, 0), ReportKey("b", 1, "E1", 2, 1));
    Compare(ReportKey("b", 1, "E1", 2, 1), ReportKey("a", 1, "E1", 2, 0));
    Compare(ReportKey("a", 1, "E1", 3, 0), ReportKey("a", 2, "E1", 3, 1));
    Compare(ReportKey("a", 2, "E1", 3, 1), ReportKey("a", 1, "E1", 3, 0));
    Compare(ReportKey("a", 1, "E1", 2, 0), ReportKey("a", 1, "E2", 2, 1));
    Compare(ReportKey("a", 1, "E2", 2, 1), ReportKey("a", 1, "E1", 2, 0));
    Compare(ReportKey("a", 1, "E1", 2, 0), ReportKey("a", 1, "E1", 3, 1));
    Compare(ReportKey("a", 1, "E1", 3, 1), ReportKey("a", 1, "E1", 2, 0));
    Compare(ReportKey("a", 1, "E1", 2, 0), ReportKey("a", 1, "E1", 2, 0));
    Compare(ReportKey("a", 1, "E1", 2, 1), ReportKey("a", 1, "E1", 2, 2));
    return 0;
}
```

手工标记在进入 ReportBefore 时输出 B，在 ReportLess 三条 if 的返回之前分别输出 F、S、C，在最后返回前输出 E。每行根据第一个标签还原三个 if 中实际被求值的真假，再记录当次被选择的返回比较的真假。比较结果在有无标记两版逐项相同。这里定义的分母仅为 3 个条件和 4 个返回比较各自的两个布尔结果，不包括 ReportBefore 内部、生成器或其他代码，不能解释为整个文件的分支覆盖或 MC/DC。

| 观察范围 | 选定布尔结果 | 相同排序键 | 原版失败 | last 失败 | helper 失败 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 前 8 行，四种首次不同字段各测正反顺序 | 14/14 | 0 | 0 | 0 | 4 |
| 再加相同记录与仅 Row 不同 | 14/14 | 2 | 0 | 2 | 4 |

原有 8 行中，最后的比较可以分别返回真与假，但没有相等时必须为假的证据。第 9 行验证严格次序的非自反性 `!Less(x,x)`。第 10 行验证 Row 不参与排序。两端通过与失败的用例身份一致。这里用两个手写反例检查排序语义，没有运行新的契约证明器。

**选测对照。** 原版只有 file.lt、file.gt、code.lt、code.gt 四行触达辅助函数，变更该函数的字节比较后，全量执行发现的四个失败恰好对应这四行。此处将历史访问关系投影到全量运行，不是按选测结果另起四个进程。若只看“历史上曾在最终比较发生相等”的证据，前八行根本无法给出所缺的测试。覆盖可用于排序，不证明可以省掉其他用例或新条件。

## 2. 同一个二进制的输入也会变化

以下程序按同样命令各编译一次，分别在各自固定工作目录运行八次，每次新进程。文件不存在时约定为使用默认配置，输出 absent 并返回 0。存在时以 UTF-8 写入两个 ASCII 字节、无换行。每次修改都把最后修改时间固定为 Unix 时间 1700000000 秒。未捕获的文件系统问题另有退出码。

<details>
<summary>文件输入探针</summary>

```csharp
import std.path;
import std.env;
import std.fs;

enum Fault { Env(env.EnvError), Path(path.PathError), Read(fs.FsError) }

string ReadSetting() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "setting.txt")?(Fault.Path);
    return fs.ReadUtf8(file, 64)?(Fault.Read);
}
int Main() {
    return match (ReadSetting()) {
        Ok(text) => {
            print(text);
            if (text == "ok") { yield 0; }
            yield 1;
        },
        Err(problem) => match (problem) {
            Fault.Env(_) => 2,
            Fault.Path(_) => 2,
            Fault.Read(error) => match (error) {
                fs.FsError.NotFound(_) => { print("absent"); yield 0; },
                fs.FsError.Denied(_) => 2,
                fs.FsError.WrongKind(_) => 2,
                fs.FsError.InvalidUtf8(_) => 2,
                fs.FsError.TooLarge(_) => 2,
                fs.FsError.InvalidLimit(_) => 2,
                fs.FsError.System(_) => 2,
                fs.FsError.InvalidName => 2
            }
        }
    };
}
```

</details>

| 次序 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 输入 | 缺失 | 缺失 | no | ok | ok | no | ok | ok |
| 退出码 | 0 | 0 | 1 | 0 | 0 | 1 | 0 | 0 |
| 仅按紧邻上次成功和完整输入相同评估 | 重跑 | 可复用 | 重跑 | 重跑 | 可复用 | 重跑 | 重跑 | 可复用 |

两个入口的结果相同。共 16 次实际运行，真正跳过 0 次。第 3 次暴露缺失项变为存在的依赖，第 6 次暴露同大小同时间戳的内容变化。表中复用仅限于给定的受控场景和模型，不代表文件 I/O 测试默认可缓存。上一轮失败仍要求重跑。

## 3. 用相同行为和已知慢版本测量波动

A 为当前 ReportLowerBound，A2 再运行同一个可执行文件，B 为故意替换的线性扫描。输入为 256 个已排序位置 0、2、…、510，查询起点遍历 0 至 512。两端分别编译另一个逐项输出的版本，逐条核对 513 个答案等于 `(j+1)//2`，单轮合计 65,792。正式计时的程序不逐项打印，改为打印总和，每次检查退出码、两个标准流和预期值。

<details>
<summary>短批次完整源码与线性版本的替换函数</summary>

```csharp
type File { string Path; }
type Project { List<File> Files; }
type World { Project Project; }
type Site { int File; int Start; int End; }

type ReportKey { string File; int Start; string Code; int End; int Row; }

bool ReportBefore(string a, string b) {
    var i = 0;
    while (i < a.ByteLength && i < b.ByteLength) {
        if (a.ByteAt(i) != b.ByteAt(i)) { return a.ByteAt(i) < b.ByteAt(i); }
        i += 1;
    }
    return a.ByteLength < b.ByteLength;
}

bool ReportLess(ReportKey a, ReportKey b) {
    if (a.File != b.File) { return ReportBefore(a.File, b.File); }
    if (a.Start != b.Start) { return a.Start < b.Start; }
    if (a.Code != b.Code) { return ReportBefore(a.Code, b.Code); }
    return a.End < b.End;
}

int ReportLowerBound(World w, List<ReportKey> errors, Site body) {
    if (errors.Count == 0) { return 0; }
    let path = w.Project.Files[body.File].Path;
    let first = ReportKey(path, body.Start, "", 0, 0);
    var begin = 0;
    var limit = errors.Count;
    while (begin < limit) {
        let mid = begin + (limit - begin) / 2;
        if (ReportLess(errors[mid], first)) { begin = mid + 1; }
        else { limit = mid; }
    }
    return begin;
}

int Main() {
    let w = World(Project([File("a")]));
    var pending = ListBuilder<ReportKey>();
    pending.Reserve(256);
    var i = 0;
    while (i < 256) {
        pending.Add(ReportKey("a", 2 * i, "E1", 2 * i + 1, i));
        i += 1;
    }
    let rows = List<ReportKey>.From(move pending);
    var count = 0;
    var total = 0;
    while (count < 24) {
        var j = 0;
        while (j <= 512) {
            total += ReportLowerBound(w, rows, Site(0, j, j + 1));
            j += 1;
        }
        count += 1;
    }
    print($"{total}");
    return 0;
}
```

只替换 ReportLowerBound。长批次另将循环上限从 24 改为 240。逐项复核版改为一轮，在每次累加前另打印该次返回值，不能再调用一次搜索代替原结果。

```csharp
int ReportLowerBound(World w, List<ReportKey> errors, Site body) {
    if (errors.Count == 0) { return 0; }
    let path = w.Project.Files[body.File].Path;
    let first = ReportKey(path, body.Start, "", 0, 0);
    var begin = 0;
    while (begin < errors.Count && ReportLess(errors[begin], first)) {
        begin += 1;
    }
    return begin;
}
```

</details>

```powershell
native.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

- 两个入口核对语义，只计 LiteLang native.exe 生成的普通 release 程序。另用 `--test-runtime` 的独立产物设 `LITE_TEST_LIST=1` 测计数，禁用覆盖和分配探针做计时。每个批次两种算法的普通程序均为 160,768 字节，探针均报告分配及扩容 calls=7、live=0、列表元素 copies=0。不能由文件大小相等推导代码或速度相同。
- 每次测量从启动前至子进程结束并收完标准流，使用 perf_counter_ns。包含启动、建立列表和最终输出，不含编译。这是整批进程耗时，不是单次查询的纯 CPU 延迟。两个算法已先各做一次构建后输出检查，另预热 A、B、B、A。每个批次将 A、A2、B 的六个排列各重复四次，再以 Random(7008) 打乱。各 24 轮，各轮三个进程依次启动，无并发计时，保留全部异常大样本。
- 下表按同轮 `100 × (候选 / A − 1)` 和 `候选 − A` 计算差值，再分别取中位数。区间取 24 个差值从小到大第 7 和第 18 项。在独立同分布且连续的假设下，配对差中位数的名义覆盖约 97.73%。同机负载可能有自相关，此区间用于演示判断规则，不能保证真实置信水平。不要用两列独立中位数的商重算配对值。

| 查询数 | 输出总和 | A / A2 / B 的墙钟中位数，ms | A2 相对 A | B 相对 A | B 比 A 多用，ms |
| ---: | ---: | --- | --- | --- | --- |
| 12,312 | 1,579,008 | 6.230 / 6.167 / 12.098 | −1.92% [−5.62%, +2.82%] | +93.12% [+83.28%, +100.88%] | +5.84 [+5.30, +6.08] |
| 123,120 | 15,790,080 | 22.921 / 22.287 / 85.085 | −2.28% [−6.12%, +3.02%] | +284.10% [+273.19%, +304.01%] | +63.04 [+61.14, +69.30] |

本次事先为两个批次设定演示用的单向预算 5% 与 1 ms。相对增幅及绝对增量的区间下界均超过预算才标出退化信号，两项上界均低于预算才报告未观察到该量级的减速，其余保留未决。A2 未触发，B 两次均触发。这个阈值不作为项目通用政策。短批次 A 最大值 28.664 ms，有一轮 B 看似更快。长批次也有明显波动，A 最大 112.375 ms，B 最大 271.759 ms。

这是单机、单一输入分布、包含启动的受控对照。不能把 B 当作实际仓库回归，也不能把结论外推到整个编译器、其他硬件或 p99。真实放行还需固定环境、重复确认、对照原生结果与独立基线。

[原生测试](../design/v0.7.0/testing.md) · [质量设计](../design/v0.7.0/quality.md) · [文档索引](../README.md)
