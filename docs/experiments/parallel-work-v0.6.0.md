# 五目标并行实验 · 构建预算、查询复用与线程传递

**Windows x64，v0.6.0@5593cf4 实测。** 截取三个可分别验证的问题。现有 Rust 种子的构建工作线程、外部并发启动的分析进程与未来 LiteLang 语言内的并发相互独立。新设计见[并发讨论稿](../design/v0.7.0/concurrency.md)。所有编译都在开发包的临时副本中完成，工具链取自包内，系统 SDK 和 MSVC 库在本机提供。

## 1. 改变现有构建调度的并行上限

每次在新目录中放入同一原始 selfhost，含 127 份工程源码。从其父目录运行以下命令。最后一个实参轮换使用 1、2 和 8。计时从启动进程前到取得完整退出结果，含加载和发布，不含复制工程和事后核对文件。四轮顺序分别为 1/2/8、2/8/1、8/1/2、1/2/8，首轮仅预热。禁用构建产物缓存，没有清空系统文件缓存。

```powershell
lite.exe build --project selfhost/lite.toml --all-targets --profile dev --linker lld --no-cache --no-gc --reproducible --debug none --timings --json --json-version 2 --jobs 1
```

| jobs | 报告的 workers | 三轮墙钟，毫秒 | 墙钟中位数 | analysis_us 换算中位数，毫秒 | workers_us 换算中位数，毫秒 |
| ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 1 | 7575.75、8322.04、8380.78 | 8322.04 | 1447.75 | 6133.92 |
| 2 | 2 | 5429.55、5666.79、5297.18 | 5429.55 | 1361.37 | 3469.25 |
| 8 | 2 | 4830.52、5511.98、5518.73 | 5511.98 | 1255.72 | 3420.70 |

三列中位数各自计算。`workers_us` 是目标工作阶段经过的时间，不是所有线程 CPU 时间之和。种子在共享分析后分配目标，`src/build/pipeline.rs` 中同时运行的目标链数取 jobs、目标数、2 的最小值，返回前按原目标序号合并。外部工具内部仍可能有自己的线程。

含预热共 12 次成功发布。每次目标顺序都是 checker、lexer、native、parser、resolver。对每个目标分别计算 IR、对象、exe、map、实例清单原始文件的 SHA-256，全部 25 组各自只有一个摘要。没有把绝对路径、时间或发布代次当成产物内容。此轮关闭调试信息，未比较 PDB，也没有执行新生成的 60 个程序。

在这台机器上，从一条目标链到两条，构建墙钟中位数下降约 35%。jobs 为 8 时实际仍是两条，不能用这组数据判断八条链的效果。没有测量峰值内存、不同机器和长期并发负载。

## 2. 让三个只读问题竞争或共享工作

复用[先前实验的两份探针源码、清单追加和原始工程](query-session-v0.6.0.md)。编译副本使用包内 LiteLang 生成器，查询的工作目录是另一份未加探针的五目标工程。仅编译探针一次。

```powershell
native.exe build --project selfhost/lite.toml --target probe --profile release --linker lld --no-cache --no-gc --debug none --json --json-version 2
```

- serial 依次启动同一程序，参数为 `all definition`、`all type`、`all argument`。
- concurrent 使用外部三个工作线程同时启动上述三个独立进程，按问题身份收集结果。没有共享内存中的分析。
- batch 只启动一次，参数为 `all batch`，同一份 World 依次回答三问。

每种模式预热一次，之后六轮轮换先后顺序。计时包括进程和标准流。所有结果按请求顺序均为 `1547`、`bool`、`byte`，各带 LF，退出 0，stderr 为空。每轮检查返回的实际字节。三个问题使用同一处源码和同一份分析输入。

| 模式 | 每组进程数 | 每组完整分析次数 | 六轮墙钟，毫秒 | 中位数，毫秒 |
| --- | ---: | ---: | --- | ---: |
| serial | 3 | 3 | 1583.67、1542.34、1835.78、1652.09、1834.60、1559.31 | 1617.88 |
| concurrent | 3 | 3 | 613.79、638.86、601.82、592.27、615.72、624.34 | 614.76 |
| batch | 1 | 1 | 516.63、542.15、530.20、530.49、574.81、536.79 | 533.64 |

六轮并发收集出现五种完成顺序，五轮与请求顺序不同。接口若依赖先到先输出，同一批问题会得到不稳定的对应关系。复用一次分析并顺序读表的中位数比并发重复分析低约 13%。这不代表读表本身无法并行，也没有测量常驻服务或跨快照缓存。

## 3. 消息队列、移动和共享读取

在 .NET SDK 11.0.101 下，先将一个数组和它的副本分别写入容量为二的 Channel。修改原数组后才启动消费任务，确保读写没有重叠。输出 `30 20`。即使没有数据竞争，原始引用仍会读到后续修改。见 [Channels](https://learn.microsoft.com/en-us/dotnet/core/extensions/channels) 和 [C# 引用类型](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/keywords/reference-types)。

```cs
using System;
using System.Threading.Channels;
using System.Threading.Tasks;
class Demo {
    static void Main() {
        var jobs = Channel.CreateBounded<int[]>(2);
        int[] data = { 20 };
        jobs.Writer.WriteAsync(data).AsTask().GetAwaiter().GetResult();
        jobs.Writer.WriteAsync((int[])data.Clone()).AsTask().GetAwaiter().GetResult();
        data[0] = 30;
        jobs.Writer.Complete();
        var work = Task.Run(async () => {
            var first = await jobs.Reader.ReadAsync();
            var second = await jobs.Reader.ReadAsync();
            return $"{first[0]} {second[0]}";
        });
        Console.WriteLine(work.GetAwaiter().GetResult());
    }
}
```

rustc 1.100.1，edition 2024。下例把 Cell 移入一条线程，又通过作用域线程读取数组。输出 `42 42`。同一 Cell 若改成跨线程共享引用则被拒绝。见 [Send 和 Sync](https://doc.rust-lang.org/book/ch16-04-extensible-concurrency-sync-and-send.html) 与[作用域线程](https://doc.rust-lang.org/std/thread/fn.scope.html)。

```rust
use std::{cell::Cell, thread};
fn main() {
    let value = Cell::new(20);
    let result = thread::spawn(move || {
        value.set(value.get() + 22);
        value.get()
    });
    let data = [20, 22];
    let sum = thread::scope(|s| s.spawn(|| data[0] + data[1]).join().unwrap());
    println!("{} {}", result.join().unwrap(), sum);
}
```

下列三个反例各为独立程序。依次报告 E0277、E0277、E0382。依次检验共享受限类型、移动单线程引用计数句柄、发送后重用被移交的向量。

```rust
use std::{cell::Cell, thread}; fn main(){ let x=Cell::new(20); thread::scope(|s| { s.spawn(|| x.get()); }); }
```

```rust
use std::{rc::Rc, thread}; fn main(){ let x=Rc::new(20); thread::spawn(move || *x).join().unwrap(); }
```

```rust
use std::{sync::mpsc, thread}; fn main(){ let (tx, rx)=mpsc::channel(); let x=vec![20]; tx.send(x).unwrap(); let _y=rx.recv().unwrap(); println!("{}", x[0]); }
```

本机 PATH 未发现 Go 工具链。按 [Go 规范](https://go.dev/ref/spec#Representation_of_values)，发送切片后，发送端与接收端仍可能访问同一底层数组。未把 Go 预期计入实测。

[闭包实验](closure-captures-v0.6.0.md) · [构建系统](../design/v0.6.0/build.md) · [文档索引](../README.md)
