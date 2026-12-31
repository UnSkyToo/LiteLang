# 原生测试的开发验证

从仓库根目录运行。把 `lite` 指向包含测试计划、同版标准库和 runner 的开发 SDK。这个工程包含两个故意失败的测试。

```text
lite test --project tests/v08/unit/lite.toml --list --json
lite test --project tests/v08/unit/lite.toml --exact probe/data/ByteLength/chinese --jobs 1
lite test --project tests/v08/unit/lite.toml --exact probe/data/RequireStops --jobs 1
lite test --project tests/v08/unit/lite.toml --exact probe/data/UnexpectedThrow --jobs 1
```

第一条应列出 8 项，第二条核对中文的 UTF-8 字节长度。第三条只应在前提处失败，后续索引不能执行。第四条应把未处理的错误交给运行器。单例程序的退出码依次为 0、1、2。运行器另有整轮退出码。

## 文件与权限

- `lite.test.toml` 的 `[test]` 指定一个独立根和一个产品目标。只接受已登记文件。路径相对于测试根，使用小写 ASCII 名、数字、下划线、点和正斜线。文件放在对应节名的目录内。注册 `[unit]` 文件必须给出当前产品闭包中的模块。只在生成的测试工程中把该文件加入该模块。
- `[integration]`、`[regression]`、`[bench]` 和 `[support]` 映射到独立模块。跨模块只允许公开接口。`[support]` 只能提供普通辅助声明。未登记的 `fixtures/excluded.lite` 含非法语法，用来检出误收。
- 注册项不得使用 `std`、`std.*`、`utentry`。产品入口在生成副本中等宽改为 `UtM0`，以便另建 `Main`。若与现有名称冲突，检查失败。测试程序使用独立的构建目录，保存原始输入、派生源文件及构建报告。列举只在内存中进行解析、绑定和检查，不启动用例。
- `[resources]` 中登记资源名并赋值 `"shared"`。星号表示独占。`[retry]` 中按完整 ID 逐项赋值 `"safe"`，调用方须先确认重复执行不会重复产生不可逆副作用。
- 具名行只接受字面量，负整数也可用。静态计划用项目、模块、函数与可选行名标识。改动其他行不会重编号。每次执行新建 Context，断言只读借用实参，失败记录最多输出 1024 个 UTF-8 字节。发现与生成会为剪裁后的测试声明、入口和断言来源创建独立文本。

## 定向复验

将 `$sdk` 设为开发 SDK 的绝对目录。

```powershell
./tools/v08/unit/verify.ps1 -Lite "$sdk/lite.exe" -PlanOnly
./tools/v08/unit/verify.ps1 -Lite "$sdk/lite.exe" -Compiler
```

第一条检查正例、非法声明、权限、参数、重名、资源和稳定身份。第二条还编译普通产品与测试工程，检查一次求值、同名方法、预期失败和 14 项编译器回归。原生编译使用开发队列和单作业。运行目录为 `target/v08/UT/verify/<运行号>`。这两条命令是外部开发验证，日常测试不依赖 PowerShell。
