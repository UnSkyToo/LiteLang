# 0036 · 泛型接口与约束验证

**状态**　已采纳，适用于 v0.5.0。v0.4.0 仅支持非泛型接口，本版增加泛型接口。候选表示和实测对照见[泛型接口专题](../design/v0.5.0/interfaces.md)。

## 决定

1. **允许接口声明类型参数和约束。** 支持 `Sink<T>`、`Lookup<K, V>`、显式实现和 `where S : Sink<T>`。沿用[静态分派](0030-static-interfaces.md)与[方法规则](0035-members-and-instances.md)，接口成员可以使用接口的类型参数，暂不独立引入方法类型参数。
2. **同一具体类型对同一泛型接口定义只提供一组类型实参。** `Buffer<int> : Sink<int>` 和 `Buffer<string> : Sink<string>` 属于不同接收者。一个接收者不能同时实现 `Reader<int>` 和 `Reader<string>`。按规范化后的类型实参精确匹配。不同接口提供相同契约时仍保留各自的声明来源。
3. **通过多个约束组合小接口。** `where P : DirectoryLister, SourceReader` 同时要求两项能力。只需要列目录的函数可只要求第一项。暂缓接口继承和默认实现。
4. **先从调用实参或显式类型实参确定替换，再验证约束。** 沿用[局部精确推导](0034-local-type-inference.md)。即使某个类型恰好只有一组 `Reader<T>` 实现，也不单靠 `where` 反推 `T`。检查泛型体时可使用其已声明的约束，实例化后再选择具体调用目标。

## 理由和代价

自举工程的八个源码加载函数中有四个只需要读源码或列目录中的一项。拆分接口使约束准确表达调用者要提供什么。实现唯一性使选择结果可以复查，代价是多种读取视角需要单独的适配类型。以约束作验证也让部分调用需要显式写出类型实参。

## 复审

- `ReportAll(mut counter, diagnostics[..])` 从实参取得接收者和载荷类型。若 `Counter` 只实现 `Sink<Diagnostic>`，传入 `ListView<string>` 时应指出所需的 `Sink<string>` 与已有实现。即使接口匹配，接收者只读时仍应拒绝写入。
- 对 `T Head<borrow R, T>(R r) where R : Reader<T>`，只传入 `IntReader` 无法从实参确定 `T`，显式 `Head<IntReader, int>(reader)` 可以继续验证。
- 用磁盘和内存两种来源核对具体调用与外部副作用。转调所需约束缺失时在泛型定义处报告，即使该函数未被调用也应发现问题。
