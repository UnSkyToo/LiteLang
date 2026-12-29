# 类型布局、调用约定与泛型实例的代码生成

**[决策 0045](../../decisions/0045-layout-abi-and-instances.md)已采纳，v0.6.0 的实现与复核见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** [决策 0044](../../decisions/0044-mir-ownership-and-cleanup.md)确定语义层的资源责任。首个目标为 Windows x64。已有实现、临时 LLVM 改写和 MSVC 探针见 [v0.5.0 前置实验](../../experiments/abi-v0.5.0.md)。示例中的查询名和数据字段都是候选。

## 从一次真实调用出发

[scanner.Next](../../../selfhost/src/syntax/scanner/scan.lite) 的签名是 `LexStep Next(string source, mut Cursor cursor) throws Diagnostic`。现有代码以 i32 报告成功与失败，前两个指针分别指向调用者准备的 `LexStep` 和 `Diagnostic`，后两个指针分别只读借用字符串槽、独占借用游标。两个输出中仅一个有效。即使两个指针在 LLVM 中都写成 `ptr`，也不能互换。`cursor` 的已有写入在失败后仍有效。

当前 Rust 种子由 `src/codegen/layout.rs` 计算大小和对齐，`src/codegen/stmt.rs` 建函数签名，`src/codegen/calls.rs` 与 `callbacks.rs` 各自组织调用。新路径宜在具体 MIR 与 LLVM 之间集中计算这三类信息，防止调用方、被调方、集合和 GC 各自推断。

## 1. 分离源码契约、内部 ABI 与平台边界

- 源码签名定义类型、权限、是否转移责任和错误类型。`pub` 继续控制源码可见性，不承诺跨版本的二进制兼容。
- 内部 ABI 使用目标相关、可演进的表示。先整项目重建，约定变化时拒用旧布局和旧目标文件。由 LLVM 的目标调用约定处理寄存器、栈、保存区及重定位。
- 固定现有 C 运行库边界。逐个声明参数语义、物理类型、指针层数、大小、对齐、错误槽和回收责任。内部数据若不同，需明确的适配函数。暂缓用户 FFI 语法、公开稳定 ABI 和跨版本动态库。
- 两套实现使用相同规则和独立验证。仍由各自从源码计算结果，运行库头文件、LLVM 目标数据和原生往返测试作为额外对照。

## 2. 为具体类型统一计算布局

建议在项目快照内用 `(目标数据布局, 内部 ABI 修订, TypeId, 表示约定)` 复用 `TypeLayout`。同一源类型可以有内部表示及运行库边界表示。跨快照对照使用声明和有序具体实参，禁止拿内部 ID 或指针充当持久身份。

```text
TypeLayout = size, alignment, elementStride, representation,
             fields, variants, resourcePlan, tracePlan
FieldLayout = declaration, type, byteOffset
```

| 类型 | Windows x64 候选 |
| --- | --- |
| `bool`、`byte` | 存储各 1 字节，逻辑值和无符号数分别处理。当前 LLVM 为 i1 和 i8，跨 C 边界以声明为准 |
| `int`、`char` | 各 4 字节，相同宽度不改变转换规则 |
| 字符串、集合句柄、构建器、共享句柄 | 各 8 字节，只计句柄。按具体类型决定复制、清理、借用和可追踪性 |
| 字符串和列表视图 | 数据地址和长度或元素数，共 16 字节。视图不保有存储 |
| 记录 | 按声明顺序自然对齐。按字段身份查询偏移。尾部补齐至最大字段对齐 |
| 空记录 | 维持大小 0、对齐 1。列表步长至少 1，与值的大小分开 |

按值嵌套先解析字段布局，发现按值递归、无界具体化或大小溢出时提供字段和实例路径。句柄大小不依赖所指对象的递归展开。所有加法、乘法和向上对齐均检查溢出。普通记录不自动重排字段，可报告填充和受影响的构造调用。判等和哈希继续按语义字段执行，不能比较填充字节或未激活载荷。

## 3. 显式枚举标签，内部载荷按需对齐

首版先复现 v0.5.0 的 32 位标签、8 字节对齐的载荷以取得对照。在验证充分的内部类型上，建议保留 i32 标签，按所有候选载荷的最大对齐和最大尺寸规划一块重叠存储。无载荷枚举只存标签。

```text
payloadOffset = alignUp(4, maxPayloadAlign)
alignment     = max(4, maxPayloadAlign)
size          = alignUp(payloadOffset + maxPayloadSize, alignment)
```

对齐不同的变体共用足够大的区域。LLVM 中还要选能提供实际对齐的存储类型，并复核字段、大小、步长和基址对齐。仅声明字节数组不能保证更高的对齐。先读标签，核准变体后才访问、复制或清理载荷。内部枚举序号不能直接充当稳定的文件协议编号。

普通 `Option<T>` 延续带标签枚举，`Some(None)` 保留两层。`Shared<T>?` 继续使用可空句柄。暂缓一般性的无效位模式优化。只有存在可证明的保留值且不影响初始化、追踪、调试和边界约定时，才考虑省标签。

`TokenKind` 和 `LexStep` 可作为首批试点。`std.io.InputError`、`OutputError`、文件和环境错误须服从 C 接口已有的规模及偏移。若试验改动某个内嵌类型，还要沿包含关系复查外层记录、枚举、列表、集合回调和共享布局描述。只通过独立类型的大小测试不足以放行。

## 4. 源码参数模式与物理传递分开

先从已具体化签名生成 `FnAbi`。函数定义、直接调用、间接调用和适配入口共享同一种描述。一个位置包含源码角色、逻辑类型、物理表示、传递模式、所需对齐和资源责任。求值依然按语言顺序，物理位置排序不改变实参取得权限的时机。

| 源码角色 | 建议的内部传递方式 |
| --- | --- |
| 只读标量 | 在不影响取值时点和借用约束时，`int`、`byte`、`bool`、`char` 优先传值。小整数的扩展约定由目标决定 |
| 只读复合值、视图和需要管理的句柄 | 第一版沿用借用槽地址。不因只读传参增加副本。进一步直接传句柄或拆分小记录要单独验证别名和存活期 |
| `mut` 和可写方法接收者 | 传入已经检查的原位置。不能用临时副本接收调用者期望观察到的写入 |
| `move` | 传待交接槽地址，进入调用后由被调方接管。准备后续实参失败仍由调用方清理 |
| 普通实例方法 | 接收者单列，沿用读写权限及两阶段规则。静态分派先代入类型和实际目标 |

逻辑参数按值传输、寄存器分配和资源复制分别报告。传指针不自动赋予写权限。`mut` 也不能机械推导出所有 LLVM 别名承诺。暂缓按大小拆解任意记录、手写寄存器调度和激进别名属性。

## 5. 返回值与类型化失败

普通标量和已有的单句柄结果可直接返回。非失败的用户记录及枚举首版保留调用者提供的结果槽，即使是小记录。视图返回仍遵守现有语言限制。`throws` 沿用成功标志和独立输出。

```text
int Add(int a, int b)                 → i32 Add(i32 a, i32 b)       [候选]
Span Make(int start, int end)         → void Make(out*, start, end)
T Read(A a) throws E                  → i32 Read(out*, error*, a)
void Write(string s) throws E         → i32 Write(error*, s)
```

上表的星号表示显式槽地址。非 `void` 失败调用先给成功槽，再给错误槽。状态 1 只初始化成功结果，0 只初始化错误。未激活的槽不读、不释放。适配层不自动复制两个输出。这是内部约定。LLVM 的 `sret` 参数要求函数返回 `void`，不能简单地给返回 i32 状态的函数附加 `sret`。`byval` 隐含副本，不能替代普通只读借用。

## 6. 函数值与闭包入口

延续 `{code, environment}` 双指针表示，空环境为 null，暂缓将普通函数值压为单指针。借用闭包环境沿用当前调用期存储。求被调表达式一次，同时保存两部分，再按顺序求实参。闭包入口的隐藏参数顺序为可选结果槽、可选错误槽、环境、显式参数。普通方法入口在输出槽之后放接收者。继续遵守现有不逃逸和捕获权限限制。

对同一具名函数既直接调用又作为函数值传递的情况，优先复用已有的环境入口，直接调用传空环境。若将来为直接调用消去隐藏参数，需要显式适配入口。错误签名、环境位置、参数类型或调用约定不匹配时，生成前拒绝。不得用裸指针强转掩盖差异。

## 7. 按可达实例单态化，语义身份独立于机器码复用

沿用[决策 0035](../../decisions/0035-members-and-instances.md)。先检查开放定义，再从目标入口及取址需求发现实例。以声明、所属类型实参、有序方法或函数实参为实例键。已登记同一键的递归引用复用声明，无界增长要有可定位的限制。通过工作队列找齐依赖，先登记被调签名，再生成正文。

```text
已检查的通用 MIR 与符号化清理
    → 代入具体实参，确定接口分派和可达实例
    → TypeLayout、复制与释放策略、GC 描述
    → FnAbi、具体清理与根保护、验证
    → LLVM IR、目标文件和链接
```

保留取地址和实际执行两种关系。代码生成须保有可被调用的入口，效果、GC 和链接依赖继续按各自现有规则计算。布局相同不能作为合并函数的充分条件。还需核对静态分派、比较与哈希、溢出、保留与释放、追踪路径和可观察身份。首版只在同一语义实例内去重，先记录实例数量与体积，再评审按形状共享和泛型字典。

## 工具查询与验证建议

建议复用 `lite type --why` 的证据和现有实例清单，按需展开布局与调用。候选 `lite layout` 回答大小、偏移、填充、步长、活跃载荷和来源，`lite abi` 给出调用点、具体实例、隐藏参数、物理传递及成功和错误出口的责任。命令尚未实现。高层查询按目标和快照区分。无法确定布局的开放类型应列出缺少的实参，不能显示为零字节。实际寄存器、内联与栈偏移仅从对应构建的后端证据报告。

- 自举端手算布局和 LLVM TargetData 逐项对照。C 边界增加独立 `sizeof`、`_Alignof`、`offsetof` 和通过真实接口的双向读写。故意错开错误槽、载荷偏移或关键字段宽度时，验证器必须拒绝。
- 复测[词法器](../../experiments/abi-v0.5.0.md)的空输入、字节和字符载荷、无效文本、输出失败及完整事件。再测列表跨元素索引、嵌套 Option、共享对象的引用字段和普通资源清理。
- 对照具名调用与回调、接收者与 `move` 参数、成功和失败返回、目标变化与过期布局。新旧程序按行为、资源、构建时间和体积对照，不要求临时编号相同。
- `impact` 分开报告源码兼容性、受影响的布局与实例、需要重建的目标和未实测的运行成本。不能仅依据空隙大小自动重排字段、替换枚举标签或推广共享代码。

## 实现参考

- [.NET 托管 ABI](https://github.com/dotnet/runtime/blob/main/docs/design/coreclr/botr/clr-abi.md)与[泛型运行时](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/generics/generics-in-the-run-time)分别介绍隐藏参数和实例共享。
- [Rust 类型布局](https://doc.rust-lang.org/reference/type-layout.html)、[传参模式](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_target/callconv/enum.PassMode.html)与[单态化](https://rustc-dev-guide.rust-lang.org/backend/monomorph.html)把内存形状和调用表示分开处理。
- [Go 内部 ABI](https://go.dev/src/cmd/compile/abi-internal)与[泛型字典及形状共享](https://go.googlesource.com/proposal/+/master/design/generics-implementation-dictionaries-go1.18.md)说明内部约定的演进空间。
- [Windows x64 调用约定](https://learn.microsoft.com/en-us/cpp/build/x64-calling-convention?view=msvc-170)和 [LLVM 语言参考](https://releases.llvm.org/20.1.0/docs/LangRef.html)用于复核目标与 IR 约束。

[资源管理](resources.md) · [生成与构建](backend.md) · [文档索引](../../README.md)
