# LiteLang v0.1.0

**已批准并实现**　[决策 0002](../../decisions/0002-native-v0.1.md) 记录本轮采纳的范围和工具选择。两个示例均已通过 Windows x64 [原生验收](../../experiments/v0.1.0-windows-x64.md)。[项目首页](../../../README.md)提供从源码构建的命令。

**首版目标**　同一个编译器能生成两种 Windows x64 原生程序。只用普通值、字符串和构建器的程序可以完全省去追踪式 GC。只有从入口可达的代码用到 `Shared<T>` 时才引入它。AI 应能仅凭调用点、接口摘要和诊断，判断能否修改数据以及哪里引入了 GC。

**范围取舍**　首版纳入可选 GC 的最小实现，用真实产物验证两种构建路径。共享句柄只放在局部和共享对象字段里，先验证引用环的回收，跨函数传递留给后续版本。

## 先看一段完整程序

`player.lite` 保存玩家受伤前的快照，修改当前状态，最后输出两个版本的生命值。

```csharp
type Snapshot {
    string Name;
    int HP;
}

mutable type Player {
    string Name;
    mut int HP;

    Snapshot Save() {
        return Snapshot(this.Name, this.HP);
    }

    mut void Damage(int amount) {
        this.HP -= amount;
    }
}

void Hit(mut Player target) {
    target.Damage(10);
}

int Main() {
    var player = Player("阿青", 100);
    let before = player.Save();
    Hit(mut player);
    print($"{before.Name} {before.HP} -> {player.HP}");
    return 0;
}
```

用 `lite build player.lite --no-gc` 构建。直接运行 `player.exe`，输出 `阿青 100 -> 90`，进程退出码为 `0`。三个小改动可以检验这套规则。

| 把示例改成这样 | 编译器应当怎样处理 |
| --- | --- |
| 把 `var player` 换成 `let player` | 拒绝 `Hit(mut player)`，指出声明只授予只读访问 |
| 去掉 `Damage` 声明上的 `mut` | 拒绝在方法体内写入 `this.HP`，指出当前接收者只读 |
| 在 `Snapshot` 中加入 `Player Owner` | 在类型定义处拒绝，给出从 `Snapshot.Owner` 到可变类型 `Player` 的路径 |

## 再看需要 GC 的程序

`cycle.lite` 中两个节点互相持有。`MakeCycle` 返回后，没有外部引用再指向它们。

```csharp
mutable type Node {
    int Id;
    mut Shared<Node>? Next;
}

void MakeCycle() {
    var a = shared Node(1, null);
    var b = shared Node(2, null);
    a.Next = b;
    b.Next = a;
}

int Main() {
    MakeCycle();
    return 0;
}
```

默认构建引入 GC。测试在 `MakeCycle` 返回前后分别触发完整回收，存活节点数从 2 变为 0。改用 `--no-gc` 在调用 LLVM 前失败，诊断显示 `Main → MakeCycle → shared Node` 和源码位置。

## 五项设计选择

| 主题 | 已采纳的选择 | 主要代价 |
| --- | --- | --- |
| 类型 | 统一 `type`，默认深度不可变。可变类型、可变字段和修改自身的方法分别显式标记 | 写入点多几个关键字，换取能在声明处检查的保证 |
| 权限 | `let` 只读且不可换绑。`var` 可换绑，写成员还需要类型和字段许可。普通参数只读，修改参数在声明和调用两端写 `mut` | 批量构建需要可写局部变量 |
| 字符串 | 合法 UTF-8、不可变、按内容比较，搭配独占的 `StringBuilder` | 动态字符串需要管理存储寿命，无 GC 仍可能分配内存 |
| 内存 | 首先打通无 GC 构建，再实现仅支持单线程对象图的可选 GC | 需要编译器精确跟踪共享引用，首版限制共享对象的使用位置 |
| 工具链 | 用 Rust 编写编译器，生成 LLVM IR，再链接小型 C 运行库。首个目标为 Windows x64 | 原生构建需要 LLVM 工具和 MSVC，检查和接口查询可独立运行 |

## 首版交付边界

- **纳入**　单文件 `.lite`、静态类型与局部推导、函数和控制流、用户类型与方法、值复制与 `with`、只读和可变借用、受限的独占转移、字符串、可选 GC、原生构建、机器可读诊断和接口摘要。
- **后续再做**　模块和包管理、用户泛型、通用集合及冻结、闭包、异步与多线程、异常、公开 FFI、通用生命周期标注、弱引用、分代或并发 GC、其他平台和自举。`Shared<T>` 是首版专用内置类型。
- **性能评价**　用相同工具链记录构建时间、产物和部署体积、运行时间与分配数据。先建立可复测的基线，不预设与其他语言的性能排名。

## 验收起点

第一个里程碑只做 `Add(40, 2)`。让正确的程序编译为原生可执行文件并返回 `42`，让传错参数的程序在调用后端前产生带位置的诊断。之后按值语义、字符串、可选 GC 的顺序扩展。

[语言规则与反例](language.md) · [编译器、验收与里程碑](compiler.md) · [返回设计索引](../../README.md)
