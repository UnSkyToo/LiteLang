# 任务接口实验 · 顺序、取消、错误与移交

**Windows x64，LiteLang v0.6.0@5593cf4 实测。** 现有 LiteLang 只验证串行数据结构、回调、错误映射和清理。C# 与 Rust 使用各自运行库。[新并发接口](../design/v0.7.0/tasks.md)尚未实现。

## 1. 现有工具能表达哪些契约

选择正式开发包的 lite.exe、native.exe 和样例包的 checker.exe。每个输入单独保存为 main.lite，UTF-8 无 BOM、LF、末尾换行。标准输入为空。对两端均接受的程序在独立目录构建，只给最终程序设置 `LITE_TEST_LIST=1`。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

20 份输入，两端均接受 11 份，拒绝 9 份。22 个原生程序均返回 42，标准输出为空，测试运行库最终 `live=0`。下文按用例名记录输入，除特别说明外两端结论相同。

### batch · 泛型结果和按输入合并的多个错误

```csharp
enum Fault { Parse(int) }
enum TaskError<E> { Failed(E), Cancelled, TimedOut }
type Failure<E> { int Index; TaskError<E> Error; }
enum BatchError<E> { Incomplete(List<Failure<E>>) }
enum BuildError { Source(BatchError<Fault>) }

int Parse(int n) throws TaskError<Fault> {
    if (n == 0) { throw TaskError<Fault>.Cancelled; }
    if (n < 0) { throw TaskError<Fault>.Failed(Fault.Parse(0 - n)); }
    return n;
}

List<U> MapOrdered<T, U, E>(List<T> items, borrow fn(T) -> U throws TaskError<E> work)
    throws BatchError<E> {
    var values = ListBuilder<U>();
    var errors = ListBuilder<Failure<E>>();
    var index = 0;
    foreach (let item in items) {
        match (work(item)) {
            Ok(value) => { values.Add(value); }
            Err(e) => { errors.Add(Failure<E>(index, e)); }
        }
        index += 1;
    }
    if (errors.Count != 0) {
        throw BatchError<E>.Incomplete(List<Failure<E>>.From(move errors));
    }
    return List<U>.From(move values);
}

List<int> Build(List<int> items) throws BuildError {
    return MapOrdered<int, int, Fault>(items, Parse)?(BuildError.Source);
}
int Main() {
    match (Build([20, 22])) {
        Ok(xs) => { if (xs[0] != 20 || xs[1] != 22) { return 1; } }
        Err(_) => { return 2; }
    }
    match (Build([-20, 5, 0, -22])) {
        Ok(_) => { return 3; }
        Err(problem) => {
            match (problem) {
                BuildError.Source(batch) => {
                    match (batch) {
                        BatchError<Fault>.Incomplete(errors) => {
                            if (errors.Count != 3) { return 4; }
                            if (errors[0].Index != 0 || errors[1].Index != 2 || errors[2].Index != 3) { return 5; }
                            var total = 0;
                            foreach (let item in errors) {
                                match (item.Error) {
                                    TaskError<Fault>.Failed(e) => {
                                        match (e) { Fault.Parse(n) => { total += n; } }
                                    }
                                    TaskError<Fault>.Cancelled => { if (item.Index != 2) { return 6; } }
                                    TaskError<Fault>.TimedOut => { return 7; }
                                }
                            }
                            return total;
                        }
                    }
                }
            }
        }
    }
}
```

先用 [20, 22] 验证成功顺序，再用 [-20, 5, 0, -22] 验证错误索引 0、2、3。两端各报告列表 retains=2、releases=8，分配 calls=11。0 只是探针内约定的测试输入。没有线程、定时器、真实的取消令牌或并发等待。原型只返回失败列表，未来完整实现还应区分没启动的项、任务组自身的故障和清理情况。

### ordered · 枚举三个错误的六种到达次序

```csharp
type Issue { int Slot; int Code; }
int Primary(List<Issue> issues) {
    var best = issues[0];
    foreach (let item in issues) {
        if (item.Slot < best.Slot) { best = item; }
    }
    return best.Code;
}
int Main() {
    let a = Issue(0, 42);
    let b = Issue(1, 7);
    let c = Issue(2, 9);
    let orders = [[a,b,c],[a,c,b],[b,a,c],[b,c,a],[c,a,b],[c,b,a]];
    var different = 0;
    foreach (let order in orders) {
        if (Primary(order) != 42) { return 1; }
        if (order[0].Code != 42) { different += 1; }
    }
    if (different != 4) { return 2; }
    return 42;
}
```

所有排列都保留相同三项失败。若把首个到达者作为主错误，六种排列有四种不同于输入槽 0 的错误。按最小输入序号则六种均选中 42。两端分配调用数分别为 15 与 14，列表释放都为 7。此例不能推出遇错立即取消也能拿到相同的错误集合。

### short · 用具名泛型枚举传播

```csharp
enum Fault { Missing }
enum TaskError<E> { Failed(E), Cancelled, TimedOut }
int Read(bool ok) throws Fault {
    if (ok) { return 20; }
    throw Fault.Missing;
}
int Work(bool ok) throws TaskError<Fault> {
    return Read(ok)?(TaskError.Failed);
}
int Invoke<E>(bool ok, borrow fn(bool) -> int throws TaskError<E> work) throws TaskError<E> {
    return work(ok)?;
}
int Main() {
    var total = 0;
    foreach (let ok in [true, false]) {
        match (Invoke<Fault>(ok, Work)) {
            Ok(n) => { total += n; }
            Err(e) => {
                match (e) {
                    TaskError<Fault>.Failed(_) => { total += 22; }
                    TaskError<Fault>.Cancelled => { return 2; }
                    TaskError<Fault>.TimedOut => { return 3; }
                }
            }
        }
    }
    return total;
}
```

- `wrapped` 把上面的 `?(TaskError.Failed)` 改为 `?(TaskError<Fault>.Failed)`。两端在 `<` 报 E0803，并派生 E0107。已有目标提供类型实参时，使用原有的枚举分支映射语法。
- `manually` 把 Work 的返回语句改为显式匹配，下方第一段可用。`bare` 在该版本中把 Invoke 的两个 `throws TaskError<E>` 都改为 `throws E`，调用改成 `Invoke<TaskError<Fault>>(ok, Work)`，两端各报两次 E0802。
- `generic` 单独测试裸类型参数作为错误，仍报 E0802。`mapped` 直接匹配并映射完整的具名错误可用。`noMap` 删除 mapped 的 `(BuildError.Worker)` 后报 E0802。工具要区分错误类型本身不合法和两种合法错误类型之间缺少映射。

```csharp
    match (Read(ok)) {
        Ok(n) => { return n; }
        Err(e) => { throw TaskError<Fault>.Failed(e); }
    }
```

```csharp
enum Fault { Stop }
int Fail<E>(E error) throws E { throw error; }
int Main() {
    return match (Fail(Fault.Stop)) { Ok(x) => x, Err(_) => 42 };
}
```

```csharp
enum Fault { Parse(int) }
enum TaskError<E> { Failed(E), Cancelled, TimedOut }
enum BuildError { Worker(TaskError<Fault>) }

int Join(int mode) throws TaskError<Fault> {
    if (mode == 0) { throw TaskError<Fault>.Failed(Fault.Parse(20)); }
    if (mode == 1) { throw TaskError<Fault>.Cancelled; }
    if (mode == 2) { throw TaskError<Fault>.TimedOut; }
    return 17;
}

int Build(int mode) throws BuildError {
    return Join(mode)?(BuildError.Worker);
}

int Main() {
    var total = 0;
    foreach (let mode in [0, 1, 2, 3]) {
        match (Build(mode)) {
            Ok(value) => { total += value; }
            Err(e) => {
                match (e) {
                    BuildError.Worker(w) => {
                        match (w) {
                            TaskError<Fault>.Failed(f) => {
                                match (f) { Fault.Parse(n) => { total += n; } }
                            }
                            TaskError<Fault>.Cancelled => { total += 2; }
                            TaskError<Fault>.TimedOut => { total += 3; }
                        }
                    }
                }
            }
        }
    }
    return total;
}
```

另用 `costly` 单独验证带列表载荷的泛型错误，不执行批量回调。两端都保留两个原始错误的索引，合计 42，列表各保留一次、释放两次。该程序测的是值和资源责任，不能据此估算任务调度开销。

```csharp
enum Fault { Bad }
type Failure<E> { int Index; E Error; }
enum BatchError<E> { Failed(List<Failure<E>>), Cancelled, TimedOut }
int Work() throws BatchError<Fault> {
    throw BatchError<Fault>.Failed([Failure<Fault>(20, Fault.Bad), Failure<Fault>(22, Fault.Bad)]);
}
int Main() {
    return match (Work()) {
        Ok(n) => n,
        Err(e) => match (e) {
            BatchError<Fault>.Failed(items) => items[0].Index + items[1].Index,
            BatchError<Fault>.Cancelled => 1,
            BatchError<Fault>.TimedOut => 2
        }
    };
}
```

### 发送端所有权与接收端状态

`send` 接管后分别模拟取消和关闭。两条错误路径都完成了清理。列表释放 3 次，含两个构建器和遍历用列表。`reuse` 在 `Err(e)` 分支第一行加入 `data.Clear();`，报 E0205。模拟调用没有真实队列，也没有验证入队与取消的竞争。

```csharp
enum SendError { Cancelled, Closed }
void Send(move ListBuilder<int> data, bool cancelled) throws SendError {
    if (cancelled) { throw SendError.Cancelled; }
    throw SendError.Closed;
}
int Main() {
    var total = 0;
    foreach (let cancelled in [true, false]) {
        var data = ListBuilder<int>();
        data.Add(42);
        match (Send(move data, cancelled)) {
            Ok => { return 1; }
            Err(e) => {
                match (e) {
                    SendError.Cancelled => { total += 20; }
                    SendError.Closed => { total += 22; }
                }
            }
        }
    }
    return total;
}
```

`receive` 区分有效载荷 None、有效载荷 Some(17)、暂时没有消息和永久关闭。`closed` 测试正常结束返回 None，取消经 throws 传播。

```csharp
enum Poll<T> { Item(T), Empty, Closed }
int Read(Poll<Option<int>> state) {
    return match (state) {
        Poll<Option<int>>.Item(x) => x ?? 20,
        Poll<Option<int>>.Empty => 2,
        Poll<Option<int>>.Closed => 3
    };
}
int Main() {
    return Read(Poll<Option<int>>.Item(None))
        + Read(Poll<Option<int>>.Item(Some(17)))
        + Read(Poll<Option<int>>.Empty)
        + Read(Poll<Option<int>>.Closed);
}
```

```csharp
enum Fault { Cancelled }
int? Receive(int mode) throws Fault {
    if (mode == 0) { return Some(20); }
    if (mode == 1) { return None; }
    throw Fault.Cancelled;
}
int Main() {
    var total = 0;
    foreach (let mode in [0,1,2]) {
        match (Receive(mode)) {
            Ok(value) => { total += value ?? 2; }
            Err(_) => { total += 20; }
        }
    }
    return total;
}
```

`badValue` 尝试用普通泛型保存独占构建器，报 E1001。`badBorrow` 试图通过借用泛型延长有效期，报两次 E1503。

```csharp
type Channel<T> { T Message; }
int Main() {
    let ch = Channel<ListBuilder<int>>(ListBuilder<int>());
    return 42;
}
```

```csharp
type Slot<T> { T Message; }
Slot<T> Save<borrow T>(T x) { return Slot<T>(x); }
int Main() { return 42; }
```

### 一次性结果与回调权限

`once` 通过普通独占记录模拟单次领取。`double` 把末行返回改成 `let value = Join(move task);` 和 `return Join(move task);`，第二次使用报 E0205。

```csharp
unique type Pending { int Value; }
int Join(move Pending task) { return task.Value; }
int Main() {
    let task = Pending(42);
    return Join(move task);
}
```

`field` 让回调先修改字段再失败。退出后可以再次访问，写入不回滚。这里没有真正加锁。`locked` 尝试直接替换 mut 参数绑定，两端在 [198,199) 拒绝，独立检查器为 E0201，Rust 种子为 E0202。两者都关联到 [190,191)。可写借用和换绑权限需要分别解释。

```csharp
mutable type Counter { mut int Value; }
enum Fault { Stop }
void Apply(mut Counter value, borrow fn(mut Counter) -> void throws Fault f) throws Fault {
    f(mut value)?;
}
int Main() {
    var count = Counter(0);
    match (Apply(mut count, (mut x) => { x.Value += 20; throw Fault.Stop; })) {
        Ok => { return 1; }
        Err(_) => { count.Value += 22; }
    }
    return count.Value;
}
```

```csharp
enum Fault { Stop }
void Apply(mut int value, borrow fn(mut int) -> void throws Fault f) throws Fault {
    f(mut value)?;
}
int Main() {
    var count = 0;
    match (Apply(mut count, (mut x) => { x += 20; throw Fault.Stop; })) {
        Ok => { return 1; }
        Err(_) => { count += 22; }
    }
    return count;
}
```

## 2. .NET 的等待、聚合与取消

.NET SDK 11.0.101，net11.0。使用 TaskCompletionSource 主动控制完成先后，不依赖 sleep。两个成功结果依次输出 20、22。先令 y 失败时 mixed 仍未结束。再令 x 失败后汇总任务为 Faulted，await 在本次抛出 A，Exception 内有两项。异常选择次序不能作为 LiteLang 的规则。容量为一的队列中，第二次写尚未完成就取消，关闭后只读到 20，再等待可读性得到 false。取消对共享任务的一次等待，底层仍可向第二位读者返回 42。

```cs
using System;
using System.Threading;
using System.Threading.Tasks;
using System.Threading.Channels;
class Demo {
    static async Task Main() {
        var a = new TaskCompletionSource<int>();
        var b = new TaskCompletionSource<int>();
        var ordered = Task.WhenAll(a.Task, b.Task);
        b.SetResult(22);
        a.SetResult(20);
        Console.WriteLine(string.Join(",", await ordered));

        var x = new TaskCompletionSource<int>();
        var y = new TaskCompletionSource<int>();
        var mixed = Task.WhenAll(x.Task, y.Task, Task.FromCanceled<int>(new CancellationToken(true)));
        y.SetException(new Exception("B"));
        Console.WriteLine(mixed.IsCompleted);
        x.SetException(new Exception("A"));
        try { await mixed; }
        catch (Exception error) {
            Console.WriteLine($"{mixed.Status} {error.Message} {mixed.Exception.InnerExceptions.Count}");
        }

        var q = Channel.CreateBounded<int>(1);
        await q.Writer.WriteAsync(20);
        var c = new CancellationTokenSource();
        var pending = q.Writer.WriteAsync(22, c.Token);
        Console.WriteLine(pending.IsCompleted);
        c.Cancel();
        try { await pending; }
        catch (OperationCanceledException) { Console.WriteLine("cancelled"); }
        q.Writer.Complete();
        Console.WriteLine($"{await q.Reader.ReadAsync()} {await q.Reader.WaitToReadAsync()}");

        var shared = new TaskCompletionSource<int>();
        var stop = new CancellationTokenSource();
        var first = shared.Task.WaitAsync(stop.Token);
        var second = shared.Task;
        stop.Cancel();
        try { await first; }
        catch (OperationCanceledException) { Console.WriteLine($"in progress: {!second.IsCompleted}"); }
        shared.SetResult(42);
        Console.WriteLine(await second);
    }
}
```

## 3. Rust 的载荷、作用域清理与原子更新

rustc 1.100.1，edition 2024。同步通道已满时取回 B，读取 A 后断开接收端，再次发送失败时仍能取回 B。线程正常退出，工作返回业务失败。锁可再次获得，先前的 20 保留，未触发 panic 中毒。结果为 `A B` 与 `Ok(Err("task")) false 42`。另将同一 JoinHandle 连续 join 两次，编译报 E0382。

```rust
use std::{sync::{Arc, Mutex, mpsc::{sync_channel, TrySendError}}, thread};
fn main() {
    let (tx, rx) = sync_channel(1);
    tx.send(String::from("A")).unwrap();
    let b = match tx.try_send(String::from("B")) {
        Err(TrySendError::Full(x)) => x,
        _ => unreachable!(),
    };
    let a = rx.recv().unwrap();
    drop(rx);
    let returned = tx.send(b).unwrap_err().0;
    println!("{a} {returned}");

    let shared = Arc::new(Mutex::new(0));
    let worker = Arc::clone(&shared);
    let result = thread::spawn(move || -> Result<(), &'static str> {
        let mut locked = worker.lock().unwrap();
        *locked += 20;
        Err("task")
    }).join();
    let mut locked = shared.lock().unwrap();
    *locked += 22;
    println!("{result:?} {} {}", shared.is_poisoned(), *locked);
}
```

在同一台机器上独立运行下例 20 次。屏障强制两个线程都先完成读取，再继续写入。两种实现都使用 SeqCst，每次均输出 `1 2`。第一个计数器的读取和写入分别原子，两个操作合在一起依然可能丢失更新。第二个计数器每次使用一次原子读改写。这个对照不用于估计性能。

```rust
use std::{sync::{atomic::{AtomicI32, Ordering::SeqCst}, Barrier}, thread};
fn main() {
    let split = AtomicI32::new(0);
    let whole = AtomicI32::new(0);
    let gate = Barrier::new(2);
    thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let old = split.load(SeqCst);
                gate.wait();
                split.store(old + 1, SeqCst);
                whole.fetch_add(1, SeqCst);
            });
        }
    });
    println!("{} {}", split.load(SeqCst), whole.load(SeqCst));
}
```

本机 PATH 中未发现 Go 工具链，Go 的行为依据规范与库文档，未计入实测。参见 [.NET WhenAll](https://learn.microsoft.com/en-us/dotnet/api/system.threading.tasks.task.whenall)、[Rust SyncSender](https://doc.rust-lang.org/std/sync/mpsc/struct.SyncSender.html)和 [Go errgroup](https://pkg.go.dev/golang.org/x/sync/errgroup)。

[有界构建与共享分析实验](parallel-work-v0.6.0.md) · [内存与根交接](thread-memory-v0.6.0.md) · [文档索引](../README.md)
