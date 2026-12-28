# v0.4.0 · 旧集成测试迁移清单

**旧版已回放，新版文件模式及整库联验通过。** 对照 [迁移规则](migration.md) 和 [A01、A07、A11、A19](acceptance.md)。基线为 `main@b9da20f`。以下计数限于 `tests/` 下原有的七个 Cargo 集成测试目标，不包含编译器内部单测、独立语料、AI 实验或发布检查。

## 基线与范围

| Cargo 目标 | 常规 | Windows x64 原生 | 复核内容 |
| --- | ---: | ---: | --- |
| cli（`tests/cli.rs`） | 17 | 0 | JSON v1、原始字节、错误退出码、权限、GC 路径及 语义用例（`tests/semantics/mod.rs`） |
| docs（`tests/docs.rs`） | 4 | 0 | 旧文档中的完整示例、只读诊断 JSON、未处理调用和缺失匹配 |
| fixes（`tests/fixes.rs`） | 22 | 4 | 预览、应用、重查、无修改、外部链接、分号、旧传播语法与缺失除数 |
| migration（`tests/migration.rs`） | 6 | 0 | v0.2 到 v0.3 的词法、泛型、可选访问、切片与错误恢复 |
| native（`tests/native.rs`） | 0 | 11 | 退出值、短路、移交、独立值、分配、清理与共享环 |
| v02（`tests/v02.rs`） | 22 | 12 | 文件模块、标准库、枚举、块、错误、标量、视图和重链接 |
| v03（`tests/v03.rs`） | 31 | 14 | 泛型、可选值、字段权限、列表、借用、特化和两份自举程序 |
| 合计 | 102 | 41 | 旧测试名称和原生运行条件全部保留 |

旧范围内有 22 份 Rust 文件和 17 份 LiteLang 夹具。17 份夹具保持原文。新增 migration04（`tests/migration04.rs`） 的 5 项常规测试和 native（`tests/native.rs`） 的 2 项原生测试单计。旧用例中增加的断言不另计测试数。

## 逐项迁移

| 调用或输入 | 旧行为与迁移断言 |
| --- | --- |
| 内层 `let n = 1;` | `declarations_scopes_control_flow_and_types` 保留原有循环、分支和返回值。旧写法改验 `E1401` 的内外两处 `n`，内层改为 `result` 后通过。同层重复和离开块后读局部仍拒绝。 |
| 形参、条件、遍历、匹配、解构 | `migration04` 用 BOM、中文和 CRLF 核对原始字节。内层目标与可见变量同名时关联外层，分开命名和兄弟分支重名通过。修复测试（`tests/fixes/edits.rs`） 验证预览和应用都不能把遮蔽改成赋值或删掉声明。 |
| 循环内移交 | 编译器单测（`src/sema/tests.rs`） 的 `loop_back_edges_and_shadowing` 由语义实现侧迁移，保留原 `b` 反例和回边检查。集成侧用 `loop_transfer_keeps_the_outer_builder_live_and_releases_both` 分别跑零轮和两轮。每轮移交 `inner`，退出后仍向外层 `b` 追加并移交。核对输出、实际分配和两次进程退出时的 `live=0`。 |
| 连续三个 `Score` | 沿用[手写输入](../../experiments/resolver-v0.3.0-baseline.md)。两条 `E0101` 在 27,32) 和 [50,55)，关联位置都为 [4,9)。第三个声明原先误指向第二个。引用实际绑定由名称对照另验。 |
| 新关键字和八个预定义名 | `interface` 作局部名应报语法错。逐个验证 `Dictionary`、`DictionaryBuilder`、`Set`、`SetBuilder`、`KeyValuePair`、`InsertResult`、`Key`、`Equatable` 顶层冲突。`key/borrow/where/as` 仍可作局部名，用户字段 `Key` 和 `b.Set` 保留。 |
| 顶层辅助函数 `Set` | 旧名及调用在 `migration04` 中验 `E0101`。借用、[跨模块权限（`tests/v02/modules.rs`） 和 byte 提升（`tests/v02/text.rs`） 用等长 `Put`，避免名称冲突掩盖原诊断。合法 `mut int` 对照通过，`mut byte` 实参仍报 `E0104`。 |
| `K.One == K.One` | 旧枚举反例（`tests/v02/flow.rs`） 的另一分支携带 `int`，现在可比。保留跨枚举反例。另测同布局不同 ID、未约束的 `T`、含列表的记录、枚举和可选值仍拒绝。原生检查来源、分支和有效载荷，成功返回 42。 |
| 入口和按需链接 | 两种 `Main` 分别合法，同一程序同时声明时报重名。无参加法程序仍返回 42，目录和链接图均不能带入参数、文件、表、列表、I/O 或 GC 对象。v02（`tests/v02/native.rs`） 和 v03（`tests/v03/native.rs`） 原生组保留原重链接和探针检查，并排除新增的可选对象。 |
| 文件模式与 API | 放入损坏的相邻 `lite.toml` 和另一个 `Main`，显式文件检查、构建和 `api std.io` 仍须成功。保留旧 `io`、`requires_gc`、函数签名与来源，检查 `effects` 和 `conditional_effects`。项目模式须显式传 `--project`。 |
| 旧 JSON 和修复 | 沿用 [v1 修复约定](../v0.3.0/fix.md)。保留单独 `--apply`、退出码 0/1/2、原始位置、按组编辑、旧传播语法的求值顺序、未编辑文件与时间戳检查。项目写入保护和跨目标重查另验。 |
| 旧自举源码与事件 | [六份冻结源码](../../../tests/fixtures/v03/selfhost/) 按文件模式复制到临时目录，构建并最小重链接。旧词法器对 `x=42` 输出 4 条，最后为 `Eof`。旧解析器对 `int Main() { return 1; }` 输出 8 条，末条仍为 v1、24 字节、7 节点。新三目标工程和解析事件 v2 由[独立协议验收](acceptance.md)覆盖，不能替换旧期望。 |

## 验证与复现

Windows x64 隔离回放了 `b9da20f` 的原始七个目标，102 项常规和 41 项原生通过。硬链接夹具在沙箱中创建失败，允许创建后单独重跑通过。六份冻结文件的原始 Git 对象与该提交的 `selfhost/*.lite` 一致。

用旧种子跑迁移后的测试作反向检查，150 项中 140 项通过。其余 10 项分别命中旧遮蔽行为（语义、修复、嵌套绑定）、重复声明关联、新保留字、带参入口、结构相等（语义、枚举、原生）和新增 API 字段。此结果只说明用例能够检出差异。新版的完整通过情况以同一候选版本的复测为准。

开发中的 v0.4.0 文件模式在 `target/v04-km/` 下独立验证。临时 crate 取当时的文件入口、检查、API、修复、代码生成和运行库，单独声明所需模块，保留工作区数据类型，未接入项目加载、名称索引和语义查询。八个目标的 107 项常规和 43 项原生测试均通过，含单独重跑的硬链接用例。此阶段未验证最终 CLI 的项目分派、新工程和独立协议。

在仓库根目录运行下列命令。原生部分需按[项目说明](../../../README.md)准备 LLVM 和 MSVC。指定单独的 Cargo 目标目录时，将 LLVM 放在该目录的 `llvm/` 下。测试夹具和原生产物跟随 Cargo 目录。

```powershell
cargo test --locked --test cli --test docs --test fixes --test migration --test migration04 --test native --test v02 --test v03
cargo test --locked --test fixes --test native --test v02 --test v03 -- --ignored
```
