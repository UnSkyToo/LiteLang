# 单线程引用计数、共享对象与根交接

**Windows x64，LiteLang v0.6.0@5593cf4 实测。** 分开三种证据。第一组比较同一 Rust 程序内的两种计数。第二组使用正式开发包的两个生成入口。第三组用单线程 C 程序对包内根栈做受控的顺序试验。未实现[多线程内存讨论稿](../design/v0.7.0/thread-memory.md)中的新运行库。

## 1. 已有强引用上的克隆和释放

rustc 1.100.1，LLVM 23.1.5，x86_64-pc-windows-msvc。在临时目录将下方程序保存为 rc.rs 并运行。

```powershell
rustc --edition 2024 -C opt-level=3 --emit=asm,link rc.rs
.\rc.exe
```

同一线程和同一进程内，分别对一个已分配的 Rc 与 Arc 重复 5,000,000 次克隆和释放。预热各一次，随后各测 10 次，交替先后。每次计时结束均验证强引用数恢复为 1，数据仍为 42。分配、最终销毁和输出都在计时外。用每轮的纳秒数除以迭代数，再取各轮中位数。

| 类型 | 每对操作中位数 | 最小至最大 | 本机汇编中计数增减 |
| --- | ---: | ---: | --- |
| Rc | 0.910 ns | 0.878–0.947 ns | incq、decq |
| Arc | 13.647 ns | 13.086–14.242 ns | lock incq、lock decq |

这个样本没有跨核心争用，没有反复分配对象，也未测内存带宽。结果包含循环和 black_box 的开销，不代表其他 CPU 的指令耗时、LiteLang 程序加速比或真实工作负载中的占比。参见 [Rc](https://doc.rust-lang.org/std/rc/index.html) 与 [Arc](https://doc.rust-lang.org/std/sync/struct.Arc.html)。

```rust
use std::{hint::black_box, rc::Rc, sync::Arc, time::Instant};

#[unsafe(no_mangle)]
#[inline(never)]
pub fn local_rc(x: &Rc<u64>, n: u64) {
    for _ in 0..n {
        drop(black_box(Rc::clone(black_box(x))));
    }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn atomic_rc(x: &Arc<u64>, n: u64) {
    for _ in 0..n {
        drop(black_box(Arc::clone(black_box(x))));
    }
}

fn main() {
    let a = Rc::new(42u64);
    let b = Arc::new(42u64);
    let n = 5_000_000;
    for round in 0..=10 {
        for pos in 0..2 {
            let local = (round + pos) % 2 == 0;
            let start = Instant::now();
            if local { local_rc(&a, n); } else { atomic_rc(&b, n); }
            let ns = start.elapsed().as_nanos();
            assert_eq!((Rc::strong_count(&a), Arc::strong_count(&b)), (1, 1));
            assert_eq!((*a, *b), (42, 42));
            println!("{round} {} {ns}", if local { "local" } else { "atomic" });
        }
    }
}
```

## 2. v0.6.0 上的计数、GC 与无 GC 对照

输入使用 UTF-8、无 BOM、LF、末尾换行，每份单独保存为 main.lite。前五份复用[原始资源实验](resources-v0.5.0.md)中的现成源码及其列表别名变体。下表的 push/pop 列各给出 LiteLang native 和 Rust 种子两个入口的结果。每个数是 program.ll 中压入的直接调用点数，在本例对应的弹出数也相等。存活数来自测试程序两次主动探测，非静态根数。

| 输入 | 源码字节 | 操作 | push/pop，native 与种子 | 两次 GC 存活对象 | 列表 retain / release | 分配调用 |
| --- | ---: | --- | --- | --- | --- | ---: |
| owned | 192 | 构建器移交给列表，随后只读传参 | 0 / 0 | 无探测 | 0 / 1 | 2 |
| alias | 209 | 同上，另加 `let ys = xs;`，返回 `Sum(ys)` | 0 / 0 | 无探测 | 1 / 2 | 2 |
| cycle | 284 | 两个 Node 成环，各自含动态字符串和列表 | 10 / 6 | 2 → 0 | 0 / 2 | 8 |
| nested | 219 | Pair 构造时嵌套分配两个 Leaf | 6 / 7 | 3 → 0 | 0 / 0 | 3 |
| empty | 151 | 只有空的可空句柄 | 0 / 0 | 无探测 | 0 / 0 | 0 |
| reader | 134 | 只读句柄观察同一对象的新值 | 4 / 4 | 1 → 0 | 0 / 0 | 1 |

reader 的完整输入如下。结果 42 说明只读句柄观察的是原对象。这里没有跨线程访问。

```csharp
mutable type Item { mut int Value; }
int Main() {
    var a = shared Item(20);
    let b = a;
    a.Value = 42;
    return b.Value;
}
```

两端分别在独立空目录构建。第一条用于 owned、alias、empty，第二条用于 cycle、nested、reader，再交换两个入口完成同样的测试。将 `LITE_TEST_LIST=1` 只传给成功构建的程序。测试运行库会在每次共享分配前收集。两端 12 次探针运行均返回 42，stdout 为空，退出时 `lite:alloc` 的 live 为 0。三个使用 GC 的程序再加 `--no-gc` 后，两端共 6 次拒绝，均为 E0501，主区间分别为 [116,150)、[135,150)、[62,77)。

```powershell
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --reproducible --json --json-version 2
lite.exe build main.lite --test-runtime --profile release --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

另外对 owned、alias、empty 关闭 `--test-runtime`，每个入口各自比较默认构建和加 `--no-gc` 两种配置。共 12 次运行，均返回 42 且标准流为空。每一对生成的 ll、obj、map、exe 原始 SHA-256 分别相同，映射中均未找到 `lite_gc_*` 符号。两个列表程序的 exe 均为 152,064 字节，空句柄程序为 117,248 字节。不能把不同输入的包体差值当成 GC 成本。以上只证明当前样本能省掉追踪依赖，尚未验证未来的线程运行库裁剪。

## 3. 把两个执行上下文的根操作显式交错

使用 MSVC 14.52.37025 x64。将 v0.6.0 仓库的 runtime 加入 INCLUDE，将正式开发包的 toolchain/lib 加入 LIB，使用系统 CRT 与 Windows SDK。以下程序存为 roots.c，不修改发行包或仓库中的运行库。

```powershell
cl /nologo /O2 /MT /std:c11 /utf-8 /DLITE_TEST roots.c lite_gc_test.lib lite_rt_test.lib
.\roots.exe lifo
.\roots.exe interleaved
.\roots.exe handoff
.\roots.exe gap
```

```c
#include <stdio.h>
#include <string.h>
#include "lite.h"

static const LiteLayout item = {8, 0, NULL, 0, NULL, NULL};

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    LiteRoot ra, rb;
    void *a = NULL, *b = NULL;
    if (!strcmp(argv[1], "lifo") || !strcmp(argv[1], "interleaved")) {
        lite_gc_push(&ra, &a);
        lite_gc_push(&rb, &b);
        if (!strcmp(argv[1], "interleaved")) lite_gc_pop(&ra);
        lite_gc_pop(&rb);
        lite_gc_pop(&ra);
        return 0;
    }
    lite_gc_push(&rb, &b);
    lite_gc_push(&ra, &a);
    a = lite_gc_alloc(&item);
    if (!strcmp(argv[1], "handoff")) b = a;
    lite_gc_pop(&ra);
    a = NULL;
    lite_gc_probe();
    lite_gc_pop(&rb);
    lite_gc_probe();
    return 0;
}
```

| 参数 | 执行顺序 | 观察 |
| --- | --- | --- |
| lifo | 压 A、压 B、弹 B、弹 A | 退出 0 |
| interleaved | 压 A、压 B、弹 A | `lite: unbalanced GC roots`，退出 1 |
| handoff | 已登记的 B 槽取得对象，撤 A，收集，撤 B，再收集 | 存活数 1 → 0 |
| gap | B 槽始终为空，撤 A，收集，撤 B，再收集 | 存活数 0 → 0 |

前两例在同一 OS 线程依次调用，模拟两个逻辑执行流。没有数据竞争，仍能观察到全局后进先出约束。给每个 push 和 pop 单独加锁仍允许该顺序。后两例中 B 都已注册，区别在于 B 是否实际保存对象。gap 只观察存活数，未读取已释放的对象。未来若开放跨执行上下文的 GC 交接，必须证明每次可能收集时至少有一条可扫描的强引用路径。这些测试没有证明跨线程发布的可见性，也没有证明并发收集正确。

[现有 MIR 根管理](../design/v0.6.0/resources.md) · [并发调度](../design/v0.7.0/concurrency.md) · [文档索引](../README.md)
