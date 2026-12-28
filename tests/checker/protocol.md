# 类型事件 v1

两端从源码生成 UTF-8 JSON Lines，无 BOM，每行含末尾 LF。只允许最后一行是 Summary。参数、清单或工具故障写 stderr 并退出 2，丢弃未完成的流。源码错误退出 1，成功退出 0。`--count-only` 只输出同一份 Summary。

文件模式附加 `--library` 时按 `lite api` 校验无 Main 的公开库入口。普通文件和清单仍检查入口函数。未能证明库中间接调用的目标安全时，`--no-gc` 在调用处报 E0501。

## 定位与顺序

每行有 `event`。明细均有 `file,start,end,targets`。路径为源码根相对路径，标准模块用逻辑路径。位置为原始字节半开区间，必须在文件内，正常文本不得切开标量。项目的 targets 为该事实适用的已选目标名升序数组。文件模式使用入口模块名数组，例如 `["main"]`。同一文件多个目标的相同事实可以合并。比较时展开，禁止用某一目标补齐别的目标。每项定义引用 D 形如 `{"file":"main.lite","start":33,"end":36,"module":"main","kind":"method"}`，位置是原声明名字。Lambda 引用使用整段，kind 为 lambda。内置引用形如 `{"builtin":"ListBuilder<string>.Add"}`。普通位置 L 只需 file、start、end。空引用为 null，空类型为 ""，空集合为 []。类型实参和形参模式均按声明顺序。规范类型显示和普通可选值按语言规则，首字母按声明原文，类型限定到真实模块，文件入口无需加前缀，标准模块省略 std.，泛型实参以逗号和一个空格分隔。开放形参在所属声明下解释。

按下表事件族顺序依次输出，族内按稳定的源码或语义遍历顺序。事件的主键是目标、类型、位置和角色，实例另含具体替换，调用边另含来源和被调实例。一个正文有多次同位置隐式操作时，按语义次序用从 0 开始的 ordinal 区分。访问与清理按正文及相应执行路径保序，不能把同一出口的清理顺序排序消去。无关的文件枚举和哈希表顺序不能影响结果。诊断按 file、start、code、end 排序。比较声明和引用按 D 的全字段比较，契约为按位置排序的去重集合。

| event | 位置与字段 |
| --- | --- |
| Declaration | 声明名，覆盖名称阶段全部声明。kind、name、type、mode、public。可调用声明 type 为返回类型，另有 parameters（每项 type、mode）、type_parameters（每项 name、borrow 布尔）、constraints（按形参和约束，形如 `"S:Sink<T>"`）、throws。记录、接口和枚举也列 type_parameters、constraints，记录还列 implements。枚举分支的 type 是所属枚举，payload 是分支的载荷类型，无载荷为空串 |
| Body | 有正文的 Function 或 Lambda 整段。declaration 为 D，status 为 known、error、blocked 或 unchecked。每个正文独立 |
| Expression | 值表达式，不含单纯的静态限定名、成员名称或直接调用的语法目标。type 是原始或补全后的类型，expected 是使用位置期望，role 是 value、receiver、argument、return、initializer、condition 或 assignment，status 同上 |
| Conversion | 发生非恒等成功转换的表达式。role、from、to、kind。kind 为 numeric_widening、nullable_shared、contextual 或 borrow |
| Binding | 每一处名称阶段 deferred 使用，位置和 role 取原 Use。status 为 known 或 blocked，declaration 为 D、内置引用或 null，contracts 为 D 数组，reason 在已知时为空串。多个同契约来源时 declaration 为 null 并列全部 contracts。接收者未知用 receiver_type |
| Call | Call 或 Shared 整段。declaration、contracts、receiver_type、receiver_mode、owner_arguments、type_arguments（方法自有实参）、modes（形参模式）、result_type、throws、valid 布尔。无接收者时 receiver_type 为空，receiver_mode 为 read。已知错误候选仍给声明和签名。有效调用才可进入可执行调用图 |
| Capture | 捕获名字。declaration 为外层 D、mode、lambda 为 L |
| Access | 关键权限操作的位置。mode（read、write、move、reserve、activate、cancel、borrow、borrow_mut、release 或 reinitialize）、path、declaration、related 为 L 或 null、ordinal。若移交的冲突证据经过回边，则给出 `backedge:true` |
| Cleanup | 退出或失败传播位置。exit、path、owner（caller 或 callee）、action（drop、transfer 或 release）、origin 为 L、ordinal |
| Instance | 实例的原声明名，Lambda 用整段。declaration、receiver_type、owner_arguments、type_arguments。每一目标、定义及替换只登记一次 |
| CallEdge | 原调用或取址表达式。caller 为来源 D，declaration 为实际目标 D 或 null，kind 为 direct、dispatch、indirect 或 address，caller_arguments、arguments 分别为调用双方按所属类型在先的完整实参列表 |
| Effects | 与 Instance 同定位和实例字段，另有 io（流名列表）、effects（文件、进程等操作列表）、requires_gc 布尔、status（known 或 blocked）、path（GC 依赖 L 数组）。操作去重升序，取地址和执行分别计算 |
| Diagnostic | 主位置。code、reason、related 为 L 数组。人类可读措辞不用于比较 |
| Summary | version 为 1，phase 为 check，targets，status 为 ok 或 error，files 为文件数，counts 为各族名称到非负明细行数的对象（不含 Summary、含零项），errors 为诊断行数、blocked 为未解决的 Binding 行数，truncated 布尔。stats 保留本实现的 types、type_args、hits、blocks 计量，不用内存下标比较 |

每个流最多报告 500 条诊断，超过上限时保留实际截断状态和已经发现的错误操作。已发生源码错误、受阻或截断都不能输出 ok。事件行数按实际输出的合并方式计数。仅汇总模式按会产生的明细计数。单条期望只固定所列字段，见 hand 下独立编写的输入及断言。历史 2,407 处另按冻结状态逐位置复核。
