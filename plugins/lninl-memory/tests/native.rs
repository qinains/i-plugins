use lninl_memory::{
    LEDGER_LIMIT, Ledger,
    eval::EvalCase,
    export::{export_selected, export_selected_with_aliases},
    manifest, serve,
};
use serde_json::{Value, json};

const BACKUP: &[u8] = include_bytes!("fixture-backup.json");
const CASE: &[u8] = include_bytes!("fixture-case.json");

fn selected() -> Vec<u8> {
    export_selected(BACKUP, &["claim-1".into()], &["suggestion-1".into()]).unwrap()
}

fn reviewed() -> Vec<u8> {
    Ledger::from_slice(&selected())
        .unwrap()
        .add_eval_case(EvalCase::from_slice(CASE).unwrap())
        .unwrap()
}

#[test]
fn regression_drafts_cannot_enter_the_reviewed_ledger_implicitly() {
    let ledger = Ledger::from_slice(&selected()).unwrap();
    let draft = ledger
        .call(
            "lninl_draft_eval_case",
            json!({
                "case_id":"rust-stack","claim_id":"claim-1","prompt":"What stack?",
                "must_include":["Rust"],"must_not_include":["Node.js"]
            }),
        )
        .unwrap();
    assert_eq!(draft["status"], "pending_review");
    assert_eq!(draft["persisted"], false);
    assert!(
        ledger
            .check_eval_case("rust-stack", "Rust and SQLite")
            .is_err()
    );
    assert!(EvalCase::from_slice(draft.to_string().as_bytes()).is_err());
    assert!(EvalCase::from_slice(draft["case"].to_string().as_bytes()).is_ok());
    assert!(
        ledger
            .call(
                "lninl_draft_eval_case",
                json!({
                    "case_id":"rust-stack","claim_id":"claim-1","prompt":"What stack?",
                    "must_include":["Uses Rust"],"must_not_include":["Rust"]
                })
            )
            .is_err()
    );
}

#[test]
fn only_unique_cases_against_the_selected_claim_revision_are_accepted() {
    let mut stale: Value = serde_json::from_slice(CASE).unwrap();
    stale["claim_updated_at"] = json!("2025-01-01T00:00:00Z");
    let ledger = Ledger::from_slice(&selected()).unwrap();
    assert!(
        ledger
            .add_eval_case(EvalCase::from_slice(stale.to_string().as_bytes()).unwrap())
            .is_err()
    );
    let ledger = Ledger::from_slice(&reviewed()).unwrap();
    assert!(
        ledger
            .add_eval_case(EvalCase::from_slice(CASE).unwrap())
            .is_err()
    );
}

#[test]
fn checks_report_missing_and_forbidden_assertions_without_echoing_the_answer() {
    let ledger = Ledger::from_slice(&reviewed()).unwrap();
    assert!(
        ledger
            .check_eval_case("rust-stack", " RUST\n \t  and sqlite. ")
            .unwrap()
            .passed
    );
    let report = ledger
        .check_eval_case("rust-stack", "rust and Node.js. Other answer text.")
        .unwrap();
    assert!(!report.passed);
    assert_eq!(report.missing, ["SQLite"]);
    assert_eq!(report.forbidden, ["Node.js"]);
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("Other answer text")
    );
    let report = ledger.check_eval_case("rust-stack", "  ").unwrap();
    assert!(report.empty_output);
    assert!(!report.passed);
    assert!(
        ledger
            .check_eval_case("rust-stack", &"x".repeat(16 * 1024 + 1))
            .is_err()
    );
}

#[test]
fn batch_fails_when_any_answer_is_missing_or_any_literal_check_fails() {
    let ledger = Ledger::from_slice(&reviewed()).unwrap();
    let report = ledger
        .evaluate_batch(br#"[{"case_id":"rust-stack","text":"Rust and SQLite"}]"#)
        .unwrap();
    assert!(report.passed);
    let report = ledger
        .evaluate_batch(br#"[{"case_id":"rust-stack","text":"Node.js"}]"#)
        .unwrap();
    assert!(!report.passed);
    assert!(report.missing_answers.is_empty());
    let report = ledger.evaluate_batch(b"[]").unwrap();
    assert!(!report.passed);
    assert_eq!(report.missing_answers, ["rust-stack"]);
    assert!(
        ledger
            .evaluate_batch(br#"[{"case_id":"unapproved","text":"Rust"}]"#)
            .is_err()
    );
}

#[test]
fn export_projects_only_explicit_confirmed_claims_and_decisions() {
    let bytes = selected();
    let output = std::str::from_utf8(&bytes).unwrap();
    for excluded in [
        "SYNTHETIC_TOKEN_HASH",
        "UNSELECTED_",
        "UNREVIEWED_",
        "UNEXPORTED_",
        "suggestion-2",
    ] {
        assert!(!output.contains(excluded));
    }
    let ledger = Ledger::from_slice(&bytes).unwrap();
    let found = ledger
        .call("lninl_search_memory", json!({"query":"示例项目 rust"}))
        .unwrap();
    assert_eq!(found["results"].as_array().unwrap().len(), 1);
    assert_eq!(found["results"][0]["provenance"]["source_id"], "source-42");
    assert_eq!(found["results"][0]["provenance"]["event_id"], "event-1");
    let record = ledger
        .call(
            "lninl_get_approval",
            json!({"suggestion_id":"suggestion-1"}),
        )
        .unwrap();
    assert_eq!(record["decision"]["status"], "applied");
    let missing = ledger
        .call("lninl_get_approval", json!({"suggestion_id":"missing"}))
        .unwrap();
    assert!(missing["decision"].is_null());
}

#[test]
fn rejects_implicit_selection_pending_decisions_unconfirmed_claims_and_duplicates() {
    assert!(export_selected(BACKUP, &[], &[]).is_err());
    assert!(export_selected(BACKUP, &["claim-3".into()], &[]).is_err());
    assert!(export_selected(BACKUP, &[], &["suggestion-2".into()]).is_err());
    assert!(export_selected(BACKUP, &["claim-1".into(), "claim-1".into()], &[]).is_err());
    assert!(Ledger::from_slice(&vec![b' '; LEDGER_LIMIT + 1]).is_err());
    assert!(Ledger::from_slice(BACKUP).is_err());
}

#[test]
fn selected_aliases_match_whole_queries_and_keep_literal_results_first() {
    let bytes = export_selected_with_aliases(
        BACKUP,
        &["claim-1".into(), "claim-2".into()],
        &[],
        &["alias-1".into()],
    )
    .unwrap();
    let mut snapshot: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        snapshot["retrieval_aliases"],
        json!([
            {"id":"alias-1","alias":"Primary Stack","target":"Rust   and SQLite"}
        ])
    );
    snapshot["claims"][1]["object"] = json!("primary stack");
    let ledger = Ledger::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
    let results = ledger
        .call("lninl_search_memory", json!({"query":"pRIMARY   stack"}))
        .unwrap();
    assert_eq!(results["results"][0]["id"], "claim-2");
    assert!(results["results"][0].get("matched_alias").is_none());
    assert_eq!(results["results"][1]["id"], "claim-1");
    assert_eq!(results["results"][1]["matched_alias"], "Primary Stack");
    let first = ledger
        .call(
            "lninl_search_memory",
            json!({"query":"primary stack","limit":1}),
        )
        .unwrap();
    assert_eq!(first["results"].as_array().unwrap().len(), 1);
    assert_eq!(first["results"][0]["id"], "claim-2");
    for query in ["primary", "UNSELECTED_ALIAS", "extra primary stack"] {
        let output = ledger
            .call("lninl_search_memory", json!({"query":query}))
            .unwrap();
        assert!(
            output["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["id"] != "claim-1")
        );
    }
    let legacy = Ledger::from_slice(&selected()).unwrap();
    assert_eq!(
        legacy
            .call("lninl_search_memory", json!({"query":"primary stack"}))
            .unwrap()["results"],
        json!([])
    );
}

#[test]
fn rejects_inactive_missing_and_ambiguous_alias_selections() {
    for ids in [
        vec!["missing"],
        vec!["alias-3"],
        vec!["alias-1", "alias-1"],
        vec!["alias-1", "alias-4"],
    ] {
        let ids: Vec<_> = ids.into_iter().map(str::to_owned).collect();
        assert!(export_selected_with_aliases(BACKUP, &["claim-1".into()], &[], &ids).is_err());
    }
    assert!(
        export_selected_with_aliases(BACKUP, &[], &["suggestion-1".into()], &["alias-1".into()])
            .is_err()
    );
}

fn load_snapshot(snapshot: &Value) -> Ledger {
    Ledger::from_slice(&serde_json::to_vec(snapshot).unwrap()).unwrap()
}

#[test]
fn aliases_support_cjk_and_unicode_whitespace_but_never_expand_recursively() {
    let mut snapshot: Value = serde_json::from_slice(&selected()).unwrap();
    snapshot["retrieval_aliases"] = json!([
        {"id":"alias-a","alias":"项目 技术栈","target":"Rust and SQLite"},
        {"id":"alias-b","alias":"开发环境","target":"项目 技术栈"},
        {"id":"alias-c","alias":"未导出","target":"UNSELECTED_CONFIRMED_CLAIM"}
    ]);
    let ledger = load_snapshot(&snapshot);
    let search = |query| {
        ledger
            .call("lninl_search_memory", json!({"query":query}))
            .unwrap()
    };
    let output = search("  项目\u{3000}技术栈  ");
    assert_eq!(output["results"][0]["id"], "claim-1");
    assert_eq!(output["results"][0]["matched_alias"], "项目 技术栈");
    for query in ["开发环境", "未导出"] {
        assert_eq!(search(query)["results"], json!([]));
    }
}

#[test]
fn edited_snapshots_still_validate_alias_shape_and_bounds() {
    let base: Value = serde_json::from_slice(&selected()).unwrap();
    let alias = "界".repeat(85) + "a";
    let mut snapshot = base.clone();
    snapshot["retrieval_aliases"] = json!([{"id":"case-edge","alias":alias,"target":"Rust"}]);
    let output = load_snapshot(&snapshot)
        .call("lninl_search_memory", json!({"query":alias}))
        .unwrap();
    assert_eq!(output["results"][0]["id"], "claim-1");
    for rules in [
        json!([{"id":"x","alias":alias.clone()+"a","target":"Rust"}]),
        json!([{"id":"x","alias":"dev","target":"\t "}]),
        json!([{"id":"x","alias":"dev","target":"Rust","path":"private.md"}]),
        json!([{"id":"x","alias":"dev","target":"Rust"},{"id":"x","alias":"other","target":"Rust"}]),
        json!(
            (0..513)
                .map(
                    |n| json!({"id":format!("a-{n}"),"alias":format!("alias {n}"),"target":"Rust"})
                )
                .collect::<Vec<_>>()
        ),
    ] {
        let mut snapshot = base.clone();
        snapshot["retrieval_aliases"] = rules;
        assert!(Ledger::from_slice(snapshot.to_string().as_bytes()).is_err());
    }
}

#[test]
fn literal_ranking_is_stable_when_multiple_matches_share_a_rank() {
    let mut snapshot: Value = serde_json::from_slice(&selected()).unwrap();
    let template = snapshot["claims"][0].clone();
    snapshot["claims"] = json!(
        [
            ("z", "rust and sqlite"),
            ("a", "rust and sqlite"),
            ("b", "sqlite and rust"),
            ("c", "Rust and SQLite; stack")
        ]
        .map(|(id, object)| {
            let mut claim = template.clone();
            claim["id"] = json!(id);
            claim["object"] = json!(object);
            claim
        })
    );
    let ledger = load_snapshot(&snapshot);
    let output = ledger
        .call(
            "lninl_search_memory",
            json!({"query":"rust and sqlite","limit":4}),
        )
        .unwrap();
    assert_eq!(
        output["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a", "c", "z", "b"]
    );
}

#[test]
fn multi_case_batches_reject_duplicates_and_report_missing_in_snapshot_order() {
    let mut snapshot: Value = serde_json::from_slice(&reviewed()).unwrap();
    let mut second = snapshot["eval_cases"][0].clone();
    second["case_id"] = json!("other-case");
    snapshot["eval_cases"].as_array_mut().unwrap().push(second);
    let ledger = load_snapshot(&snapshot);
    let report = ledger.evaluate_batch(b"[]").unwrap();
    assert_eq!(report.missing_answers, ["rust-stack", "other-case"]);
    let report = ledger.evaluate_batch(br#"[{"case_id":"other-case","text":"Rust and SQLite"},{"case_id":"rust-stack","text":"Node.js"}]"#).unwrap();
    assert!(!report.passed);
    assert_eq!(report.evaluations[0].case_id, "rust-stack");
    assert!(!report.evaluations[0].passed);
    assert!(report.evaluations[1].passed);
    let duplicate =
        br#"[{"case_id":"rust-stack","text":"Rust"},{"case_id":"rust-stack","text":"Rust"}]"#;
    assert_eq!(
        ledger.evaluate_batch(duplicate).unwrap_err(),
        "duplicate evaluation answer"
    );
}

#[test]
fn evaluation_byte_limit_counts_utf8_and_rejects_nul() {
    let ledger = Ledger::from_slice(&reviewed()).unwrap();
    let prefix = "Rust and SQLite";
    let remaining = 16 * 1024 - prefix.len();
    let at_limit = format!(
        "{prefix}{}{}",
        "界".repeat(remaining / 3),
        " ".repeat(remaining % 3)
    );
    assert_eq!(at_limit.len(), 16 * 1024);
    assert!(
        ledger
            .check_eval_case("rust-stack", &at_limit)
            .unwrap()
            .passed
    );
    assert!(
        ledger
            .check_eval_case("rust-stack", &(at_limit + " "))
            .is_err()
    );
    assert!(
        ledger
            .check_eval_case("rust-stack", "Rust and SQLite\0")
            .is_err()
    );
}

#[test]
fn correction_is_only_a_draft_and_no_input_can_claim_approval_or_choose_a_file() {
    let ledger = Ledger::from_slice(&selected()).unwrap();
    let draft = ledger
        .call(
            "lninl_draft_correction",
            json!({"claim_id":"claim-1","proposed_text":"Rust","reason":"Correct technology list"}),
        )
        .unwrap();
    assert_eq!(draft["status"], "pending_review");
    assert_eq!(draft["persisted"], false);
    assert_eq!(draft["original_text"], "Rust and SQLite");
    assert!(
        ledger
            .call(
                "lninl_draft_correction",
                json!({"claim_id":"claim-1","proposed_text":"x","reason":"x","approved":true})
            )
            .is_err()
    );
    assert!(
        ledger
            .call(
                "lninl_search_memory",
                json!({"query":"Rust","path":"elsewhere.json"})
            )
            .is_err()
    );
    assert!(
        ledger
            .call("lninl_search_memory", json!({"query":"Rust","limit":11}))
            .is_err()
    );
    assert!(ledger.call("lninl_approve", json!({})).is_err());
}

#[test]
fn persistent_worker_preserves_frame_ids_and_stays_live_after_tool_error() {
    let ledger = Ledger::from_slice(&selected()).unwrap();
    let input = [
        json!({"id":1,"event":"tool","workspace":"/fixture","data":{"name":"lninl_get_approval","arguments":{"suggestion_id":"suggestion-1"}}}),
        json!({"id":2,"event":"tool","workspace":"/fixture","data":{"name":"lninl_search_memory","arguments":{"query":"Rust","path":"other.json"}}}),
        json!({"id":3,"event":"tool","workspace":"/fixture","data":{"name":"lninl_search_memory","arguments":{"query":"Rust"}}}),
    ].map(|v| v.to_string()+"\n").concat();
    let mut output = Vec::new();
    serve(&ledger, input.as_bytes(), &mut output).unwrap();
    let rows = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter()
            .map(|v| v["id"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(rows[0]["data"]["output"].is_string());
    assert_eq!(rows[1]["error"], "invalid tool arguments");
    assert!(
        rows[2]["data"]["output"]
            .as_str()
            .unwrap()
            .contains("claim-1")
    );
    assert!(serve(&ledger, b"{}".as_slice(), Vec::new()).is_err());
    let mut oversized = vec![b' '; 128 * 1024];
    oversized.push(b'\n');
    assert!(serve(&ledger, oversized.as_slice(), Vec::new()).is_err());
}

#[test]
fn manifest_has_only_explicit_tools_and_one_worker_binding() {
    let m = manifest("/worker", "/ledger.json");
    assert_eq!(m["hooks"], json!([]));
    let tools = m["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 5);
    assert!(
        tools
            .iter()
            .all(|t| t["exec"] == json!(["/worker", "serve", "/ledger.json"]))
    );
}
