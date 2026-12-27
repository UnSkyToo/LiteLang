# 块表达式与 yield

**状态**　[决策 0006](../../decisions/0006-block-expressions.md) 确定 v0.2.0 支持显式 `yield` 的块表达式。以下为[正式版规则](language.md)的设计用例，已在 v0.2.0 实现。

## 词法器中的诊断文本

假设 `token.Location` 给出词法单元的 UTF-8 字节区间。仅 `Found` 分支需要取出原文。两种成功结果都产生字符串，取词失败则由 [`?` 传播诊断](errors.md)。

```csharp
string DescribeNext(string source, mut Cursor cursor) throws Diagnostic {
    let message = match (Next(source, mut cursor)?) {
        LexStep.Found(token) => {
            let span = token.Location;
            let text = source.SliceBytes(span.Start, span.End);
            yield $"读到 {text}";
        },
        LexStep.End(_) => "文件结束"
    };
    return message;
}
```

`Next` 只执行一次。命中 `End` 时不会取切片。命中 `Found` 时，离开分支后仍能返回 `message`，而 `span` 和 `text` 只在该块内可见。切片和插值都可能分配，词法单元本身仍只需记录原文位置。

## 如何判断 yield 的目标

建议由语法位置确定块的角色。初始化、赋值、返回值、实参和 `match` 表达式的分支等需要值的位置，允许写块表达式。函数体、普通语句块、`if`、`while` 和 `match` 语句的分支保持语句含义。

```csharp
let width = {
    let start = {
        if (skipBom) { yield 3; }
        yield 0;
    };
    if (end < start) { yield 0; }
    yield end - start;
};
```

这里的 `start` 是跳过的 BOM 字节数，`end` 是结束偏移。若 `skipBom` 为真且 `end` 为 11，内层块产生 3，外层块产生 8。若 `end` 为 2，外层提前产生 0。

- `yield` 对结果求值一次，结束同一函数内最近的块表达式。普通语句块不截获它。没有目标时报告错误。它不暂停执行，也不保留可恢复的状态。
- `return` 成功退出当前函数，`throw` 和 `?` 的失败路径带着错误退出当前函数。它们经过的块无需为该路径提供 `yield` 值。
- 每条能正常离开块表达式的路径都必须显式给出值。建议首版至少有一个可达的 `yield`，各结果合并为同一种非 `void` 类型。沿用[字节提升规则](byte-char.md)，仅混合 `byte` 与 `int` 时统一为 `int`。表达式分支继续遵守[枚举穷尽检查](enums.md)。
- 先保存结果，再清理本次退出经过的局部作用域。合并后仍可到达的路径要继续检查移动状态。块表达式遵守已有的所有权与借用规则。

## 验收用例

| 场景 | 预期行为 |
| --- | --- |
| `let x = { if (flag) { yield 1; } };`，其中 `flag` 是运行时参数 | 指出条件为假时能走到块末尾，关联缺少结果的块 |
| `let x = { if (flag) { yield 1; } yield "x"; };` | 标出结果类型冲突，并关联另一处 `yield` |
| 在普通函数体直接写 `yield 1;`，或仅写 `yield;` | 分别报告没有匹配的块表达式、缺少结果值 |
| `int F(bool stop) { let n = { if (stop) { return 7; } yield 2; }; return n + 1; }` | `F(true)` 返回 7，`F(false)` 返回 3 |
| `int F() throws Diagnostic { let n = { yield ReadNumber()?; }; return n + 1; }` | 假设 `ReadNumber` 返回 `int` 且声明同一错误类型。成功时加一，失败时原样传播并跳过加法 |
| 块中用 `yield string.From(move builder);` 交出局部构建器的内容 | 在块外读到完整字符串，在测试模式下验证没有重复释放或残留分配 |

诊断应区分“枚举少了分支”和“分支内有路径缺少值”。后一种情况保留出错路径和相关块的位置，不自动补上 `0` 或空字符串。

[返回 v0.2.0 规划](README.md)
