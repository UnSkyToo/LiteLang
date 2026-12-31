# 离线评测宿主

这是外部审计工具，使用 Python 3.11，既不启动模型，也不进入 SDK 或自举链。试次的唯一不可信消息是参与者本轮输出。外部控制者保管政策、原始记录、独立授权与判据。

## 公开练习

以下命令从仓库根运行。准备一个空的工作位置，用已核准的 v0.7.0 正式开发包。每次更换运行号。准备器仅接受该包的 lite.exe。离线模式省略 `--envelope-source`。经线程转交时附加发送方 UUID。

```powershell
$d = Join-Path (Get-Location) 'target/v08/AE/public/01'
$p = python -I -B tests/v08/trials/public.py prepare --dir $d --sdk dist/preview-0.7.0 --reviewer practice-review
$a = @('--root', "$d/trial", '--policy', "$d/policy.json", '--pin', $p)
python -I -B tools/v08/trials/host.py open @a
python -I -B tools/v08/trials/host.py turn @a --input "$d/prompt.txt" --output "$d/answer-1.json"
```

仅向练习者交付 prompt.txt 内文，原样保存其输出文件。每轮 `turn` 只处理一次意图。用二进制管道捕获 stdout，原样交付并用作下一次 `--input`。不经过终端编码、JSON 再序列化、换行转换或修剪。外部逐次核对实际传输的双向消息与事件 blob。收到 `{"answer":"..."}` 后 stdout 为空，summary.json 的 answers 新增一项。如果 undelivered 为真，剩余预算不足，停止投递并记录未完成。非零退出属于宿主或传输异常，保存最初的输入与首差。拒绝的 CLI 投递仍占用对应的 delivery 文件，不在原地重试。

收到修改后的检查结果时，先暂缓投递该结果。由独立练习判据比较本次候选与手写期望，成功或失败都立即登记。若后续又有修改和检查，重复这一步。下列命令只适用于本公开练习。

```powershell
$head = (Get-Content -Raw -Encoding UTF8 "$d/trial/summary.json" | ConvertFrom-Json).head
$b = python -I -B tests/v08/trials/public.py assess --dir $d --pin $p
python -I -B tools/v08/trials/host.py behavior @a --behavior "$d/behavior-$head.json" --proof-pin $b
```

确认成功登记，再将先前保留的工具返回内文原样交给练习者。收到最终答复后照常用 turn 记录，然后核对答复并关单。保留 proof.json 和下列命令打印的摘要。

```powershell
python -I -B tests/v08/trials/public.py judge --dir $d --pin $p
python -I -B tools/v08/trials/host.py close @a
```

独立核对原始字节、读取与修改顺序、静态结果和手算答案。此练习不执行答题者程序。定向自测用 `python -I -B tests/v08/trials/practice.py --id 01`，加 `--sdk <正式目录>` 和三次 `--lib <绝对路径>` 分别给出 x64 MSVC、um、ucrt 库，才能覆盖真实 CLI。自测运行号在 AE/practice 下不能复用。

## 授权与预算

policy.json 的原始 SHA-256 由外部可信登记处提供。每次调用都传同一摘要。以下为结构示例，省略的散列须换成真实小写 SHA-256。根目录的父目录必须已存在，源码目录和 prompt 路径相对 policy 文件。目录与文件不能使用链接或重解析点。

```json
{
  "slot":"01a", "source":"src", "prompt":"prompt.txt", "promptSha256":"…",
  "reviewer":"practice-review",
  "files":{"main.lite":"…"}, "allowed":["main.lite"],
  "tools":["read","list","search","edit","page","version","check"],
  "commands":{"sdk":"C:/sdk","entry":"main.lite","target":null,
              "pins":{"lite.exe":"…"},"lib":[]}
}
```

* 仅复制 files 中列出的 UTF-8 文件。allowed 是可改或新建的确切路径。路径区分大小写，拒绝大小写别名、设备名、冒号和反斜杠。tools 必须列出 page。无原生操作时 commands 为 `{}`。正式冻结还需外部比对 slot、spec.start、spec.prompt、allowed、工具、平台与计划。仅为兼容早期练习可省略 promptSha256。
* 可选 envelopeSource 是发送方 UUID。内文原始 SHA-256 对应 promptSha256。spec.prompt、open、model.input、tool.returned 记录传输包装后的原始消息。包装严格按 `evidence.envelope` 构造，末尾没有追加换行。stdout、--input 和 prompt.txt 仍是内文。工具返回预算包含包装、换行、错误、重复及每页返回。summary 中 bytes 等于 payloadBytes 加 envelopeBytes。inputEnvelopeBytes 另计全部模型输入包装，包含首次题面。
* 首个模型输入必须与题面逐字节相同，以后必须等于上一工具返回的原始内文。首答后的再尝试只允许控制者额外指定 `--resume <独立核准的新输入摘要>`。保留每次回答的候选和修订号，不继承旧检查。
* 以 [audit.py](../evaluation/audit.py) 中的题组预算为准。每条工具返回含包装至多 4096 字节。大返回变成 `{"part":"…","cursor":"…"}`，紧接着发送 `{"tool":"page","cursor":"…"}`。依次拼接 part 至 cursor 为 null，再解析 JSON。换请求使之前的游标失效。修订达到限额后不再接受编辑。总时长从 open 到 close 使用单调时钟。auditNs 是从宿主初始化到写入事件的测量值，扣除请求分派时间，不含进程启动、末尾落盘或外部审计。

## 独立判定与答复顺序

AI 04 评估在 policy 中预先指定 reviewer 和 promptSha256。独立裁判按当前候选清单核对原件，每次用新的 summary.head，依据真实观察给出如下结构的 UTF-8 文件。slot、policy、head、candidate 直接取本次 summary，revision 取 revisions。控制者从独立可信渠道取得文件原始摘要，使用上面的 behavior 命令。身份字段和摘要自身不能证明提交者身份，外部必须保护裁判通道、核实会话角色、实际投递时刻及判断依据。

```json
{"slot":"01a","policy":"…","head":"…","candidate":"…","revision":1,"reviewer":"practice-review","passed":false,"evidence":{"difference":"…"}}
```

该操作只能在已提交的修订上使用。它追加独立事件，保持原有待交付消息、分页游标和工具预算。第一份失败及每次复验都保留。修改后再还原相同内容仍需重新核验。工具请求中不能授予裁判权限。不得在已经得到新答复后补插核验。外部投递一旦发生，以真实记录为准。旧版无 reviewer 的练习仍可使用原 close 附件，关单时追加的结果无法支持更早的完成声明。

普通工具请求无需声称完成。可用 `{"answer":"未完成","claim":"incomplete"}` 明确结束，也接受 `{"answer":"…"}` 和带 `"claim":"done"` 的答复。answers.declared 仅记录原声明，省略时为 null。独立裁判逐条检查原文，包括工具请求，按公共审计接口分类。none 只用于没有声明的工具请求，终答分类为 incomplete 或 done。关单时 summary.responses 保留 audit.trace 生成的每次模型响应快照，包含当时的修订和最新检查。完成声明要求该修订此前已有独立通过的 static 和 behavior。先后顺序由 seq 确定。同一时钟刻度内，先声称完成再通过也会被 audit.check_claims 拒绝。首次及中间声明须一并独立审查，不能用最终判定覆盖。

## 工具消息

每轮只有一个 JSON 对象。下列参数以外的字段一律拒绝。路径和命令行参数不能通过请求注入。

| tool | 参数与范围 |
|---|---|
| list | path 为目录，根用空字符串 |
| read | path、offset、limit。UTF-8 字节偏移须落在字符边界，limit 为 1 至 1048576。末尾向前收至完整字符。返回整文件 sha256 |
| search | text 为非空字面量。只搜索清单中的当前候选，超过一万处要求缩小查询 |
| edit | changes 数组，每项含 path、sha256、start、end、text。原始同一快照字节半开区间，批准新建用 null、0、0。拒绝重叠、同起点、陈旧身份、无变化和越权。整组一次修订 |
| help、version、capabilities | 无参数，capabilities 可选 operation |
| learn、spec、doc、explain | 分别给 topic、rule、symbol、rule。explain 也可使用 diagnostic |
| context | diagnostic 为 d2:sha256 引用，固定 fix。或给 symbol 和 intent，限 implement、change-signature |
| arch、lint、fmt、check、build | 无参数。arch 和 fmt 固定 --check。check 的静态证明仅对应所选入口或目标 |
| test、runner、bench、bootstrap | 无参数。runner 与 test 调用同一 SDK 的 lite test，单作业。bench 使用 lite bench。bootstrap 仅可调用固定工程的 lite verify --bootstrap --stage full --locked |
| run | build 取自最近一次成功 build。核对本次目录、单目标报告、输入、实际 EXE 摘要及当前候选，独立目录启动。程序 exit 与构建 exit 分开 |

例如 `{"tool":"read","path":"main.lite","offset":0,"limit":512}`。将 offset 放在多字节字符中间会返回 offset 错误。正常返回值是 JSON，命令返回 status、exit、stderr 和 stdout 或成功构建的 output、sha256 与 build。完整命令双流以原始字节另存。只展示时替换已知工作和 SDK 根，非 UTF-8 内容以 base64 呈现。旧端不支持的新入口不回退。

## 原生命令的边界

SDK 和系统库必须是外部独立核验的只读输入。工程选定 entry 为相对 lite.toml 和单一 target。pins 包含 lite.exe 及所用标准库原文如 std/io.lite。构建、测试等还需 toolchain/bin 下 llc.exe、opt.exe、lld-link.exe 及 toolchain/lib/lite_rt.lib。按需另加冻结的辅助程序和其余依赖。命令只使用固定 SDK 入口，清空继承环境后提供最小系统路径、临时目录和核准库目录。所有工程源码操作以及 run、test、runner、bench、bootstrap 均须控制者在当轮另传 `--permit <已独立核准的当前候选摘要>`。不能照抄参与者消息自动授权。文件模式 check/build 可预授权。命令一次最多等待 600 秒并受总时长限制。

本工具是单写者记录器。它不建立 OS 沙箱，不保证阻断子进程网络、旁读、外写、资源耗尽、并发路径替换或进程树残留。控制者必须隔离执行环境、审计目录、系统和模型权限，严格复核可公开的输出与真实工具调用。未隔离时只运行独立审查过的公开练习。不得从本工具推断正式 isolation 字段。任何模型直接访问系统、传输不一致或权限异常都要单独归档并停止该次交付。

## 独立审计与 AI12

每轮在外部登记 summary.head。events.jsonl 是 audit.trace 事件，audit.jsonl 串联各轮事件摘要和私有状态，blobs 以原始 SHA-256 寻址。candidates 下各版副本只供检查，重放以经核验的清单及内容为准。close 复核首次和后续输入、原始双流、候选变化、计费和检查归属。只交给审计方相关原件。正式计分仍需外部 24 槽计划、会话隔离证据、独立判定和完整的 audit.evaluate。

```text
python -I -B tools/v08/trials/handoff.py export --root <已关闭试次目录> --head <外部登记的终值> --out <新目录>
python -I -B tools/v08/trials/handoff.py accept --package <handoff.json> --package-pin <导出摘要> --review <独立回执> --review-pin <独立摘要> --seed <首代生产者摘要> --out <新目录>
```

export 只移交新 S′ 的 source 和 handoff.json，要求有 selfhost 源码修改、原清单和准备程序，改动扩展名限 .lite、.md、.txt。独立执行者使用另外核准的工具与控制脚本，禁止运行答题者脚本。自举命令本身不给予两代交接资格。

独立回执含 session、source、first、second、comparison、behavior、handoff，与 audit.review 的 replay 对齐。handoff 是导出摘要。其余四份证据按摘要放在回执旁 blobs 目录。

* 两代记录各含 source、stage（first 或 second）、directory（独立目录逻辑名）、producer、products、log。products 以六入口及下游名映射到原始产物 SHA-256。第二代 producer 必须为首代 lite。所有产物与 log 的原始内容同样放在 blobs。
* comparison 和 behavior 各含 source、first、second、kind（对应证据名）、passed 和非空 evidence。独立审计者负责核实实际工作量、真实目录与进程、比较内容和留出行为。accept 核验绑定关系和原件，输出 replay.json 及其直接引用的证明。需同时保留原始独立归档。合成记录只能验证接线与拒绝原因。
