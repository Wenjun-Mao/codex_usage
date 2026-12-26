use crate::{LEDGER, merge_private, saved, wire};
use anyhow::Result;
use flate2::{Compression, GzBuilder, read::GzDecoder};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};

const AT: &str = "2026-12-01T00:00:00Z";
const FIELD: &str = "opening_gap_generations_v1";
const REASON: &str = "paginated_history_opening_counter_unavailable";
const MAC: &str = "snapshot-fedcba9876543210fedcba9876543210";

fn fixture(root: &Path, name: &str) -> Result<Connection> {
    let db = usage_ledger::open_writer(&root.join(name).join(LEDGER))?;
    db.execute_batch(&format!(
        "insert into capture_runs(request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
         values ('test','{AT}','{AT}','success',0,'{{}}','');
         insert into ledger_sources values
            (9,'private-key','private-path','','active','','',80,0,'{AT}',null,0,1,'private-error',''),
            (7,'other','','','active','','',12,0,'{AT}',null,0,0,'','');
         insert into ledger_generations values
            (77,9,'old',1,'superseded',40,0,'','',0,'{AT}','{AT}'),
            (80,9,'new',2,'trusted',80,0,'','',0,'{AT}','{AT}'),
            (11,7,'new',1,'trusted',12,0,'','',0,'{AT}','{AT}');"
    ))?;
    Ok(db)
}

#[test]
fn legacy_bytes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = fixture(temp.path(), "peer")?;
    // Exact saved projection before the optional field was introduced.
    let expected = concat!(
        r#"{"version":1,"revision":0,"capture":["2026-12-01T00:00:00Z","success"],"#,
        r#""image":{"status":"pending","artifacts_total":0,"tasks_total":0,"completed":[],"unavailable":{}},"#,
        r#""tables":{"source":[[7,"active",12,"2026-12-01T00:00:00Z",0,0],[9,"active",80,"2026-12-01T00:00:00Z",0,1]],"#,
        r#""generation":[[11,7,"trusted",12,0,"2026-12-01T00:00:00Z","2026-12-01T00:00:00Z"],"#,
        r#"[80,9,"trusted",80,0,"2026-12-01T00:00:00Z","2026-12-01T00:00:00Z"]],"#,
        r#""project":[],"model":[],"task":[],"context":[],"usage":[],"image":[],"speed":[],"#,
        r#""speed_identity":[],"speed_recovery":[],"transition":[]}}"#
    );
    let mut gzip = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::new(3));
    gzip.write_all(expected.as_bytes())?;
    gzip.flush()?;
    let compressed = gzip.finish()?;
    for state in ["invalid", r#"{"history_gap_ordinal":"1"}"#, "{}"] {
        checkpoint(&db, "private-key", state)?;
        let data = saved::capture(&db)?;
        assert_eq!(wire::encode(&data, false)?, expected);
        assert_eq!(saved::encode(data)?, compressed);
    }
    Ok(())
}

fn checkpoint(db: &Connection, key: &str, state: &str) -> Result<()> {
    db.execute(
        "insert or replace into parser_checkpoints values (?,0,0,0,'','','','','private-session',?)",
        [key, state],
    )?;
    Ok(())
}

fn saved_json(db: &Connection) -> Result<String> {
    let bytes = saved::encode(saved::capture(db)?)?;
    let mut text = String::new();
    GzDecoder::new(&bytes[..]).read_to_string(&mut text)?;
    assert!(!text.contains("private"));
    assert!(!text.contains("history_gap_ordinal"));
    assert!(!text.contains(REASON));
    Ok(text)
}

fn decode(text: &str) -> Result<()> {
    let mut input = serde_json::Deserializer::from_str(text);
    let mut packet: wire::Export = wire::object(&mut input)?;
    input.end()?;
    packet.validate(false)
}

#[test]
fn rejects_invalid_or_ambiguous_opening_evidence() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = fixture(temp.path(), "peer")?;
    let raw = saved_json(&db)?;
    decode(&raw)?;
    let mut valid: Value = serde_json::from_str(&raw)?;
    valid["tables"][FIELD] = json!([11, 80]);
    decode(&valid.to_string())?;
    for invalid in [
        json!(null),
        json!([]),
        json!({}),
        json!(80),
        json!(["80"]),
        json!([80.0]),
        json!([true]),
        json!([0]),
        json!([-1]),
        json!([11, 11]),
        json!([77]),
        json!([{"generation":80,"reason":"private"}]),
    ] {
        let mut packet = valid.clone();
        packet["tables"][FIELD] = invalid;
        assert!(decode(&packet.to_string()).is_err(), "{packet}");
    }
    for (pointer, replacement) in [
        ("/tables/generation/0/0", json!(80)),
        ("/tables/generation/0/1", json!(9)),
        ("/tables/generation/0/1", json!(99)),
        ("/tables/source/0/0", json!(9)),
        ("/version", json!(2)),
    ] {
        let mut packet = valid.clone();
        *packet.pointer_mut(pointer).unwrap() = replacement;
        assert!(decode(&packet.to_string()).is_err(), "{pointer}");
    }
    let mut staging = valid.clone();
    staging["tables"]["source"][0][4] = json!(1);
    staging["tables"]["generation"][0][2] = json!("staging");
    assert!(decode(&staging.to_string()).is_err());
    for id in [0, -1] {
        let mut packet = valid.clone();
        packet["tables"]["source"][0][0] = json!(id);
        packet["tables"]["generation"][0][1] = json!(id);
        assert!(decode(&packet.to_string()).is_err());
        let mut packet = valid.clone();
        packet["tables"]["generation"][0][0] = json!(id);
        packet["tables"][FIELD] = json!([id]);
        assert!(decode(&packet.to_string()).is_err());
    }
    let mut misplaced = valid.clone();
    misplaced[FIELD] = json!([11]);
    assert!(decode(&misplaced.to_string()).is_err());
    for extra in [
        r#""opening_gap_generations":[11]"#,
        r#""opening_gap_generations_v2":[11]"#,
        r#""parser_checkpoints":[]"#,
        r#""stale_reason":"private""#,
        r#""opening_gap_generations_v1":[11],"opening_gap_generations_v1":[80]"#,
    ] {
        let text = raw.replace(r#""source":"#, &format!(r#"{extra},"source":"#));
        assert!(decode(&text).is_err());
    }
    let mut over_limit = valid;
    over_limit["tables"][FIELD] = json!(vec![11; wire::opening::LIMIT + 1]);
    let err = decode(&over_limit.to_string()).unwrap_err();
    assert!(err.to_string().contains("too many opening gaps"));
    Ok(())
}

#[test]
fn remote_and_combined_classify_only_the_remapped_sources() -> Result<()> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let state = temp.path().canonicalize()?;
    let stage = state.join("fleet-0123456789abcdef0123456789abcdef");
    fs::create_dir(&stage)?;
    let [a, b] = usage_profile::peers::keys()?;
    let first = fixture(&state, "peer-a")?;
    let second = fixture(&state, "peer-b")?;
    let local = fixture(&state, MAC)?;
    first.execute(
        "update ledger_sources set stale_reason=? where source_id=9",
        [REASON],
    )?;
    let raw = saved_json(&first)?;
    assert_eq!(
        serde_json::from_str::<Value>(&raw)?["tables"][FIELD],
        json!([80])
    );
    checkpoint(&first, "private-key", r#"{"history_gap_ordinal":1234}"#)?;
    assert_eq!(saved_json(&first)?, raw);
    fs::write(stage.join(format!("{a}.json")), raw)?;
    checkpoint(
        &second,
        "other",
        r#"{"history_gap_ordinal":0,"private":"private"}"#,
    )?;
    let raw = saved_json(&second)?;
    assert_eq!(
        serde_json::from_str::<Value>(&raw)?["tables"][FIELD],
        json!([11])
    );
    let mac = state.join(MAC).join(LEDGER);
    // ID 11 exists on A and the local snapshot but cannot authorize B.
    let input = stage.join(format!("{b}.json"));
    let mut unbound: Value = serde_json::from_str(&raw)?;
    unbound["tables"]["generation"][0][0] = json!(12);
    fs::write(&input, unbound.to_string())?;
    assert!(merge_private(&state, &stage, "all", Some(&mac)).is_err());
    assert_eq!(stage.read_dir()?.count(), 2);
    fs::write(input, raw)?;
    for (mode, path, expected) in [
        (a.as_str(), None, vec![(format!("fleet:{a}:9"), 1)]),
        (b.as_str(), None, vec![(format!("fleet:{b}:7"), 0)]),
        (
            "all",
            Some(mac.as_path()),
            vec![(format!("fleet:{a}:9"), 1), (format!("fleet:{b}:7"), 0)],
        ),
    ] {
        merge_private(&state, &stage, mode, path)?;
        let db = usage_ledger::open_reader(&stage.join(mode).join(LEDGER))?;
        let mut stmt = db.prepare(
            "select s.source_key,s.is_stale,g.generation_id from ledger_sources s
             join ledger_generations g using(source_id)
             where g.status='trusted' and s.stale_reason=? order by g.generation_id",
        )?;
        let mut rows = stmt.query([REASON])?;
        for (key, stale) in expected {
            let row = rows.next()?.unwrap();
            assert_eq!(row.get::<_, String>(0)?, key);
            assert_eq!(row.get::<_, i64>(1)?, stale);
            assert!(!matches!(row.get::<_, i64>(2)?, 11 | 80));
        }
        assert!(rows.next()?.is_none());
        assert!(!db.prepare("select 1 from parser_checkpoints")?.exists([])?);
    }
    assert!(
        !local
            .prepare("select 1 from ledger_sources where stale_reason=?")?
            .exists([REASON])?
    );
    Ok(())
}
