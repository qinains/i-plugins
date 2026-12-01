use i_wasm_sdk::{HostResponse, Plugin, StepOutput, ToolRequest, export_plugin, host_read};
use lninl_memory::{Invocation, Ledger};

const SNAPSHOT_PATH: &str = "lninl-memory.json";

#[derive(Default)]
pub struct Memory {
    pending: Option<Invocation>,
}

fn failure(error: &str) -> StepOutput {
    StepOutput::Error {
        error: error.into(),
    }
}

impl Plugin for Memory {
    fn start(&mut self, request: ToolRequest) -> StepOutput {
        match Invocation::parse(&request.data.name, request.data.arguments) {
            Ok(invocation) => {
                self.pending = Some(invocation);
                host_read(1, SNAPSHOT_PATH)
            }
            Err(error) => failure(error),
        }
    }

    fn resume(&mut self, response: HostResponse) -> StepOutput {
        let Some(invocation) = self.pending.take() else {
            return failure("no pending invocation");
        };
        if !response.ok {
            return failure("cannot read lninl-memory.json in this workspace");
        }
        let Some(text) = response
            .result
            .as_ref()
            .and_then(|value| value["text"].as_str())
        else {
            return failure("invalid workspace read response");
        };
        match Ledger::from_slice(text.as_bytes()).and_then(|ledger| ledger.execute(invocation)) {
            Ok(value) => StepOutput::Done {
                output: value.to_string(),
            },
            Err(error) => failure(error),
        }
    }
}

export_plugin!(crate::Memory);

#[cfg(test)]
mod tests {
    use super::*;
    use i_wasm_sdk::{Machine, StepInput, Value, json, serde_json};

    fn start(name: &str, args: Value) -> StepInput {
        serde_json::from_value(json!({"type":"start","request":{
            "id":"fixture","workspace_id":"default","event":"tool",
            "data":{"name":name,"arguments":args}
        }}))
        .unwrap()
    }

    #[test]
    fn invalid_arguments_never_request_workspace_access() {
        let mut machine = Machine::<Memory>::default();
        assert!(matches!(
            machine.step(start(
                "lninl_search_memory",
                json!({"query":"Rust","path":"other.json"})
            )),
            StepOutput::Error { .. }
        ));
        let mut machine = Machine::<Memory>::default();
        assert!(matches!(
            machine.step(start(
                "lninl_draft_correction",
                json!({"claim_id":"x","proposed_text":"x","reason":"x","approved":true})
            )),
            StepOutput::Error { .. }
        ));
    }

    #[test]
    fn uses_only_the_fixed_read_path_and_does_not_echo_host_errors() {
        let mut machine = Machine::<Memory>::default();
        let StepOutput::HostCall { request } = machine.step(start(
            "lninl_get_approval",
            json!({"suggestion_id":"fixture"}),
        )) else {
            panic!("expected a read request")
        };
        assert_eq!(request.op, "fs.read");
        assert_eq!(request.args, json!({"path":"lninl-memory.json"}));
        let reply = machine.step(StepInput::Resume {
            response: HostResponse {
                id: request.id,
                ok: false,
                result: None,
                error: Some("private host diagnostic".into()),
            },
        });
        let StepOutput::Error { error } = reply else {
            panic!("expected a read failure")
        };
        assert_eq!(error, "cannot read lninl-memory.json in this workspace");
    }

    fn search(result: Value) -> StepOutput {
        let mut machine = Machine::<Memory>::default();
        let StepOutput::HostCall { request } = machine.step(start(
            "lninl_search_memory",
            json!({"query":"primary stack"}),
        )) else {
            panic!("expected a new workspace read")
        };
        machine.step(StepInput::Resume {
            response: HostResponse {
                id: request.id,
                ok: true,
                result: Some(result),
                error: None,
            },
        })
    }

    #[test]
    fn successful_reads_still_require_a_valid_bounded_snapshot() {
        for (result, expected) in [
            (json!({"text":42}), "invalid workspace read response"),
            (json!({"text":"["}), "invalid ledger JSON"),
            (
                json!({"text":" ".repeat(lninl_memory::LEDGER_LIMIT + 1)}),
                "ledger exceeds 512 KiB",
            ),
        ] {
            let StepOutput::Error { error } = search(result) else {
                panic!("expected snapshot validation error")
            };
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn workspace_reads_match_native_search_with_and_without_aliases() {
        use lninl_memory::export::{export_selected, export_selected_with_aliases};
        let backup = include_bytes!("../../tests/fixture-backup.json");
        let claims = ["claim-1".into()];
        let with_alias =
            export_selected_with_aliases(backup, &claims, &[], &["alias-1".into()]).unwrap();
        let without_alias = export_selected(backup, &claims, &[]).unwrap();
        for (bytes, expected_hits) in [(with_alias, 1), (without_alias, 0)] {
            let expected = Ledger::from_slice(&bytes)
                .unwrap()
                .call("lninl_search_memory", json!({"query":"primary stack"}))
                .unwrap();
            let StepOutput::Done { output } =
                search(json!({"text":String::from_utf8(bytes).unwrap()}))
            else {
                panic!("expected search output")
            };
            let actual: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(actual["results"].as_array().unwrap().len(), expected_hits);
            assert_eq!(actual, expected);
        }
    }
}
