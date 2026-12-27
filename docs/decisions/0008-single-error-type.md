# 0008 · 每个可失败函数只声明一种错误类型

**状态**　已采纳并在 v0.2.0 实现。细化[决策 0007](0007-typed-throws.md)。跨类型传播采用[带括号的显式映射](0009-explicit-error-mapping.md)。

## 决定

函数和方法至多声明一个可恢复错误类型。无此类错误时省略 `throws`。需要把多种失败交给调用方时，使用具名的封闭枚举组合各个来源，例如 `CompileError.Input(io.InputError)` 与 `CompileError.Lexical(Diagnostic)`。签名只写 `throws CompileError`，拒绝 `throws io.InputError, Diagnostic` 和重复的 `throws` 子句。

## 原因与代价

读取源码与词法分析会产生不同错误。组合枚举让上层保留原始错误数据，也让 AI 从一个返回契约找到各个来源。模块内部可以就地处理部分失败，只暴露调用方需要做决定的部分。

代价是边界处要选择如何包装错误。两个分支可能携带相同的类型，例如配置文件和源码文件都可能产生 `io.InputError`。仅凭载荷类型无法推断调用者想表达哪一种来源。

## 验收

- 用同一个函数读取并扫描源码。验证文件末尾正常结束，读取失败保留系统原因，词法失败保留诊断编号与原始字节范围。
- 给组合枚举增加一个分支。函数签名仍为 `throws CompileError`，遗漏新分支的匹配必须按[决策 0004](0004-explicit-enum-matches.md)报错。
- 在普通函数、单错误声明和非法多错误声明上分别核对 `api` 或 `check` 的结果。具体示例见[错误处理提案](../design/v0.2.0/errors.md)。
