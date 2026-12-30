# 调用语法前置试验 · 名称、权限与执行次序

**Windows x64，v0.6.0@5593cf4，已实测。** 使用正式开发包中的 `native.exe` 和 `lite.exe`，在独立临时目录中编译现有语法。新[扩展与管道语法](../design/v0.7.0/call-syntax.md)均未实现。这里验证普通函数、固有方法与手写循环各自的行为，不能作为新语法已通过测试的依据。

## 1. 相同源码只有一个调用名，三种来源

四个文件同目录，UTF-8、无 BOM、LF、含末尾换行。`main.lite` 使用以下内容。

```csharp
import model;
import alpha as a;
import beta as b;
int Main() {
    let t = model.Item(40);
    return t.Score();
}
```

`model.lite` 的有方法版本如下。无方法版本仅去掉 `pub int Score()` 所在整行。

```csharp
pub type Item {
    pub int Value;
    pub constructor;
    pub int Score() { return this.Value - 33; }
}
```

`alpha.lite` 如下，`beta.lite` 将 `+ 2` 换成 `+ 3`。

```csharp
import model;
pub int Score(model.Item x) { return x.Value + 2; }
```

在各用例目录执行，第二端用 `lite.exe` 替换程序名。每次只运行成功返回的本次 `output`。下方表格中的错误号来自编译阶段，数值来自程序退出码。

```powershell
native.exe build main.lite --profile dev --debug none --linker lld --no-cache --no-gc --json --json-version 2
```

| Item 自带 Score | Main 的返回表达式 | 两端结果 |
| --- | --- | --- |
| 无 | `a.Score(t)` | 42 |
| 无 | `t.Score()` | E0108 |
| 有 | `t.Score()` | 7 |
| 有 | `a.Score(t)` | 42 |
| 有 | `b.Score(t)` | 43 |
| 有 | `t.Score(2)` | E0109 |

这说明普通导入与真实成员在 v0.6.0 可以并存。将来若自动从可见函数中拾取扩展，应用升级新增成员就可能把原来想表达的 42 改成 7。这个升级风险是基于实验的推演。此表没有模拟新解析器。

## 2. 显式参数与隐式接收者

`main.lite` 如下，构建选项与第 1 节相同。

```csharp
void Add(mut ListBuilder<int> list, int n) { list.Add(n); }
int Main() {
    var b = ListBuilder<int>();
    b.Add(41);
    Add(mut b, b.Count);
    return b[0] + b[1];
}
```

两端均在偏移 135 报 E0204。仅把调用行改为 `b.Add(b.Count);` 时两端均返回 42。改成先 `let n = b.Count;` 再 `Add(mut b, n);` 也都返回 42。前一种固有方法接收者有受限的预留与激活，显式 `mut b` 立即取得可写借用。不能把两种调用任意互换。

## 3. 已有方法链、嵌套调用与分步处理

新建独立目录，`seq.lite` 如下。这是本地实验模块，`std.seq` 尚未发布。

```csharp
pub List<T> FilterToList<T>(List<T> items, borrow fn(T) -> bool keep) {
    var b = ListBuilder<T>();
    foreach (let item in items) {
        if (keep(item)) { b.Add(item); }
    }
    return List<T>.From(move b);
}

pub List<U> MapToList<T, U>(List<T> items, borrow fn(T) -> U project) {
    var b = ListBuilder<U>();
    b.Reserve(items.Count);
    foreach (let item in items) { b.Add(project(item)); }
    return List<U>.From(move b);
}
```

下面是用现有类型给两个普通函数增加方法外观的 `main.lite`。`Source`、`Keep` 和 `Project` 都有可观察的副作用。

```csharp
import seq;

List<int> Source() {
    print("source");
    return [1, 20, 22];
}

bool Keep(int x) {
    print($"keep {x}");
    return x >= 20;
}

int Project(int x) {
    print($"map {x}");
    return x + 1;
}

type Batch<T> {
    List<T> Items;

    Batch<T> FilterToList(borrow fn(T) -> bool keep) {
        return Batch<T>(seq.FilterToList(this.Items, keep));
    }

    List<U> MapToList<U>(borrow fn(T) -> U project) {
        return seq.MapToList<T, U>(this.Items, project);
    }
}

int Main() {
    let result = Batch<int>(Source()).FilterToList(Keep).MapToList(Project);
    return result[0] + result[1] - 2;
}
```

方法版只替换 `Main` 中定义 `result` 的一行。分步、嵌套和手写循环版还去掉 `Batch<T>` 的整段声明及紧随的空行。保留原有返回表达式。按以下配置使用两个编译器，运行程序时设 `LITE_TEST_LIST=1`。

```powershell
native.exe build main.lite --profile release --debug none --linker lld --no-cache --no-gc --test-runtime --json --json-version 2
```

| 写法 | 定义 result 的代码或变化 | 结果 |
| --- | --- | --- |
| 分步 | `let kept = seq.FilterToList(Source(), Keep);` 后接 `let result = seq.MapToList<int, int>(kept, Project);` | 42 |
| 嵌套 | `let result = seq.MapToList<int, int>(seq.FilterToList(Source(), Keep), Project);` | 42 |
| 显式泛型方法 | `let result = Batch<int>(Source()).FilterToList(Keep).MapToList<int>(Project);` | 42 |
| 具名函数推导 | 上面的完整原例 | 42 |
| 显式结果类型与 Lambda | `let result = Batch<int>(Source()).FilterToList(x => Keep(x)).MapToList<int>(x => Project(x));` | 42 |
| 去掉方法类型实参 | 上一行只把 `MapToList<int>` 改成 `MapToList` | 两端拒绝，明细见下文 |
| 手写一次遍历 | 下方片段 | 42 |

```csharp
    var b = ListBuilder<int>();
    foreach (let x in Source()) {
        if (Keep(x)) { b.Add(Project(x)); }
    }
    let result = List<int>.From(move b);
```

前五份合法写法的完整 stdout 顺序都是 `source → keep 1 → keep 20 → keep 22 → map 20 → map 22`，每项一行。手写一次遍历变为 `source → keep 1 → keep 20 → map 20 → keep 22 → map 22`。两端各自测得前五份的分配及扩容调用为 21、列表释放调用为 3，手写循环分别为 19 和 2。所有成功用例退出时 `live=0`。这些计数包含打印开销，不能外推到任意程序。只核对最终返回值会漏掉回调次序差异。

**诊断分歧。** 未给出输出类型的 Lambda 版本，在 `main.lite` 的 [522,596) 两端均报 E1002。独立 native 还在 [580,595) 给出 E1701。建议对已知是推导失败所致的派生错误复核根因与证据，保留独立的真实签名错误。不能通过改绑其他候选来消除诊断。

三组实验共 16 份输入、32 次构建请求。两端各有 12 份成功并运行、4 份按预期拒绝。所有权、名称或推导规则若有变更须重新对照，也要为新语法另写独立期望。

[调用语法讨论稿](../design/v0.7.0/call-syntax.md) · [标准库与迭代](../design/v0.7.0/data-processing.md) · [文档索引](../README.md)
