# 开工前测 · 不运行旧 Rust CLI，能否复用已核准的启动锁

**Windows x64，v0.6.0@5593cf4 的独立演练。** 已有两份锁的完整摘要作为外部期望时，在本次匹配的工具环境中可以重现它们。两次从源码构建 native 成功，三个错误输入均在工具链阶段拒绝。仅验证旧版输入怎样交接。外层由 Python 准备和核对，没有完整的进程、文件访问审计，未生成 v0.7.0 或验证其发行包。不能据此勾选[正式验收项](../design/v0.7.0/acceptance.md)。

## 1. 先有独立期望，再核对当前机器

基线取[五目标前测记录](scope-five-targets-v0.6.0.json)。正式开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。使用包内 LLVM 20.1.8、LLD、运行库和本机 MSVC 14.52.37025、Windows SDK 10.0.26100.0 链接库。只在新临时目录解出 toolchain、selfhost、native.exe 和所需样例，不解出 lite.exe。PATH 只保留系统目录，显式给定随包工具根和上述链接库目录。

[本轮记录](kickoff-inputs-v0.6.0.json)保留全部输入值、命令参数和输出摘要。记录只用于复核，不能当作发布授权或跨机器通用锁。按如下步骤在临时目录准备 v0.6.0 的 format 1 锁。

1. 先核对已冻结开发包，使用旧版协议头部、目标和配置。以包内 native、opt、llc、lld-link 和四份运行库归档的原始 SHA-256 作为对应值。`seed` 保留前次记录的 Rust CLI 身份，当前 native 的这条路径不调用它。
2. 按 ascii、binary、env、fs、identity、io、path、process 的顺序拼接八份原始标准库文件再求摘要。按实际 LIB 解析顺序核对八份 C 及平台库。具体键见[旧版读锁实现](../../selfhost/src/driver/lock.lite)与[依赖验证](../../selfhost/src/driver/tools.lite)。
3. 将 24 项按键名升序编码为 `key=value` 行，UTF-8 无 BOM，每行末尾 LF，共 1480 字节。先比较整份锁与前测已知值 A。第二轮只允许使用前测中**已经指定**的 B 构建者值，先比较整份 B 锁与前测摘要，再复核第一轮实际产物确实是 B。不能把当前机器上任意文件的摘要自动写回期望。

| 记录 | SHA-256 |
| --- | --- |
| A 锁 | `c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab` |
| B 锁 | `e87494bc5a44af72382302d9a3f264d26195c361553f233f45967815a131de30` |
| 包内 A | `65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1` |
| 本次 A 构建的 B 及 B 再构建的程序 | `50873faf294b75f54011fa4c99b1b40790a804faf5ea91304e78b5eac3c2f71f` |

## 2. 原始输入、改动和还原

每轮使用新的工程目录。把上述锁放在该轮清单旁。复核 127 份源码和清单，调用当轮 native，两次构建的 IR、程序对象、EXE、map 和实例清单的完整摘要均与各自的前测记录一致。实际命令如下。

```powershell
native.exe build --project selfhost/lite.toml --target native --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

将第二轮产物作为构建者。分别在新的临时目录使用 B 锁，把[原版 batch.lite](../../examples/batch.lite)、只把 `x >= limit` 改为 `x > limit` 的副本以及恢复原件依次命名为 main.lite。每轮只执行本次 JSON output。

```powershell
native.exe build main.lite --profile release --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

| 版本 | 程序退出 | 标准输出与错误流 | EXE 摘要前 16 位 |
| --- | ---: | --- | --- |
| 原始 | 42 | 均为空 | `0042b31556727f8f` |
| 改为严格大于 | 22 | 均为空 | `d1effcea7ff8aa55` |
| 恢复 | 42 | 均为空 | `0042b31556727f8f` |

独立判据为原输入 [1,20,22] 在阈值 20 时包含 20 和 22，修改后只包含 22。上表是**修改用户程序**的结果。正式验收还要单独[修改编译器本身](seed-handoff-v0.6.0.md)。

## 3. 拒绝路径与未解决的问题

沿用最后一条命令和原始样例。三次分别换回 A 锁、仅将 B 锁的 std 摘要置为 64 个零、仅将 lib.kernel32.lib 摘要置为 64 个零。均退出 2，在 toolchain 阶段分别报告 native、std 或 lib.kernel32.lib 不匹配，publication 为 not_published。输入锁保持原始字节，未产生 program.exe。

正式方案必须让用户拿到可核验的初始输入，在不要求 Python 或旧 Rust CLI 的环境里执行。旧版演练可依靠预先知道的 B 摘要，新版首次构建还没有这一数值。首次交接必须核实本轮实际父子关系、固定输入和阶段验收，不能把这份历史 B 锁改个版本号作为新锁。具体见[交接契约](../design/v0.7.0/integration.md)。

[开工方案](../design/v0.7.0/README.md) · [五目标基线](scope-v0.6.0.md) · [文档索引](../README.md)
