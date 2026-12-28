# v0.4.0 前置实验 · AI 查询一个类型错误需要多少上下文

**实验范围**　Windows x64，`LiteLang v0.4.0@dd9983c`。在临时副本中使用已发布的 `lite.exe` 和 Rust 种子的现有命令，不改原工程。JSON 大小按程序输出的 UTF-8 原始字节统计，计入末尾 LF。下文的离线裁剪只评估数据构成。尚未实现[新版查询](../design/v0.5.0/type-queries.md)。

## 一处错误让查询超过预算

将 `selfhost/src/cmd/resolver/main.lite` 中唯一的 `inputs.Add(arg);` 改为 `inputs.Add(true);`。所有命令从临时副本的父目录执行，清单相对路径为 `selfhost/lite.toml`。

```powershell
lite check --project selfhost/lite.toml --all-targets --no-gc --json
lite context --project selfhost/lite.toml --all-targets --no-gc --file src/cmd/resolver/main.lite --offset 580 --intent inspect --json
lite context --project selfhost/lite.toml --all-targets --no-gc --file src/cmd/resolver/main.lite --offset 580 --intent inspect --max-bytes 16384 --json
```

`check` 原始版退出 0，错误版退出 1，错误版共 839 字节。`E0104` 指向 [584,588)，需要 `string`，实际为 `bool`，无自动补丁。`fix` 预览也没有编辑组。下表为不限预算的 `context`。

| 字节起点 | 原始版，退出 0 | 错误版，退出 1 |
| --- | --- | --- |
| 573，`inputs` | `resolved`，`ListBuilder<string>`，944 字节 | 仍可定位声明，局部类型为空，168,076 字节 |
| 580，`Add` | `resolved`，`ListBuilder<string>.Add`，714 字节 | `deferred`，167,820 字节 |
| 584，实参 | `arg` 是 `string`，924 字节 | `true` 是字面量，标识符查询得到 `missing`，167,655 字节 |

在 `Add` 上设置 16,384 字节或 4,096 字节预算，错误版均退出 2，得到 206 字节的 `E9001`，报告至少需要 167,820 字节。`src/query.rs` 把全部诊断和未完成的绑定加入 `coverage.blocked`。`src/query/page.rs` 给可分页的结果行限制大小，但这些覆盖信息在每一页都存在。错误版的 `page.truncated=false` 与 `coverage.complete=false` 同时成立。

在该次响应中，`coverage` 本身占 165,136 字节。996 条记录包括 1 个 `E0104` 和 995 个 `receiver_type`，后者分为 683 处读、288 处调用、13 处字段相关位置和 11 处写。它们是整目标检查未成功后遗留的待解析项，不能认定为 995 个独立类型错误，也不能认定它们都在语义上依赖当前实参。另在文件末尾仅加一个无关错误函数，`Add` 查询也变成 `deferred`，响应 167,818 字节。原因见[此前的按目标对照](type-facts-v0.4.0.md)。

### 离线体积试验

对错误版 167,820 字节的 JSON 解析后，用紧凑 UTF-8 和末尾 LF 重新序列化，确认原始大小一致。仅把 `coverage.blocked` 缩为本次诊断和本次 `Add` 的两条记录，增加 `blocked_total`、`blocked_by_reason` 和 `blocked_omitted`，保留 `complete=false`、全部 15 份输入指纹及其余字段，得到 **3,114 字节**。进一步只保留该文件的指纹，得到 **1,270 字节**。

这个试验没有恢复类型，也未加入实际的续页游标和解释记录。它表明仅分页命中行不足以控制错误响应。正式实现须允许查看被省略的覆盖明细，继续使用完整快照核验改动，不能通过删掉缺口或伪造完整性来达标。

## 泛型冲突没有预先指定的目标类型

下面的 `main.lite` 是 UTF-8、无 BOM、LF、含末尾换行的 130 字节文件。

```csharp
T Pick<T>(T a, T b) { return a; }

int Other() { return 4200; }

int Main() {
    let value = Pick(b'A', 66);
    return value;
}
```

运行 `lite check main.lite --no-gc --json`，在调用名偏移 94 处分别用 `resolve` 与 `context --intent inspect` 查询。`Pick` 的声明可定位，两个形参都是 `T`。现有诊断把第一个推导结果作为 `expected_type`，第二个作为 `actual_type`。

| 变体 | 诊断序号 | 编号 | 期望 / 实际 | 主位置与关联 |
| --- | ---: | --- | --- | --- |
| 原程序 | 1 | E1002 | byte / int | [105,107) 关联 [99,103) |
| 交换实参 | 1 | E1002 | int / byte | 第二个实参关联第一个 |
| 原程序仅将 `4200` 换成等长的 `true` | 2 | E1002 | byte / int | 原始位置不变。新增 E0104 占用序号 1 |

交换实参只用于观察诊断。由于 `Pick` 返回第一个参数，交换会改变程序意图。仅凭 `expected_type` 不能选择要改哪一项。仅凭顺序号也不能跨快照定位诊断。

### 两种候选都能返回 65

分别从原版查询的快照及文件指纹构造 v1 `ChangeSet`。一份在 [98,98) 插入 `<int>`，另一份把 [105,107) 改成 `b'B'`。用 `lite impact main.lite --patch changes.json --no-gc --json` 做内存复查，均保持磁盘原文不变。两份均显示 `before_checked=false`、`after_checked=true`、改后无诊断、`behavior_verified=false`。由于改前检查失败，完整的类型影响比较不可用，命令仍退出 1。只插入 `<byte>` 则仍有 `E0104`。

将两种可行改法分别放在独立副本，以 `--no-gc --test-runtime` 构建。两版均返回 65，退出存活块 0，但实例清单和局部类型分别为 `Pick<int>`、`int` 与 `Pick<byte>`、`byte`。把 `let value` 改成 `var value`，在返回前加 `value = 300;`，整数版本能检查通过，字节版本报 `E0104`。原程序无法执行，两个候选退出码相同不构成等价证明。

## C# 和 Rust 交叉核对

- Roslyn 5.12，.NET 11.0.1。将 `Box<byte>.Get()` 的无参调用写成 `box.Get(1)`，得到 `CS1501`。`GetSymbolInfo` 未给出成功符号，但保留一个候选及 `OverloadResolutionFailure`。`GetOperation` 为 `Invalid`，仍能查询到 `byte` 和转换后的 `int`。单独在另一函数制造 `CS0029` 时，合法调用仍正常绑定。
- rustc 1.100.1，Edition 2021，`--emit=metadata --error-format=json`。在 `for _ in 0..2 { take(s); }` 中传入同一个 `String`，`E0382` 包含上一轮移交、循环和声明位置，建议的 `.clone()` 标注为 `MachineApplicable`。此次观测只说明该修复可以机械应用，复制字符串的成本和语义仍需核对。另对 `u8` 传给 `i32` 形参复核 `E0308` 及 `rustc --explain E0308`。
- 本机无 Go 命令，Go 侧参考 [go/types](https://pkg.go.dev/go/types#Info)、[gopls 诊断](https://go.dev/gopls/features/diagnostics)和 [MCP 支持](https://go.dev/gopls/features/mcp)。

[查询与诊断草案](../design/v0.5.0/type-queries.md) · [文档索引](../README.md)
