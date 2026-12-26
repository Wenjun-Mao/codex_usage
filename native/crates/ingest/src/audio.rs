//! Sound is an independent observation, never a language counter or a price.
//! Staged replays carry only the allowlisted projection, not the MCP payload.
mod boundary;
mod coverage;
mod idle;
mod receipt;
mod recovery;
mod window;
pub use idle::resume_audio;
pub use recovery::audio_pending;

use crate::{
    events::aliases,
    project::{Parents, Project},
    state::State,
};
use anyhow::Result;
pub(crate) use coverage::mark_replay;
use receipt::{Fact, Kind, Outcome};
pub(super) use recovery::recover;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Batch {
    groups: Vec<Group>,
    #[serde(skip)]
    new_owner: bool,
}

#[derive(Serialize, Deserialize)]
struct Group {
    facts: Vec<Fact>,
    project: Project,
    parent: String,
}

#[derive(Default)]
pub(crate) struct Publication {
    pub current: Batch,
    pub staged: Option<crate::stage::Install>,
    pub prefix: Option<i64>,
}

impl Publication {
    // Resolve parents only after all source worksets are installed. The
    // stage digest authenticates each pass without retaining every chunk.
    pub fn publish(self, db: &Connection, generation: i64, parents: &mut Parents) -> Result<()> {
        if let Some(stage) = self.staged {
            for batch in stage.sounds(db) {
                batch?.publish(db, generation, None, parents)?;
            }
            stage.finish(db)?;
        }
        self.current.publish(db, generation, self.prefix, parents)
    }
}

impl Batch {
    pub fn extend(&mut self, other: Self) {
        self.groups.extend(other.groups);
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn observe(&mut self, state: &mut State, row: &Value, raw: &[u8], project_root: &Path) {
        let p = &row["payload"];
        match (row["type"].as_str(), p["type"].as_str()) {
            (Some("session_meta"), _) => {
                self.new_owner = true;
                state.audio_turn_closed = true;
            }
            (Some("turn_context"), _) | (Some("event_msg"), Some("task_started")) => {
                state.audio_turn_closed = p["turn_id"].as_str().is_none_or(str::is_empty);
            }
            (Some("event_msg"), Some("task_complete" | "task_aborted" | "turn_aborted")) => {
                state.audio_turn_closed = true;
            }
            (Some("event_msg"), Some("item_completed")) => {
                let owner = &state.root_session_id;
                if state.audio_turn_closed
                    || state.metadata.session_id != *owner
                    || state.root_metadata.is_none()
                    || !receipt::possible(raw)
                    || (state.root_session_is_fork
                        && state.root_inline_replay_possible
                        && (!state.subagent_own_activity_started || !state.counted_root_fork_usage))
                {
                    return;
                }
                if let Some((turn, fact)) = Fact::read(raw, owner)
                    && turn == state.current_turn_id
                {
                    // One metadata projection per header, not per tool call.
                    if self.new_owner || self.groups.is_empty() {
                        let mut project =
                            Project::from_metadata(&state.metadata, Some(project_root));
                        if project.key == *owner || project.label == *owner {
                            project = unassigned(&fact.owner);
                        }
                        self.groups.push(Group {
                            facts: Vec::new(),
                            project,
                            parent: state.metadata.parent_thread_id.clone(),
                        });
                        self.new_owner = false;
                    }
                    self.groups.last_mut().unwrap().facts.push(fact);
                }
            }
            _ => {}
        }
    }

    /// A verified inode rotation copies the proven prefix exactly once; a
    /// semantic rewrite, including an archive restore, starts from nothing.
    pub fn publish(
        self,
        db: &Connection,
        generation: i64,
        prefix: Option<i64>,
        parents: &mut Parents,
    ) -> Result<()> {
        if self.is_empty() && prefix.is_none() {
            return Ok(());
        }
        usage_ledger::audio::install(db)?;
        if let Some(old) = prefix {
            db.execute(
                "INSERT INTO ledger_audio_events
                 SELECT ?1,call_hash,owner_hash,receipt_hash,timestamp_us,project_id,kind,outcome,
                        requested_ms,elapsed_ms,wav_bytes,allow_estimate
                 FROM ledger_audio_events WHERE generation_id=?2",
                (generation, old),
            )?;
        }
        for e in self.groups {
            let mut project = e.project;
            if !e.parent.is_empty()
                && let Some(p) = parents.resolve(db, &e.parent)?
            {
                project = project.inherit(&p);
            }
            let project_id = direct_project(db, project)?;
            for fact in e.facts {
                fact.write(db, generation, project_id)?;
            }
        }
        Ok(())
    }
}

fn unassigned(owner_hash: &str) -> Project {
    Project {
        key: format!("sound-unassigned:{owner_hash}"),
        label: "Unassigned".into(),
        aliases: vec![],
        cwd: String::new(),
        repository: String::new(),
        branch: String::new(),
    }
}

fn direct_project(db: &Connection, project: Project) -> Result<i64> {
    db.prepare_cached(
        "INSERT INTO ledger_projects(project_key,label,aliases_json,repository_url)
                 VALUES(?,?,?,?) ON CONFLICT(project_key) DO NOTHING",
    )?
    .execute(params![
        project.key,
        project.label,
        aliases(&project.aliases),
        project.repository
    ])?;
    let project_id = db
        .prepare_cached("SELECT project_id FROM ledger_projects WHERE project_key=?")?
        .query_row([project.key], |r| r.get::<_, i64>(0))?;
    Ok(project_id)
}

impl Fact {
    fn write(&self, db: &Connection, generation: i64, project_id: i64) -> Result<bool> {
        let kind = match self.kind {
            Kind::Generate => "generate",
            Kind::Extend => "extend",
            Kind::Lookup => "lookup",
        };
        let outcome = match self.outcome {
            Outcome::Succeeded => "succeeded",
            Outcome::Attempted => "attempted",
            Outcome::Failed => "failed",
            Outcome::Unverified => "unverified",
        };
        // A repeated call ID does not create an extra output. Contradictory
        // evidence must never increase the estimated spend.
        let n = db
            .prepare_cached(
                "INSERT INTO ledger_audio_events VALUES(?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(generation_id,call_hash) DO UPDATE SET
                outcome='unverified',allow_estimate=0,wav_bytes=NULL
             WHERE outcome!='unverified' AND
                (owner_hash!=excluded.owner_hash OR receipt_hash!=excluded.receipt_hash
                 OR kind!=excluded.kind OR outcome!=excluded.outcome
                 OR requested_ms IS NOT excluded.requested_ms OR wav_bytes IS NOT excluded.wav_bytes
                 OR allow_estimate!=excluded.allow_estimate)",
            )?
            .execute(params![
                generation,
                self.call,
                self.owner,
                self.receipt,
                self.timestamp_us,
                project_id,
                kind,
                outcome,
                self.requested_ms,
                self.elapsed_ms,
                self.wav_bytes,
                self.allow_estimate
            ])?;
        Ok(n > 0)
    }
}
