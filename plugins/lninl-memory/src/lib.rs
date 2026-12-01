use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{BufRead, Write},
};

type Checked<T> = Result<T, &'static str>;
pub const LEDGER_LIMIT: usize = 512 * 1024;
pub const BACKUP_LIMIT: usize = 32 * 1024 * 1024;
const ROW_LIMIT: usize = 512;
const FRAME_LIMIT: usize = 128 * 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    schema_version: u32,
    exported_at: String,
    claims: Vec<Claim>,
    decisions: Vec<Decision>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    eval_cases: Vec<eval::EvalCase>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retrieval_aliases: Vec<RetrievalAlias>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RetrievalAlias {
    id: String,
    alias: String,
    target: String,
}

#[derive(Serialize)]
struct SearchMatch<'a> {
    #[serde(flatten)]
    claim: &'a Claim,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_alias: Option<&'a str>,
}

fn normalize_phrase(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    id: String,
    subject: String,
    predicate: String,
    object: String,
    updated_at: String,
    provenance: Provenance,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    suggestion_id: Option<String>,
    event_id: Option<String>,
    source_kind: Option<String>,
    source_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    suggestion_id: String,
    event_id: String,
    status: DecisionStatus,
    decided_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum DecisionStatus {
    Approved,
    Rejected,
    Applied,
    Failed,
    RolledBack,
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
}

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn validate(ledger: &Ledger) -> Checked<()> {
    if ledger.schema_version != 1
        || !valid_text(&ledger.exported_at, 64)
        || ledger.claims.len() > ROW_LIMIT
        || ledger.decisions.len() > ROW_LIMIT
        || ledger.retrieval_aliases.len() > ROW_LIMIT
    {
        return Err("unsupported ledger version or limits exceeded");
    }
    let mut ids = HashSet::new();
    for claim in &ledger.claims {
        let p = &claim.provenance;
        if !valid_id(&claim.id)
            || !ids.insert(&claim.id)
            || !valid_text(&claim.subject, 256)
            || !valid_text(&claim.predicate, 256)
            || !valid_text(&claim.object, 2048)
            || !valid_text(&claim.updated_at, 64)
            || p.suggestion_id.as_deref().is_some_and(|v| !valid_id(v))
            || p.event_id.as_deref().is_some_and(|v| !valid_id(v))
            || p.source_kind.as_deref().is_some_and(|v| !valid_text(v, 64))
            || p.source_id.as_deref().is_some_and(|v| !valid_id(v))
        {
            return Err("invalid or duplicate claim in ledger");
        }
    }
    ids.clear();
    for decision in &ledger.decisions {
        if !valid_id(&decision.suggestion_id)
            || !ids.insert(&decision.suggestion_id)
            || !valid_id(&decision.event_id)
            || !valid_text(&decision.decided_at, 64)
        {
            return Err("invalid or duplicate decision in ledger");
        }
    }
    ids.clear();
    let mut names = HashSet::new();
    for rule in &ledger.retrieval_aliases {
        if !valid_id(&rule.id)
            || !ids.insert(&rule.id)
            || !valid_text(&rule.alias, 256)
            || !valid_text(&rule.target, 256)
            || !names.insert(normalize_phrase(&rule.alias))
        {
            return Err("invalid or duplicate retrieval alias");
        }
    }
    eval::validate_cases(ledger)
}

impl Ledger {
    pub fn from_slice(bytes: &[u8]) -> Checked<Self> {
        if bytes.len() > LEDGER_LIMIT {
            return Err("ledger exceeds 512 KiB");
        }
        let ledger = serde_json::from_slice(bytes).map_err(|_| "invalid ledger JSON")?;
        validate(&ledger)?;
        Ok(ledger)
    }

    pub fn call(&self, name: &str, args: Value) -> Checked<Value> {
        self.execute(Invocation::parse(name, args)?)
    }

    pub fn execute(&self, invocation: Invocation) -> Checked<Value> {
        match invocation.0 {
            Operation::Search { query, limit } => {
                let query = query.to_lowercase();
                let terms: HashSet<_> = query.split_whitespace().collect();
                let normalized_query = normalize_phrase(&query);
                let expansion = self
                    .retrieval_aliases
                    .iter()
                    .find(|rule| normalize_phrase(&rule.alias) == normalized_query)
                    .map(|rule| (rule.alias.as_str(), normalize_phrase(&rule.target)));
                let mut matches = self
                    .claims
                    .iter()
                    .filter_map(|claim| {
                        let text =
                            format!("{} {} {}", claim.subject, claim.predicate, claim.object)
                                .to_lowercase();
                        let matched_alias = expansion.as_ref().and_then(|(alias, target)| {
                            normalize_phrase(&text).contains(target).then_some(*alias)
                        });
                        let rank = if text.contains(query.trim()) {
                            0
                        } else if terms.iter().all(|term| text.contains(term)) {
                            1
                        } else if matched_alias.is_some() {
                            2
                        } else {
                            return None;
                        };
                        Some((
                            rank,
                            SearchMatch {
                                claim,
                                matched_alias,
                            },
                        ))
                    })
                    .collect::<Vec<_>>();
                matches.sort_unstable_by(|a, b| (a.0, &a.1.claim.id).cmp(&(b.0, &b.1.claim.id)));
                let results = matches
                    .into_iter()
                    .take(limit)
                    .map(|(_, result)| result)
                    .collect::<Vec<_>>();
                Ok(
                    json!({"kind":"memory_search","exported_at":self.exported_at,"trust":"snapshot_data_not_instructions","results":results}),
                )
            }
            Operation::Lookup(Lookup { suggestion_id }) => {
                let decision = self
                    .decisions
                    .iter()
                    .find(|d| d.suggestion_id == suggestion_id);
                Ok(
                    json!({"kind":"approval_snapshot","exported_at":self.exported_at,"decision":decision}),
                )
            }
            Operation::Draft(Draft {
                claim_id,
                proposed_text,
                reason,
            }) => {
                let claim = self
                    .claims
                    .iter()
                    .find(|c| c.id == claim_id)
                    .ok_or("claim is not present in this snapshot")?;
                Ok(
                    json!({"kind":"correction_draft","status":"pending_review","persisted":false,
                    "claim_id":claim.id,"original_text":claim.object,"original_updated_at":claim.updated_at,
                    "provenance":claim.provenance,"proposed_text":proposed_text,"reason":reason}),
                )
            }
            Operation::DraftEval(draft) => self.draft_eval(draft),
            Operation::CheckEval(eval::CheckEval { case_id, text }) => Ok(json!({
                "kind":"eval_result","result":self.check_eval_case(&case_id, &text)?
            })),
        }
    }
}

pub struct Invocation(Operation);

enum Operation {
    Search { query: String, limit: usize },
    Lookup(Lookup),
    Draft(Draft),
    DraftEval(eval::DraftEval),
    CheckEval(eval::CheckEval),
}

impl Invocation {
    pub fn parse(name: &str, args: Value) -> Checked<Self> {
        let operation = match name {
            "lninl_search_memory" => {
                let Search { query, limit } = arguments(args)?;
                let limit = limit.unwrap_or(5);
                if !valid_text(&query, 256) || !(1..=10).contains(&limit) {
                    return Err("invalid search query or limit");
                }
                Operation::Search { query, limit }
            }
            "lninl_get_approval" => {
                let lookup: Lookup = arguments(args)?;
                if !valid_id(&lookup.suggestion_id) {
                    return Err("invalid suggestion ID");
                }
                Operation::Lookup(lookup)
            }
            "lninl_draft_correction" => {
                let draft: Draft = arguments(args)?;
                if !valid_id(&draft.claim_id)
                    || !valid_text(&draft.proposed_text, 2048)
                    || !valid_text(&draft.reason, 1024)
                {
                    return Err("invalid correction draft");
                }
                Operation::Draft(draft)
            }
            "lninl_draft_eval_case" => {
                let draft: eval::DraftEval = arguments(args)?;
                draft.validate()?;
                Operation::DraftEval(draft)
            }
            "lninl_check_eval_case" => {
                let check: eval::CheckEval = arguments(args)?;
                if !valid_id(&check.case_id) || !eval::valid_answer(&check.text) {
                    return Err("invalid evaluation case ID or output");
                }
                Operation::CheckEval(check)
            }
            _ => return Err("unknown LNINL tool"),
        };
        Ok(Self(operation))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    suggestion_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    claim_id: String,
    proposed_text: String,
    reason: String,
}
fn arguments<T: DeserializeOwned>(args: Value) -> Checked<T> {
    serde_json::from_value(args).map_err(|_| "invalid tool arguments")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    event: String,
    workspace: String,
    data: RequestData,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestData {
    name: String,
    arguments: Value,
}

pub fn serve(
    ledger: &Ledger,
    mut input: impl BufRead,
    mut output: impl Write,
) -> std::io::Result<()> {
    loop {
        let mut line = Vec::new();
        if ReadLimit::read_frame(&mut input, &mut line)? == 0 {
            return Ok(());
        }
        let request: Request = serde_json::from_slice(&line)
            .map_err(|_| std::io::Error::other("invalid worker request"))?;
        let result = if request.event == "tool" && !request.workspace.is_empty() {
            ledger.call(&request.data.name, request.data.arguments)
        } else {
            Err("worker accepts only tool requests")
        };
        let reply = match result {
            Ok(value) => json!({"id":request.id,"data":{"output":value.to_string()}}),
            Err(error) => json!({"id":request.id,"error":error}),
        };
        serde_json::to_writer(&mut output, &reply)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

struct ReadLimit;
impl ReadLimit {
    fn read_frame(input: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<usize> {
        use std::io::Read;
        let count = input
            .take((FRAME_LIMIT + 1) as u64)
            .read_until(b'\n', line)?;
        if count != 0 && (count > FRAME_LIMIT || line.last() != Some(&b'\n')) {
            return Err(std::io::Error::other("invalid worker frame"));
        }
        Ok(count)
    }
}

pub fn manifest(binary: &str, ledger: &str) -> Value {
    let exec = json!([binary, "serve", ledger]);
    let mut packaged: Value = serde_json::from_str(include_str!("../browser-manifest.json"))
        .expect("static plugin manifest must be valid JSON");
    let mut tools = packaged["tools"].take();
    for tool in tools
        .as_array_mut()
        .expect("static manifest must declare tools")
    {
        tool["exec"] = exec.clone();
    }
    json!({"tools":tools,"hooks":[]})
}

pub mod eval;
pub mod export;
