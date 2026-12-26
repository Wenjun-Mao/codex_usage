use crate::{
    audio::{self, Audio},
    import::{import, shared_projects},
    projection::{self, Identities},
    sandbox::Sandbox,
    wire::{AudioEvent, Export, ImageState, Tables, encode, object},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read},
    path::Path,
};

#[derive(Default)]
struct AudioState {
    status: Option<&'static str>,
    missing: bool,
    calls: HashSet<String>,
    owners: HashSet<String>,
    receipts: HashSet<String>,
    facts: HashMap<Vec<u8>, usize>,
}

// Count the original evidence with multiplicity. Only generation and project
// are local foreign keys, remapped by import rather than transported as facts.
fn fact(row: &AudioEvent) -> Result<Vec<u8>> {
    let AudioEvent(_, call, owner, receipt, at, _, kind, outcome, requested, elapsed, wav, flag) =
        row;
    Ok(serde_json::to_vec(&(
        call, owner, receipt, at, kind, outcome, requested, elapsed, wav, flag,
    ))?)
}

impl AudioState {
    fn include(&mut self, audio: Option<&Audio>) -> Result<bool> {
        let Some(audio) = audio else {
            self.missing = true;
            return Ok(true);
        };
        // Replays within one host are candidates for the metrics reader. A
        // collision with an earlier host must reject the whole projection.
        if audio.events.iter().any(|r| {
            self.calls.contains(&r.1)
                || self.owners.contains(&r.2)
                || (!r.3.is_empty() && self.receipts.contains(&r.3))
        }) {
            return Ok(false);
        }
        for row in &audio.events {
            *self.facts.entry(fact(row)?).or_default() += 1;
            self.calls.insert(row.1.clone());
            self.owners.insert(row.2.clone());
            if !row.3.is_empty() {
                self.receipts.insert(row.3.clone());
            }
        }
        self.status = Some(match (self.status, audio.status.as_str()) {
            (Some("partial"), _) | (_, "partial") => "partial",
            (Some("pending"), _) | (_, "pending") => "pending",
            (None | Some("complete"), "complete") => "complete",
            _ => anyhow::bail!("invalid audio coverage"),
        });
        Ok(true)
    }

    fn finish(self, db: &Connection) -> Result<()> {
        let Some(status) = self.status else {
            // A copied marker without its optional table is not evidence.
            db.execute("delete from ledger_meta where key=?", [audio::KEY])?;
            return Ok(());
        };
        let status = if self.missing { "partial" } else { status };
        db.execute(
            "insert or replace into ledger_meta values (?,?)",
            params![audio::KEY, json!({"status":status}).to_string()],
        )?;
        // Re-read through the binding verifier. In particular a markerless
        // local row cannot inherit a peer's coverage, even at equal counts.
        let actual = Audio::read(db)?.context("missing fleet audio")?;
        ensure!(actual.status == status, "fleet audio coverage mismatch");
        self.verify(&actual.events)
    }

    fn verify(mut self, events: &[AudioEvent]) -> Result<()> {
        for row in events {
            let key = fact(row)?;
            let n = self.facts.get_mut(&key).context("unexpected fleet audio")?;
            *n -= 1;
            if *n == 0 {
                self.facts.remove(&key);
            }
        }
        ensure!(self.facts.is_empty(), "missing fleet audio");
        Ok(())
    }
}

#[test]
fn audio_accounting_preserves_multiplicity_and_rejects_equal_count_changes() -> Result<()> {
    let event = |gid| {
        AudioEvent(
            gid,
            "a".repeat(64),
            "b".repeat(64),
            "".into(),
            123,
            1,
            "lookup".into(),
            "attempted".into(),
            None,
            Some(0),
            None,
            0,
        )
    };
    let source = Audio {
        status: "complete".into(),
        events: vec![event(1), event(2)],
    };
    let expected = || -> Result<_> {
        let mut state = AudioState::default();
        assert!(state.include(Some(&source))?);
        Ok(state)
    };
    let mut remapped = [event(4), event(6)];
    remapped[0].5 = 42;
    expected()?.verify(&remapped)?;
    assert!(expected()?.verify(&remapped[..1]).is_err());
    remapped[0].9 = None;
    assert!(expected()?.verify(&remapped).is_err());
    Ok(())
}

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
    assemble(Sandbox::get()?, stage, mode, mac)
}

/// The launcher supplies its pinned state directory, never a caller-selected
/// root. Publish one fresh view; the host stamps it from a separate reader.
pub fn build_private(state: &Path, stage: &Path, mode: &str, mac: Option<&Path>) -> Result<Value> {
    Sandbox::private(state, stage, mac)
        .and_then(|guard| assemble(guard, stage, mode, mac))
        .map_err(|_| anyhow::anyhow!("private fleet merge refused"))
}

fn assemble(guard: Sandbox, stage: &Path, mode: &str, mac: Option<&Path>) -> Result<Value> {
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
    let (draft, snapshot) = match mac {
        Some(source) if guard.is_private() => {
            let (draft, snapshot) = guard.snapshot(source, &temp)?;
            (draft, Some(snapshot))
        }
        Some(source) => (guard.copy_db(source, &temp)?, None),
        None => (
            usage_ledger::FleetDraft::copy(temp.path(), false, |_, _| Ok(()))?,
            None,
        ),
    };
    let Some(response) = draft.merge(|tx| {
        if let Some(snapshot) = snapshot {
            snapshot.verify(tx)?;
        }
        combine(tx, &guard, &stage, hosts, mac.is_none())
    })?
    else {
        return Ok(json!({"overlap":true}));
    };
    guard.publish(temp, &stage, mode)?;
    Ok(response)
}

fn read_peer(file: File, private: bool) -> Result<Export> {
    if private {
        const LIMIT: u64 = 48 * 1024 * 1024;
        let len = file.metadata()?.len();
        ensure!((1..=LIMIT).contains(&len), "invalid export size");
        let mut bytes = Vec::with_capacity(len as usize);
        file.take(len + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == len && bytes.is_ascii(),
            "invalid export"
        );
        let mut input = serde_json::Deserializer::from_slice(&bytes);
        let data = object(&mut input)?;
        input.end()?;
        return Ok(data);
    }
    let mut input = serde_json::Deserializer::from_reader(BufReader::new(file));
    let data = object(&mut input)?;
    input.end()?;
    Ok(data)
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
    let mut audio = AudioState::default();
    if remote_only {
        state.status = "complete".into();
    } else {
        if guard.is_private() {
            // Projection ranks repeated image receipts. Overlap, however,
            // includes every trusted local call, even a losing occurrence.
            let mut calls = tx.prepare(
                "select distinct tool_call_id from ledger_image_events
                 join ledger_generations using(generation_id)
                 where status='trusted' and tool_call_id!=''",
            )?;
            for call in calls.query_map([], |row| row.get::<_, String>(0))? {
                ids.image.insert(crate::wire::opaque(&call?));
            }
        }
        let local = Audio::read(tx)?;
        if let Some(local) = &local {
            local.check()?;
        }
        audio.include(local.as_ref())?;
    }
    let mut capture = None;
    // One host in memory at a time. A collision on the second also discards
    // the first host's inserts and the unpublished local backup.
    for host in hosts {
        let mut data = guard.read(&stage.join(format!("{host}.json")), |f| {
            read_peer(f, guard.is_private())
        })?;
        data.validate(false)?;
        if !ids.extend_disjoint(&data.tables) || !audio.include(data.audio.as_ref())? {
            return Ok(None);
        }
        if remote_only {
            capture = data.capture.map(|c| c.0);
        }
        expected.add(&data.tables)?;
        state.combine(data.image)?;
        import(tx, host, data.tables, data.audio, &shared)?;
    }
    ensure!(expected == Totals::read(tx)?, "fleet accounting mismatch");
    audio.finish(tx)?;
    if guard.is_private() && !remote_only {
        tx.execute(
            "insert or replace into ledger_meta values ('private_fleet_audio_v1','1')",
            [],
        )?;
    }
    finish(tx, state, capture).map(Some)
}
