# 工具链锁、模块来源与版本解析对照

**Windows x64，v0.6.0@5593cf4 实测。** 在独立临时目录使用正式开发包、外部摘要检查和两套本地包管理工具。未修改编译器、正式包或项目依赖。LiteLang 的[包管理设计](../design/v0.7.0/packages.md)尚未实施。以下没有测试线上仓库、签名、网络隔离或完整离线交付。

## 1. 同一套工具能构建不同的源码

使用开发包的 `lite.exe`、`native.exe`、随包工具和机器上的 MSVC 14.52.37025、Windows SDK 10.0.26100.0 链接库。开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。在单独的工程目录写入以下三个文件。全部为 UTF-8、无 BOM、LF 结尾。

`lite.toml`

```toml
[project]
name = "demo"
source = "src"

[targets]
app = "app"
```

`src/app/main.lite`

```lite
import lib.value;
int Main() { return value.Read(); }
```

`src/lib/value/value.lite`

```lite
pub int Read() { return 42; }
```

从临时工程根目录运行。下面的命令用可执行文件名简写，实验使用解压包的完整路径。显式设置 `LITE_TOOLCHAIN` 指向随包工具，`LIB` 指向上述本机库。只制锁一次，前后核对原始字节。每次成功仅执行 JSON 中本轮生成的 `output`，检查退出码与标准流。失败不运行旧产物。

```powershell
lite.exe toolchain lock --project lite.toml --linker lld --json
lite.exe build --project lite.toml --target app --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
native.exe build --project lite.toml --target app --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

| 输入 | lite.exe | native.exe |
| --- | --- | --- |
| 原始源码 | 构建成功，程序退出 42 | 构建成功，程序退出 42 |
| 只将 42 改为 41，文件等长 | 构建成功，程序退出 41 | 构建成功，程序退出 41 |
| 复制清单、入口和锁，模块只放在 `vendor/lib/value/value.lite` | 构建退出 1，E0601 | 构建退出 1，E0601 |
| 在上例同时补回 src 内的模块，在清单末尾另起一段加入 `[dependencies]` 和 `value = "1.0.0"` | 退出 2，E9001 | 退出 2，native.configuration |
| 原工程经外部检查恢复原始字节 | 构建成功，程序退出 42 | 构建成功，程序退出 42 |

缺失模块两端都定位到入口文件 `[7,16)` 的 `lib.value`。未知表从清单字节 63 开始。三个成功用例两端程序的标准输出和错误流均为空。工具链锁摘要不变。每端的工程快照及程序摘要在改动时变化，在恢复时回到初始值。下表只列 SHA-256 前 16 个十六进制字符，实际比较完整摘要。

| 产物 | 原始 | 等长替换 | 恢复 |
| --- | --- | --- | --- |
| 种子入口生成的 exe | `7a2aef245905fc8e` | `0de46cd6defc9238` | `7a2aef245905fc8e` |
| 原生入口生成的 exe | `7b11f83a85ea2a13` | `c22d53cadc12ef33` | `7b11f83a85ea2a13` |

外部检查只模拟固定一个文件。预先记录原件的 SHA-256 `8fe4829d693130eb67f58e41fecbf3ac283abaeb7da2875b8d4edf64173f458b`。读取临时 `cache/value/1.0.0/value.lite` 后检查同一份内存字节。缺文件、内容为 41 均在外部停止，只有原件被写回临时工程并构建。这不能验证发布者、包内文件集合或跨包隔离。实际包管理须另做受控加载，避免第三方源码进入本地模块的私有作用域。

## 2. 用相同依赖图比较 NuGet 与 Cargo

在两个独立临时目录手工生成仅含元数据和空占位文件的包。根项目精确依赖 Reader 1.0.0 和 Errors 1.0.0。Reader 要求 Text 在 `[1.3.0,2.0.0)`，Errors 要求 `[1.5.0,2.0.0)`。冲突用例改用 Errors 2.0.0，要求 `[2.0.0,3.0.0)`。候选版本为 `1.3.0`、`1.5.0`、`1.8.0`、`1.9.0-beta.1`、`2.0.0`。

| 独立对照 | NuGet，.NET SDK 11.0.101 | Cargo 1.100.1 |
| --- | --- | --- |
| 全部候选，首次解析 | 1.5.0 | 1.8.0 |
| 保持清单和锁不变 | 1.5.0，锁字节相同 | 1.8.0，锁字节相同 |
| 无旧锁，Errors 改为 2.0.0 | NU1107 | 同时选入 1.8.0 和 2.0.0 |

- NuGet 使用 `Trial.Reader`、`Trial.Errors` 和 `Trial.Text`。包中含同名 nuspec 和 `lib/net11.0/_._`。用 `net11.0` 项目、`PackageReference` 方括号精确直接依赖、上表半开区间传递依赖，开启 `RestorePackagesWithLockFile`。清空默认源并仅指定本地目录。对虚构样例关闭联网审计。执行 `dotnet restore`，再加 `--locked-mode`。另有一例保留原锁把 Errors 改为 2.0.0，锁定模式返回 NU1004。
- Cargo 使用 `trial-reader`、`trial-errors` 和 `trial-text`。各目录含 Cargo.toml、空 src/lib.rs 和文件校验清单。用全新 CARGO_HOME，目录源替换 crates.io。直接依赖为等号精确版本，间接要求分别写 `^1.3.0`、`^1.5.0` 和 `^2.0.0`。执行 `cargo metadata --offline --format-version 1`，锁定时加 `--locked`。独立一轮先不放 1.8.0，锁定 1.5.0 后再放入 1.8.0。锁定查询仍为 1.5.0，`cargo update -p trial-text --offline` 后变为 1.8.0。
- 这里比较的是解析结果，没有编译这些虚构依赖。本机未找到 Go 命令，Go 的对照来自[官方 MVS 说明](https://go.dev/ref/mod#minimal-version-selection)。Go 的普通 require 只表达最低版本，不能把上表的区间原样移植。

本地摘要记录在 `dist/planning/v0.7.0/` 的 `package-lock-boundary.json`、`package-nuget-resolution.json`、`package-cargo-fresh.json` 和 `package-cargo-resolution.json`。记录不随正式包发布。复查时应保持所选版本、错误类别与同一入口内的比较关系。不同工具链生成的程序摘要不要求相同。

[已有构建约定](../design/v0.6.0/integration.md) · [包管理设计](../design/v0.7.0/packages.md) · [文档索引](../README.md)
