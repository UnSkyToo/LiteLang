# 编译器数据库前置实验 · 声明对应与依赖切换

**Windows x64，v0.6.0@5593cf4，已实测。** 用[上版](../design/v0.6.0/README.md)开发包的 Rust 种子 `lite.exe` 和 LiteLang 实现的 `native.exe` 分别从源码构建以下临时程序。两端均用 dev、LLD、`--no-cache --no-gc --debug none`。全部程序的 stdout 按字节对照，stderr 为空，程序均退出 0。所有改动都在临时目录，未修改实际产品。实现提案见[编译器数据库](../design/v0.7.0/compiler-database.md)。

## 1. 先确定身份，再比较事实

给临时工程加 `probe = "cmd.probe"`。一个进程依次从内存读取九组输入，使用现有 [Analyze](../../selfhost/src/semantics/check/driver.lite) 对每组都做全量分析。只对单个工程、app 目标、lib 模块的公开无参非泛型函数，提取内置 int 或 byte 返回类型与该实例的已知 GC 布尔值。分别使用 `ProbeTable<string>` 和 `ProbeTable<bool>`。相等时保留旧值，始终从当前索引取最新位置。未找到、重名、已有错误或截断时不返回历史值。

下表中的行是当前快照声明表的零基行号。start 是文件中的 UTF-8 字节偏移。两个编译器生成的输出完全相同。

```text
base src/lib/a.lite row=3 start=41 new:int new:false
insert src/lib/a.lite row=4 start=72 same:int same:false
move src/lib/b.lite row=4 start=8 same:int same:false
body src/lib/b.lite row=4 start=8 same:int same:false
shared src/lib/b.lite row=4 start=8 same:int changed:true
type src/lib/b.lite row=4 start=9 changed:byte changed:false
rename-old candidates=0 errors=0 skip
rename-new src/lib/b.lite row=4 start=8 new:int new:false
duplicate candidates=2 errors=1 skip
```

- 插入函数改变表下标与位置。移到同一模块另一文件又改变位置。目标函数的结构化键仍然唯一。
- 返回常量改成 43，没有改变本实验询问的两个事实，但正文和最终行为已变。改成共享分配后仅 GC 事实变化。改为 byte 且无共享分配时两个事实都变。
- 改为 Reply 并同步修改调用点后，工程合法，旧键为零个候选，新键独立登记。还可观察到新名字占用了旧版本曾使用的行号与位置。复制出同名函数后，索引中保留两个候选，不能选第一个。
- 这里的 `same` 表示投影值相同。整个试验每轮都重建 World，不能据此声称已经跳过前端检查、识别任意重命名或测得性能收益。

### 原型源码

`selfhost/src/semantics/check/probe.lite` 放在同一模块内以访问现有私有语义表。唯一声明的检查只适用于本输入族。`InstPlatformType` 仅在这里识别两个内置返回类型，正式方案不能使用展示名称代表任意类型。

```csharp
import semantics.source;
import std.fs;

key type ProbeKey {
    string Module;
    string Kind;
    string Name;
    int Arity;
}

type MemoValue<T> {
    string Proof;
    string Digest;
    T Value;
}

unique mutable type ProbeTable<T> {
    mut DictionaryBuilder<ProbeKey, MemoValue<T>> Items;

    mut string Update(ProbeKey key, string proof, string digest, T value) {
        if (let old = this.Items.TryGet(key)) {
            if (old.Digest == digest && old.Proof == proof) { return "same"; }
            this.Items.Upsert(key, MemoValue<T>(proof, digest, value));
            return "changed";
        }
        this.Items.Add(key, MemoValue<T>(proof, digest, value));
        return "new";
    }
}

string PartKey(string s) { return $"{s.ByteLength}:{s}"; }

pub unique mutable type ProbeStore {
    mut ProbeTable<string> Returns;
    mut ProbeTable<bool> Gc;

    pub mut void Observe(string label, source.Project project, string name) throws fs.FsError {
        let w = Analyze(project, false, false);
        let key = ProbeKey("lib", "function", name, 0);
        var count = 0;
        var row = -1;
        var i = 0;
        while (i < w.Index.SymbolCount()) {
            let symbol = w.Index.SymbolAt(i);
            let file = project.Files[symbol.File];
            if (symbol.Kind == key.Kind && symbol.Name == key.Name &&
                file.Module == key.Module && w.Get(i).Params.Count == key.Arity) {
                count += 1;
                row = i;
            }
            i += 1;
        }
        if (count != 1 || w.Truncated || w.Errors.Count > 0) {
            print($"{label} candidates={count} errors={w.Errors.Count} skip");
            return;
        }
        let d = w.Get(row);
        let at = w.Location(row);
        let file = project.Files[at.File];
        let result = InstPlatformType(w, d.Type);
        if (d.Inputs.Count != 0 || Known(d.Throws) ||
            !w.Index.SymbolAt(row).Public || (result != "byte" && result != "int")) {
            print("unsupported");
            return;
        }
        var hits = 0;
        var gc = false;
        foreach (let item in w.Effects) {
            let inst = w.Instances[item.Instance];
            if (w.Bodies[inst.Body].Def == row && inst.Target == "app" && !item.Unknown) {
                hits += 1;
                gc = item.Gc;
            }
        }
        if (hits != 1) { print("missing effect"); return; }
        let signature = "return/v1/" + PartKey(result);
        let need = "gc/v1/" + PartKey($"{gc}");
        let sd = fs.TextDigest(signature)?;
        let gd = fs.TextDigest(need)?;
        let rs = this.Returns.Update(key, signature, sd, result);
        let gs = this.Gc.Update(key, need, gd, gc);
        let s = this.Returns.Items[key].Value;
        let g = this.Gc.Items[key].Value;
        print($"{label} {file.Path} row={row} start={at.Start} {rs}:{s} {gs}:{g}");
    }
}

pub ProbeStore NewProbe() {
    let types = ProbeTable<string>(DictionaryBuilder<ProbeKey, MemoValue<string>>());
    let effects = ProbeTable<bool>(DictionaryBuilder<ProbeKey, MemoValue<bool>>());
    return ProbeStore(move types, move effects);
}
```

`selfhost/src/cmd/probe/main.lite` 生成输入。前两份文件均为 UTF-8、LF 并保留末尾换行。

```csharp
import semantics.check;
import semantics.source;

int Sample(mut check.ProbeStore db, string label, string name, string left, string right, string find) {
    let files = source.Memory(Dictionary {
        "lite.toml": "[project]\nname = \"demo\"\nsource = \"src\"\n[targets]\napp = \"app\"\n",
        "src/app/main.lite": "import lib;\nint Main() { return lib." + name + "(); }\n",
        "src/lib/a.lite": "mutable type Cell { int Value; }\n" + left,
        "src/lib/b.lite": right
    });
    return match (source.LoadFrom(files, ["--project", "lite.toml", "--target", "app"])) {
        Ok(project) => match (db.Observe(label, project, find)) {
            Ok => 0,
            Err(_) => 2
        },
        Err(_) => 1
    };
}

int Main() {
    var db = check.NewProbe();
    let answer = "pub int Answer() { return 42; }\n";
    let other = "pub int Before() { return 1; }\n";
    let renamed = "pub int Reply() { return 42; }\n";
    var n = Sample(mut db, "base", "Answer", answer, "", "Answer");
    n += Sample(mut db, "insert", "Answer", other + answer, "", "Answer");
    n += Sample(mut db, "move", "Answer", other, answer, "Answer");
    n += Sample(mut db, "body", "Answer", other, "pub int Answer() { return 43; }\n", "Answer");
    n += Sample(mut db, "shared", "Answer", other, "pub int Answer() { let box = shared Cell(43); return box.Value; }\n", "Answer");
    n += Sample(mut db, "type", "Answer", other, "pub byte Answer() { return b'*'; }\n", "Answer");
    n += Sample(mut db, "rename-old", "Reply", other, renamed, "Answer");
    n += Sample(mut db, "rename-new", "Reply", other, renamed, "Reply");
    n += Sample(mut db, "duplicate", "Answer", answer, answer, "Answer");
    return n;
}
```

从临时自举工程的父目录运行，分别换用包内另一个编译器。每次从 JSON 读取本次成功的 `output` 并运行。

```powershell
native.exe build --project selfhost/lite.toml --target probe --profile dev --linker lld --no-cache --no-gc --debug none --json --json-version 2
```

## 2. 一个能实际跳过计算的小型查询库

输入为 Selector、Left 和 Right。Pick 根据选择器读取 Left 或 Right，Parent 取 Pick 加一。输入 2 故意让 Pick 回调 Parent，用于检验查询重入和清理。本例所有查询返回 int，可以直接精确比较，不需要摘要。只沿单条修订序列更新，不覆盖并发或分叉的持久快照。

| 轮次 | 选择器、左、右 | 正确结果 | 累计计算 Pick / Parent | 应观察到 |
| --- | --- | ---: | --- | --- |
| 1 | 0、41、41 | 42 | 1 / 1 | 首次读取 Left |
| 2 | 1、41、41 | 42 | 2 / 1 | Pick 重算并把依赖换到 Right。Parent 复用 |
| 3 | 1、41、42 | 43 | 3 / 2 | 只改当前依赖，必须传播 |
| 4 | 1、97、42 | 43 | 3 / 2 | 只改原来的依赖，无须重算 |
| 5 | 2、97、42 | 循环错误 | 4 / 2 | 不提交错误的成功结果，退出后活动集合为空 |
| 6 | 0、44、42 | 45 | 5 / 3 | 选择恢复正常，能够继续查询 |

故意在第二轮保留新选择器与旧数据依赖的组合，第三轮在两端均错误返回 42。即使程序没有崩溃也会返回陈旧事实。另一组试验先改已不用的左值，再改右值。若结果相同就保留整份旧读集，每轮会先发现旧选择器失效，第三轮额外计算一次 Pick，却没有产生错误返回值。失效验证应同时比较结果和实际重算次数。

### 原型源码

保存为 `main.lite`。`Read` 自动登记本次读取。核验旧依赖时直接调用 `Eval`，防止把子查询的内部依赖混进父查询。递归时只握有不可变的旧记录和独立的局部读集，执行完才更新表。这里用 -1 展示循环失败，正式接口应保留结构化错误。输入只有三项，计算规则仅对 Pick 和 Parent 成立。

```csharp
key enum Q { Selector, Left, Right, Pick, Parent }
enum Fault { Cycle }
type Observation { Q Key; int Value; }
type Entry { int Verified; int Value; List<Observation> Deps; }

unique mutable type Db {
    mut int Revision;
    mut DictionaryBuilder<Q, int> Inputs;
    mut DictionaryBuilder<Q, Entry> Cache;
    mut SetBuilder<Q> Active;
    mut int Picks;
    mut int Parents;
}

int Read(mut Db db, mut ListBuilder<Observation> reads, Q key) throws Fault {
    let value = Eval(mut db, key)?;
    reads.Add(Observation(key, value));
    return value;
}

int Compute(mut Db db, mut ListBuilder<Observation> reads, Q key) throws Fault {
    if (key == Q.Pick) {
        db.Picks += 1;
        let source = Read(mut db, mut reads, Q.Selector)?;
        if (source == 2) { return Read(mut db, mut reads, Q.Parent)?; }
        if (source == 0) { return Read(mut db, mut reads, Q.Left)?; }
        return Read(mut db, mut reads, Q.Right)?;
    }
    db.Parents += 1;
    return Read(mut db, mut reads, Q.Pick)? + 1;
}

int Refresh(mut Db db, Q key) throws Fault {
    if (let old = db.Cache.TryGet(key)) {
        var clean = true;
        foreach (let edge in old.Deps) {
            let current = Eval(mut db, edge.Key)?;
            if (current != edge.Value) { clean = false; break; }
        }
        if (clean) {
            db.Cache.Upsert(key, old with { Verified = db.Revision });
            return old.Value;
        }
    }
    var reads = ListBuilder<Observation>();
    let value = Compute(mut db, mut reads, key)?;
    let deps = List<Observation>.From(move reads);
    db.Cache.Upsert(key, Entry(db.Revision, value, deps));
    return value;
}

int Eval(mut Db db, Q key) throws Fault {
    if (let given = db.Inputs.TryGet(key)) { return given; }
    if (let old = db.Cache.TryGet(key)) {
        if (old.Verified == db.Revision) { return old.Value; }
    }
    if (!db.Active.Add(key)) { throw Fault.Cycle; }
    match (Refresh(mut db, key)) {
        Ok(v) => { db.Active.Remove(key); return v; }
        Err(e) => { db.Active.Remove(key); throw e; }
    }
}

int Run(mut Db db, int selector, int left, int right) {
    db.Revision += 1;
    db.Inputs.Upsert(Q.Selector, selector);
    db.Inputs.Upsert(Q.Left, left);
    db.Inputs.Upsert(Q.Right, right);
    let value = match (Eval(mut db, Q.Parent)) {
        Ok(v) => v,
        Err(_) => -1
    };
    print($"{db.Revision} {value} {db.Picks} {db.Parents} {db.Active.Count}");
    return value;
}

int Main() {
    var db = Db(0, DictionaryBuilder<Q, int>(), DictionaryBuilder<Q, Entry>(),
                SetBuilder<Q>(), 0, 0);
    Run(mut db, 0, 41, 41);
    Run(mut db, 1, 41, 41);
    Run(mut db, 1, 41, 42);
    Run(mut db, 1, 97, 42);
    Run(mut db, 2, 97, 42);
    Run(mut db, 0, 44, 42);
    return 0;
}
```

在 `Refresh` 的最终 `Upsert` 之前插入下方代码，仅用于制造失效错误。两个版本分别放在独立目录。

```csharp
    if (let previous = db.Cache.TryGet(key)) {
        if (key == Q.Pick && previous.Value == value) {
            let mixed = [deps[0], previous.Deps[1]];
            db.Cache.Upsert(key, Entry(db.Revision, value, mixed));
            return value;
        }
    }
```

```powershell
native.exe build main.lite --profile dev --linker lld --no-cache --no-gc --debug none --json --json-version 2
```

## 3. 检查现有语言边界

另用 Rust 种子的 `check` 和独立 checker 分别检查三份程序，均显式指定 `--no-gc`。`DictionaryBuilder<int, ListBuilder<int>>` 将独占构建器作为普通值实参，两端报 E1001。`Work(mut db, db.Count)` 在显式可写借用之后又读同一构建器，两端报 E0204。先用局部保存 Count，再调用 `Work(mut db, n)`，两端均通过。此处的 Work 接收一个可写 `ListBuilder<int>` 和一个 int 并追加该值。

两个原型说明可以用具体独占表保存普通不可变值，可以用显式状态和局部读集实现串行重算与错误清理。没有测量海量摘要成本、深度递归、通用固定点、跨线程读写、取消或长时间内存占用。两端一致仍须对照手工期望。

[数据库设计](../design/v0.7.0/compiler-database.md) · [上轮复用实验](query-session-v0.6.0.md) · [文档索引](../README.md)
