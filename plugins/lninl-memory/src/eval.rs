use crate::{Checked, Ledger, valid_id, valid_text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub const CASE_LIMIT: usize = 128;
pub const CASE_FILE_LIMIT: usize = 32 * 1024;
pub const ANSWER_LIMIT: usize = 16 * 1024;
pub const BATCH_LIMIT: usize = 14 * 1024 * 1024;
const RULE_LIMIT: usize = 8;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EvalCase {
    case_id: String,
    claim_id: String,
    claim_updated_at: String,
    prompt: String,
    must_include: Vec<String>,
    must_not_include: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DraftEval {
    case_id: String,
    claim_id: String,
    prompt: String,
    must_include: Vec<String>,
    must_not_include: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckEval {
    pub case_id: String,
    pub text: String,
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn rules_valid(
    case_id: &str,
    claim_id: &str,
    prompt: &str,
    include: &[String],
    exclude: &[String],
) -> Checked<()> {
    if !valid_id(case_id)
        || !valid_id(claim_id)
        || !valid_text(prompt, 2048)
        || include.len() > RULE_LIMIT
        || exclude.len() > RULE_LIMIT
        || (include.is_empty() && exclude.is_empty())
    {
        return Err("invalid evaluation case or assertion count");
    }
    fn normalized(rules: &[String]) -> Checked<HashSet<String>> {
        let mut unique = HashSet::new();
        for rule in rules {
            if !valid_text(rule, 256) || !unique.insert(normalize(rule)) {
                return Err("invalid or duplicate evaluation assertion");
            }
        }
        Ok(unique)
    }
    let required = normalized(include)?;
    let forbidden = normalized(exclude)?;
    if required
        .iter()
        .any(|required| forbidden.iter().any(|term| required.contains(term)))
    {
        return Err("evaluation assertions cannot both pass");
    }
    Ok(())
}

pub fn valid_answer(text: &str) -> bool {
    text.len() <= ANSWER_LIMIT && !text.chars().any(|ch| ch == '\0')
}

impl DraftEval {
    pub(crate) fn validate(&self) -> Checked<()> {
        rules_valid(
            &self.case_id,
            &self.claim_id,
            &self.prompt,
            &self.must_include,
            &self.must_not_include,
        )
    }
}

impl EvalCase {
    pub fn from_slice(bytes: &[u8]) -> Checked<Self> {
        if bytes.len() > CASE_FILE_LIMIT {
            return Err("evaluation case exceeds 32 KiB");
        }
        let case: Self = serde_json::from_slice(bytes).map_err(
            |_| "invalid evaluation case JSON; use the case object, not the draft envelope",
        )?;
        case.validate()?;
        Ok(case)
    }

    fn validate(&self) -> Checked<()> {
        if !valid_text(&self.claim_updated_at, 64) {
            return Err("invalid case claim revision");
        }
        rules_valid(
            &self.case_id,
            &self.claim_id,
            &self.prompt,
            &self.must_include,
            &self.must_not_include,
        )
    }

    fn evaluate(&self, text: &str) -> EvalResult<'_> {
        let text = normalize(text);
        let missing: Vec<_> = self
            .must_include
            .iter()
            .filter(|term| !text.contains(&normalize(term)))
            .map(String::as_str)
            .collect();
        let forbidden: Vec<_> = self
            .must_not_include
            .iter()
            .filter(|term| text.contains(&normalize(term)))
            .map(String::as_str)
            .collect();
        EvalResult {
            case_id: &self.case_id,
            claim_id: &self.claim_id,
            empty_output: text.is_empty(),
            passed: !text.is_empty() && missing.is_empty() && forbidden.is_empty(),
            missing,
            forbidden,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct EvalResult<'a> {
    pub case_id: &'a str,
    pub claim_id: &'a str,
    pub passed: bool,
    pub empty_output: bool,
    pub missing: Vec<&'a str>,
    pub forbidden: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct BatchResult<'a> {
    pub passed: bool,
    pub evaluations: Vec<EvalResult<'a>>,
    pub missing_answers: Vec<&'a str>,
}

pub(crate) fn validate_cases(ledger: &Ledger) -> Checked<()> {
    if ledger.eval_cases.len() > CASE_LIMIT {
        return Err("too many evaluation cases");
    }
    let claims: BTreeMap<_, _> = ledger
        .claims
        .iter()
        .map(|claim| (claim.id.as_str(), claim.updated_at.as_str()))
        .collect();
    let mut seen = HashSet::new();
    for case in &ledger.eval_cases {
        case.validate()?;
        if !seen.insert(&case.case_id) {
            return Err("duplicate evaluation case ID");
        }
        let revision = claims
            .get(case.claim_id.as_str())
            .ok_or("evaluation case refers to an unselected claim")?;
        if *revision != case.claim_updated_at {
            return Err("evaluation case claim changed; review the case again");
        }
    }
    Ok(())
}

impl Ledger {
    pub(crate) fn draft_eval(&self, draft: DraftEval) -> Checked<Value> {
        let claim = self
            .claims
            .iter()
            .find(|claim| claim.id == draft.claim_id)
            .ok_or("claim is not present in this snapshot")?;
        if self
            .eval_cases
            .iter()
            .any(|case| case.case_id == draft.case_id)
        {
            return Err("evaluation case ID already exists");
        }
        let case = EvalCase {
            case_id: draft.case_id,
            claim_id: draft.claim_id,
            claim_updated_at: claim.updated_at.clone(),
            prompt: draft.prompt,
            must_include: draft.must_include,
            must_not_include: draft.must_not_include,
        };
        Ok(
            json!({"kind":"eval_case_draft","status":"pending_review","persisted":false,"case":case}),
        )
    }

    pub fn add_eval_case(mut self, case: EvalCase) -> Checked<Vec<u8>> {
        self.eval_cases.push(case);
        crate::validate(&self)?;
        let mut bytes =
            serde_json::to_vec_pretty(&self).map_err(|_| "could not serialize ledger")?;
        bytes.push(b'\n');
        if bytes.len() > crate::LEDGER_LIMIT {
            return Err("updated ledger exceeds 512 KiB");
        }
        Ok(bytes)
    }

    pub fn check_eval_case(&self, id: &str, text: &str) -> Checked<EvalResult<'_>> {
        if !valid_id(id) || !valid_answer(text) {
            return Err("invalid evaluation case ID or output");
        }
        let case = self
            .eval_cases
            .iter()
            .find(|case| case.case_id == id)
            .ok_or("reviewed evaluation case not found")?;
        Ok(case.evaluate(text))
    }

    pub fn evaluate_batch(&self, responses: &[u8]) -> Checked<BatchResult<'_>> {
        if responses.len() > BATCH_LIMIT || self.eval_cases.is_empty() {
            return Err("oversized batch or no reviewed evaluation cases");
        }
        let responses: Vec<CheckEval> =
            serde_json::from_slice(responses).map_err(|_| "invalid evaluation answers JSON")?;
        if responses.len() > self.eval_cases.len() {
            return Err("too many evaluation answers");
        }
        let mut answers = BTreeMap::new();
        for response in responses {
            if !valid_answer(&response.text)
                || !self
                    .eval_cases
                    .iter()
                    .any(|case| case.case_id == response.case_id)
            {
                return Err("invalid output or unknown evaluation case ID");
            }
            if answers.insert(response.case_id, response.text).is_some() {
                return Err("duplicate evaluation answer");
            }
        }
        let mut evaluations = Vec::new();
        let mut missing_answers = Vec::new();
        for case in &self.eval_cases {
            match answers.get(&case.case_id) {
                Some(text) => evaluations.push(case.evaluate(text)),
                None => missing_answers.push(case.case_id.as_str()),
            }
        }
        Ok(BatchResult {
            passed: missing_answers.is_empty() && evaluations.iter().all(|eval| eval.passed),
            evaluations,
            missing_answers,
        })
    }
}
