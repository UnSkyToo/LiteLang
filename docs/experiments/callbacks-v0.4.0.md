# 函数值与回调的 v0.4.0 前置实验

**实测范围**　Windows x64，`v0.4.0@dd9983c`。在临时目录测试，仓库中的自举源码未更改。v0.4.0 暂无函数值与 Lambda 语法。以下用现有接口、泛型和显式状态模拟调用路径。新语法及其存储策略仍是[候选设计](../design/v0.5.0/functions.md)。

## 一个状态，两个行为

外层设置 `limit = 10`，建立判断 `n > limit` 的函数，将 `limit` 改为 20，再调用该函数判断 15。

| 路径 | 结果及原因 |
| --- | --- |
| C#，Roslyn 5.12，.NET 11.0.1 | `Func<int, bool> check = n => n > limit;` 返回 `False`。访问同一外部变量。改用 `static` 后捕获报 `CS8820`，去掉目标类型且不标注参数时报 `CS8917` |
| Rust，rustc 1.100.1，Edition 2021 | 普通闭包继续借用 `limit`，在调用前给它赋值报 `E0506`。写 `move` 后整数按值复制，两次调用都返回 `true`，外层仍为 20 |
| Go | 按[规范](https://go.dev/ref/spec#Function_literals)推演，共用外部变量，得到 `false`。本机没有 Go 编译器 |

另测 C# 返回递增计数器，给第二个变量赋同一委托后，两次调用依次返回 1、2。Rust 返回拥有计数器状态的 `impl FnMut() -> i32`，连续调用同样得到 1、2。Rust 将 `String` 移出闭包后再次使用报 `E0382`，返回借用局部变量的闭包报 `E0373`。无捕获表达式可赋给 `fn(i32) -> i32`，捕获局部整数的表达式在同处报 `E0308`。

- C# 的[捕获语义](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions#122262-captured-outer-variables)和[静态 Lambda](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/lambda-expressions)。
- Rust 的[闭包捕获与调用能力](https://doc.rust-lang.org/reference/types/closure.html)及[函数指针规则](https://doc.rust-lang.org/reference/types/function-pointer.html)。
- Go 编译器的[逃逸分析](https://go.dev/src/cmd/compile/internal/escape/escape.go)与[直接调用优化](https://go.dev/src/cmd/compile/internal/walk/closure.go)。

## 用现有 LiteLang 模拟可变环境

下面的 `Sum` 显式持有状态，`Each` 只在调用期间借用它。以 `lite build main.lite --no-gc --test-runtime` 构建。原生程序返回 42，测试运行库报告 `calls=0 live=0`。将 `var s` 改成 `let s` 后，在可写实参处报 `E0201`。

```csharp
interface Visit { mut void Call(int x); }
mutable type Sum : Visit {
    int Limit;
    mut int Total;
    pub mut void Call(int x) {
        if(x >= this.Limit) { this.Total += x; }
    }
}
void Each<borrow V>(mut V visit) where V : Visit {
    visit.Call(1);
    visit.Call(20);
    visit.Call(22);
}
int Main(){
    var s=Sum(20,0);
    Each(mut s);
    return s.Total;
}
```

这个实验没有列表分配，也没有实际的 Lambda。`Sum` 的字段由结构体拥有，不能据此证明编译器已能安全捕获两个独立的外层局部变量。另测直接将顶层函数名用于 `let next = Plus;` 报 `E0103`，再调用 `next(41)` 报 `E0108`。`let next = x => x + 1;` 在箭头处报 `E0005`。

## 在名称解析器副本中替换排序比较器

`selfhost/src/semantics/resolve/order.lite` 直接调用 `Before(Order, Order)`。在临时副本加入以下比较器，保留原有 `Before`。

```csharp
interface CompareOrder {
    bool Less(Order x, Order y);
}

type ByLocation : CompareOrder {
    bool Reverse;
    pub bool Less(Order x, Order y) {
        if (this.Reverse) { return Before(y, x); }
        return Before(x, y);
    }
}
```

将 `Sort` 改成 `Sort<borrow C>`，追加只读形参 `C compare` 和 `where C : CompareOrder`。递归时原样转借。两个比较位置均改用 `compare.Less`。`Ordered` 在开始排序前创建 `ByLocation(false)`，反例只把这个布尔值改成 `true`。

每版运行 `lite build --project lite.toml --target resolver --no-gc --test-runtime --json`。把未修改的同一份三目标自举工程交给三份 exe，另测正常入口、未定义名字、重复声明、缺失导入四个文件。以退出码和完整 stdout 比较，stderr 另查分配计数。

| 实现实验 | 可达实例数 | 测试版 exe 字节 | 全项目事件数 | 全项目运行库分配次数 | 与原始退出码及 stdout 一致的输入 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 直接比较 | 281 | 387,072 | 15,829 | 289,545 | 5 / 5 |
| 显式比较器，正序 | 282 | 387,072 | 15,829 | 289,545 | 5 / 5 |
| 显式比较器，反序 | 282 | 387,072 | 15,829 | 289,564 | 1 / 5 |

每版的五个退出码均为 0、0、1、1、1，所有运行均报告 `live=0`。三版完整工程都报告 0 个名称错误，输出均为 3,785,567 字节。反序版的完整输出从第 67 条事件开始不同。正序版 LLVM IR 里存在对 `ByLocation.Less` 的直接调用。

结果只说明现有静态接口可以表达这次重构。相同文件大小和分配计数不能证明指令数、运行时间或未来闭包的成本相同。正式验收需要在相同输入上分别比较普通函数、无捕获 Lambda、借用捕获与手写对象，并核对每一条事件。

[函数类型讨论](../design/v0.5.0/functions.md) · [文档索引](../README.md)
