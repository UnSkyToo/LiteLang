# 标准库数据处理前置试验 · 复制、迭代与编码

**Windows x64，v0.6.0@5593cf4，已实测。** 使用本地正式开发包。在独立临时目录编译小程序和改动后的生成器，不改产品源码。完整 API 仍见[讨论稿](../design/v0.7.0/data-processing.md)。

## 1. 4,096 个元素，四种保存与读取方式

用以下 `main.lite` 作预留版本。其他三份分别只改一个位置。各版本分别用 `native.exe` 和 `lite.exe` 执行同一请求，再运行该次返回的 `output`，子进程设置 `LITE_TEST_LIST=1`。

```powershell
native.exe build main.lite --profile release --debug none --linker lld --no-cache --no-gc --test-runtime --json --json-version 2
```

```csharp
int Read(ListView<int> xs) { return xs[0]; }

int Main() {
    var b = ListBuilder<int>();
    b.Reserve(4096);
    var i = 0;
    while (i < 4096) { b.Add(i); i += 1; }
    let values = List<int>.From(move b);
    return Read(values[42..106]);
}
```

| 变体 | 修改 | 分配及扩容调用 | 列表复制元素 | 列表释放调用 |
| --- | --- | ---: | ---: | ---: |
| 自然增长 | 删除 Reserve 一行 | 12 | 0 | 1 |
| 预留并移交 | 保持原样 | 2 | 0 | 1 |
| 独立快照 | `List<int>.From(move b)` 改成 `b.ToList()` | 4 | 4,096 | 2 |
| 拥有子列表 | 最后改成 `let part = values.Slice(42, 106);` 再 `return Read(part[..]);` | 4 | 64 | 2 |

八次都退出 42，stdout 为空。两端表中数字相同，退出时 `live=0`。计数来自 `runtime/core.c` 和 `runtime/list.c`。`calls` 包括分配和重新分配，不能换算成实际搬运字节数。`copies` 只计入显式列表复制路径的元素数，不能覆盖追加、普通值复制或系统扩容的成本。

## 2. 对真实 MIR 构建器做一次消费式解构

[现有 MFreeze](../../selfhost/src/backend/mir_helpers.lite) 已经接收整个 `move MBuilder`，内部仍对三份表调用 `ToList()`。在第二份临时工程中，只把 MFreeze 改成以下代码。显式列出全部字段，遵守[独占值一次性解构](../decisions/0015-unique-ownership.md)。

```csharp
MirBody MFreeze(World w, move MBuilder builder) {
    let MBuilder {
        Owner: owner, Instance: instance, Body: body, File: _, Tree: _, Sig: sig,
        Locals: locals, Blocks: blocks, Code: code, Bindings: _, Live: _, Loans: _,
        NextLoan: _, Current: _, First: _, Failure: _, FailedAt: _, Loops: _, Yields: _,
        Lengths: _
    } = move builder;
    return MirBody(owner, BodyId(w.Owner, body), instance, sig, MStage.Built,
                   MBlockId(owner, 0), List<MLocal>.From(move locals),
                   List<MBlock>.From(move blocks), List<MInst>.From(move code));
}
```

用发行包的 `native.exe` 分别编译原始与改动版驱动。每个驱动再从同一份未改的第三份自举源码构建 lexer 和 parser。下游参数把 `--target native` 改为相应目标，去掉 `--test-runtime`。在两版驱动运行时打开列表计数。

```powershell
native.exe build --project selfhost/lite.toml --target native --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --json --json-version 2 --test-runtime
```

| 生成目标 | 列表复制元素，原版 → 移交版 | 减少元素 | 分配及扩容调用，原版 → 移交版 |
| --- | ---: | ---: | ---: |
| lexer | 126,182,126 → 126,178,079 | 4,047 | 242,503 → 242,235 |
| parser | 128,270,197 → 128,251,161 | 19,036 | 1,204,848 → 1,203,845 |

四次驱动退出后 `live=0`。每个目标的 LLVM IR、对象、exe、map 和实例清单对应摘要均相同。以 `int Main() { return 42; }` 为无换行输入，两个版本生成的同一目标输出摘要相同、退出 0、stderr 为空。这里只对照了两个目标与一条运行输入。总计数涵盖完整驱动和二进制文件操作，不能仅凭差值认定速度、峰值或包体改善。移交会保留多余容量，长期驻留的表要另测。仍需保留来源的快照不能作这种替换。

## 3. 显式形成中间列表与提前停止

用第 1 节配置，分别编译两份程序。它们都寻找第一个大于等于 40 的数字并加 2，计数检查写在程序内部。

```csharp
List<T> Filter<T>(ListView<T> xs, borrow mut fn(T) -> bool test) {
    var out = ListBuilder<T>();
    out.Reserve(xs.Count);
    foreach (let x in xs) {
        if (test(x)) { out.Add(x); }
    }
    return List<T>.From(move out);
}

List<U> Map<T, U>(ListView<T> xs, borrow mut fn(T) -> U project) {
    var out = ListBuilder<U>();
    out.Reserve(xs.Count);
    foreach (let x in xs) { out.Add(project(x)); }
    return List<U>.From(move out);
}

int Main() {
    var b = ListBuilder<int>();
    b.Reserve(4096);
    var i = 0;
    while (i < 4096) { b.Add(i); i += 1; }
    let values = List<int>.From(move b);
    var tests = 0;
    var maps = 0;
    let filtered = Filter(values[..], [mut tests] x => { tests += 1; return x >= 40; });
    let mapped = Map<int, int>(filtered[..], [mut maps] x => { maps += 1; return x + 2; });
    if (tests != 4096 || maps != 4056) { return 1; }
    return mapped[0];
}
```

```csharp
void VisitWhile<T>(ListView<T> xs, borrow mut fn(T) -> bool visit) {
    foreach (let x in xs) {
        if (!visit(x)) { return; }
    }
}

int Main() {
    var b = ListBuilder<int>();
    b.Reserve(4096);
    var i = 0;
    while (i < 4096) { b.Add(i); i += 1; }
    let values = List<int>.From(move b);
    var tests = 0;
    var maps = 0;
    var result = -1;
    VisitWhile(values[..], [mut tests, mut maps, mut result] x => {
        tests += 1;
        if (x < 40) { return true; }
        maps += 1;
        result = x + 2;
        return false;
    });
    if (tests != 41 || maps != 1) { return 1; }
    return result;
}
```

| 版本 | 判断次数 | 映射次数 | 分配及扩容调用 | 列表释放调用 |
| --- | ---: | ---: | ---: | ---: |
| Filter 再 Map，两个中间列表 | 4,096 | 4,056 | 6 | 3 |
| VisitWhile，命中即停 | 41 | 1 | 2 | 1 |

两端均返回 42，`copies=0`，`live=0`。这里故意对比两种不同的执行契约。第一份仍然通过 Add 写入了新列表。本实验未实现通用惰性管道，不能将第一行成本归给 C# LINQ。若后续元素会抛错或写入，提前停止可能改变外部行为。

## 4. 现有静态接口能否支持拉取

用第 1 节相同配置，编译下面的自定义 Range 和泛型查找。命中 40 后下一次还能读到 41，随后两次均结束。两端返回 42，`calls=0 live=0`，列表计数全为零。该用例只保存两个整数，不代表任意迭代器都能做到零分配。

```csharp
interface Source<T> {
    mut T? Next();
}

mutable type Range : Source<int> {
    mut int Position;
    int Limit;

    pub mut int? Next() {
        if (this.Position >= this.Limit) { return None; }
        let x = this.Position;
        this.Position += 1;
        return Some(x);
    }
}

T? Find<T, borrow S>(mut S input, borrow fn(T) -> bool test)
    where S : Source<T>
{
    while (true) {
        if (let item = input.Next()) {
            if (test(item)) { return Some(item); }
        } else {
            return None;
        }
    }
}

int Main() {
    var input = Range(0, 42);
    let threshold = 40;
    let result = Find<int, Range>(mut input, [threshold] x => x >= threshold);
    if (input.Position != 41 || (result ?? -1) != 40) { return 1; }
    if ((input.Next() ?? -1) != 41) { return 2; }
    if (input.Next() != None || input.Next() != None) { return 3; }
    return 42;
}
```

另对五份输入执行 Rust 种子的 `check` 和独立 checker，分别使用 `--no-gc`。将 `ListView<int>` 保存为字段时两端报 E0902。将 `borrow fn(int) -> bool` 保存为字段或从函数返回捕获局部的借用闭包时两端报 E1703。遍历构建器期间调用 `Reserve(60)` 报 E0204。先预留 8、追加一个元素再预留 4 的普通代码通过检查。此组只测静态接受与拒绝。

## 5. 哈希输入的分段与字段边界

用第 1 节的编译配置去掉 `--test-runtime`。以下程序使用**已有**文件写入和摘要接口。没有实现或调用新型流式摘要器。临时目录按每次执行隔离。

```csharp
import std.binary;
import std.fs;
import std.path;

enum Problem {
    Path(path.PathError),
    Write(fs.WriteError),
    Read(fs.FsError),
    Decode(binary.BinaryError)
}

void PutInt(mut fs.FileWriter w, int n) throws Problem {
    var b = ListBuilder<byte>();
    b.Reserve(4);
    binary.AppendI32LE(mut b, n);
    let value = List<byte>.From(move b);
    w.WriteBytes(value[..])?(Problem.Write);
}

void PutText(mut fs.FileWriter w, string text) throws Problem {
    PutInt(mut w, text.ByteLength)?;
    w.WriteUtf8(text)?(Problem.Write);
}

void Encode(string file, string left, string right) throws Problem {
    let p = path.Parse(file)?(Problem.Path);
    var w = fs.BeginWrite(p, fs.WriteMode.CreateNew)?(Problem.Write);
    w.WriteUtf8("LLFP")?(Problem.Write);
    PutInt(mut w, 1)?;
    PutText(mut w, left)?;
    PutText(mut w, right)?;
    fs.Commit(move w)?(Problem.Write);
    let hash = fs.FileDigest(p)?(Problem.Read);
    let prefix = fs.ReadPrefix(p, 12)?(Problem.Read);
    let size = binary.ReadI32LE(prefix[..], 8)?(Problem.Decode);
    print($"{file} {size} {hash}");
    match (binary.ReadI32LE(prefix[..], 9)) {
        Ok(_) => { print("unexpected"); }
        Err(_) => {}
    }
}

void Work() throws Problem {
    let first = fs.TextDigest("ab" + "c")?(Problem.Read);
    let second = fs.TextDigest("a" + "bc")?(Problem.Read);
    if (first == second) { print("same input"); }
    Encode("a.bin", "ab", "c")?;
    Encode("b.bin", "a", "bc")?;
    var text = StringBuilder();
    var i = 0;
    while (i < 65523) { text.Append("x"); i += 1; }
    text.Append("\u4e2d");
    Encode("c.bin", string.From(move text), "\u0000x")?;
    Encode("d.bin", "", "")?;
}

int Main() { return match (Work()) { Ok => 0, Err(_) => 3 }; }
```

两端均返回 0。前两组直接拼接的输入都是 `abc`。写入 `LLFP`、版本 1 和两个带长度的 UTF-8 字段后，两组输入不同。逐字节核对实际文件与独立编码，再用 Python 标准库每次 17 字节更新一次 SHA-256，结果与 LiteLang 的整文件摘要一致。

```text
same input
a.bin 2 5a72f2e6225b9f6855299bea96c3645fc9952919f71e419ace2b21d4ca627864
b.bin 1 7cae14b751fe1093c7bf57ae02ec38d6c3e240d8fbb62ab862ab9ff5f5e17ab8
c.bin 65526 3528882446d4fb6ee1660157bd2c8eba5c600e6d2794552d4971cd8452619387
d.bin 0 55429ebba03d9633c49e723fd09b3607a8754acbb8d107b288439c7e46167f64
```

第三组在文件中第 65,535 字节偏移开始写三字节汉字，使其跨过 64 KiB 分界，第二字段含 NUL。第四组有两个空字段。四组在 12 字节前缀的偏移 9 读取 i32 都按预期失败。这个示例只测固定的二字段格式。未来编码器还要验证总长度预算、数据版本、嵌套深度和恶意长度输入。

[标准库讨论稿](../design/v0.7.0/data-processing.md) · [编译器数据库](../design/v0.7.0/compiler-database.md) · [文档索引](../README.md)
