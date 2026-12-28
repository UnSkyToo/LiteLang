# 名称解析与驻留成本

在仓库根目录用 Windows x64、Python 3.11 以上、MSVC x64 和已配好 LLVM 的编译器运行。

```powershell
python -I tests/v04_perf/test_bench.py
python -I tools/resolver_bench.py --lite target/release/lite.exe --project selfhost/lite.toml --out target/resolver-cost.json
```

第一条只检查语料、计数与故障检测。第二条从源码构建，工作副本在报告同级的临时目录。可用 `--package` 和 `--samples` 指定本次发布的两个 ZIP，记录大小和摘要。未指定时 `release_archives` 为空。报告中的 `standalone_zip_bytes` 只包含一个 resolver.exe。

## 怎样读报告

- `v03` 保留 b9da20f 的六份源码原始字节。按文件主名各建一个目录，lexer 和 parser 为独立目标，保留原导入。两组工程都由同一个新版 resolver 和它内嵌的标准库分析。它们用于比较输入规模和输出成本，不能据此推断旧版工具的运行速度。
- `selfhost` 使用所给清单及 src 下的 LiteLang 文件。输入字节数只统计工程源码，名称阶段的 Summary 还包括实际载入的标准模块。完整事件与 `--count-only` 的 Summary 必须一致。各次运行与探针版的 stdout 摘要必须完全相同。
- 每个程序先独立构建探针版，再预热一次、在新目录构建五次。每条路径各预热一次、计时 21 次，轮换顺序。进程耗时包括启动、文件操作、重定向输出和退出。工作集是整个进程的峰值。分配次数与运行库显式复制的文本字节数来自单独的探针运行，要求退出时存活分配为零。
- [驻留程序](bench.lite)按文件解析源码，遍历可达 Name 节点。建树区间只包围 Parse。做完遍历后释放该树，保留已有的 Data 字符串。字符串策略每次另存一份文本，逐文件与项目策略调用真实 Pool.InternView。三者都保留每次出现的键和逐文件首次出现位置的字典，所有表同时存活后再反向逐文件查表。查表含逐次验证。原解析器已经复制的文本计在建树阶段。
- [计时探针](intervals.c)只替换驻留程序的 io.obj，保留生成的 program.obj。报告按 tree、build、lookup 汇总各区间，不含收尾析构。时间含边界调用。任何查表分配或文本复制都会使验证失败。
- `unique` 含六份生成源码中的 6,091 个不同函数名，与旧样本的 Name 总数相同。即使文本完全不重复，驻留表仍需分配存储。应结合耗时、分配次数和工作集判断代价。
- `identity_checks` 运行 [A13 身份检查](../v04_names/identity.lite)和[视图检查](../v04_names/views.lite)。零命中对照只在副本中把 4096 换成 0。两份动态来源离开作用域后须能反查名字，两次运行的分配次数与复制量必须一致。
