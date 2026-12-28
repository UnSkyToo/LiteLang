//! Project existing semantic advice into preview-only alternatives. Keep
//! the original suggestions for version 1 clients. No advice grants write
//! access: only parser/checker proof records can contain automatic edits.
use lite::diag::{Diagnostic, Fix};

pub(super) fn classify(d: &mut Diagnostic) {
    if !d.fixes.is_empty() {
        return;
    }
    let mut add = |applicability, title: &str, effect: &str| {
        d.fixes.push(Fix {
            applicability,
            title: title.into(),
            effects: vec![effect.into()],
            edits: vec![],
        });
    };
    let suggested = "suggested";
    let context = "requires_context";
    for (action, effect) in &d.suggestions {
        let title = match action.as_str() {
            "allow_mutation" => "核对绑定或形参的写权限",
            "copy_value" => "改为修改局部副本",
            "bind_snapshot" => "保存稳定快照",
            "return_range" => "传递来源中的区间",
            "to_owned" => "复制为独立值",
            _ => continue,
        };
        add(suggested, title, effect);
    }
    match d.code {
        "E1002" => add(
            context,
            "核对全部实参和所需的类型实例",
            "显式指定类型或修改数据会影响转换、可表示范围和后续写入",
        ),
        "E1501" | "E1502" | "E1503" => add(
            context,
            "核对约束来源、接口实参及每个实现",
            "变更契约会影响所有实现、调用权限、实际分派及错误出口",
        ),
        "E1701" | "E1702" | "E1703" => add(
            context,
            "核对回调签名、捕获项和借用期限",
            "扩大捕获或改为可写会影响别名、外部状态及失败后的可见结果",
        ),
        "E0201" | "E0202" if d.suggestions.is_empty() => add(
            suggested,
            "核对写入对象和权限",
            "将 let 改为 var 会允许后续写入，mut 形参需要调用方授权",
        ),
        "E0203" | "E0205" => add(
            suggested,
            "核对独占值最后一次使用和移交顺序",
            "move 会转移清理责任，原绑定在重新初始化前不可用",
        ),
        "E0204" | "E0206" => add(
            suggested,
            "检查借用区间和求值顺序",
            "缩短借用可能改变读写顺序，复制可能增加分配并使写入只影响副本",
        ),
        "E0404" | "E0501" => add(
            context,
            "检查共享对象的使用路径",
            "共享会引入别名，改为独占值会影响其他引用和 GC 依赖",
        ),
        "E0604" | "E1201" if !d.related.is_empty() => add(
            suggested,
            "核对公开接口或使用已有工厂",
            "扩大可见性会暴露实现，公开构造可能绕过验证",
        ),
        "E0701" => add(
            context,
            "为遗漏分支指定行为",
            "逐一决定如何使用载荷及返回什么值，空分支可能丢弃数据",
        ),
        "E0801" | "E0802" | "E0803" | "E1102" => add(
            context,
            "核对错误来源、传播目标和映射",
            "match 可就地处理失败，传播会提前退出并清理资源，映射会改变调用方收到的错误",
        ),
        "E1101" => add(
            context,
            "明确可选类型和缺失时的行为",
            "Some 和 None 表示不同数据，使用 ?? 需要确定缺失时才求值的回退表达式",
        ),
        "E1202" => add(
            context,
            "核对字段及其用途",
            "为每个字段选择绑定或明确丢弃，忽略字段可能丢失数据并触发清理",
        ),
        "E0901" | "E0902" if d.suggestions.is_empty() => add(
            suggested,
            "检查视图来源或显式复制",
            "视图不能超过来源的生命周期，独立副本可能需要堆分配",
        ),
        _ => {}
    }
}

#[cfg(test)]
#[test]
fn permissions_and_data_choices_never_grant_write_access() {
    for (code, level) in [
        ("E0201", "suggested"),
        ("E0203", "suggested"),
        ("E0701", "requires_context"),
        ("E0801", "requires_context"),
        ("E1101", "requires_context"),
        ("E1202", "requires_context"),
        ("E1002", "requires_context"),
        ("E1502", "requires_context"),
        ("E1701", "requires_context"),
        ("E1702", "requires_context"),
        ("E1703", "requires_context"),
    ] {
        let mut d = Diagnostic::new(code, Default::default(), "");
        classify(&mut d);
        assert_eq!(d.fixes[0].applicability, level);
        assert!(d.fixes[0].edits.is_empty());
        assert!(!d.fixes[0].effects.is_empty());
    }
    let mut d = Diagnostic::new("E0005", Default::default(), "");
    classify(&mut d);
    assert!(d.fixes.is_empty());
}
