# K 线离线复核

使用 PowerShell 7.4 以上，保持原始重定向字节。只接受已经独立核验的开发包。在未发布的独立 SDK 布置目录运行下列步骤，正式包由 BOOT 操作。以同代根目录的 lite.exe 和 std/binary.lite，配套 docs/spec、docs/guide、knowledge、docs/examples 及 examples/docs。交叉树示例另需 D 线的三份编译器源码及发行清单。生成物 knowledge/manifest.json 不放入源码输入 S。

```powershell
$kit = (Resolve-Path $kit).Path
$index = Join-Path $kit knowledge/manifest.json
if (Test-Path -LiteralPath $index) { throw "use a fresh staging directory" }
& "$kit/lite.exe" learn --export --json > $index
if ($LASTEXITCODE) { throw "export failed" }
& "$kit/lite.exe" learn --index --json
if ($LASTEXITCODE) { throw "index mismatch" }
```

C2、C3 各自生成，在独立目录比较原始索引字节。索引包含同代 lite.exe 和公开资料的 SHA-256，包含全部 18 个规则和 8 个 D 线用例。修改 D 的已核准示例清单后，须分别复核知识索引与文档执行器内的清单摘要、身份、模式和独立判据。索引不能替代发行清单。查询用固定路径逐项重建并核对全部资料，每次读取的单份文本上限 1 MiB，包含执行器摘要核验成本。正文或位置变化均使旧索引失效，同签名实现变化仍需重跑行为。脚本仅作外部验证，日常导出和查询由 LiteLang 实现。

## 从单独解压的 SDK 复验

在仓库根运行。将 $kit 设为已单独解压的 SDK 目录，$run 取新的运行号。脚本只在目标目录写入测试材料，保留首次错误和实际输出。需要提交给 G 的是同一版本的输入、预期、实际结果和首次差异。测试用临时 SDK 副本会故意留下损坏的附件，不得用于执行或发布。

```powershell
$run = [guid]::NewGuid().ToString('N')
& ./tests/v08/knowledge/replay.ps1 -Kit $kit -Destination "target/v08/K/replay/$run"
& ./tools/v08/knowledge/verify.ps1 -Kit $kit -Destination "target/v08/K/verify/$run"
& ./tools/v08/knowledge/compare.ps1 -Kit $kit -Destination "target/v08/K/x10/$run"
```

- replay 使用独立保存的 [oracle.json](../../../tests/v08/knowledge/oracle.json)，核对 18 份完整静态检查、18 条精确反例、构建报告和运行结果。仅检查可传 `-CheckOnly`。开发时 `-Seed` 配合正式 C0，只读仓库中的公共资料并排除新版测试声明。
- verify 覆盖帮助、能力、精确查询、预算、错误修复、陈旧引用、报告产物、文档执行、缺附件、失效与迁移。开发时加 `-ProbeCompiler PATH` 可用独立 C0 检验学习流程，此时 $kit 为只含知识命令的探针包，跳过帮助、能力及 D 的执行，不计作正式 A39/A40。正式验证另记进程、文件和网络审计。
- compare 执行 X10 公开资料对照。每题每组 4,096 字节预算，A 取普通规则表相关行及其完整正反例，B 取包含同样源码的 learn 响应，另导出转义后的静态 HTML。只比较原始资料大小、源码一致性与是否包含完整迁移提示。增量变化由 verify 在完整重建后比较逐项摘要，拒绝复用旧行为结论。检索耗费不等于阅读难度。未开展会话试验，首答、修订与成功率均留空。
