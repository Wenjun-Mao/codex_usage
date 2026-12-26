use crate::wire::*;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use serde::Serialize;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::collections::BTreeSet;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod opening_tests;

const TRUSTED: &str = " join ledger_generations g using(generation_id) where g.status='trusted'";

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Serialize, Default)]
pub(crate) struct Identities {
    pub task: BTreeSet<String>,
    pub turn: BTreeSet<String>,
    pub image: BTreeSet<String>,
    pub response: BTreeSet<String>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Identities {
    pub fn from_db(db: &Connection) -> Result<Self> {
        let ids = |sql: &str| -> Result<_> {
            let mut result = BTreeSet::new();
            let mut stmt = db.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: &str = row.get_ref(0)?.as_str()?;
                if !id.is_empty() {
                    result.insert(opaque(id));
                }
            }
            Ok(result)
        };
        Ok(Self {
            task: ids("select task_id from ledger_tasks")?,
            turn: ids(&format!(
                "select distinct turn_id from ledger_usage_events{TRUSTED}"
            ))?,
            image: ids(&format!(
                "select distinct tool_call_id from ({})",
                usage_ledger::TRUSTED_IMAGES
            ))?,
            response: ids(&format!(
                "select distinct response_id from ledger_speed_facts{TRUSTED}"
            ))?,
        })
    }

    pub fn extend_disjoint(&mut self, t: &Tables) -> bool {
        fn extend<'a>(
            seen: &mut BTreeSet<String>,
            values: impl Iterator<Item = &'a String>,
        ) -> bool {
            let current: BTreeSet<_> = values.filter(|s| !s.is_empty()).cloned().collect();
            if !seen.is_disjoint(&current) {
                return false;
            }
            seen.extend(current);
            true
        }
        extend(&mut self.task, t.task.iter().map(|r| &r.0))
            && extend(&mut self.turn, t.usage.iter().map(|r| &r.5))
            && extend(&mut self.image, t.image.iter().map(|r| &r.1))
            && extend(&mut self.response, t.speed.iter().map(|r| &r.2))
    }
}

pub(crate) fn check_db(db: &Connection) -> Result<()> {
    ensure!(
        db.prepare("select 1 from ledger_meta where key='schema_version' and value='7'")?
            .exists([])?,
        "unsupported fleet schema"
    );
    ensure!(
        !db.prepare("select 1 from ledger_sources where source_key like 'fleet:%'")?
            .exists([])?,
        "cannot republish a fleet projection as original evidence"
    );
    usage_ledger::revision(db)?;
    Ok(())
}

fn aliases(raw: &str) -> Result<String> {
    let keys: Vec<String> = serde_json::from_str(raw)?;
    encode(
        &keys
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| project_key(s))
            .collect::<Vec<_>>(),
        true,
    )
}

// Match account::status::coverage without transferring parser state or errors.
fn opening_gaps(db: &Connection) -> Result<Vec<i64>> {
    let mut stmt = db.prepare(
        "select g.generation_id from ledger_generations g
         join ledger_sources s using(source_id)
         left join parser_checkpoints p on p.file_key=s.source_key
         where g.status='trusted' and (s.stale_reason=?1 or
           case when json_valid(p.state_json)
             then json_type(p.state_json,'$.history_gap_ordinal')='integer' end)
         order by g.generation_id limit ?2",
    )?;
    let limit = i64::try_from(opening::LIMIT + 1)?;
    let rows = stmt.query_map((opening::REASON, limit), |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn export(db: &Connection) -> Result<Export> {
    let mut tables=Tables{
        source:Source::select(db,"select source_id,storage_state,size_bytes,last_seen_at,is_missing,is_stale
            from ledger_sources where is_missing=0 or exists (select 1 from ledger_generations g
            where g.source_id=ledger_sources.source_id and g.status in ('trusted','staging'))")?,
        generation:Generation::select(db,"select generation_id,source_id,status,captured_size,record_count,captured_at,completed_at
            from ledger_generations where status='trusted' or generation_id in
            (select min(g.generation_id) from ledger_generations g join ledger_sources s using(source_id)
             where g.status='staging' and s.is_missing=1 group by source_id)")?,
        project:Project::select(db,"select project_id,project_key,label,aliases_json,repository_url!='' from ledger_projects")?,
        model:Model::select(db,"select model_id,model_key from ledger_models")?,
        task:Task::select(db,"select task_id,parent_task_id,usage_role,project_id,first_seen_at,last_seen_at from ledger_tasks")?,
        context:Context::select(db,"select context_id,project_id,effort,collaboration_mode,project_aliases_json,
            repository_url!='' from ledger_contexts")?,
        usage:Usage::select(db,&format!("select generation_id,source_record_index,timestamp,timestamp_us,task_id,turn_id,
            model_id,context_id,parent_task_id,usage_role,input_tokens,cached_input_tokens,cache_write_input_tokens,
            output_tokens,reasoning_output_tokens,total_tokens from ledger_usage_events{TRUSTED}"))?,
        image:Image::select(db,&format!("select generation_id,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,
            usage_role,turn_id,project_id,kind,outcome,output_count,output_width,output_height,output_format,quality,
            model_family,model_variant,model_raw_identity,evidence_json,usage_json from ({})", usage_ledger::TRUSTED_IMAGES))?,
        speed:Speed::select(db,&format!("select generation_id,record_index,response_id,timestamp_us,evidence_json,
            signature,reason from ledger_speed_facts{TRUSTED}"))?,
        speed_identity:SpeedIdentity::select(db,&format!("select response_id,generation_id,record_index,conflict
            from ledger_speed_identities{TRUSTED}"))?,
        speed_recovery:Recovery::select(db,&format!("select generation_id,target_offset,speed_recovery.status,reason,
            latest_us from speed_recovery{TRUSTED}"))?,
        transition:Transition::select(db,"select owner_task_id,source_key,source_label,target_key,target_label,
            effective_from,confidence,task_ids_json from ledger_transitions")?,
        opening_gap_generations_v1: opening_gaps(db)?,
    };
    tables.check_openings()?;
    for row in &mut tables.project {
        row.1 = project_key(&row.1);
        row.2 = label(&row.2);
        row.3 = aliases(&row.3)?;
    }
    for row in &mut tables.task {
        row.0 = opaque(&row.0);
        row.1 = opaque(&row.1);
    }
    for row in &mut tables.context {
        row.4 = aliases(&row.4)?;
    }
    for row in &mut tables.usage {
        row.4 = opaque(&row.4);
        row.5 = opaque(&row.5);
        row.8 = opaque(&row.8);
    }
    for row in &mut tables.image {
        row.1 = opaque(&row.1);
        row.4 = opaque(&row.4);
        row.5 = opaque(&row.5);
        row.7 = opaque(&row.7);
    }
    for row in &mut tables.speed {
        row.2 = opaque(&row.2);
    }
    for row in &mut tables.speed_identity {
        row.0 = opaque(&row.0);
    }
    for row in &mut tables.transition {
        row.0 = opaque(&row.0);
        row.1 = project_key(&row.1);
        row.2 = label(&row.2);
        row.3 = project_key(&row.3);
        row.4 = label(&row.4);
        let tasks: Vec<String> = serde_json::from_str(&row.7)?;
        row.7 = encode(&tasks.iter().map(|s| opaque(s)).collect::<Vec<_>>(), true)?;
    }
    let mut data = Export {
        version: 1,
        revision: usage_ledger::revision(db)?,
        capture: db
            .query_row(
                "select completed_at,outcome from capture_runs where completed_at is not null
            order by run_id desc limit 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?,
        image: ImageState::read(db)?,
        tables,
        audio: crate::audio::Audio::read(db)?,
    };
    data.validate(true)?;
    Ok(data)
}
