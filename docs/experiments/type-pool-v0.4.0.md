# 类型身份与驻留的 v0.4.0 前置实验

**实测范围**　Windows x64，`v0.4.0@dd9983c`。使用本机 `target/release/lite.exe` 及 `selfhost/.lite` 下的原生解析器和名称解析器。只在临时目录编译小程序。以下数据用于评审[类型身份草案](../design/v0.5.0/type-identity.md)，尚未把类型池接入编译器。

## 同一个名字对应几个声明

用 `resolver.exe --project selfhost/lite.toml --all-targets` 取得整个项目的绑定。逐份把 `selfhost/src` 中 25 个文件的原始字节送入 `parser.exe`。按事件 v2 的子项数还原树，统计 `Type` 和 `OptionalType` 节点，包含嵌套类型。标准库文件本身不计入本组语法统计。

| 口径 | 结果 |
| --- | ---: |
| 语法节点 | 1,496 |
| 无类型实参 / 一项 / 两项 / 可选包装 | 1,365 / 80 / 12 / 39 |
| 按原始区间取文本后不同的拼写 | 153 |
| 以已解析声明和有序子类型构成的不同键 | 136 |
| 包含中间前缀的不同非空实参序列 | 40 |

复算时对每个 `Type` 取 `(文件, 起点 + 名称路径的 UTF-8 字节长度)`，匹配同文件同终点的 `Use(role=type)`。本批路径全部能定位。使用内置项的固定名称或 `(声明文件, 声明起点, 声明种类)`，再按顺序拼入递归生成的子键。普通 `OptionalType` 按内置 `Option` 加一项实参归一。这批输入没有 `Shared` 类型节点。此坐标匹配只用于固定语料实验，正式实现应直接使用各段名称的真实区间。

分别将 `Diagnostic` 映射到 `syntax.scanner` 与 `syntax.ast` 的两个声明。`scanner.Diagnostic` 与扫描器内的 `Diagnostic` 指向同一声明。`P` 在八个泛型函数中各有不同声明。直接按文本合并会同时漏合并和误合并。136 只是这组显式语法节点的投影，尚未计入表达式推导、实例替换或其他隐式类型。不能由此推算整机内存降幅。

## 两份类型与一次调用

- 临时模块 `left` 和 `right` 都声明 `pub type Id { pub int Value; pub constructor; }`。以 `import left as item;` 导入，`Read(item.Id id)` 读取 `id.Value`。传 `item.Id(42)` 返回 42，换成 `right.Id(42)` 得到 `E0104`，需要 `left.Id`，实际为 `right.Id`。
- `int? Echo(Option<int> x) { return x; }` 配合 `Echo(Some(42)) ?? 0` 返回 42。`int Echo(int x)` 接受 `b'*'`，也返回 42。将独立推导出的 `let xs = [b'*'];` 传给需要 `List<int>` 的函数，报 `E0104`，实际为 `List<byte>`。
- `DictionaryBuilder<List<TypeId>, int>()` 报 `E1501`。即使 `TypeId` 是键，列表仍不具备键能力。

## 用现有字典做一次最小试验

把 `selfhost/src/semantics/names/names.lite` 原样复制到临时目录。将下段保存为该目录的 `pool.lite`，以文件模式执行 `lite build pool.lite --no-gc --test-runtime`，运行生成的程序。另将循环上限从 4096 改为 0，重新构建运行。

本例由测试代码直接提供模拟的声明行号 0–4，依次表示字典、列表、另一种二参类型及两个不同的类型形参。实际实现须由名称表提供已验证的真实声明或内置项。测试只从本池里的合法输入构造键，跨池检查仅覆盖读取。正式实现仍要验证传入的符号、实参和序列归属、边界、元数及约束。

```csharp
import std.identity;
import names;

key type TypeId { int Owner; int Index; }
key type TypeArgsId { int Owner; int Index; }
key type ArgKey { TypeArgsId Prefix; TypeId Last; }
key type Applied { names.SymbolId Definition; TypeArgsId Args; }
key enum TypeKey { IntTy, TextTy, Param(names.SymbolId), Named(Applied) }

unique mutable type TypePool {
    int Owner;
    mut DictionaryBuilder<TypeKey, TypeId> ByKey;
    mut ListBuilder<TypeKey> Types;
    mut DictionaryBuilder<ArgKey, TypeArgsId> ByArgs;
    mut ListBuilder<ArgKey> Args;

    TypeArgsId Empty() { return TypeArgsId(this.Owner, 0); }

    mut TypeId Intern(TypeKey descriptor) {
        let candidate = TypeId(this.Owner, this.Types.Count);
        match (this.ByKey.Insert(descriptor, candidate)) {
            InsertResult<TypeId>.Existing(old) => { return old; }
            InsertResult<TypeId>.Inserted => {
                this.Types.Add(descriptor);
                return candidate;
            }
        }
    }

    mut TypeArgsId Append(TypeArgsId prefix, TypeId item) {
        let pair = ArgKey(prefix, item);
        let next = TypeArgsId(this.Owner, this.Args.Count + 1);
        match (this.ByArgs.Insert(pair, next)) {
            InsertResult<TypeArgsId>.Existing(old) => { return old; }
            InsertResult<TypeArgsId>.Inserted => {
                this.Args.Add(pair);
                return next;
            }
        }
    }

    TypeKey? Resolve(TypeId id) {
        if (id.Owner != this.Owner) { return None; }
        return this.Types.TryGet(id.Index);
    }
}

TypePool Start() {
    return TypePool(identity.Next(), DictionaryBuilder<TypeKey, TypeId>(), ListBuilder<TypeKey>(),
        DictionaryBuilder<ArgKey, TypeArgsId>(), ListBuilder<ArgKey>());
}

int Main() {
    let symbols = names.Start();
    let dict = symbols.Symbol(0);
    let list = symbols.Symbol(1);
    var types = Start();
    let i = types.Intern(TypeKey.IntTy);
    let s = types.Intern(TypeKey.TextTy);
    let root = types.Empty();
    let onlyI = types.Append(root, i);
    let onlyS = types.Append(root, s);
    let listOfI = types.Intern(TypeKey.Named(Applied(list, onlyI)));
    let args = types.Append(onlyS, listOfI);
    let d = types.Intern(TypeKey.Named(Applied(dict, args)));
    let swap = types.Append(root, listOfI);
    let reversed = types.Append(swap, s);
    if (types.Intern(TypeKey.Named(Applied(dict, reversed))) == d) { return 1; }
    if (types.Intern(TypeKey.Named(Applied(symbols.Symbol(2), args))) == d) { return 2; }
    let p = types.Intern(TypeKey.Param(symbols.Symbol(3)));
    if (types.Intern(TypeKey.Param(symbols.Symbol(4))) == p) { return 3; }
    var another = Start();
    let other = another.Intern(TypeKey.IntTy);
    if (other == i || types.Resolve(other) != Option<TypeKey>.None || another.Resolve(i) != Option<TypeKey>.None) { return 4; }
    var n = 0;
    while (n < 4096) {
        let one = types.Append(root, i);
        let li = types.Intern(TypeKey.Named(Applied(list, one)));
        let prefix = types.Append(root, s);
        let pair = types.Append(prefix, li);
        if (types.Intern(TypeKey.Named(Applied(dict, pair))) != d) { return 5; }
        n += 1;
    }
    if (types.Types.Count != 8 || types.Args.Count != 5) { return 6; }
    return 42;
}
```

| 额外重复构造 `Dictionary<string, List<int>>` 的轮数 | 主池类型 / 非空参数前缀 | 进程分配次数 | 退出存活块 | 退出码 |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 8 / 5 | 25 | 0 | 42 |
| 4,096 | 8 / 5 | 25 | 0 | 42 |

两轮都验证了参数交换、不同定义、不同形参声明以及两个池中同下标的身份隔离。差值表明在这次预热后的重复命中负载下，没有观察到新增的运行库分配。该探针没有测量总工作集、哈希次数、首次插入或过多唯一类型的代价，也未证明这种实现最快。

第一版反例中直接写 `types.Resolve(other) != None` 得到 `E1101`。改成 `Option<TypeKey>.None` 后通过。这个现象也说明，类型身份和表达式能否取得足够的推导上下文是两个问题。

[设计讨论](../design/v0.5.0/type-identity.md) · [文档索引](../README.md)
