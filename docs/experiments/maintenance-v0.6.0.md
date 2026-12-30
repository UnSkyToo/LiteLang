# 扫描器变更、依赖、改绑与修复对照

**Windows x64，v0.6.0@5593cf4 实测。** 正式开发包和样例包的临时副本，未修改自举工程或正式包。只验证现有命令与外部对照。[格式化、语义差异、API 和架构工具](../design/v0.7.0/maintenance.md)已选定方向，新增工具尚未实施。这里的格式变化是手工编辑，规则由外部读取报告后判断。

## 1. 基线和覆盖范围

从开发包根目录执行前两条命令。项目报告完整且未截断，覆盖 checker、lexer、native、parser、resolver。24 个模块中有 16 个工程模块、8 个内嵌标准模块。工程源码 127 份。共 146 处导入，按来源与目标模块去重后 58 条直接依赖。syntax.scanner 在五个目标中均可达，直接导入只有 std.ascii。semantics.check 有 89 份源码，其中有 MIR 与后端发射实现。跨模块导入图无法展示全部模块内耦合。

```powershell
lite.exe deps --project selfhost/lite.toml --all-targets --json
lite.exe deps --project selfhost/lite.toml --target lexer --json
lite.exe impact --project selfhost/lite.toml --target lexer --patch candidate.json --json
lite.exe check --project selfhost/lite.toml --all-targets --json --json-version 2
lite.exe api --project selfhost/lite.toml --target lexer --json --json-version 2
checker.exe --project selfhost/lite.toml --target lexer --no-gc
```

每个候选独立从基线生成。按[ChangeSet v1](../design/v0.4.0/context.md)从第二条命令取得当次 snapshot 和原始 fingerprint，file 为 `src/syntax/scanner/scan.lite`。第三条命令只分析内存候选，核对原文件字节未变。再用物理副本执行后三条命令。checker.exe 来自样例包。全目标检查与仅针对 lexer 的候选分析、API 和效果记录分开。所有候选的 `behavior_verified` 均为 false。

## 2. 对同一个文件做六种独立修改

位置为[原始扫描器](../../selfhost/src/syntax/scanner/scan.lite)的 UTF-8 字节半开区间。下表说明改动，精确替换数据见对应实验包。API 形状取 syntax.scanner 的公开类型、枚举、接口与函数，滤去位置、文件、目标以及单独对照的效果字段。仅作为本组样本的对照依据，未实现通用声明对应或兼容性判定。

| 代号 | 修改 | 结果 |
| --- | --- | --- |
| spaces | [1069,1111) 将 SkipTrivia 的第二个参数周围增加空格 | 通过。公开形状与效果不变。旧版 impact 把相同私有签名分别列为删除与新增 |
| trace | 在同一段函数头后插入 `print("audit");` | 通过。导入和公开签名不变，私有 SkipTrivia、公开 Next 均增加 stdout |
| bom | [1214,1230) 将跳过 UTF-8 BOM 的 `pos = 3;` 改成 `pos = 0;` | 通过。相同公开形状与已有外部效果，带 BOM 的输入行为变化 |
| case | [667,711) 给 LexStep 增加 `NeedMore(Span)` | 仅 lexer 的候选报告一处 E0701，全目标检查发现四处，覆盖受阻 |
| import | [0,17) 在 std.ascii 后再导入 std.io，不调用 | 通过。新增直接依赖，Next 没有新增 stdout |
| newApi | 在 SkipTrivia 前增加 `pub int FormatVersion() { return 1; }` | 通过。公开函数从四个增加到五个，新增公开面应单独审查 |

四个缺少 NeedMore 的位置在 [lexer](../../selfhost/src/cmd/lexer/main.lite)、[MIR 查询](../../selfhost/src/backend/mir_query.lite)、[名称解析](../../selfhost/src/semantics/resolve/headers.lite)和[解析器](../../selfhost/src/syntax/parse/parse.lite)。目标覆盖取各条诊断的 targets 并集，为五个入口。没有自行补空分支或在候选失败时运行旧产物。

### 运行时对照

基线与五个可通过候选分别使用两个入口，在独立目录执行以下命令。每次只运行其 JSON 的 output。6 种源码、12 个程序、每个 6 份原始标准输入，共 72 次。比较退出状态、完整 stdout 和 stderr。原始输入用十六进制表示如下，第一项为空。

```text
(empty)
3432
2f2f20636f6d6d656e740a3432
efbbbf3432
696e74204d61696e2829207b2072657475726e2034323b207d
22756e7465726d696e61746564
```

```powershell
native.exe build --project selfhost/lite.toml --target lexer --no-gc --profile release --linker lld --no-cache --reproducible --debug none --json --json-version 2
lite.exe build --project selfhost/lite.toml --target lexer --no-gc --profile release --linker lld --no-cache --reproducible --debug none --json --json-version 2
```

每个版本两端的六组行为逐项相同。trace 每端六组全部改变，所有退出码仍与原版相同。bom 每端只改变一组，输入 `EF BB BF 34 32` 时原版报告 Digits [3,5) 和 Eof [5,5)，退出 0。改错版报告 E0001 [0,3)，退出 1。其他通过候选各自的六组观察均无差异。有限样例一致不能证明任意输入语义等价。

spaces 在每个入口各自比较时，原始 ll 摘要发生变化，obj、map 与 exe 摘要未变。不能以 ll 字节差异判定存在逻辑变更，也不能以几份二进制相同代替检查注释、文档、位置和调用契约。

本轮只尝试两个示意规则。若扫描器只准直接依赖 std.ascii，import 会违规。若扫描器的公开函数不得产生 stdout，trace 会违规。两条规则都无法发现 bom 的逻辑错误，需要语料或业务判据。生产规则还需核对未被当前目标使用的声明、外部摘要及隐式清理。

## 3. 调用行没变，实际目标变了

在独立文件模式下分别放入以下三个文件，依次为 main.lite、first.lite 和 other.lite。各为 LF，保留末尾换行。

```csharp
import first as data;
int Main() { return data.Read(); }
```

```csharp
pub int Read() { return 42; }
```

```csharp
pub int Read() { return 41; }
```

在 main.lite 的 [7,12) 将 first 替换成 other。前后用 `lite.exe definition main.lite --offset 47 --json` 定位。内存中用 `lite.exe impact main.lite --patch input.json --json` 比较，确认调用 [47,51) 从 first.lite 中的 first.Read 改绑到 other.lite 中的 other.Read。原调用处和签名未变化。两个生成入口分别构建前后版本，程序退出码均从 42 变为 41。分析器给出改绑依据，运行实验另行证明输出差异。

## 4. 实际自动修复范围

每个输入在独立临时目录中执行 `lite.exe fix main.lite --json`，随后执行两次 `lite.exe fix main.lite --apply --json`。所有预览保持源码原样。下列 JSON 中转义表示实际输入字节串，读入后使用 UTF-8。通过者另在隔离目录用两个入口构建。包括上一节的文件模式程序，共 10 次额外运行。

```json
{
  "punct": "\ufeffint Main() {\r\n    let n = 42 // keep note\r\n    return n;\r\n}\r\n",
  "simple": "int Main() {\n    let n = 42\n    return n;\n}\n",
  "binding": "int Main() { let n = 41; n += 1; return n; }\n",
  "missing": "enum Stage { Start, End }\nint Main() {\n    return match (Stage.Start) { Stage.Start => 42 };\n}\n",
  "broken": "int Main() { let n = ; return 42; }\n",
  "clean": "int  Main( ) {return 42;}\n"
}
```

```powershell
native.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
```

| 输入 | 结果 |
| --- | --- |
| punct、simple | 首次应用只在 42 后插入分号。BOM、CRLF、LF 和注释均保留。再次应用无变化 |
| binding | E0202，suggested，不自动把 let 改为 var |
| missing | E0701，requires_context，不猜测缺失分支的处理方式 |
| broken | E0005，no_reliable_fix，不猜表达式 |
| clean | 语法合法但空白不规范，现有 fix 不改格式 |

punct、simple 和 clean 的两端原生程序均返回 42，标准流为空。尚未测试新格式器、完整 Lint 平台、长期架构治理或对仓库外调用方的兼容保证。

[现有修复机制](../design/v0.3.0/fix.md) · [现有变更保护](../design/v0.4.0/context.md) · [文档索引](../README.md)
