use super::*;
use crate::project::Source;

#[test]
fn api_preserves_generic_contracts_and_separates_callback_permissions() {
    let checked = crate::check(
        "pub enum Fault { Busy }
         pub interface Sink<T> where T : Equatable { mut void Send(T item); }
         pub mutable type Out : Sink<int> {
            pub mut void Send(int item) {}
         }
         pub type Batch<T> where T : Equatable {
            pub void Emit<borrow S>(mut S sink, borrow fn(mut int, T) -> bool throws Fault test)
              where S : Sink<T> {}
         }
         pub fn(int) -> int Maker(){return x => x;}
         int Main(){return 0;}",
        true,
    )
    .unwrap();
    for api in [module_api(&checked, "main"), project_api(&checked)] {
        let sink = &api["interfaces"][0];
        assert_eq!(
            sink["type_parameters"],
            json!([{"name":"T","constraint":"value"}])
        );
        assert_eq!(sink["constraints"][0]["bounds"], json!(["Equatable"]));
        assert_eq!(sink["methods"][0]["params"][0]["type"], "T");
        assert_eq!(api["types"][0]["implements"], json!(["Sink<int>"]));
        let emit = &api["types"][1]["methods"][0];
        assert_eq!(
            emit["type_parameters"],
            json!([{"name":"S","constraint":"borrow"}])
        );
        assert_eq!(
            emit["constraints"],
            json!([{"parameter":"S","bounds":["Sink<T>"]}])
        );
        let callback = &emit["params"][1];
        assert_eq!(callback["mode"], "read");
        assert_eq!(
            callback["type"],
            "borrow fn(mut int, T) -> bool throws Fault"
        );
        assert_eq!(
            callback["function_type"],
            json!({
                "mode":"borrow fn","params":[{"mode":"mut","type":"int"},{"mode":"read","type":"T"}],
                "return_type":"bool","throws":"Fault"
            })
        );
        assert_eq!(api["functions"][0]["return_function_type"]["mode"], "fn");
        assert!(!api.to_string().contains('$'));
    }
}

#[test]
fn interface_display_keeps_qualification_order_and_nested_arguments() {
    let site = Span::new(0, 0);
    let bound = InterfaceRef {
        name: Name {
            text: "a$b$Pair".into(),
            span: site,
        },
        args: vec![
            TypeRef {
                ty: Ty::Named("other$Key".into()),
                span: site,
            },
            TypeRef {
                ty: Ty::List(Box::new(Ty::Option(Box::new(Ty::Byte)))),
                span: site,
            },
        ],
        full_span: site,
    };
    assert_eq!(
        interface_names(&[bound]),
        ["a.b.Pair<other.Key, List<Option<byte>>>"]
    );
}

#[test]
fn borrowed_constraints_and_open_effects_survive_a_concrete_call() {
    let checked = crate::check(
        "pub enum Fault { Busy }
         pub interface Sink { mut void Send(int value); int? Read(mut int pos) throws Fault; }
         pub mutable type Device : Sink {
             mut int Last;
             pub mut void Send(int x) { this.Last = x; }
             pub int? Read(mut int index) throws Fault { return None; }
         }
         pub void Emit<borrow S, T>(mut S sink, T key) where S : Sink where T : Key {
             sink.Send(1);
         }
         int Main() { var dev = Device(0); Emit(mut dev, 2); return 0; }",
        true,
    )
    .unwrap();
    let file = project_api(&checked);
    assert_eq!(file["conditional_effects"], json!([]));
    let module = module_api(&checked, "main");
    let emit = &module["functions"][0];
    assert_eq!(
        emit["type_parameters"],
        json!([
            {"name":"S","constraint":"borrow"}, {"name":"T","constraint":"value"}
        ])
    );
    assert_eq!(
        emit["constraints"],
        json!([
            {"parameter":"S","bounds":["Sink"]}, {"parameter":"T","bounds":["Key"]}
        ])
    );
    assert_eq!(emit["conditional_effects"], json!(["Sink.Send"]));
    assert_eq!(module["conditional_effects"], emit["conditional_effects"]);
    assert_eq!(module["types"][0]["implements"], json!(["Sink"]));
    let methods = &module["interfaces"][0]["methods"];
    assert_eq!(methods[0]["receiver"], "mut");
    assert_eq!(methods[1]["receiver"], "read");
    assert_eq!(methods[1]["params"][0]["mode"], "mut");
    assert_eq!(methods[1]["throws"], "Fault");
    assert_eq!(methods[1]["return_type"], "Option<int>");
    assert_eq!(methods[1]["conditional_effects"], json!(["Sink.Read"]));
}

#[test]
fn structural_capabilities_include_hidden_storage_and_only_required_arguments() {
    let checked = crate::check(
        "pub type Plain { int Value; }
         pub type Opaque { List<int> Secret; }
         pub type Pair<T,U> where T : Equatable { T Left; U? Right; }
         pub key type Id<K> where K : Key { K Value; }
         pub enum Color { Blue, Red }
         pub enum Wrapped<T> { Item(Pair<int,T>) }
         pub key enum Token<T> where T : Key { Item(T) }
         int Main() { return 0; }",
        true,
    )
    .unwrap();
    let module = module_api(&checked, "main");
    let types = &module["types"];
    assert_eq!(types[0]["equatable"], true);
    assert_eq!(types[0]["key"], false);
    assert_eq!(types[1]["equatable"], false);
    assert_eq!(types[1]["equatable_if"], json!([]));
    assert_eq!(types[2]["equatable"], false);
    assert_eq!(types[2]["equatable_if"], json!(["U"]));
    assert_eq!(types[3]["key"], true);
    assert_eq!(types[3]["equatable"], true);
    assert_eq!(types[3]["constraints"][0]["bounds"], json!(["Key"]));
    let enums = &module["enums"];
    assert_eq!(enums[0]["key"], true);
    assert_eq!(enums[1]["equatable_if"], json!(["T"]));
    assert_eq!(enums[2]["key"], true);
    assert!(!module.to_string().contains("Secret"));
}

#[test]
fn module_members_are_selected_by_module_and_sorted_by_path_not_file_id() {
    let mut checked = crate::check(
        "import std.ascii as letters;
         pub int Last() { return 1; }
         int Main(List<string> args) { return 0; }",
        true,
    )
    .unwrap();
    let file = project_api(&checked);
    assert_eq!(file["functions"][1]["name"], "Main");
    assert_eq!(file["effects"], json!(["env.args"]));
    assert_eq!(file["imports"][0]["alias"], "letters");
    assert_eq!(file["imports"][0]["alias_site"]["start"], 20);
    // Append earlier-sorting members after the imported module in the snapshot.
    let src = "\u{feff}// 中文\r\npub int First() { return 0; }";
    for (path, text) in [("Z.lite", src), ("empty.lite", "")] {
        let tree = crate::parser::parse_file(text, checked.sources.files.len()).unwrap();
        checked.program.functions.extend(tree.functions);
        checked.sources.files.push(Source {
            module: "main".into(),
            path: path.into(),
            text: text.into(),
            imports: tree.imports,
        });
    }
    let module = module_api(&checked, "main");
    assert_eq!(
        module["files"],
        json!(["Z.lite", "empty.lite", "main.lite"])
    );
    assert_eq!(module["effects"], json!([]));
    let functions = module["functions"].as_array().unwrap();
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0]["name"], "First");
    assert_eq!(functions[1]["name"], "Last");
    let start = src.find("First").unwrap();
    assert_eq!(
        functions[0]["definition"],
        json!({"file":"Z.lite","start":start,"end":start+5})
    );
    assert_eq!(project_api(&checked), file);
}
