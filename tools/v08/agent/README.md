# Agent 本地验收

从仓库根调用 PowerShell 7 的定向脚本。运行号必须为新名称。脚本将公开样例复制到 `target/v08/AG/replay/<运行号>/input`，只在该副本验证改名、写后回读和中途失败的回滚。每条命令的原始双流与退出码、独立断言和首次差异由同目录的编号文件与 `record.json` 保存。

```powershell
./tools/v08/agent/verify.ps1 -Lite $lite -Run baseline -Legacy
./tools/v08/agent/verify.ps1 -Lite $lite -Run candidate -Extended -Native -Scanner selfhost/lite.toml
./tools/v08/agent/recovery.ps1 -Lite $lite -Run concurrent
```

第一条只测 v0.7.0 公共契约。第二条要求完整的 v0.8.0 路由和可链接的 SDK。仅在允许执行公开测试程序时指定 `-Native`。`-Scanner` 只读六目标清单，不在编译器源码中应用改名。独立样例固定两名调用者、三个改动区间和退出码 3、5。无文档附件及无性能判据的样例不提供整版验证结论。

第三条在 `target/v08/AG/recovery/<运行号>` 创建独立副本。它阻止替换第二个文件，在第一个文件已改名后写入一条外部编辑，要求编译器退出 2、保留外部编辑和三份可核对的恢复备份。如果未赶上并发编辑窗口，脚本报告未完成，保留当次结果。

## 协商与预览

```powershell
lite capabilities --operation task.plan --json
lite rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --protocol agent/1 --max-bytes 4096
lite query --batch examples/questions.json --protocol agent/1 --max-bytes 2048
```

`--protocol agent/1` 与 `--json-version` 互斥。按同一命令加 `--cursor TOKEN` 续页。以 `page.start`、`returned` 和 `total` 检查是否连续，批量问题按 id 合并数组及完整字段。预算包含最终 LF。预览总是 `writeEligible=false`。只有完整回答携带 `changeset` 和 `plan_id`。需要写入时，仍走受控的旧命令和公开变更许可检查。

## 验证

在公开样例的副本中执行 `lite agent plan --request plan.json`。请求限制公开变更，应报告冲突并退出 1。以 `lite rename --project lite.toml --all-targets --symbol sample.Next --to Advance --protocol agent/1` 取得当前快照和完整 ChangeSet。把 `result.changeset` 单独存为 `patch.json`，用响应中的 `workspace.snapshot` 替换下例的占位值。

```json
{
  "schema": "lite.task/1",
  "operation": "task.verify",
  "requestId": "preview-check",
  "project": "lite.toml",
  "targets": "all",
  "baseline": "sha256:BASE",
  "patch": "patch.json",
  "profile": "quick",
  "expected": "expected.json"
}
```

- `lite agent verify --request verify.json` 在内存中检查基线、候选和各目标。Quick 不运行程序。请求文件中的路径相对当前目录，不得越界或经重解析点。验证在 `.lite/agent` 中保存记录。
- `standard` 需要宿主显式传入 `--allow-build` 和 `--allow-run` 才能完成原生核验。测试程序以当前用户权限运行，隔离工作目录不提供系统沙箱。`expected.json` 按目标固定退出码、标准输出和错误输出的 UTF-8 原始字节。可加 `docs` 字符串数组指定 SDK 受信文档用例。公开改名虽能通过两个退出码，仍会触发 API 比较失败。
- `full` 另建 release 目录并以原版入口模块复查客户端。性能比较需要项目测试注册、合格的基准、配套 SDK 与独占计时环境。用 `benchFiles` 列出需要补充冻结的已注册基准相对路径。无法取得充分证据时返回缺口。Full 不替代自举。
- 使用 `--jsonl` 时按同一运行身份读取 start、verification 和 summary 三条事件。缺失、重复或顺序不符须拒绝。用 `lite agent report RUN --json` 重算候选绑定。旧记录只供复查，不能授予执行或写入权限。

## X11 实验

`agent compare --request FILE --editor-version V` 接受 `lite.session/1` 对象，包含 `requestId`、`runs`、`editorVersion` 和 `maxTotalBytes`。最多 16 个独立报告必须对应同一基线。用 `agent resume ID --editor-version V` 复查当前性。成功返回累计扣减预算，账本只适用于可信本地目录。编辑器版本由宿主提供，无常驻服务。

`agent mcp --request FILE` 只做本地文件上的 JSON-RPC 对照。支持 `tools/list` 和 `tools/call` 的只读 `task.plan`，不启动监听器，不执行任意命令。
