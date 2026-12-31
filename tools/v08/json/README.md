# J 线复验与使用边界

从仓库根目录用 PowerShell 7 运行 [verify.ps1](verify.ps1)。将 `$kit` 设为待测 0.8.0 工具链目录。脚本以单作业、无缓存、无追踪 GC 和 LLD 编译，退出码应为零，程序双流应为空。每次在 `target/v08/J/verify` 下新建目录，保存实际源码、输入摘要、命令、编译和运行输出。失败后保留目录，复跑使用新目录。旧端检查要求正式 Windows x64 开发包。

```powershell
./tools/v08/json/verify.ps1 -Lite target/v08/BOOT/recover/01/C0/lite.exe -C0
./tools/v08/json/verify.ps1 -Lite "$kit/native.exe"
./tools/v08/json/verify.ps1 -Lite "$kit/native.exe" -Profile release
```

| 目标 | 独立期望和反例 | 可用阶段 |
|---|---|---|
| suite | [文档与旧编码对照](../../../tests/v08/json/document.lite)、[行与写入状态](../../../tests/v08/json/lines.lite)、[配置](../../../tests/v08/json/config.lite) | C0 去掉宽整数方法，C1 起读嵌入模块 |
| wide | [三种宽整数极值、溢出与协议字符串](../../../tests/v08/json/wide.lite) | C1 起 |
| stream | [原生文件与刷新失败](../../../tests/v08/json/stream.lite)，用 2 字节块写入、1/3/7/24 字节读回 | C1 起 |
| experiment | [词法分块与单字段编辑](../../../tests/v08/json/experiment.lite)、[快照](../../../tests/v08/json/envelope.lite) | C0、C1 起，独立 X08 目标 |

## JSON 文档与行

[std.json](../../../std/json.lite) 的 `Parse(text)?` 返回持有原文和节点表的不可变根值。子值也保留二者。需要字节校验时用 `ParseBytes(data[..], limits)?`，先验证并复制为字符串。默认限制是 16 MiB、64 层容器及 262144 个值，`Limits(bytes, depth, values)` 可调，深度范围 0–64。异常 `Error.Invalid(Issue)` 带稳定分类、JSON Pointer 路径、原始 UTF-8 半开区间和行号。输入编码错误发生在解析前，路径为空。普通文档行号为 0。

- `(doc.Require("count")?).AsInt()?` 依次检查所属对象、字段存在、数值种类、整数写法和范围。可选访问用 `Get` 或 `At`，Kind 的 `missing`、`null` 和空字符串有别。缺失位置为容器结尾的零宽区间。`Raw()` 保留引号、转义和数字原文。`AsU32`、`AsI64`、`AsU64` 只接受整数数字，`1.0` 与 `1e0` 不隐式取整。受控协议按其 Schema 对宽数使用十进制字符串。
- `Canonical(value)` 用 lite.json/1 紧凑格式。解码键名按 UTF-8 字节递增，数组与数字原文顺序保留。引号、反斜线及控制字符转义，其他标量直接编码。缺失值无编码，返回空串。这里没有 RFC 8785 的浮点或 UTF-16 排序规则。旧命令和锁仍走原路径。
- 直接写入用 `NewWriter(maxBytes)`。按 UTF-8 键序调用 `Field`，对象或数组必须配对结束。[完整写法](report.lite)在 `FinishLine(move writer)?` 后分段发送并检查刷新。未完成、重复、逆序、无效数字或超限均不交出部分输出。`Finish` 省略 LF，`FinishLine` 把 LF 计入限额。
- `NewLines(limits)` 对每块同步逐字节 `Push(b)?`，每次 LF 最多交出一个值。只保留当前行，解析时复制该行字节，已完成值可独立留存。行上限包含 CR 和 LF，行号从 1 起，偏移相对全流，累计偏移上限为 int 最大值。最后调用 `Finish()?`。需要汇总的协议由调用方先核验汇总内容，立即 `MarkSummary()?`，EOF 调用 `FinishReport()?`。截断、汇总后追加、缺少汇总、写入或刷新失败都不能宣告整轮成功。

## TOML 与项目责任

[std.toml](../../../std/toml.lite) 的 `ParseManifest` 只读旧清单语法，保留引号内原字节和 BOM、LF、CRLF 坐标。[示例消费端](project.lite)独立核对目标排序、名称、目录路径和配置字段，实际文件权限仍由项目加载器负责。旧 CLI 用[七组原始输入](../../../tests/v08/json/manifests.json)复核。组合错误 `a="x"\r` 在旧加载器先报 byte 0 的项目字段错误，纯语法层先报 byte 5 的孤立 CR。合法字段后的单独 CR 两侧都报 byte 18。保留旧入口可避免改变旧调用者的首错。

`Parse` 读取配置语法 v1。第一张表为匿名根表，其后按原顺序返回普通表及重复表。支持裸键、双引号键、单行基本字符串、带符号十进制 i64 范围整数、布尔、一维数组与注释。整数 Text 保留分隔符和符号。浮点、日期、点分键、嵌套数组与多行字符串等不受支持。调用方检查配置版本、允许字段和类型，读取文件时另设字节预算。

## X08 的结论范围

[Scanner](tokens.lite) 将 48 字节输入按 1–48 字节切块，核对 11 个 Token 的内容和原始区间。最大待处理 Token 为 14 字节，限额降至 13 时在 [41,42) 拒绝。这里统计有效载荷，未测进程峰值或分配器容量。逐 Token 解码仍需临时副本，完整 JSON 结构校验由文档解析器承担。[单值编辑](edit.lite)仅返回候选文本，按字节保留 BOM、CRLF、注释、空格和其他字段，拒绝重复表、改类型与注入新字段。

[快照](snapshot.lite)仅验证 7 字节帧头和受控 JSONL，复用 ListBuilder 后检查先前独立副本。31 字节文件由 `4c4a0118000000` 和 `22e4b8adf09f9880220a7b2273756d6d617279223a317d0a` 拼成。文件摘要与独立 SHA-256 对照，读回再次校验长度、原始字节和汇总。小文件无法说明大文件摘要吞吐或多块内存成本。上述实验保持为单独目标，暂不扩大标准库接口。
