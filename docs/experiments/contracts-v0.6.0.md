# 诊断定位、契约强度和原生检查对照

**Windows x64，v0.6.0@5593cf4 实测。** 使用正式开发包的 native.exe 和 lite.exe，以及样例包的 checker.exe。契约条件由实验程序或独立核对程序表达。新语法和自动证明见[契约讨论稿](../design/v0.7.0/contracts.md)，尚未在产品中实现。

## 1. 一个合法下标是否足够

从[诊断定位](../../selfhost/src/semantics/check/report_order.lite)原样取出 ReportKey、ReportBefore、ReportLess、ReportLowerBound 和 ReportHasError。仅为访问文件路径和正文范围提供四种最小记录。保留原二分查找和判定，另加三个故意改错的版本，原仓库文件和发行包保持不变。

- LateBound 使用 `body.Start + 1` 作为查找起点。LateHas 使用这个位置检查正文。
- ClosedHas 把右边界 `<` 换成 `<=`。
- ForeignHas 删除命中时的文件相等判断。

输入池含 6 条诊断记录，按文件、起点、代码和终点排序。文件依次为 a、b、甲。遍历所有长度 0 至 4 的非降序记录序列，允许重复记录，共 210 份。每份取 3 个文件，各取所有 `0 ≤ start ≤ end ≤ 4` 的半开区间，共 45 次。每个程序 9,450 组。枚举包含零宽区间和同起点不同代码，覆盖的是这组有限数据，不代表任意程序或所有文件顺序。

| 检查 | 原实现不符合期望的组数 | 故意改错后不符合的组数 |
| --- | ---: | ---: |
| 下标在 [0, Count] | 0 | LateBound 仍为 0 |
| 与线性统计的插入位置一致 | 0 | LateBound 为 1,764 |
| 下标合法且左右相邻元素站在正确一侧 | 0 | LateBound 为 1,764 |
| 是否存在同文件、起点位于正文半开区间内的诊断 | 0 | LateHas 为 1,162，ClosedHas 为 1,015，ForeignHas 为 2,154 |

错误组可重叠，不能将各列相加当成互异错误。相邻元素检查以已排序为前提。这里用另一套线性判断核对，不复用被测比较器，也不主张这是所有用户需要的“诊断位于正文内”定义。按起点归属和与区间存在任意重叠是两个不同的业务要求。

### 一条诊断就能重现的反例

| 诊断起点 | 查询 | 正确结果 | 错误实现 |
| --- | --- | --- | --- |
| a 的 0 | a 的 [0,1) | 插入位置 0，命中 | LateBound 返回 1，LateHas 漏报 |
| a 的 0 | a 的 [0,0) | 不命中 | ClosedHas 命中 |
| b 的 1 | a 的 [0,2) | 不命中 | ForeignHas 命中 |

四份构建输出逐字节相同，stdout 的 SHA-256 为 `3e0bd0b8dfdd7b81c2a01df605a9f003de701b64b95f753049bd59389c519784`，退出 0，stderr 为空。四份输出都包含相同的错误变体。只做差分、不核对独立期望会漏掉它们。实验没有把这些人为错误算作仓库缺陷。

### 复测方法

UTF-8、无 BOM、LF、末尾换行。每个源码独立写入空目录的 main.lite。两个入口各用 dev、release 两次独立构建。按返回 JSON 的 output 运行程序，标准输入为空。以下示例各列一个配置，再交换 profile。未启用计数运行库。

```powershell
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
```

<details>
<summary>完整定位探针，3,976 字节</summary>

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

bool ReportHasError(World w, List<ReportKey> errors, Site body) {
    let begin = ReportLowerBound(w, errors, body);
    return begin < errors.Count && errors[begin].File == w.Project.Files[body.File].Path && errors[begin].Start < body.End;
}

int LateBound(World w, List<ReportKey> errors, Site body) {
    if (errors.Count == 0) { return 0; }
    let path = w.Project.Files[body.File].Path;
    let first = ReportKey(path, body.Start + 1, "", 0, 0);
    var begin = 0;
    var limit = errors.Count;
    while (begin < limit) {
        let mid = begin + (limit - begin) / 2;
        if (ReportLess(errors[mid], first)) { begin = mid + 1; }
        else { limit = mid; }
    }
    return begin;
}

bool LateHas(World w, List<ReportKey> errors, Site body) {
    let begin = LateBound(w, errors, body);
    return begin < errors.Count && errors[begin].File == w.Project.Files[body.File].Path && errors[begin].Start < body.End;
}

bool ClosedHas(World w, List<ReportKey> errors, Site body) {
    let begin = ReportLowerBound(w, errors, body);
    return begin < errors.Count && errors[begin].File == w.Project.Files[body.File].Path && errors[begin].Start <= body.End;
}

bool ForeignHas(World w, List<ReportKey> errors, Site body) {
    let begin = ReportLowerBound(w, errors, body);
    return begin < errors.Count && errors[begin].Start < body.End;
}

void Visit(World w, List<ReportKey> rows) {
    var file = 0;
    while (file < 3) {
        var start = 0;
        while (start <= 4) {
            var end = start;
            while (end <= 4) {
                let body = Site(file, start, end);
                let pos = ReportLowerBound(w, rows, body);
                let late = LateBound(w, rows, body);
                var flags = 0;
                if (ReportHasError(w, rows, body)) { flags += 1; }
                if (LateHas(w, rows, body)) { flags += 2; }
                if (ClosedHas(w, rows, body)) { flags += 4; }
                if (ForeignHas(w, rows, body)) { flags += 8; }
                print($"{pos} {late} {flags}");
                end += 1;
            }
            start += 1;
        }
        file += 1;
    }
}

void Walk(World w, List<ReportKey> pool, List<ReportKey> rows, int first) {
    Visit(w, rows);
    if (rows.Count == 4) { return; }
    var i = first;
    while (i < pool.Count) {
        Walk(w, pool, [..rows, pool[i]], i);
        i += 1;
    }
}

int Main() {
    let w = World(Project([File("a"), File("b"), File("甲")]));
    let pool = [
        ReportKey("a", 0, "E1", 1, 0),
        ReportKey("a", 2, "E1", 3, 1),
        ReportKey("a", 2, "E2", 3, 2),
        ReportKey("b", 1, "E1", 2, 3),
        ReportKey("甲", 0, "E3", 2, 4),
        ReportKey("甲", 3, "E1", 4, 5)
    ];
    Walk(w, pool, List<ReportKey>(), 0);
    return 0;
}
```

</details>

按 Walk 的先序、文件、起点、终点读取输出。三列整数依次为正确版本的候选位置、偏移版本的候选位置和四种命中结果的位图。独立核对只用 Python 的整数和有序对，不依赖诊断的原始排序算法。以下为可单独复核一份 stdout 文件的程序。先将运行时原始标准输出保存为 stdout.txt。

```python
from pathlib import Path
pool = [(0, 0), (0, 2), (0, 2), (1, 1), (2, 0), (2, 3)]
def arrays(rows=(), low=0):
    yield rows
    if len(rows) < 4:
        for i in range(low, len(pool)):
            yield from arrays(rows + (pool[i],), i)

lines = iter(Path("stdout.txt").read_bytes().splitlines())
cases = wrong = weak = strong = late_hits = end_hits = file_hits = 0
for rows in arrays():
    for file in range(3):
        for start in range(5):
            for end in range(start, 5):
                pos, late, bits = map(int, next(lines).split())
                key = (file, start)
                expected = sum(r < key for r in rows)
                found = any(f == file and start <= p < end for f, p in rows)
                def valid(i):
                    return (0 <= i <= len(rows)
                            and (i == 0 or rows[i-1] < key)
                            and (i == len(rows) or rows[i] >= key))
                assert pos == expected and valid(pos) and bool(bits & 1) == found
                assert valid(late) == (late == expected)
                cases += 1
                wrong += late != expected
                weak += not (0 <= late <= len(rows))
                strong += not valid(late)
                late_hits += bool(bits & 2) != found
                end_hits += bool(bits & 4) != found
                file_hits += bool(bits & 8) != found
assert next(lines, None) is None
print(cases, wrong, weak, strong, late_hits, end_hits, file_hits)
```

期望输出为 `9450 1764 0 1764 1162 1015 2154`。检查代码需要启用 Python 的 assert。

## 2. 现有静态诊断、运行时保护和错误后置条件

另取 13 个旧版输入，每份均执行以下命令。共同通过的 8 份输入分别由前述两个入口构建 dev 和 release。接受参数的程序分别传空参数列表及单个参数 x，其余不传参数。共 32 次构建、52 次运行。四个配置的同一用例均得到相同的退出码与两个标准流。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
```

**runtime**

```csharp
int Read(List<int> items, int index) {
    return items[index];
}
int Main(List<string> args) {
    let items = [42];
    print("before");
    return Read(items, args.Count);
}
```

**typed**

```csharp
enum Fault { BadIndex(int) }
int Read(List<int> items, int index) throws Fault {
    if (!items.IsValidIndex(index)) { throw Fault.BadIndex(index); }
    return items[index];
}
int Main(List<string> args) {
    let items = [42];
    print("before");
    return match (Read(items, args.Count)) {
        Ok(n) => n,
        Err(e) => match (e) { Fault.BadIndex(i) => i + 6 }
    };
}
```

| 输入 | 结果 |
| --- | --- |
| literal、constOut | 常量越界，两端均报 E1302 |
| overflow、divzero | 均静态拒绝。checker 报 E0007，Rust 种子分别报 E0301、E0302 |
| runtime | 两次都先输出 before。无参数返回 42。传 x 时在 main.lite 第 2 行第 12 列报告下标 1、长度 1 并退出 1 |
| guarded、optional、typed | 输出 before，无参数返回 42，传 x 时返回 7。分别通过显式分支、TryGet、具名可恢复错误处理 |
| runOverflow | 无参数返回 2147483647。传 x 时在第 3 行第 12 列报告整数溢出，退出 1 |
| names | 现有 requires、ensures、invariant、old、assert、debug_assert 和 result 均可作为普通名字，本例返回 42 |
| draft | 旧语法不认识签名中新条件，均报 E0005、E0103 |

### 相同的错误与不同的游标状态

**cursor**

```csharp
mutable type Cursor { mut int Offset; }
enum Fault { End }
byte Next(string input, mut Cursor cursor) throws Fault {
    let pos = cursor.Offset;
    if (pos == input.ByteLength) { throw Fault.End; }
    let value = input.ByteAt(pos);
    cursor.Offset += 1;
    return value;
}
int Main() {
    var c = Cursor(0);
    let s = "*";
    let first = c.Offset;
    match (Next(s, mut c)) {
        Ok(b) => { if (b != b'*' || c.Offset != first + 1) { return 1; } }
        Err(_) => { return 2; }
    }
    let saved = c.Offset;
    match (Next(s, mut c)) {
        Ok(_) => { return 3; }
        Err(_) => { if (c.Offset != saved) { return 4; } }
    }
    return 42;
}
```

**errorWrite**

```csharp
mutable type Cursor { mut int Offset; }
enum Fault { End }
byte Next(string input, mut Cursor cursor) throws Fault {
    let pos = cursor.Offset;
    if (pos == input.ByteLength) { cursor.Offset = 0; throw Fault.End; }
    let value = input.ByteAt(pos);
    cursor.Offset += 1;
    return value;
}
int Main() {
    var c = Cursor(0);
    let s = "*";
    let first = c.Offset;
    match (Next(s, mut c)) {
        Ok(b) => { if (b != b'*' || c.Offset != first + 1) { return 1; } }
        Err(_) => { return 2; }
    }
    let saved = c.Offset;
    match (Next(s, mut c)) {
        Ok(_) => { return 3; }
        Err(_) => { if (c.Offset != saved) { return 4; } }
    }
    return 42;
}
```

两个字节读取器都在第二次读取返回 Fault.End。cursor 的手写成功、失败检查均通过，程序返回 42。errorWrite 在失败前覆盖游标，检查发现后返回 4。此处没有任何隐式回滚。使用手写字节读取器演示候选规则，未假设[真实词法器](../../selfhost/src/syntax/scanner/scan.lite)在所有失败路径上都应回滚。

<details>
<summary>其余 9 份独立输入</summary>

**guarded**

```csharp
int Read(List<int> items, int index) {
    if (!items.IsValidIndex(index)) { return 7; }
    return items[index];
}
int Main(List<string> args) {
    let items = [42];
    print("before");
    return Read(items, args.Count);
}
```

**optional**

```csharp
int Read(List<int> items, int index) {
    return items.TryGet(index) ?? 7;
}
int Main(List<string> args) {
    let items = [42];
    print("before");
    return Read(items, args.Count);
}
```

**literal**

```csharp
int Main() {
    let items = [42];
    return items[1];
}
```

**constOut**

```csharp
int Main() { return [42][1]; }
```

**overflow**

```csharp
int Main() { return 2147483647 + 1; }
```

**divzero**

```csharp
int Main() { return 42 / 0; }
```

**runOverflow**

```csharp
int Main(List<string> args) {
    let n = args.Count;
    return 2147483647 + n;
}
```

**names**

```csharp
int requires(int x) { return x; }
int ensures(int x) { return x; }
int invariant(int x) { return x; }
int old(int x) { return x; }
int assert(int x) { return x; }
int debug_assert(int x) { return x; }
int Main() {
    let result = 42;
    return requires(ensures(invariant(old(assert(debug_assert(result))))));
}
```

**draft**

```csharp
int Half(int n)
    requires (n >= 0)
    ensures (result >= 0)
{
    return n / 2;
}
int Main() { return Half(84); }
```

</details>

## 3. 调试断言中的副作用会改变行为

.NET SDK 11.0.101，net11.0。Roslyn 开启可空分析。分别组合 DEBUG 已定义或未定义与优化开或关。下方两个例子故意在断言条件中增加计数以观察参数是否求值。这样的写法不应进入 LiteLang 契约。

```cs
using System;
using System.Diagnostics;
using System.Diagnostics.CodeAnalysis;
class Demo {
    static int calls;
    static bool Observe() { calls++; return true; }
    static bool Valid([NotNullWhen(true)] string? x) => x != null;
    static int Size(string? x) => Valid(x) ? x.Length : 0;
    static void Main() {
        Debug.Assert(Observe());
        bool caught = false;
        try { ArgumentNullException.ThrowIfNull((object?)null, "x"); }
        catch (ArgumentNullException) { caught = true; }
        Console.WriteLine($"{calls} {caught} {Size("AB")}");
    }
}
```

无 DEBUG 的两组都输出 `0 True 2`，有 DEBUG 的两组都输出 `1 True 2`。普通 ThrowIfNull 守卫均执行并捕获异常。移除 NotNullWhen(true) 后出现 CS8602。见 [Debug.Assert](https://learn.microsoft.com/en-us/dotnet/api/system.diagnostics.debug.assert) 与[可空分析属性](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/attributes/nullable-analysis)。

```rust
use std::cell::Cell;
fn observe(calls: &Cell<i32>) -> bool {
    calls.set(calls.get() + 1);
    true
}
fn main() {
    let calls = Cell::new(0);
    assert!(observe(&calls));
    debug_assert!(observe(&calls));
    println!("{}", calls.get());
}
```

rustc 1.100.1，edition 2024。组合 opt-level=0、3 和 debug-assertions=yes、no。启用调试断言时都输出 2，关闭时都输出 1。另编译 `const _: () = assert!(1 == 2);` 和空 main，在常量求值期间报 E0080。见 [Rust assert!](https://doc.rust-lang.org/std/macro.assert.html) 与 [debug_assert!](https://doc.rust-lang.org/std/macro.debug_assert.html)。

本机 PATH 未发现 Go，按 [Go FAQ](https://go.dev/doc/faq#assertions) 与[模糊测试说明](https://go.dev/doc/security/fuzz/)对照，未计入执行。

[效果实验](function-effects-v0.6.0.md) · [验证基线](../design/v0.6.0/verification.md) · [文档索引](../README.md)
