# 从入口诊断到实际退出码

先读[离线入口](../../knowledge/bootstrap.md)，按 SDK 路径选定工具。下面的 PowerShell 7 命令从**开发包根目录**开始，在新建的空目录中工作。全程使用同一个工具、文件名和 `--no-gc` 设置。

```powershell
$lite = (Resolve-Path ./lite.exe).Path
& $lite --help
& $lite --version
& $lite capabilities --json
$reply = & $lite learn --topic first-program --json | ConvertFrom-Json
if ($LASTEXITCODE -or !$reply.ok -or $reply.records.Count -ne 1) { throw "missing lesson" }
$lesson = $reply.records[0]
$work = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid()))
Push-Location $work.FullName
try {
    [IO.File]::WriteAllText("$work/main.lite", $lesson.negative.source)
    $report = & $lite check main.lite --no-gc --json --json-version 2 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 1 -or $report.diagnostics_total -ne 1 -or $report.diagnostics[0].code -ne "E0102") { throw "expected invalid entry" }
    $ref = $report.diagnostics[0].diagnostic_ref
    & $lite explain main.lite --no-gc --diagnostic $ref --json
    if ($LASTEXITCODE -ne 1) { throw "expected source error" }
    & $lite context main.lite --no-gc --intent fix --diagnostic $ref --max-bytes 8192 --json
    if ($LASTEXITCODE -ne 1) { throw "expected source error" }
    [IO.File]::WriteAllText("$work/main.lite", $lesson.positive.source)
    $check = & $lite check main.lite --no-gc --json --json-version 2 | ConvertFrom-Json
    if ($LASTEXITCODE -or !$check.ok -or !$check.coverage.complete) { throw "check failed" }
    $build = & $lite build main.lite --no-gc --jobs 1 --no-cache --linker lld --json | ConvertFrom-Json
    if ($LASTEXITCODE -or !$build.ok -or $build.publication -ne "published" -or !$build.output) { throw "build failed" }
    & $build.output
    if ($LASTEXITCODE -ne 42) { throw "expected 42" }
} finally { Pop-Location }
```

[反例](../../knowledge/examples/first-program.fail.lite)把入口写成了 `void Main()`。两次查询应指向同一条 E0102，主区间为 [5,9)，对应 Main。[修复](../../knowledge/examples/first-program.lite)选择返回整数，40 加 2 产生可观察的退出码。退出 42 是这个程序的约定。标准输出和错误输出都应为空。编辑前的诊断引用随即失效，后续问题从新检查返回的引用开始。若把 2 改为 1，静态检查仍应通过，最终断言会发现错误。

## 从其他语言迁移

- 只读绑定不能授权修改。对比 `lite spec bindings.write --json`，有意让修改可见时用 var。若传入副本，调用者仍观察到原值。
- 文本的字节长度和字符数可能不同。按 `lite learn --topic unicode --json` 选择单位，避免将字节偏移当作字符序号。
- 二进制读取失败时保留零的含义。参考[读取示例](../../knowledge/examples/binary-io.lite)，先匹配成功和失败。−1 是这个调用者的选择。把它改成 0 后，程序仍能正常退出，输出却从 `16961 -1` 变成 `16961 0`。分别核对退出码和输出。
