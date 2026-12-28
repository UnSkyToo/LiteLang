# 名称解析与泛型的 v0.3.0 前置实验

**已复核旧版行为。** Windows x64，使用 `dist/lite-0.3.0-windows-x64.zip` 内的 `lite.exe`，源码取自 `b9da20f` 及下列手写输入。每例在仓库 `target` 下的临时目录运行 `lite check main.lite --no-gc --json`，原始输入为 UTF-8、无 BOM、LF，位置从 0 开始。只执行检查，没有把 [v0.4.0 计划](../design/v0.4.0/README.md)的行为计作实测。

## 第三次重名应该关联哪里

```csharp
int Score(){return 1;}
int Score(){return 2;}
int Score(){return 3;}
int Main(){return Score();}
```

退出 1。两次 `E0101` 的主位置是 [27,32) 和 [50,55)，关联位置依次为 [4,9) 和 [27,32)。旧版在 `src/project/resolve.rs` 中插入同名声明时替换了原记录。v0.4.0 的目标是两次都能找到首个声明 [4,9)，不允许最后一项悄悄成为有效目标。

## 类型名相同仍不能比较

```csharp
type SymbolId { int Domain; int Index; }
int Main() { if (SymbolId(1, 0) == SymbolId(1, 0)) { return 42; } return 0; }
```

退出 1，`E0104` 位于 [58,90)。按[相等性方案](../design/v0.4.0/language.md)，新版应允许比较并返回 42。把右边的来源改为 2 后应返回 0。作为字典键还需要显式的 `key` 声明。

## 诊断接收者的两个独立限制

把 `selfhost/ast.lite`、`selfhost/scanner.lite` 原样复制到入口旁，检查如下程序。

```csharp
import ast;
void ReportAll(mut ast.Builder sink, ListView<ast.Diagnostic> items) {
    foreach (let item in items) { sink.Report(item); }
}
int Main() {
    var session = ast.NewSession();
    var builder = ast.Start(mut session);
    let items = List<ast.Diagnostic>();
    ReportAll(mut builder, items[..]);
    return builder.ErrorCount();
}
```

具体类型检查通过，退出 0。仅把 `ReportAll(mut ast.Builder` 换为 `ReportAll<S>(mut S`，退出 1。`E0108` 在 [115,121) 指向 `Report`，类型参数没有承诺该方法。`E1001` 在 [282,289) 指向 `builder`，独占对象不满足普通值泛型的存储要求。新版须分别通过 `where` 和 `borrow` 解除这两项限制。这里特意用了空列表，未验证运行时写入和分配。

## 两组名称位置

- [单文件手写样例](../design/v0.4.0/resolver.md)无末尾换行，使用 `x` 时退出 0。只把返回处的名字换成 `y`，退出 1，`E0103` 在 [32,33)。
- [三文件同名函数](../design/v0.4.0/queries.md)检查通过。保留字节长度把 `math.lite` 的 `pub ` 换成四个空格，只在入口的 [57,60) 和 [86,89) 得到 `E0604`。还原后只改 `other.lite`，仅在 [99,102) 报错。关联位置分别是对应模块的 [8,11)。这里通过已有诊断核对手工坐标，正式查询命令待开发。

[版本验收计划](../design/v0.4.0/acceptance.md) · [双入口改名基线](../design/v0.4.0/context.md) · [文档索引](../README.md)
