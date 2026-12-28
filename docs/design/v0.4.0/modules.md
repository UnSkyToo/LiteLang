# v0.4.0 · 模块、命名空间与项目组织

**已批准并实现。** [决策 0025](../../decisions/0025-directory-modules.md)已确定目录模块、相对路径推导、文件级限定导入与多目标项目。已发布的 v0.3.0 仍按[决策 0012](../../decisions/0012-minimal-modules.md)将一份文件视为一个模块。[成员封装](../../decisions/0018-module-members.md)继续以模块为边界。

## 为什么解析器需要拆文件

在 `v0.3.0@b9da20f` 上运行 `parser.exe`，逐个解析 `selfhost` 的六份源码。统计 `parse.lite` 文件根下的 `Function` 节点得到 56 个顶层函数，只有 `Parse` 公开。只取调用目标为本文件顶层函数名的直接调用，得到 27 个与 `Expression` 互相可达的函数。这个统计基于语法树，不含接收者方法的完整语义调用图。

```text
Expression → Prefix → Block → Statement → Bind → Transfer → Expression
```

以表达式、块、语句为单位拆文件时，这些函数仍然需要互相调用。另一个例子是 AST。以下片段在同一个 `ast.lite` 中用当前编译器验证过，入口调用 `ast.Read(ast.Make())` 返回 42。

```csharp
pub type ExprId { int Index; }
pub ExprId Make() { return ExprId(42); }
pub int Read(ExprId id) { return id.Index; }
```

把 `Make` 移到独立的 `build.lite`，导入 `ast` 后改用 `ast.ExprId(42)`，得到 `E0604`。另测两个文件彼此导入，得到 `E0603`。旧版 `selfhost/lexer.lite` 和 `selfhost/parser.lite` 各有一个 `Main` 和三个同名私有辅助函数，不能直接把旧目录的所有文件合并。

## 取舍

| 方案 | 优点 | 代价 |
| --- | --- | --- |
| 每文件一模块，扩展点分导入 | 对现有编译器改动较少，按名称直接找到文件 | 拆分私有实现会改变访问权限和依赖图 |
| 项目模式下一目录一模块 | 文件可拆分，模块路径可推导，成员授权可保持稳定 | 同目录中新增文件会改变编译输入和模块内可访问代码 |
| 显式命名空间，允许多个目录合并 | 物理布局自由 | 查找一个模块的所有组成文件、判断私有边界和处理并发变更都更复杂 |

## 目录模块与多个构建目标

```text
selfhost/
  lite.toml
  src/
    cmd/
      lexer/main.lite
      parser/main.lite
      resolver/main.lite
    syntax/
      scanner/scan.lite
      ast/ast.lite
      parse/expression.lite
      parse/statement.lite
      parse/declaration.lite
      parse/parse.lite
      encode/encode.lite
    semantics/
      names/names.lite
      builtin/sources.lite
      source/{source,load,manifest,disk,memory,order}.lite
      resolve/{index,headers,paths,walk,uses,order,events}.lite
```

一个项目可有多个构建目标。以下为自举项目的清单，命令以清单所在目录为当前目录。

```toml
[project]
name = "compiler"
source = "src"

[targets]
lexer = "cmd.lexer"
parser = "cmd.parser"
resolver = "cmd.resolver"
```

- `lite build --project lite.toml --target parser` 选择 `src/cmd/parser/` 的入口。相对路径以清单所在目录为基准，入口模块恰好有一个 `Main`，普通依赖模块不得声明入口。其他目标不进入本次编译。`lite build main.lite` 继续使用原有单文件模块规则，避免新增相邻文件改变旧程序含义。
- `src/syntax/parse/` 对应 `syntax.parse`。只合并该目录直接包含的 `.lite` 文件，子目录是独立模块。路径段沿用小写命名和精确大小写检查。`std` 保留给内嵌标准库。无模块文件与同名目录的隐式候补搜索，不把项目名自动加进本项目的导入路径。
- 模块路径同时充当命名空间。暂缓额外的 `namespace` 声明、嵌套模块声明和跨文件拼接同一个类型。一个类型的主体仍在一处，同模块的辅助函数可以访问其私有字段与构造器。
- 同模块先登记所有顶层声明，再绑定各文件函数体中的名称。允许跨文件的前向调用和相互递归。模块之间保持无环，循环诊断列出每条导入边的文件与位置。父子模块也遵守相同的导入与可见性规则。
- `import syntax.ast;` 默认绑定 `ast`。`import syntax.ast as tree;` 只绑定 `tree`。别名只在当前文件生效，同一个模块在不同文件中的导入仍指向同一个 `ModuleId`。保留限定访问，不允许通配符、隐式转导出或因另一文件导入而获得名称。同文件的别名冲突应关联两处源码。
- 顶层、字段、方法和构造继续默认模块内可见，跨模块需要显式公开。只有在存在真实的跨项目消费边界后再讨论 `internal`。独立文件移入模块等于获得该模块内部权限，工具应能列出组成文件。
- 每次构建只读取选定目标和可达模块。清单先只描述项目、源码根和入口目标。暂缓网络依赖、版本求解、构建脚本和工作区。

## 清单与选择规则

- 首版显式传入 `--project <清单路径>`，不向上搜索。`lite.toml` 仅接收上述 TOML 子集。UTF-8，接受开头 BOM、LF 或 CRLF、空行、行尾注释、等号两侧空格或制表符。每行一个表头或键值，两个表各出现一次，次序任意。仅裸键、无转义的双引号字符串。拒绝重复项、未知项、越界路径和未支持的语法，给出清单位置。两端直接读同一份清单，共用手工正反例。
- `project.name` 和目标名为 `[a-z][a-z0-9_]*`。`project.source` 为相对于清单的非空目录路径，用 `/` 分隔，每段采用同一规则。`targets` 至少一项，每个值是点分的入口模块名，各段遵循该规则。`std` 首段保留。项目所在的外层路径与普通源码文件名可以包含中文和空格。
- `build` 每次选一个 `--target`，结果位于清单同级 `.lite/<目标>/<目标>.exe`，各目标的 IR 和链接中间文件隔离。`check/api/fix`、查询与独立名称解析支持 `--target` 或 `--all-targets`。仅一个目标时可省略选择，多目标时禁止猜测。清单模式与旧文件入口互斥。`--all-targets` 取所有目标的可达并集，保留每一项的目标归属。清单无效、选项冲突或目标不存在均退出 2。
- 根目录相对路径统一使用 `/`，按未经大小写折叠的 UTF-8 字节排序，模块内再按字节起点排序。精确匹配扩展名和目录段。目录提供者应报告链接与重解析点，项目加载拒绝经此类项跳出源码根或把同一实际文件当成多份可编辑输入。原始输入和成员固定后，改动候选只在内存中覆盖已有文件。写入保护见[变更计划](context.md)。

可从仓库根运行以下命令。

```powershell
lite check --project selfhost/lite.toml --all-targets --no-gc --json
lite build --project selfhost/lite.toml --target resolver --no-gc
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets
```

## 对 AI 与工具的要求

1. 一个 `ModuleId` 关联多份 `FileId`。模块共享顶层声明作用域，每份文件独立保存导入限定名及其位置。模块依赖边保留原始导入位置。相同文件的多个引用应复用同一份快照。
2. 使用 `lite api`，按模块返回限定路径、组成文件、公开声明和每个声明的原始文件与 UTF-8 区间。公开接口不泄漏私有字段。模块内协作者需要另有明确的内部查询视图。
3. 固定相对路径的排序规则，模块内按文件路径及源码位置确定登记顺序。改变文件枚举顺序不应改变绑定和诊断。拆文件可能改变内部数字 ID，跨版本仍按[身份规则](identity.md)重新定位。
4. [文件提供者](files.md)需要能列出模块文件并读取按根目录限定的相对路径。磁盘、内存、修复预览都要使用同一套成员选择规则。两个目录中的 `main.lite` 不能按文件名合并。快照覆盖清单、目标、可达目录成员及内容。增加、移走或重命名参与编译的文件时，旧编辑必须重新核对。

## 先验证的反例

- 在 `syntax.ast` 内把上述 `ExprId` 和 `Make` 分文件，构建后仍返回 42。移到 `syntax.parse` 后直接构造必须报权限错误。
- 把表达式和语句解析拆到同一模块的两个文件，旧语料的规范化解析结果应一致。改成两个互相导入的模块则报告完整环。
- 在同模块两个文件中使用相同导入别名指向不同模块。分别查定义与引用，确认每个文件只使用自己的导入。删除其中一个文件的导入，不得从相邻文件获得补偿。
- 新增同模块文件造成重名，诊断关联两处声明，旧修复计划失效。单独构建另一目标时，不相干的文件不进入当前依赖图。
- 一个模块有多份文件，丢失声明或错误恢复不得吞掉其他文件的独立诊断。对照两端的模块路径、文件集合、绑定位置和错误编号。

[文档索引](../../README.md) · [自举路线](../self-hosting.md)
