//! A plan describes dependencies. It never creates a lock or runs a tool,
//! and therefore cannot promise hits or downstream artifact identities.
use super::*;

pub(super) fn render(
    o: &Options,
    a: &Analysis,
    tools: &Value,
    mut report: Value,
) -> Result<Value, String> {
    let mut targets = vec![];
    for name in &a.snapshot.selected {
        let gc = a.checked[name].deps.requires_gc("Main");
        let mut phases = vec![json!({"phase":"emit","result":"planned","depends_on":["check"]})];
        let second = if o.emit == "llvm-ir" {
            "verify"
        } else {
            "object"
        };
        phases.push(
            json!({"phase":second,"result":"unknown","depends_on":["emit"],"reason":"awaiting_ir"}),
        );
        if o.emit == "exe" {
            phases.push(json!({"phase":"link","result":"unknown","depends_on":["object"],"reason":"awaiting_object"}));
        }
        let mut row = json!({"target":name,"module":a.snapshot.targets[name],"gc":gc,"phases":phases,
            "inputs":pipeline::inputs(a,name)});
        if o.why {
            row["instances"] = a.checked[name].native.manifest(&a.checked[name].sources)
        }
        targets.push(row);
    }
    report["outputs"] = json!(targets);
    report["tools"] = tools.clone();
    report["status"] = json!("planned");
    report["ok"] = json!(true);
    report["cache"] = json!({"enabled":o.cache,"result":"unknown"});
    page(o, a, report)
}

pub(super) fn page(o: &Options, a: &Analysis, report: Value) -> Result<Value, String> {
    let Some(budget) = o.budget else {
        return Ok(report);
    };
    // The cursor binds the whole ordered result, including tool availability
    // and all target dependencies. Exclude volatile timing and build IDs.
    let token = digest(&report)?;
    let start = if let Some(cursor) = &o.cursor {
        let Some((id, index)) = cursor.split_once('.') else {
            return Err("无效的构建计划游标".into());
        };
        if id != token {
            return Err("构建计划游标已过期".into());
        }
        index.parse::<usize>().map_err(|_| "无效的构建计划游标")?
    } else {
        0
    };
    let mut items = Vec::new();
    flatten(&report, "", &mut items);
    if start >= items.len() {
        return Err("构建计划游标越界".into());
    }
    let mut page = json!({"version":2,"backend":"seed","status":report["status"],"ok":report["ok"],"diagnostics":[],
        "snapshot":a.snapshot.fingerprint,"targets":a.snapshot.selected,"total":items.len(),"start":start,
        "publication":"not_published","items":[],"cursor":null});
    // Count UTF-8 on the actual JSON representation, including the final
    // line feed. Only the array contents and the cursor change per item.
    let mut size = page.to_string().len() + 1 - "null".len();
    let total = items.len();
    for (index, item) in items.into_iter().enumerate().skip(start) {
        let next = if index + 1 == total {
            Value::Null
        } else {
            json!(format!("{token}.{}", index + 1))
        };
        size += item.to_string().len() + usize::from(index != start);
        let required = size + next.to_string().len();
        if required > budget {
            if index == start {
                return Ok(
                    json!({"version":2,"backend":"seed","status":"failed","ok":false,
                    "required_bytes":required,"publication":"not_published",
                    "diagnostics":[{"code":"E9001","severity":"error","reason":"budget_too_small",
                        "primary":null,"related":[],"message":format!("构建计划本页至少需要 {required} 字节（含末尾 LF）")}]}),
                );
            }
            break;
        }
        page["items"].as_array_mut().unwrap().push(item);
        page["cursor"] = next;
    }
    Ok(page)
}

fn flatten(v: &Value, path: &str, out: &mut Vec<Value>) {
    match v {
        Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                let key = key.replace('~', "~0").replace('/', "~1");
                flatten(value, &format!("{path}/{key}"), out);
            }
        }
        Value::Array(arr) if !arr.is_empty() => {
            for (index, value) in arr.iter().enumerate() {
                flatten(value, &format!("{path}/{index}"), out);
            }
        }
        _ => out.push(json!({"path":path,"value":v})),
    }
}
