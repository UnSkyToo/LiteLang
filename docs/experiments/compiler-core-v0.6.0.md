# 编译器核心前置实验 · 哪些代码和结论应当共用

**Windows x64，v0.6.0@5593cf4，已实测。** 从 [换代试验](seed-handoff-v0.6.0.md)使用的开发包和九程序样例包复制输入。模块试验和 API 原型均在独立的临时目录中完成。原型未并入产品。候选设计见[编译器核心](../design/v0.7.0/compiler-core.md)。

## 1. 给同一段错误代码换个目录

在同一份 `selfhost` 临时工程内，依次检查原始版本、只在 [mir_emit_ops.lite](../../selfhost/src/backend/mir_emit_ops.lite) 末尾添加一个未调用的 `int BoundaryProbe() { return false; }`、恢复后改为添加到 [driver/main.lite](../../selfhost/src/driver/main.lite)、恢复两份原文。每次追加前后各有一个 LF。每种状态分别选择 resolver、checker、native 和全部入口。从清单目录执行两种检查，表中列出两个程序一致的退出码。

```powershell
lite.exe check --project lite.toml --target checker --no-gc --json --json-version 2
checker.exe --project lite.toml --target checker --no-gc --count-only
```

| 选择 | 含标准库的输入数 | 原始 | 改发射文件 | 改驱动文件 | 恢复 |
| --- | ---: | ---: | ---: | ---: | ---: |
| resolver | 30 | 0 | 0 | 0 | 0 |
| checker | 119 | 0 | 1 | 0 | 0 |
| native | 130 | 0 | 1 | 1 | 0 |
| 全部 | 135 | 0 | 1 | 1 | 0 |

种子 CLI 失败时均报告一次 E0104。独立检查器汇总均为一个错误。共 32 次执行。原始 checker 的输入中有 89 份 `semantics.check` 文件，共 713,478 字节。其中文件名以 `mir_` 开头的有 48 份，共 327,792 字节，包含构图、验证、查询和发射。原始 checker 与 native 均读入这 48 份文件。

这是**编译 checker 自身时的源码依赖**。不能由此推断运行 checker 时执行了 LLVM，也不能把 48 份文件都归为可以删除的后端。改变模块边界后，应让独立 checker 继续检查其依赖的所有定义，而单独属于 LLVM 发射的错误只影响需要发射器的目标。

## 2. 声明位置不变时如何看待旧结论

使用[旧版 161 字节程序](type-facts-v0.4.0.md)的 `main.lite`。原始 `box.Get()` 位于 [148,157)，成员名在 [152,155)，声明位于 [33,36)。使用开发包里的 `lite.exe` 和 `native.exe`，各自执行独立查询。

```powershell
lite.exe definition main.lite --offset 152 --json-version 2 --no-gc --max-bytes 4096 --json
lite.exe type main.lite --span 148..157 --why --no-gc --max-bytes 4096 --json
lite.exe mir main.lite --offset 152 --why --no-gc --max-bytes 4096 --json
```

| 输入 | 定义 | 类型 | MIR 查询 |
| --- | --- | --- | --- |
| A 原版 | `Get` 声明 | 实际 byte，期望 int，无损提升 | 可查询 |
| B 只把 `4200` 换成 `true` | 同一声明 | 原结论仍然成立，E0104 在 [85,89) | 可见绑定，完整 MIR 受阻 |
| C 从 A 把初始化式换成 `42` 并补 13 个空格 | 原绑定不再成立 | 接收者为 int，成员错误 E0108，结果类型受阻，仍期望 int | 无有效绑定，完整 MIR 受阻 |
| 恢复 A | 与 A 相同 | 与 A 相同 | 与 A 相同 |

两个错误版本的三条命令均退出 1。A 上三份输出依次为 997、2,069、4,012 字节。B 上类型回答 2,342 字节。v0.6.0 的定义与类型查询使用同一类快照指纹，MIR 查询采用另一套输入身份。不能用位置相同或两端各自输出的字符串判断能否共用引用。这里的 12 次 CLI 调用不共享进程内缓存。

## 3. 临时原型能否按一次分析查询多次

在临时版 `selfhost/lite.toml` 的 `[targets]` 里追加 `review = "cmd.review"`。下面两份文件为实际原型。第一份放在 `src/semantics/check/review_api.lite`，允许在模块内访问现有私有 `World`。每次打开只调用一次 `Analyze`。位置定位限定为本实验单文件和准确表达式范围。

```csharp
import semantics.source;

pub type ReviewRef {
    int Owner;
    Site At;
}

pub unique mutable type ReviewCompilation {
    mut World Data;

    pub int Errors() { return this.Data.Errors.Count; }

    pub ReviewRef? Locate(int file, int start, int end) {
        let at = Site(file, start, end);
        if (!this.Data.Expressions.ContainsKey(at)) { return None; }
        return Some(ReviewRef(this.Data.Owner, at));
    }

    pub string Actual(ReviewRef target) {
        if (target.Owner != this.Data.Owner) { return "stale"; }
        let item = this.Data.Expressions[target.At];
        if (!Known(item.Type)) { return "unknown"; }
        return Display(this.Data, item.Type);
    }

    pub int CalleeStart(ReviewRef target) {
        if (target.Owner != this.Data.Owner) { return -2; }
        if (let call = this.Data.Calls.TryGet(target.At)) {
            if (call.Valid && call.Def >= 0) { return this.Data.Location(call.Def).Start; }
        }
        return -1;
    }
}

pub ReviewCompilation ReviewOpen(source.Project project) {
    let w = Analyze(project, true, false);
    return ReviewCompilation(move w);
}
```

第二份放在 `src/cmd/review/main.lite`。通过内存输入装载 A、B、C，同一进程同时保有三份结果。访问引用先核对所有者。

```csharp
import semantics.source;
import semantics.check;

source.Project Read(string text) throws source.SourceError {
    let memory = source.Memory(Dictionary { "main.lite": text });
    return source.LoadFrom(memory, ["main.lite"])?;
}

int Review() throws source.SourceError {
    let a = check.ReviewOpen(Read("type Box<T> {\n    T Value;\n    T Get() { return this.Value; }\n}\nint Other() { return 4200; }\nint Main() {\n    let box = Box<byte>(b'*');\n    return box.Get();\n}\n")?);
    let b = check.ReviewOpen(Read("type Box<T> {\n    T Value;\n    T Get() { return this.Value; }\n}\nint Other() { return true; }\nint Main() {\n    let box = Box<byte>(b'*');\n    return box.Get();\n}\n")?);
    let c = check.ReviewOpen(Read("type Box<T> {\n    T Value;\n    T Get() { return this.Value; }\n}\nint Other() { return 4200; }\nint Main() {\n    let box = 42             ;\n    return box.Get();\n}\n")?);
    if (let refA = a.Locate(0, 148, 157)) {
        print($"A {a.Errors()} {a.Actual(refA)} {a.CalleeStart(refA)}");
        print($"old-in-B {b.Actual(refA)} {b.CalleeStart(refA)}");
        if (let refB = b.Locate(0, 148, 157)) {
            print($"B {b.Errors()} {b.Actual(refB)} {b.CalleeStart(refB)}");
        }
        if (let refC = c.Locate(0, 148, 157)) {
            print($"C {c.Errors()} {c.Actual(refC)} {c.CalleeStart(refC)}");
        }
        print($"A-again {a.Actual(refA)} {a.CalleeStart(refA)}");
        return 0;
    }
    return 1;
}

int Main() {
    return match (Review()) {
        Ok(code) => code,
        Err(_) => 2
    };
}
```

从临时工程父目录运行开发包的独立编译器，随后按返回的 `output` 启动程序。

```powershell
native.exe build --project selfhost/lite.toml --target review --profile dev --linker lld --no-cache --no-gc --json --json-version 2
```

程序退出 0，stderr 为空。A、B、C 三行在名称后依次显示错误计数、实际类型与声明起点。交叉读取和再次读取省略错误计数。

```text
A 0 byte 33
old-in-B stale -2
B 1 byte 33
C 1 unknown -1
A-again byte 33
```

这里用 `-2` 表示所有者不匹配，用 `-1` 表示缺少有效调用目标。正式 API 应使用可穷尽区分的状态，避免依赖魔数。结果支持用现有 `unique`、只读参数与不透明引用实现初步封装。原型没有实现真正的模块拆分、共享工作区、跨进程缓存、自动失效或写入授权，也未测量性能收益。
