# Agent Protocol V1 与候选修改

**已批准的实施范围** · [总览](README.md) · [维护策略](quality.md) · [六目标验收](acceptance.md)

## 一个操作，多种入口

CLI、Agent 和未来的开发服务共用操作注册表、Workspace、Compiler Core 与验证执行器。Agent V1 是一次性本地请求与可复核记录。模型决定需求取舍，工具给出事实与必要验证。MCP、LSP 或账户服务不能成为日常路径前提。

| 候选入口 | 首批操作与输入 | 结果和效果 |
|---|---|---|
| `lite capabilities --json`、`--operation <id>` | 工具链、平台、操作与支持的协议版本 | 返回输入输出 Schema、示例、预算、分页、批量、取消和副作用。只读，不隐式安装工具 |
| `lite context --intent implement`、`--intent fix` | 入口或项目与目标、符号或诊断引用 | 实际可见签名、构造与借用权限、调用者、错误出口、附近示例。复用现有 change-signature 与 query 批量入口 |
| `lite agent plan --request task.json` | `task.plan`，意图、范围、保护要求、预算 | 可解释的工作顺序、依赖、必需检查、阻塞项与后续查询。只读 |
| `lite impact --patch …` | `change.analyze`，入口或项目、目标、已有 ChangeSet v1 | 只读内存候选，比较原版与候选。静态检查不执行程序 |
| `lite agent verify --request verification.json` | `task.verify`，基线、候选、验证配置、独立输入 | 依指定范围编译、运行和收集证据，默认不写源码。没有执行授权时如实报告受阻 |
| `lite agent report <run-id> --json` | `task.report`，已有运行身份 | 只读呈现已执行项、缺口、第一处差异、重放入口和当前性。缺少材料独立报告 |

读取报告时，先在本次 `lite agent verify` 的原始响应顶层取得 `runId`，再在同一工作目录调用 `lite agent report`。能力查询示例中连续的 64 个零只展示参数形状。空目录没有这次运行的记录，照抄占位值会失败。报告不授予修改权限。

每个操作单列 `supported`（版本实现）、`available`（环境齐全）、`permitted`（调用范围允许）与 `ready`（前提就绪）。如构建缺 SDK，仍可做静态查询。注册描述由同一份声明生成帮助和 Schema，示例必须能按 Schema 校验。新字段只在协商过的协议公开。原 [CLI v1、显式 v2、批量与受控修改](../v0.7.0/integration.md) 保持原行为。`--json` 不自动切换 Agent 协议。

## 请求与返回示意

```json
{
  "schema": "lite.task/1",
  "requestId": "scanner-01",
  "operation": "task.plan",
  "intent": "change-signature",
  "project": "selfhost/lite.toml",
  "targets": "all",
  "subject": "syntax.scanner.Next",
  "constraints": {"preserveBehavior": true, "allowPublicChange": false},
  "budget": {"maxResponseBytes": 4096}
}
```

如果计划直接修改公开签名，应指出与限制冲突。下面是改名预览在紧预算下的候选响应摘录。标识、字节数和覆盖范围由实际运行产生。

```json
{
  "schema": "lite.agent/1",
  "requestId": "rename-preview-01",
  "operation": "change.rename",
  "status": "completed",
  "workspace": {"view": "disk", "snapshot": "<base>"},
  "coverage": {"scope": "project", "complete": true},
  "page": {"returned": 8, "total": 8, "truncated": false},
  "result": {
    "changeSetComplete": false,
    "externalCallers": "unverified",
    "writeEligible": false,
    "blockedBy": ["complete_plan_required", "public_confirmation_required"]
  },
  "verification": {"behavior": "not_run"},
  "nextActions": [
    {"operation": "change.rename", "arguments": {"mode": "preview", "detail": "full"}}
  ]
}
```

正式响应需携带已选目标、工具链与规则身份、来源、`resolution`、必要诊断、工作量和分页，不得伪造例中的具体数字。`nextActions` 引用当前请求的可复用选择条件，执行时重新解析并检查参数、范围与权限。不能直接运行响应、文档或项目附带的 Shell 字符串。

| 相互独立的事实 | 必须能区分 |
|---|---|
| 请求与目标 | 命令完成、目标唯一、声明歧义、目标不存在 |
| 分析范围 | 单入口、单目标、项目全目标、受阻范围和工程外消费者 |
| 事实可靠性 | known、error、blocked、unchecked |
| 本页与完整计划 | 已展示多少、是否有续页、是否返回完整 ChangeSet、是否有计划身份 |
| 验证与写入 | 基线错误、候选静态检查、构建、执行、期望核对、已应用、发布后清理结果 |

## 预算和事件

- 源位置采用原始 UTF-8 字节、左闭右开。`--max-bytes` 计整个序列化响应和末尾 LF。按完整条目分页。预算不足给最小需求或明确超限错误，不能输出半个 JSON。游标绑定快照、目标、版本、选择、排序和预算。原条件续页，改变条件从头查询。
- 默认先给结论、调用义务、受阻项、风险和索引，再按意图展开。紧预算优先给完整事实的引用。`coverage.complete` 只适用于已选范围。`page.truncated=false` 也不证明持有完整可复核计划。记录累计字节与请求次数，跨命令总预算和恢复属 X11。
- [三问样例](../../../examples/questions.json)在 v0.7.0 的一次讨论期复查共 55 个计量项。单次 2 KiB 预算需 20 页共 39,382 字节，4 KiB 需 4 页共 14,572 字节，完整输出 9,912 字节。按任务比较总成本，不把这些版本相关的字节数写死为新标准。
- 单响应为 UTF-8 JSON，长执行可选 JSONL，事件至少有协议、请求、运行、递增序号、事件种类、可选用例与尝试、最终汇总。日志独立，用户程序输出作为有界附件。缺失、重复、错序、截断或无终止记录都不能形成完整通过。
- 退出码沿用 0、1、2 表示满足本请求、源码或验证要求未满足、参数或工具故障等。保留旧命令各自契约。用户程序退出码、超时、取消、验证阶段和来源另列。不能以进程退出 0 推断 API 兼容。

## 从候选到交付

```text
取基线 S0 与旧要求 T0 → 产生 ChangeSet → 冻结候选 S1
→ 重查相关目标和未编辑调用点 → 独立输出目录构建 S1
→ 对照 T0 与新增 T1 → 汇总首差与覆盖 → 获准时重新核对并应用 → 回读与再验证
```

[ChangeSet v1](../v0.4.0/context.md)沿用 `base_snapshot / files[].file / original_fingerprint / edits[].{start,end,replacement,group}`。保留原始字节条件和互斥组。缺文件、越界、分割字符、依赖被替换、冲突和身份不完整均拒绝。不把任意外部 patch 转成通用写盘操作。

1. **Quick** 复查声明、名称、类型、所有权和直接影响。明确未运行的项。
2. **Standard** 再做相关全目标检查、公开面与架构规则、fmt、Lint、回归和必要文档测试。X04 的预测只改变执行顺序，仍完成应执行的全集。
3. **Full** 再做项目全部必需用例、旧客户端、原生行为、配置矩阵和性能对照。自举项目的正式交接另执行 [Bootstrap](integration.md) 全流程，不把一般 full 当成完成自举。

验证请求将基线、候选内容、编辑、目标与配置、工具链、独立判据和策略版本绑定。使用构建响应的 `output / outputs` 与实际摘要，不猜 exe 名称、不运行上代残留。已有 `fix`、`rename` 继续使用各自的完整复查和受控写入。其他 AI 补丁由已授权宿主应用核验过的确切内容，写后重查。不存在隐含的 `--apply`。跨会话传递报告不转交写权限。

读、提案、编译、运行、写入和对外操作分开。权限来自当前宿主及任务授权。操作清单、计划标识、历史回执和分页结果均不能扩大权限。未满足时返回缺少的条件，禁止自动降级验证、更新旧断言、放宽预算或永久开启公开修改。M5 不交付后台服务、任意命令执行和模型托管。
