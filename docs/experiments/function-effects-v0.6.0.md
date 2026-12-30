# 函数效果实验 · 可能执行、需要链接与本次实际发生

**Windows x64，v0.6.0@5593cf4 实测。** 对照[函数效果候选](../design/v0.7.0/effects.md)。现有 Effects 事件描述具体实例的已知外部操作和追踪依赖。实验没有实现 Pure、NoAlloc、NoBlock 或工作线程检查，不能把未记录的维度视为已经证明安全。

## 1. 输入、检查与执行

正式开发包提供 lite.exe、native.exe 和工具链，样例包提供 checker.exe。每份源码独立保存为 main.lite，UTF-8 无 BOM、LF、末尾换行。每个检查入口分别用默认配置和 `--no-gc`。从默认配置的 checker 记录 Effects 和 Call。按事件 file 中原始 UTF-8 半开字节区间定位实例，同时核对类型实参。

```powershell
checker.exe main.lite
lite.exe check main.lite --json
checker.exe main.lite --no-gc
lite.exe check main.lite --json --no-gc
```

默认配置通过的程序在两个入口分别从空目录构建。若两端都允许 `--no-gc` 就加该选项，若均因 E0501 拒绝则去掉。只对成功生成的程序设置 `LITE_TEST_LIST=1`，在新的空目录执行，标准输入为空。核对退出值、输出、测试分配器与工作目录，另检查 program.map 中的 `lite_gc_` 符号和部分程序的 program.ll。

```powershell
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

52 份不同输入，208 次检查。44 份两种配置均通过，6 份只在允许 GC 时通过，2 份旧版拒绝。100 次原生运行均返回 42，测试分配器退出时均为 `live=0`。calls 包含运行库分配及扩容操作，不能衡量 CRT、操作系统和外部工具的所有分配。下表为每次完整执行的计数，不是单个被调用函数的计数。

## 2. 无追踪依赖、无分配、纯度是不同问题

**literal**

```csharp
int Size() { let s = "AB"; return s.ByteLength; }
int Main() { return 40 + Size(); }
```

**branch**

```csharp
int Work(bool flag) {
    if (flag) { let s = "a" + "b"; return s.ByteLength + 40; }
    return 42;
}
int Main() { return Work(false); }
```

**identity**

```csharp
import std.identity;
int Tick() { return identity.Next(); }
int Main() {
    let a = Tick();
    let b = Tick();
    if (a != b) { return 42; }
    return 1;
}
```

| 输入 | Main 的 io 与 effects | 分配 calls | 观察 |
| --- | --- | ---: | --- |
| literal、concat | 均为空 | 0、1 | 只有静态字面量与运行时拼接的区别 |
| branch、branchTaken | 均为空 | 0、1 | Work 的源码相同。两组原始 IR 都有 lite_concat 调用点，只有一组实际执行 |
| readView、readCopy | 均为空 | 0、1 | 在静态文本上取视图和复制字节区间 |
| argAlloc、defaulted | 均为空 | 0、1 | 进入长度函数前，调用方准备实参的成本不同 |
| view、ownedStrings、withAlloc | 均为空 | 2 | 包含来源列表的建立，不能归因给只读求和 |
| local、write、put、mutation、captured | 均为空 | 0 | 私有局部写、参数写和捕获写需通过来源继续区分 |
| identity、ngClosure | 均为空 | 0 | 两次 Next 的结果不同，闭包转调也可改变状态 |
| checked、init | 均为空 | 0 | 有类型的失败出口与普通返回均可不分配 |
| io | stdout | 0 | 打印 called。测试计数为零不能证明平台流操作无分配或无等待 |

上述输入均在 `--no-gc` 通过。`std.identity.Next` 在 `runtime/core.c` 中更新进程内的计数器。`status=known` 仅对旧事件已经覆盖的维度成立。禁止据此把 Tick 当成按参数可复用的计算。

## 3. 读具体实例、回调和调用点

**generic**

```csharp
interface Provider { int Read(); }
type Memory : Provider { pub int Read() { return 20; } }
type Logged : Provider { pub int Read() { print("called"); return 22; } }
int Load<borrow P>(P provider) where P : Provider {
    return provider.Read();
}
int Main() { return Load(Memory()) + Load(Logged()); }
```

**mixed**

```csharp
int Plain(int x) { return x; }
int Log(int x) { print("called"); return x; }
int Apply(borrow fn(int) -> int f, int n) { return f(n); }
int Quiet() { return Apply(Plain, 20); }
int Loud() { return Apply(Log, 22); }
int Main() { return Quiet() + Loud(); }
```

**passed**

```csharp
int Log(int n) { print("called"); return n; }
int Ignore(borrow fn(int) -> int f) { return 42; }
int Main() { return Ignore(Log); }
```

- generic 的 Load<Memory> 没有 stdout，Load<Logged> 有 stdout。删掉后者的调用形成 genericMemory，Main 不再报告 stdout，标准输出也为空。
- mixed 的 Apply 汇总含 stdout。Quiet 的 io 为空，Loud 的 io 含 stdout。本次只打印一行 called。gcMixed 把副作用换成共享分配，Quiet 不需要 GC，Loud 需要。nested 只保留 Quiet 的使用，整个目标可禁用 GC。
- passed 的 Log 有 stdout，Ignore 和 Main 没有输出。invoked 真正调用回调后打印 called。invokeArg 只打印 argument，确认即使不执行回调，其他实参仍然求值。crashless 未执行传入的 Lambda，synced 的可写捕获回调则打印 done。
- recurse 和 recursionFalse 都在 A、B 两个相互递归实例上报告 stdout，只有前者执行打印。ioGuard、throwsPrint 未执行输出但都有潜在 stdout。throwsTaken 在错误出口前打印 bad。namedFns 仅取了 Pure、NoGC、NoAlloc 三个普通函数名，仍打印 not checked。

## 4. 取函数地址与追踪依赖

**gcPassed**

```csharp
mutable type Item { int Value; }
int Read(int n) {
    let x = shared Item(n);
    return x.Value;
}
int Ignore(borrow fn(int) -> int f) { return 42; }
int Main() { return Ignore(Read); }
```

| 输入 | 默认配置 Main.requires_gc | 严格检查 | 最终映射含 GC | 分配 calls |
| --- | --- | --- | --- | ---: |
| gcDead、nested | false | 通过 | 否 | 0 |
| gcPassed、gcGuard | true | E0501 | 是 | 0 |
| gc、gcCalled、gcMixed、shared | true | E0501 | 是 | 1 |

gcPassed 中 Ignore 本身无需 GC，Main 引用带追踪依赖的入口。gcGuard 运行时没有进入对应分支。两者均不能靠本次零分配消除链接依赖。gcDead 中没有使用也没有取址，未使用声明本身不会拖入追踪库。

## 5. 空函数也可能清理文件

**dropWriter**

```csharp
import std.env;
import std.fs;
import std.path;
enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }

fs.FileWriter Open() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var w = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    w.WriteUtf8("42")?(Fault.Write);
    return move w;
}
void Check(bool stop) throws Fault {
    if (stop) { throw Fault.Stop; }
}
void Discard(move fs.FileWriter w) {}
void Publish() throws Fault {
    match (Open()) {
        Ok(w) => { Discard(move w); }
        Err(e) => { throw e; }
    }
}
int Main() {
    return match (Publish()) { Ok => 42, Err(_) => 1 };
}
```

| 输入 | Main 的外部操作 | Discard 的外部操作 | 分配 calls 与文件 |
| --- | --- | --- | --- |
| dropWriter、earlyWriter | env.cwd、fs.write | 空 | 6，目录空 |
| abortWriter | env.cwd、fs.remove、fs.write | fs.remove | 6，目录空 |
| staged | env.cwd、fs.write | 无该函数 | 6，目录空 |
| abort | env.cwd、fs.remove、fs.write | 无该函数 | 6，目录空 |
| commit | env.cwd、fs.publish、fs.write | 无该函数 | 8，仅 artifact.txt，十六进制 34 32 |
| readFile | env.cwd、fs.read | 无该函数 | 5，捕获读取缺失文件的错误，目录空 |

dropWriter、earlyWriter 的 IR 都包含 `lite_fs_drop_writer` 调用，两个入口各有 2 与 1 处静态调用点。`runtime/write.c` 中该函数对有效句柄执行 `lite_fs_abort`，未发布路径会尝试移除暂存文件。现有摘要只在显式 Abort 时列出 fs.remove。目录为空不能单独证明清理尝试次数或是否阻塞。应在具体化清理后补充保守效果及来源。并未模拟删除失败、文件锁竞争或进程超时。

## 6. 边界和可复现输入

reset 使用已被内建集合占用的 Set，两个检查器都先报 E0101，独立 checker 还报 E0109 和 E1001。改成 Put 后两端均通过。attributed 测候选 guarantees 写法，两端均报 E0005 和 E0103。旧版本对新语法的拒绝不作为新版本必须保留的断言。

<details>
<summary>其余 21 份独立输入</summary>

**local**

```csharp
int Add(int x) {
    var n = x;
    n += 2;
    return n;
}
int Main() { return Add(40); }
```

**write**

```csharp
mutable type Cell { mut int Value; }
void Add(mut Cell c) { c.Value += 2; }
int Main() {
    var c = Cell(40);
    Add(mut c);
    return c.Value;
}
```

**checked**

```csharp
enum Fault { Negative }
int Twice(int n) throws Fault {
    if (n < 0) { throw Fault.Negative; }
    return n + n;
}
int Main() { return match (Twice(21)) { Ok(n) => n, Err(_) => 0 }; }
```

**view**

```csharp
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Main() {
    let xs = [9, 20, 22, 8];
    return Sum(xs[1..3]);
}
```

**captured**

```csharp
void Visit(borrow mut fn(int) -> void f) { f(22); }
int Main() {
    var total = 20;
    Visit([mut total] n => { total += n; });
    return total;
}
```

**io**

```csharp
void Trace() { print("called"); }
int Main() { Trace(); return 42; }
```

**recurse**

```csharp
int A(int n) {
    if (n == 0) { return 42; }
    return B(n - 1);
}
int B(int n) { print("called"); return A(n); }
int Main() { return A(1); }
```

**gc**

```csharp
mutable type Item { int Value; }
int Read(int n) {
    let x = shared Item(n);
    return x.Value;
}
int Main() { return Read(42); }
```

**withAlloc**

```csharp
T Keep<T>(T value) { return value; }
int Main() {
    let items = [20, 22];
    let saved = Keep(items);
    return saved[0] + saved[1];
}
```

**ngClosure**

```csharp
import std.identity;
int Ask(borrow fn() -> int f) { return f(); }
int Main() {
    let first = Ask(() => identity.Next());
    let second = Ask(() => identity.Next());
    if (first != second) { return 42; }
    return 1;
}
```

**invokeArg**

```csharp
int Next() { print("argument"); return 42; }
int Log(int n) { print("callback"); return n; }
int Ignore(borrow fn(int) -> int f, int v) { return v; }
int Main() { return Ignore(Log, Next()); }
```

**ownedStrings**

```csharp
int Sum(ListView<int> items) { return items[0] + items[1]; }
int Work(List<int> items) { return Sum(items[1..3]); }
int Main() {
    let values = [0, 20, 22];
    return Work(values);
}
```

**namedFns**

```csharp
int Pure(int n) { print("not checked"); return n; }
int NoGC(int n) { return Pure(n); }
int NoAlloc(int n) { return NoGC(n); }
int Main() { return NoAlloc(42); }
```

**readFile**

```csharp
import std.path;
import std.env;
import std.fs;
enum Fault { Env(env.EnvError), Path(path.PathError), Read(fs.FsError) }
int Read() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "missing.txt")?(Fault.Path);
    return (fs.ReadUtf8(file, 256)?(Fault.Read)).ByteLength;
}
int Main() {
    return match (Read()) {
        Ok(_) => 1,
        Err(e) => match (e) { Fault.Read(_) => 42, Fault.Env(_) => 2, Fault.Path(_) => 3 }
    };
}
```

**put**

```csharp
mutable type Cell { mut int Value; }
void Put(mut Cell c) { c.Value = 42; }
int Work() {
    var local = Cell(0);
    Put(mut local);
    return local.Value;
}
int Main() { return Work(); }
```

**attributed**

```csharp
int Sum(int x, int y) guarantees(Pure, NoGC, NoAlloc) { return x + y; }
int Main() { return Sum(20, 22); }
```

**readView**

```csharp
int Read(string text) { return text.ViewBytes(0, 2).ByteLength; }
int Main() { return 40 + Read("abcd"); }
```

**crashless**

```csharp
int Next() { print("ran"); return 42; }
int Ignore(borrow fn() -> int f) { return 42; }
int Main() { return Ignore(() => Next()); }
```

**argAlloc**

```csharp
int Size(string value) { return value.ByteLength; }
int Main() { return 40 + Size("AB"); }
```

**init**

```csharp
int Get(int x) { return x; }
int Main() { return Get(42); }
```

**mutation**

```csharp
mutable type State { mut int N; }
int Next(mut State s) { s.N += 1; return 42; }
int Main() {
    var s = State(0);
    let first = Next(mut s);
    if (s.N == 1) { return first; }
    return 1;
}
```

</details>

<details>
<summary>从原始输入独立生成其余 23 个变体</summary>

每一条差异应用到指定的原始输入，保留未列出的行和末尾 LF。文件实验均在单独的空目录运行。

```diff
--- literal
+++ concat
@@ -1,1 +1,1 @@
-int Size() { let s = "AB"; return s.ByteLength; }
+int Size() { let s = "A" + "B"; return s.ByteLength; }
--- gc
+++ gcGuard
@@ -6,1 +6,5 @@
-int Main() { return Read(42); }
+int Run(bool flag) {
+    if (flag) { return Read(42); }
+    return 42;
+}
+int Main() { return Run(false); }
--- gc
+++ gcDead
@@ -6,1 +6,1 @@
-int Main() { return Read(42); }
+int Main() { return 42; }
--- gcPassed
+++ gcCalled
@@ -6,2 +6,2 @@
-int Ignore(borrow fn(int) -> int f) { return 42; }
-int Main() { return Ignore(Read); }
+int Apply(borrow fn(int) -> int f) { return f(42); }
+int Main() { return Apply(Read); }
--- passed
+++ invoked
@@ -2,2 +2,2 @@
-int Ignore(borrow fn(int) -> int f) { return 42; }
-int Main() { return Ignore(Log); }
+int Apply(borrow fn(int) -> int f) { return f(42); }
+int Main() { return Apply(Log); }
--- mixed
+++ gcMixed
@@ -2,1 +2,2 @@
-int Log(int x) { print("called"); return x; }
+mutable type Item { int Value; }
+int Log(int x) { let y = shared Item(x); return y.Value; }
--- recurse
+++ recursionFalse
@@ -6,1 +6,1 @@
-int Main() { return A(1); }
+int Main() { return A(0); }
--- checked
+++ throwsTaken
@@ -3,4 +3,4 @@
-    if (n < 0) { throw Fault.Negative; }
-    return n + n;
-}
-int Main() { return match (Twice(21)) { Ok(n) => n, Err(_) => 0 }; }
+    if (n < 0) { print("bad"); throw Fault.Negative; }
+    return n + n;
+}
+int Main() { return match (Twice(-1)) { Ok(n) => n, Err(_) => 42 }; }
--- generic
+++ genericMemory
@@ -7,1 +7,1 @@
-int Main() { return Load(Memory()) + Load(Logged()); }
+int Main() { return Load(Memory()) + 22; }
--- dropWriter
+++ staged
@@ -16,4 +16,3 @@
-void Discard(move fs.FileWriter w) {}
-void Publish() throws Fault {
-    match (Open()) {
-        Ok(w) => { Discard(move w); }
+void Publish() throws Fault {
+    match (Open()) {
+        Ok(_) => {}
--- dropWriter
+++ abort
@@ -16,4 +16,3 @@
-void Discard(move fs.FileWriter w) {}
-void Publish() throws Fault {
-    match (Open()) {
-        Ok(w) => { Discard(move w); }
+void Publish() throws Fault {
+    match (Open()) {
+        Ok(w) => { fs.Abort(move w)?(Fault.Write); }
--- dropWriter
+++ commit
@@ -16,4 +16,6 @@
-void Discard(move fs.FileWriter w) {}
-void Publish() throws Fault {
-    match (Open()) {
-        Ok(w) => { Discard(move w); }
+void Publish() throws Fault {
+    match (Open()) {
+        Ok(w) => {
+            Check(false)?;
+            fs.Commit(move w)?(Fault.Write);
+        }
--- dropWriter
+++ abortWriter
@@ -16,4 +16,4 @@
-void Discard(move fs.FileWriter w) {}
-void Publish() throws Fault {
-    match (Open()) {
-        Ok(w) => { Discard(move w); }
+void Discard(move fs.FileWriter w) throws Fault { fs.Abort(move w)?(Fault.Write); }
+void Publish() throws Fault {
+    match (Open()) {
+        Ok(w) => { Discard(move w)?; }
--- dropWriter
+++ earlyWriter
@@ -16,9 +16,9 @@
-void Discard(move fs.FileWriter w) {}
-void Publish() throws Fault {
-    match (Open()) {
-        Ok(w) => { Discard(move w); }
-        Err(e) => { throw e; }
-    }
-}
-int Main() {
-    return match (Publish()) { Ok => 42, Err(_) => 1 };
+void Discard(move fs.FileWriter w) throws Fault { throw Fault.Stop; }
+void Publish() throws Fault {
+    match (Open()) {
+        Ok(w) => { Discard(move w)?; }
+        Err(e) => { throw e; }
+    }
+}
+int Main() {
+    return match (Publish()) { Ok => 1, Err(e) => match (e) { Fault.Stop => 42, Fault.Env(_) => 2, Fault.Path(_) => 3, Fault.Write(_) => 4 } };
--- captured
+++ synced
@@ -4,1 +4,1 @@
-    Visit([mut total] n => { total += n; });
+    Visit([mut total] n => { total += n; print("done"); });
--- branch
+++ branchTaken
@@ -5,1 +5,1 @@
-int Main() { return Work(false); }
+int Main() { return Work(true); }
--- put
+++ reset
@@ -2,4 +2,4 @@
-void Put(mut Cell c) { c.Value = 42; }
-int Work() {
-    var local = Cell(0);
-    Put(mut local);
+void Set(mut Cell c) { c.Value = 42; }
+int Work() {
+    var local = Cell(0);
+    Set(mut local);
--- readView
+++ readCopy
@@ -1,1 +1,1 @@
-int Read(string text) { return text.ViewBytes(0, 2).ByteLength; }
+int Read(string text) { return text.SliceBytes(0, 2).ByteLength; }
--- mixed
+++ nested
@@ -2,5 +2,6 @@
-int Log(int x) { print("called"); return x; }
-int Apply(borrow fn(int) -> int f, int n) { return f(n); }
-int Quiet() { return Apply(Plain, 20); }
-int Loud() { return Apply(Log, 22); }
-int Main() { return Quiet() + Loud(); }
+mutable type Item { int Value; }
+int Log(int x) { let y = shared Item(x); return y.Value; }
+int Apply(borrow fn(int) -> int f, int n) { return f(n); }
+int Quiet() { return Apply(Plain, 20); }
+int Loud() { return Apply(Log, 22); }
+int Main() { return Quiet() + 22; }
--- argAlloc
+++ defaulted
@@ -1,2 +1,2 @@
-int Size(string value) { return value.ByteLength; }
-int Main() { return 40 + Size("AB"); }
+int Length(string value) { return value.ByteLength; }
+int Main() { return 40 + Length("A" + "B"); }
--- checked
+++ throwsPrint
@@ -3,1 +3,1 @@
-    if (n < 0) { throw Fault.Negative; }
+    if (n < 0) { print("bad"); throw Fault.Negative; }
--- gc
+++ shared
@@ -1,6 +1,3 @@
-mutable type Item { int Value; }
-int Read(int n) {
-    let x = shared Item(n);
-    return x.Value;
-}
-int Main() { return Read(42); }
+mutable type Cell { mut int Value; }
+int Read() { let item = shared Cell(42); return item.Value; }
+int Main() { return Read(); }
--- io
+++ ioGuard
@@ -2,1 +2,5 @@
-int Main() { Trace(); return 42; }
+int Run(bool flag) {
+    if (flag) { Trace(); }
+    return 42;
+}
+int Main() { return Run(false); }
```

</details>

## 7. 宿主语言对照

.NET SDK 11.0.101，net11.0，Roslyn 直接编译，定义 CONTRACTS_FULL，未加载额外分析器。下例在本机输出 `1 2 True 4120`。Pure 属性未阻止调用修改静态状态。TryStartNoGCRegion 本次成功，当前线程的托管分配仍增加 4,120 字节。这是一次运行的观察，成功进入区域与具体字节数均非跨环境保证。参见 [PureAttribute](https://learn.microsoft.com/en-us/dotnet/api/system.diagnostics.contracts.pureattribute) 和 [GetAllocatedBytesForCurrentThread](https://learn.microsoft.com/en-us/dotnet/api/system.gc.getallocatedbytesforcurrentthread)。

```cs
using System;
using System.Diagnostics.Contracts;
class Demo {
    static int counter;
    [Pure]
    static int Next() => ++counter;
    static void Main() {
        var a = Next();
        var b = Next();
        bool active = GC.TryStartNoGCRegion(4194304, true);
        long bytes;
        try {
            long before = GC.GetAllocatedBytesForCurrentThread();
            var buffer = new byte[4096];
            buffer[0] = 42;
            GC.KeepAlive(buffer);
            bytes = GC.GetAllocatedBytesForCurrentThread() - before;
        } finally {
            if (active) GC.EndNoGCRegion();
        }
        Console.WriteLine($"{a} {b} {active} {bytes}");
    }
}
```

rustc 1.100.1，edition 2024。下例输出 `1 2 42`。Fn 闭包通过 Cell 改变可观察状态，常量函数也可在普通调用中写入显式传入的可写参数。给 run 的 F 增加 Sync 约束后报 E0277。参见 [Rust 闭包调用能力](https://doc.rust-lang.org/reference/types/closure.html) 与 [const 函数](https://doc.rust-lang.org/reference/const_eval.html#const-functions)。

```rust
use std::cell::Cell;
fn run<F: Fn() -> i32>(f: F) -> (i32, i32) { (f(), f()) }
const fn bump(x: &mut i32) { *x += 1; }
fn main() {
    let state = Cell::new(0);
    let (a, b) = run(|| {
        state.set(state.get() + 1);
        state.get()
    });
    let mut n = 41;
    bump(&mut n);
    println!("{a} {b} {n}");
}
```

本机 PATH 未找到 Go。Go 仅核对规范、编译器源码与[分配测量 API](https://pkg.go.dev/testing#AllocsPerRun)，未计入执行次数。

[能力实验](capabilities-v0.6.0.md) · [跨快照失效对照](query-session-v0.6.0.md) · [文档索引](../README.md)
