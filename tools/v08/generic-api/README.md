# 开放接口的 API 与实例效果对照

[最小输入](../../../tests/v08/generic-api/open.lite)只有一个公开接口和一个约束泛型函数，没有 Main。调用 `lite api open.lite --no-gc --json` 时，Read 的 `conditional_effects` 包含 `Source.Read`。这里的 `requires_gc=false` 只说明已知部分没有追踪 GC 依赖，调用者仍需按实际提供者复核。`checker --library` 的类型事件保留有效 Call 和契约来源，没有具体 dispatch 边。Effects 仍为 blocked，Summary 为 error、零诊断、退出 1。这与[类型事件](../../../tests/checker/protocol.md)中的成员绑定计数分开。

库模式下，检查器只对替换后仍为类型参数的接口调用保留开放效果。已知的契约名由现有 API 视图投影。定义处检查、实例化、GC 路径和函数值分析继续使用原有实现。这个调整不增加用户程序的复制、分配或运行时分派。

- [同一处调用](../../../tests/v08/generic-api/mixed.lite)同时有开放和具体实例。只有 Local 对应一条实际分派边。[换成需要 GC 的实现](../../../tests/v08/generic-api/mixed-gc.lite)必须在共享分配处报 E0501。
- [外部函数值](../../../tests/v08/generic-api/callback.lite)及[接口返回的函数值](../../../tests/v08/generic-api/returned.lite)仍要检查。在 `--no-gc` 下，未知间接调用在 `f()` 处报 E0501。只取址的代码也必须满足链接要求。
- [多契约](../../../tests/v08/generic-api/multi.lite)、[所属类型参数](../../../tests/v08/generic-api/owner.lite)和[跨函数转发](../../../tests/v08/generic-api/forwarded.lite)分别核对所有来源、方法和已知 stdout 效果。标准模块按同一规则检查。

## 重放

在仓库根用 PowerShell 7 执行。Before 选修复前的同版候选包，Kit 选修复后的完整包，两个目录均包含 lite、checker、native 和对应工具链。程序模式三例在普通与严格配置下逐行比对所有检查事件。整包模式另在两个空目录生成同一正常程序的 LLVM IR，分别核对文件与构建报告摘要，再比较两份 IR。

```powershell
$out = 'target/v08/N/generic-verify/' + [guid]::NewGuid().ToString('N')
./tools/v08/generic-api/verify.ps1 -Kit C:/kits/after -Before C:/kits/before -Out $out
```

仅开发检查可用 `-Probe <probe.exe>` 替代 `-Kit`。将 [probe/main.lite](probe/main.lite) 放入临时 selfhost 源码副本的 src/probe 目录，在副本 lite.toml 的 targets 下加 `probe = "probe"`，用正式 C0 单独构建。该入口直接调用 inspect.Run 和 check.Run，复用同一份内嵌标准库。此模式记录 `ir=null`，不代表已经验证原生产物。

历史对照可加 `-SeedKit <正式 v0.7.0 包>` 和 `-RustDir target/debug`。两者只复核最小输入，保留 C0 的 E0108 和严格模式 E0501，以及 Rust API 的条件效果与独立 checker 的受阻状态。Rust 参考未参与候选的编译或分析。
