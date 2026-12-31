# M 线定向复查

从仓库根执行。$lite 指向含 quality.Run 的本代 lite.exe，$sdk 指向同版 SDK 根。前两条检查冻结的正式包自举工程并对照每个目标，第三条检查本代工程，第四条单列 X04、X12。需要 PowerShell 7.4 或更高版本，原生对照需要 MSVC 和 Windows SDK。

```powershell
$run = [guid]::NewGuid().ToString('N')
./tools/v08/quality/verify.ps1 -Tool $lite -Kit target/v08/BOOT/recover/01/C0 -Native -Run $run
./tools/v08/quality/targets.ps1 -Kit target/v08/BOOT/recover/01/C0 -InputRun $run
./tools/v08/quality/verify.ps1 -Tool $lite -Kit $sdk -Project selfhost -Native
./tools/v08/quality/extra.ps1 -Tool $lite -Kit $sdk
```

每次在 target/v08/M 下的 verify、targets 或 extra 中生成独立子目录。targets.ps1 只读取指定成功运行的副本和报告，使用相同 Kit 的 deps、check 和 checker --count-only 单独核对六个入口，按位置合并旧消费者诊断。record.json 保留命令、执行者摘要、预期、返回码和首次失败。文件与报告在同一目录。脚本只写副本。未给 -Native 时不构建、运行四个 lexer。原生输出按原始字节比较，输入 EF BB BF 34 32。旧源码诊断在单个 lexer 和六目标合查分别计数。只有正式包原件适用 oracle.json 的历史数量。

## 命令与解释

```powershell
lite arch --check --project selfhost/lite.toml --json
lite diff --base old/lite.toml --project new/lite.toml --json
lite api --compare old/lite.toml --project new/lite.toml --json
lite arch --check --base old/lite.toml --project new/lite.toml --json
lite quality --compare old/lite.toml --project new/lite.toml --json
```

四个入口只读，默认读取当前目录的 lite.toml 和全部目标。显式 --all-targets 具有相同含义。输入必须是可复查的工程清单和源码。两个工程均由当前分析器及其内嵌标准库打开。status 为 tool_error 时退出 2。源码错误、架构禁项、政策变化、缺失验证或 api 发现已有公开声明变化时退出 1。退出 0 只表示所请求的静态检查通过。

lite.quality/1 的 inventory 按合查枚举文件摘要、所属目标、缺失模块和检查状态。imports 保留每次绑定及其别名，paths 给出可达路径样例。calls 按目标、源模块、目的模块与调用种类汇总入口可达的实例边，并附调用点。取地址、只因链接保留的调用边和无法解析的调用分别计数。publicTypes 记录外部模块出现在公开类型中的位置。findings 给出具体受禁路径。所有文件坐标都是 UTF-8 字节半开区间。

changes 中的 api 记录包含接收者、参数、泛型、构造、枚举顺序、错误责任和注解。比较时以模块、所属类型和声明名定位，歧义单列。未编辑使用点按文件和相同字节前缀、后缀匹配。编辑区间内部不猜测对应关系。editedRegions 记录发生编辑或新增的文件数。移动、重命名可能表现为移除与新增。预测影响取变更文件在两侧所属目标的并集，绝不据此跳测。

例如只改 Default 的函数体仍能保持公开签名。extra.ps1 用未修改的调用者实测退出码变化。quality 列出静态风险与未采集的独立证据，单独调用无法证明运行、资源或性能合格，因此返回 release 为 blocked 和退出码 1。行为、外部消费者、ABI 与协议须分开复查。

## 受保护政策

配置位于清单同级。lite.arch.toml 上限 64 KiB，支持版本 1、整行注释、单行双引号字符串及字符串数组。官方规则始终启用，项目可附加 allow_direct、forbid_transitive、forbid_effects、forbid_public_types 规则。比较时只应用旧版政策。候选对该文件或 lite.quality.toml 的变化单列并阻止通过。没有基线不能授权豁免。

例外按版本、规则、目标、主体、原因逐项匹配，必须提供 owner、justification 和 review。while_present 只可沿用完整基线中已存在的同一违规，expired 表示复查期限已到。删除旧违规后例外失效，任何新违规独立判定。禁新增环不能豁免。配置与正反例见 tools/v08/quality/cases.ps1 和 extra.ps1。
