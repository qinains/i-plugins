use super::{
    BACKUP_LIMIT, Checked, Claim, Decision, DecisionStatus, LEDGER_LIMIT, Ledger, Provenance,
    ROW_LIMIT, RetrievalAlias, valid_id, validate,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
struct Backup {
    version: String,
    exported_at: String,
    knowledge_claims: Vec<BackupClaim>,
    learning_suggestions: Vec<BackupSuggestion>,
    learning_events: Vec<BackupEvent>,
    #[serde(default)]
    retrieval_aliases: Vec<BackupAlias>,
}

#[derive(Deserialize)]
struct BackupAlias {
    id: String,
    alias: String,
    target: String,
    status: String,
}

#[derive(Deserialize)]
struct BackupClaim {
    id: String,
    subject: String,
    predicate: String,
    object: String,
    status: String,
    updated_at: String,
    source_suggestion_id: Option<String>,
}

#[derive(Deserialize)]
struct BackupSuggestion {
    id: String,
    event_id: String,
    status: String,
    decided_at: Option<String>,
}

#[derive(Deserialize)]
struct BackupEvent {
    id: String,
    source_kind: String,
    source_id: Option<String>,
}

fn index<T>(items: &[T], key: impl Fn(&T) -> &str) -> Checked<HashMap<&str, &T>> {
    let mut index = HashMap::new();
    for item in items {
        if index.insert(key(item), item).is_some() {
            return Err("duplicate record ID in backup");
        }
    }
    Ok(index)
}

fn selection(ids: &[String]) -> bool {
    let mut seen = HashSet::new();
    ids.len() <= ROW_LIMIT && ids.iter().all(|id| valid_id(id) && seen.insert(id))
}

pub fn export_selected(
    backup: &[u8],
    claim_ids: &[String],
    suggestion_ids: &[String],
) -> Checked<Vec<u8>> {
    export_selected_with_aliases(backup, claim_ids, suggestion_ids, &[])
}

pub fn export_selected_with_aliases(
    backup: &[u8],
    claim_ids: &[String],
    suggestion_ids: &[String],
    alias_ids: &[String],
) -> Checked<Vec<u8>> {
    if backup.len() > BACKUP_LIMIT {
        return Err("backup exceeds 32 MiB");
    }
    if claim_ids.is_empty() && suggestion_ids.is_empty()
        || !selection(claim_ids)
        || !selection(suggestion_ids)
        || !selection(alias_ids)
    {
        return Err("select unique claim or suggestion IDs explicitly");
    }
    if !alias_ids.is_empty() && claim_ids.is_empty() {
        return Err("retrieval aliases require at least one selected claim");
    }
    let backup: Backup = serde_json::from_slice(backup).map_err(|_| "invalid LNINL backup JSON")?;
    if backup.version != "1.0.0" {
        return Err("unsupported LNINL backup version");
    }
    let claims = index(&backup.knowledge_claims, |r| &r.id)?;
    let suggestions = index(&backup.learning_suggestions, |r| &r.id)?;
    let events = index(&backup.learning_events, |r| &r.id)?;
    let mut ledger = Ledger {
        schema_version: 1,
        exported_at: backup.exported_at,
        claims: vec![],
        decisions: vec![],
        eval_cases: vec![],
        retrieval_aliases: vec![],
    };
    for id in claim_ids {
        let r = claims
            .get(id.as_str())
            .ok_or("selected claim does not exist")?;
        if r.status != "confirmed" {
            return Err("only confirmed claims can be exported");
        }
        let suggestion = r
            .source_suggestion_id
            .as_deref()
            .and_then(|id| suggestions.get(id));
        let event = suggestion.and_then(|suggestion| events.get(suggestion.event_id.as_str()));
        let provenance = Provenance {
            suggestion_id: r.source_suggestion_id.clone(),
            event_id: suggestion.map(|s| s.event_id.clone()),
            source_kind: event
                .filter(|evt| valid_id(&evt.source_kind) && evt.source_kind.len() <= 64)
                .map(|evt| evt.source_kind.clone()),
            source_id: event
                .and_then(|evt| evt.source_id.as_ref().filter(|id| valid_id(id)).cloned()),
        };
        ledger.claims.push(Claim {
            id: r.id.clone(),
            subject: r.subject.clone(),
            predicate: r.predicate.clone(),
            object: r.object.clone(),
            updated_at: r.updated_at.clone(),
            provenance,
        });
    }
    for id in suggestion_ids {
        let r = suggestions
            .get(id.as_str())
            .ok_or("selected suggestion does not exist")?;
        let status = match r.status.as_str() {
            "approved" => DecisionStatus::Approved,
            "rejected" => DecisionStatus::Rejected,
            "applied" => DecisionStatus::Applied,
            "failed" => DecisionStatus::Failed,
            "rolled_back" => DecisionStatus::RolledBack,
            _ => return Err("selected suggestion has no supported final decision"),
        };
        let decided_at = r
            .decided_at
            .clone()
            .ok_or("selected suggestion has no decision timestamp")?;
        ledger.decisions.push(Decision {
            suggestion_id: r.id.clone(),
            event_id: r.event_id.clone(),
            status,
            decided_at,
        });
    }
    if !alias_ids.is_empty() {
        let aliases = index(&backup.retrieval_aliases, |r| &r.id)?;
        for id in alias_ids {
            let r = aliases
                .get(id.as_str())
                .ok_or("selected retrieval alias does not exist")?;
            if r.status != "active" {
                return Err("only active retrieval aliases can be exported");
            }
            ledger.retrieval_aliases.push(RetrievalAlias {
                id: r.id.clone(),
                alias: r.alias.clone(),
                target: r.target.clone(),
            });
        }
    }
    validate(&ledger)?;
    let mut bytes = serde_json::to_vec_pretty(&ledger).map_err(|_| "could not serialize ledger")?;
    bytes.push(b'\n');
    if bytes.len() > LEDGER_LIMIT {
        return Err("selection exceeds 512 KiB; select fewer records");
    }
    Ok(bytes)
}
