# 269 项冻结客户端与跨后端复验

两条记录独立保留。第一条在 v0.6.0 和每一代候选上重放同一份 5593cf4 客户端，只将测试二进制的编译期路径变量指向受验程序。第二条从同一份归档重新取出测试源码，只在临时副本增加下列判据，重新编译并运行全部 269 项。原 Cargo 输出与第一条的通过数永不回写。不得以第二条的总数减去或覆盖原失败数。

每条运行核对十组完整用例名的 SHA-256，禁止缺项、重名或 ignored。旧版检查代码中有直接调用 Rust 库的断言，尤其是 native_v05 的两个静态用例；保留其参考性质。它们不证明候选执行过该检查。独立事件、命令和实际构建还须通过各自的语料。

~~~powershell
python -I -B tools/v07/v/run.py old-clients
python -I -B tools/v07/v/run.py clients --bin $C2 --toolchain $Kit
python -I -B tools/v07/v/run.py equivalent --bin $C2 --toolchain $Kit --raw $C2Original
~~~

在 C3 上改用另一套目录和相应的原始记录。$C2Original 是 clients 本次输出目录。equivalent 省略 --raw 时先在本次运行里做原样重放。full 同样先执行原断言。单独指定 --raw 时，只有核对程序摘要、工具链、旧记录双流与身份复查后才能把第二条结果归到该候选。历史试跑可继续分析，身份复查不通过仍会标红。

每个 clients.json 或 original.json 都以组名和用例全名为键，记录首差文件、原行号、错误摘要和原始流位置。trial.diff 展示独立副本全部修改。equivalent.json 与 comparison.json 给出第二条每个程序的结果及两条记录并列对照。各组完整 stderr/stdout 和编译输入在运行目录内，archive 成员提取命令和提取物摘要在 report.json。review 字段仅用于定位待审断言。首差是链接失败、缺文件、程序拒绝或查询结果不符时，后续某个私有检查可能也需要迁移，两件事分开处理。没有自动豁免或发布判定。

## 当前的 legacy 验收条件

fast/06 起，无配置的 legacy build 沿用旧陷阱 ABI。两条测试都保留原动态错误位置和文本、原链接命令和对象集合，不追加 debug.obj。旧前缀、UTF-8 报错或重链接失败仍阻断。显式配置和独立 native 仍须按其约定报告带文件名的位置。下面 fast/02 和 fast/05 的分析仅解释早期开发版的实际首差和当时试验，不适用于修改上述条件。

## fast/02 试验的 21 处可单独复核首差

以下行号对应冻结版。表中简写的 v02 原生用例均在 tests/v02/native.rs，首差在第 45 行。原断言要求在构建目录逐个看到 core.obj 等文件，早期候选改用静态库。试验逐一验证程序对象、指定运行库及其成员，检查 map 中的确切归档与成员名、普通或探针选择、未要求成员的排除，再使用独立提取的对象做受限重链接。早期试验还加入了同一归档的 debug.obj 来确认缺少带位置的陷阱实现是否为唯一依赖。GC 检查另验成对的 push/pop 调用和原探针。

| 用例及首差 | 原约束和等价复查 |
| --- | --- |
| v02/modules.rs:54 embedded_and_user_apis | stdlib_version 精确为 0.7.0。函数数量、签名、读写能力和用户 API 逐项保留 |
| native.rs:299 invalid_dynamic_arithmetic | 原比较行号和原因。新检查逐字要求 arithmetic.lite、2:12、对应原因与 CRLF。三次错误退出、空 stdout 保持 |
| a02_duo_relinks_without_gc_and_private_symbols_do_not_collide | 精确重链接 core 和 io，执行原件和重链接程序，复查私有同名声明 |
| a03_enum_copy_and_single_evaluation | 复查活跃载荷、求值次数、分配和两个流 |
| a04_yield_return_short_circuit_and_move_balance | 逐分支保留 yield、短路与移交的输出和资源断言 |
| a05_explicit_and_mapped_errors_preserve_origin_and_stop_after_failure | 复核错误映射、传播及失败后停止执行 |
| a06_all_bytes_match_ascii_and_promote_unsigned_without_io_or_gc | 复核全部字节及仅 core 的重链接结果 |
| a06_scalar_and_byte_constructors_retain_invalid_values_and_encode_valid_ones | 保留无效值、编码与退出检查 |
| a07_dynamic_ranges_are_checked_before_access | 枚举全部原区间与非法输入，保留 UTF-8 错因和原行号，另要求 ranges.lite 前缀 |
| a07_hot_view_path_has_no_allocations_text_copies_or_reference_counts | 通过实例清单找出 EqualWord、Forward、Repeat 各唯一函数体，继续禁止 retain、release、owned、concat，并保留 4096 次循环与独立 C 探针 |
| a07_owned_bytes_survive_source_cleanup_and_include_zero | 字节输出、零字节与释放顺序继续核对 |
| a10_recursive_propagation_keeps_only_the_active_payload | 保留递归输入和资源平衡 |
| a10_same_scope_releases_resources_on_every_exit | 各退出分支的原始输出和探针保持 |
| a10_tracing_releases_only_live_payloads_and_dead_modules_leave_no_runtime | 复查 GC 曲线、第二次无 GC 构建、实例清单无 Allocate 及受限重链接 |
| native_v05.rs:186 reinitialize_split_and_reserve | 由公开实例符号定位唯一 Update 定义。Add 前 Count 恰好一次且不复制，循环清理与重新初始化保持 |
| native_v05.rs:224 plain_values_return_assign_shadow_and_promote | 旧 %Callback 返回改为 Make 的隐藏输出槽。核对完整代码指针、空环境、双指针聚合写回、不可达 Next 无实例及无分配 |
| native_v05.rs:260 borrowed_environments_forward_and_observe_writes | 两个指针的环境，第二捕获在 Win64 字节偏移 8，实例执行继续检查可见写入和转交 |
| native_v05.rs:308 generic_sink_specialization_and_predicate | Total.Report 的具体定义与直接调用恰好一次，保留所属类型与方法实参、间接调用、两次分配、42 与 22 两条路径 |
| native_v05.rs:377 one_lambda_uses_each_methods_concrete_capture_type | 两个同位置 Lambda 的独立符号，string 只 retain 一次且不释放借用，int 无引用计数 |
| native_v05.rs:470 failure_before_and_after_indirect_handoff | 从 Step 和间接调用的状态值跟随真实 CFG。移交前先清空源，求值失败只释放暂存所有者；已移交的错误路径不再释放。旧实现会额外释放已置空的源。保留两路错误槽、成功槽、11 次分配和实际输出 |
| native_v05.rs:505 address_only_and_called_effects | 由实例定位 Log 的唯一定义和其中打印操作，保留 called=false、分配、GC 及实际未调用检查 |

## 被更早错误挡住的可比项

v03 与 v04 的旧版重链接和对象清单按上述静态库规则逐个核查。v03 Sum 的实例仍禁止 retain、release、复制。菱形依赖要求一个 Identity、两个分别来自 left.lite 和 right.lite 的 Adjust、零个 UnusedHeap。v04 原有的实例清单文件与 CLI 响应相等断言保留，不能把 v2 私有清单冒充 v1 数组。对能在记录失败后安全继续的清单和热路径检查，仅延迟到用例结束判定失败，避免首次不匹配遮住后续程序的输出和成本。

第二条测试将 Rust 测试程序复制到本次短目录执行，以便单独复核曾在长路径上链接失败的程序。每个原始长路径失败仍然阻断，原样重放不能因此省略。旧运行时链接错误、缺少辅助工具、主位置或原因变化、公开 JSON 改动、不同的退出结果和额外资源操作都没有迁移许可。

## fast/05 的首差变动

该候选恢复了裸对象和数组形式的实例清单，不能继续假定 map 一定含有归档前缀。逐个比较实际附件与同版同配置静态库成员的完整字节，保留原来的对象有无、程序调用、链接和执行要求。下表与上表共同列出 fast/05 的全部 19 个原始失败。其中 9 个首差沿用上表的 stdlib_version、arithmetic.lite 与七个 native_v05 项。

| 其余十项 | 旧断言位置与复核 |
| --- | --- |
| v02 a02_duo_relinks | common/mod.rs:68，原有 core 和 io 缺少 lite_byte_at_site、lite_panic_site。只追加同版 debug.obj，检查两份程序的输出 |
| v02 a06_all_bytes | common/mod.rs:68，仅缺 lite_panic_site。只将 debug.obj 加入原 core 子集，执行所有字节运算 |
| v02 a07_dynamic_ranges | v02/native.rs:262，严格核对 ranges.lite 的 7:15 和 10:13、错误原因、CRLF 与全部原输入 |
| v02 a07_hot_view_path | v02/native.rs:308，旧 EqualWord 名称无法直接搜索。逐实例定位三个函数体，保留额外调用的阻断，继续运行成本探针 |
| v02 a10_tracing | v02/native.rs:56，改查精确根栈的实际 push、pop，保留每次收集与退出的活跃计数 |
| v03 a11_read_only_iteration | v03/native.rs:283，使用 Sum 的唯一实例检查禁止复制及计数调用，保留两种构造的运行探针 |
| v03 a12_diamond | v03/native.rs:317，逐实例确认合并与区别，独立重链接并执行两份程序 |
| v03 a12_relink_lexer | v03.rs:85，缺少 byte_at、char_at、panic 与 view_range 对应的 site 函数。只补 debug.obj，保留完整词法事件与末事件检查 |
| v03 a12_relink_parser | v03.rs:85，同四个 site 函数，保留语法事件与列表依赖 |
| v04_language a08_first_insert | v04_language/native.rs:77，原碰撞替代对象缺 lite_panic_site。只补 debug.obj，碰撞实现不得换回生产表实现 |

这五个具名重链接案例当时的 LNK1120 未解析符号均属于上述 site 函数。现行验证保留原对象子集并阻断任何重链接失败。

## 独立检查 EqualWord

~~~powershell
python -I -B tools/v07/v/hot/run.py --bin $C2 --toolchain $Kit
~~~

使用原始 4096 次循环与仅改上限的 0、1 次对照。在两端分别构建传统模式和 release，先执行驱动返回的程序，再对同一个 program.obj 做 COFF 反汇编和独立重链接。counter.c 包住原运行库操作，区分引用计数为零的静态文本、空指针和真正的引用计数修改。measurements.json 记录调用、分配、复制和存活数。此处测量操作次数，不能据此计算性能百分比。
