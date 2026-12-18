use crate::{
    import::{import, shared_projects},
    projection::{self, Identities},
    sandbox::Sandbox,
    wire::{Export, ImageState, Tables, encode},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{collections::HashMap, io::BufReader, path::Path};

#[derive(Default, PartialEq)]
struct Totals {
    models: HashMap<String, [i64; 7]>,
    images: i64,
    facts: i64,
}

impl Totals {
    fn read(db: &Connection) -> Result<Self> {
        let mut totals = Self::default();
        let mut stmt=db.prepare("select model_key,count(*),sum(input_tokens),sum(cached_input_tokens),
            sum(cache_write_input_tokens),sum(output_tokens),sum(reasoning_output_tokens),sum(total_tokens)
            from ledger_usage_events join ledger_generations using(generation_id) join ledger_models using(model_id)
            where status='trusted' group by model_key")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            totals.models.insert(
                row.get(0)?,
                [
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ],
            );
        }
        totals.images = db.query_row(
            "select count(*) from ledger_image_events join ledger_generations using(generation_id)
            where status='trusted'",
            [],
            |r| r.get(0),
        )?;
        totals.facts = db.query_row(
            "select count(*) from ledger_speed_facts join ledger_generations using(generation_id)
            where status='trusted'",
            [],
            |r| r.get(0),
        )?;
        Ok(totals)
    }

    fn add(&mut self, t: &Tables) -> Result<()> {
        let mut models = HashMap::new();
        for model in &t.model {
            models.insert(model.0, (&model.1, [0i64; 7]));
        }
        for row in &t.usage {
            let (_, counts) = models.get_mut(&row.6).context("missing model")?;
            sum(counts, [1, row.10, row.11, row.12, row.13, row.14, row.15])?;
        }
        for (key, counts) in models.into_values() {
            if counts[0] > 0 {
                sum(self.models.entry(key.clone()).or_default(), counts)?;
            }
        }
        self.images = self
            .images
            .checked_add(t.image.len().try_into()?)
            .context("image overflow")?;
        self.facts = self
            .facts
            .checked_add(t.speed.len().try_into()?)
            .context("speed overflow")?;
        Ok(())
    }
}

fn sum(target: &mut [i64; 7], values: [i64; 7]) -> Result<()> {
    for (count, value) in target.iter_mut().zip(values) {
        *count = count.checked_add(value).context("token overflow")?;
    }
    Ok(())
}

fn finish(db: &Connection, image: ImageState, capture: Option<String>) -> Result<Value> {
    db.execute(
        "insert or replace into ledger_meta values('image_backfill_state_v1',?)",
        [encode(&image, true)?],
    )?;
    let revision = usage_ledger::advance(db)?;
    let speed: String = db.query_row(
        "select value from ledger_meta where key='speed_revision'",
        [],
        |r| r.get(0),
    )?;
    let speed = speed
        .parse::<i64>()?
        .checked_add(1)
        .context("speed revision overflow")?;
    ensure!(speed > 0, "invalid speed revision");
    db.execute(
        "update ledger_meta set value=? where key='speed_revision'",
        [speed.to_string()],
    )?;
    db.execute_batch("delete from speed_report_cache;delete from speed_html_cache;")?;
    if let Some(at) = capture {
        db.execute("insert into capture_runs(request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
            values ('remote-snapshot',?1,?1,'success',?2,'{}','')",params![at,revision])?;
    }
    ensure!(
        !db.prepare("pragma foreign_key_check")?.exists([])?,
        "invalid report references"
    );
    let mut stmt = db.prepare(
        "select project_key,label from ledger_projects order by lower(label),project_key",
    )?;
    let projects = stmt
        .query_map([], |r| {
            Ok(json!({"project_key":r.get::<_,String>(0)?,"project_label":r.get::<_,String>(1)?}))
        })?
        .collect::<rusqlite::Result<Vec<Value>>>()?;
    Ok(json!({"projects":projects}))
}

pub(crate) fn build(stage: &Path, mode: &str, mac: Option<&Path>) -> Result<Value> {
    let guard = Sandbox::get()?;
    let stage = guard.dir(stage)?;
    let peers = usage_profile::peers::keys()?;
    let hosts = match (mode, mac) {
        ("all", Some(_)) => peers.iter().map(String::as_str).collect(),
        (key, None) if peers.iter().any(|peer| peer == key) => vec![key],
        _ => anyhow::bail!("invalid fleet selection"),
    };
    ensure!(
        matches!(stage.join(mode).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        "target exists"
    );
    let temp = guard.work(&stage)?;
    let draft = match mac {
        Some(source) => guard.copy_db(source, &temp)?,
        None => usage_ledger::FleetDraft::copy(temp.path(), false, |_, _| Ok(()))?,
    };
    let Some(response) = draft.merge(|tx| combine(tx, &guard, &stage, hosts, mac.is_none()))?
    else {
        return Ok(json!({"overlap":true}));
    };
    guard.publish(temp, &stage, mode)?;
    Ok(response)
}

fn combine(
    tx: &Connection,
    guard: &Sandbox,
    stage: &Path,
    hosts: Vec<&str>,
    remote_only: bool,
) -> Result<Option<Value>> {
    projection::check_db(tx)?;
    let mut ids = Identities::from_db(tx)?;
    let shared = shared_projects(tx)?;
    let mut expected = Totals::read(tx)?;
    let mut state = ImageState::read(tx)?;
    if remote_only {
        state.status = "complete".into();
    }
    let mut capture = None;
    // One host in memory at a time. A collision on the second also discards
    // the first host's inserts and the unpublished local backup.
    for host in hosts {
        let mut data: Export = guard.read(&stage.join(format!("{host}.json")), |f| {
            Ok(serde_json::from_reader(BufReader::new(f))?)
        })?;
        data.validate(false)?;
        if !ids.extend_disjoint(&data.tables) {
            return Ok(None);
        }
        if remote_only {
            capture = data.capture.map(|c| c.0);
        }
        expected.add(&data.tables)?;
        state.combine(data.image)?;
        import(tx, host, data.tables, &shared)?;
    }
    ensure!(expected == Totals::read(tx)?, "fleet accounting mismatch");
    finish(tx, state, capture).map(Some)
}
