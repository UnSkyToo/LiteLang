use super::*;

#[path = "flow_access.rs"]
mod access;
#[path = "flow_cleanup.rs"]
mod cleanup;

fn ordinal(ordinals: &mut HashMap<Span, usize>, site: Span) -> usize {
    let next = ordinals.entry(site).or_default();
    *next += 1;
    *next - 1
}

impl View<'_> {
    pub(super) fn flow(&self, rows: &mut Rows) {
        self.emit_accesses(rows);
        self.emit_cleanups(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite::workspace::{Overlay, Request};

    fn events(source: &str, expected_exit: u8) -> Vec<Value> {
        let request = Request {
            entry: "tests/checker/hand/box/main.lite".into(),
            no_gc: true,
            ..Request::default()
        };
        let overlay = Overlay::from([("main.lite".into(), source.as_bytes().to_vec())]);
        let analysis = lite::analysis::analyze(&request, &overlay).unwrap();
        let mut out = vec![];
        assert_eq!(write(&analysis, false, &mut out).unwrap(), expected_exit);
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect()
    }

    fn accesses(source: &str, expected_exit: u8) -> Vec<Value> {
        events(source, expected_exit)
            .into_iter()
            .filter(|row| row["event"] == "Access")
            .collect()
    }

    #[test]
    fn repeated_move_blocks_the_projection_without_creating_a_result_owner() {
        let src = "int Main(List<string> args) {
            var b = ListBuilder<int>();
            while (args.Count > 0) {
                let n = b.Count;
                let xs = List<int>.From(move b);
            }
            return 0;
        }";
        let rows = events(src, 1);
        let receiver = src.find("b.Count").unwrap();
        let moved = src.find("b);").unwrap();
        let issue = rows
            .iter()
            .find(|r| r["code"] == "E0205" && r["start"] == receiver)
            .unwrap();
        assert_eq!(issue["end"], receiver + 1);
        assert_eq!(issue["related"][0]["start"], moved);
        assert_eq!(
            issue["related"][1]["start"],
            src.find("args.Count").unwrap()
        );
        let marked: Vec<_> = rows.iter().filter(|r| r["backedge"] == true).collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0]["mode"], "move");
        assert_eq!(marked[0]["start"], moved);
        assert!(
            !rows
                .iter()
                .any(|r| r["event"] == "Cleanup" && r["path"] == "xs")
        );
        assert!(
            rows.iter()
                .any(|r| r["event"] == "Cleanup" && r["path"] == "b")
        );
    }

    #[test]
    fn denied_capture_has_a_declaration_but_no_loan_or_release() {
        for (environment, binding, allowed) in [
            ("borrow mut", "let", false),
            ("borrow", "var", false),
            ("borrow mut", "var", true),
        ] {
            let source = format!(
                "void Use({environment} fn() -> void cb) {{ cb(); }}
                int Main() {{
                    let delta = 2;
                    {binding} sum = 3;
                    Use([delta, mut sum] () => {{ sum += delta; }});
                    return sum;
                }}"
            );
            let rows = events(&source, u8::from(!allowed));
            let site = source.find("sum]").unwrap();
            let capture = rows
                .iter()
                .find(|r| r["event"] == "Capture" && r["start"] == site)
                .unwrap();
            assert_eq!(capture["mode"], "mut");
            assert_eq!(
                capture["declaration"]["start"],
                source.find("sum =").unwrap()
            );
            let loans = |name: &str| {
                rows.iter()
                    .filter(|r| r["event"] == "Access" && r["path"] == name)
                    .filter_map(|r| r["mode"].as_str())
                    .filter(|m| matches!(*m, "borrow" | "borrow_mut" | "release"))
                    .collect::<Vec<_>>()
            };
            assert_eq!(loans("delta"), ["borrow", "release"]);
            if allowed {
                assert_eq!(loans("sum"), ["borrow_mut", "release"]);
            } else {
                assert!(loans("sum").is_empty());
                assert!(
                    rows.iter()
                        .any(|r| r["code"] == "E1702" && r["start"] == site)
                );
            }
        }
    }

    #[test]
    fn return_ends_each_active_iteration_once() {
        let source = "int Main() {
            let xs = [7];
            foreach (let n in xs) {
                foreach (let m in xs) { return n + m; }
            }
            return 0;
        }";
        let rows = accesses(source, 0);
        let ends = rows
            .iter()
            .filter(|r| r["mode"] == "release")
            .collect::<Vec<_>>();
        assert_eq!(ends.len(), 4);
        for (ordinal, path) in ["m", "xs", "n", "xs"].into_iter().enumerate() {
            assert_eq!(ends[ordinal]["ordinal"], ordinal);
            assert_eq!(ends[ordinal]["path"], path);
            assert_eq!(ends[ordinal]["start"], source.find("return").unwrap());
        }
        assert_ne!(ends[1]["related"], ends[3]["related"]);
    }

    #[test]
    fn reservation_observes_only_reachable_failure_edges() {
        let source = "enum E { Bad }
            bool Step() throws E { throw E.Bad; }
            int Run() throws E {
                var items = ListBuilder<bool>();
                items.Add(false && Step()?);
                items.Add(Step()?);
                return 0;
            }
            int Main() { return 1; }";
        let rows = accesses(source, 0);
        let modes = rows
            .iter()
            .map(|r| r["mode"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            modes,
            [
                "reserve", "activate", "release", "reserve", "cancel", "activate", "release"
            ]
        );
        assert_eq!(rows[4]["related"]["start"], source.rfind("Step").unwrap());
        assert_eq!(rows[4]["ordinal"], 1);
        assert_eq!(rows[5]["ordinal"], 2);
    }
}
