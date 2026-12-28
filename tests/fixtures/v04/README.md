# v0.4.0 三目标历史回归

固定点为 `dd9983c5db0e8f173e668d0f8cc413d4d13be99b`。这里保存 A01 的旧版输入和 A19 的回归对照。新版四目标工程需要重新计数，手写用例单独验收。

## 复查方式

从仓库根目录执行。首条命令要求本地 Git 含上述提交。第二条使用内存中的投影测试比较器的拒绝路径。第三条另需本机的旧包、原始报告和 `target/v05/old` 留存程序。

```powershell
python -I tools/history_v04.py
python -I tests/fixtures/v04/test_history.py
python -I tools/history_v04.py --reports --old
```

- `selfhost/` 的清单、25 个源码文件（185,880 字节，含内嵌标准库模块）、`std/` 和 `tests/` 中列入清单的旧语料按 Git blob 逐字节复查。语料文件保留上版目录约定，供投影或在原提交中重放。独立语料还包含动态生成的输入，原始报告给出完整清单。
- `rust-tests.txt` 按文件列出测试属性行、函数名和分类。Windows 下 `src/fix/fingerprint.rs` 分别由库的 `digest` 和 CLI 的 `fix::fingerprint` 引入。同一测试编入两次，447 处属性对应 379 项常规、69 项原生。这里复核历史数量及来源，未重新联编和运行 448 项测试。
- `inventory.json` 固定旧版程序、八个包、报告、断言范围与回归夹具的摘要或来源。原始数据在本机 `dist/history-0.4.0/`，包含 22 份原报告、425 个旧 Git 文件的 `git.json`、29 份开工资料的 `review.json` 和逐项输出索引 `observations.json`。报告分别检查 877 项词法与 I/O、199 组解析、57 组名称和旧 AI 记录。历史实验的重放与本轮新盲测分开计数。
- `--old` 在新临时目录执行旧反例，运行旧参考程序与样例包中三个原生前端。可选 `--requery` 还会用留存程序再次执行 6,223 条定义查询，耗时较长。所有临时结果写入 `target/v05/history/`。

## 使用位置与目标

旧名称事件 v1 的每个 `deferred` 使用对应 `bindings.jsonl` 一行。位置为逻辑路径与半开 UTF-8 字节区间，保留模块、角色与适用目标。旧版 `lite definition --no-gc --json` 的结果写成原始声明位置、模块及种类，或完整内置操作名。标准模块使用逻辑路径，例如 `std.path` 的 `Text` 在 [1027,1031)。定位时不可省略模块或仅用短名称。

| 查询范围 | 字段声明 | 方法声明 | 内置操作 | 使用位置 |
| --- | ---: | ---: | ---: | ---: |
| lexer | 101 | 0 | 76 | 177 |
| parser | 589 | 560 | 211 | 1,360 |
| resolver | 1,165 | 665 | 449 | 2,279 |
| 三目标合并去重 | 1,249 | 667 | 491 | 2,407 |

旧版实测为 1,288 处读取、1,015 处调用、67 处写入、37 处字段角色。单目标总计 3,816 行，逐目标均与合并结果吻合。留存的 `lite.exe` 与发行包内的 `lite.exe` 摘要不同，两个程序的 2,407 份全目标定义响应逐字节相同。原输出见 `observations/{definition,kit,lexer,parser,resolver}.jsonl`，对应命令、程序摘要和退出码见 `observations.json`。

## 有意改变或必须保留的结论

| 输入 | 旧版实测 | 新版验收要求 |
| --- | --- | --- |
| `a->b`、24 字节的单函数 | 两个独立符号、解析 v2 共 7 个节点 | 相邻箭头为一个符号，旧节点保留原始区间并核对 v3 投影。名称 v1 仍延后依赖接收者类型的成员 |
| `assertions/lists.txt` 和 `controls/two-phase.lite` | `b.Add(b.Count)` 报 E0204 | 稳定的隐式可写接收者允许此读，显式可写实参与重叠移交仍拒绝 |
| `assertions/language.txt`、`assertions/tests.txt` | 具体方法独立泛型 E1001、泛型接口 E0005、接口方法独立泛型 E0005 | 前两项转正，最后一项保留拒绝。错误输入仍要恢复后续声明 |
| `controls/multi.lite` | 调换约束顺序，定义随首个契约变化，实际目标均为 X.Read | 保留两个契约来源，实际调用边去重 |
| `controls/box.lite` | 无关错误 E0104 与错误参数个数 E0109 均令 Get 查询延后 | 无关错误保留合法调用，错误参数保留候选并拒绝执行 |
| `controls/sample.lite`、`inputs.Add(true)` | 首页样例首错 E0005。错误实参令 Add 上下文由 714 增至 167,820 字节，16 KiB 返回 E9001 | 新语法需端到端验证。错误实参保留类型证据，单独按查询 v2 预算检查 |

## 新版两端接入

以下命令供程序就绪后使用。比较器只检查历史位置、两个受影响调用和所需的错误与汇总。完整事件顺序、类型、权限、实例、手写期望和新工程覆盖另验。

```powershell
python -I tools/history_v04.py --reference target/release/checker-reference.exe --checker selfhost/.lite/checker/checker.exe --lite target/release/lite.exe
```

1. 分别检查全部目标与三个单目标。按目标展开 Binding，逐项核对文件、区间、角色以及声明或内置操作，拒绝漏项、重复、错绑和受阻。静态用例与编译器输出分离。
2. 只在 resolver 入口追加 LF、`int UnrelatedError() { return true; }`、LF。旧版全目标查询丢失 995 项，单目标丢失 2,279 项。新版要求所有原位置仍可查，E0104 指向 [1383,1387)，退出 1。传入 `--lite` 还检查损坏的 resolver 构建失败。
3. 在 `src/semantics/source/order.lite` 将 `Before(string a,` 等长改为 `Before(bool   a,`。偏移 66、114、151、213 的四处访问应受阻，报告 E0108。其余绑定保留，包括第二个参数的同名访问。两次 Before 调用无效，首个参数在 [666,676) 和 [830,842) 报 E0104。避免直接复用旧快照通过回归。

两项错误变体都检查合并结果和 resolver 单目标。保留临时源码、命令、退出码和两个标准流，失败时查看对应目录下的 `first-difference.txt`。
