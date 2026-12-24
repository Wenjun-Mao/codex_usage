mod common;
#[path = "audio/identity.rs"]
mod identity;

use anyhow::Result;
use common::{database, filter, sha};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tempfile::TempDir;
use usage_metrics::{Filter, audio};

const AT: i64 = 1_793_512_800_000_000;

#[derive(Clone, Copy)]
struct Event {
    generation: i64,
    call: i64,
    owner: i64,
    receipt: i64,
    at: i64,
    project: i64,
    kind: &'static str,
    outcome: &'static str,
    requested: Option<i64>,
    elapsed: Option<i64>,
    wav: Option<i64>,
    allow: bool,
}

const CLIP: Event = Event {
    generation: 1,
    call: 1,
    owner: 1,
    receipt: 1,
    at: AT,
    project: 1,
    kind: "generate",
    outcome: "succeeded",
    requested: Some(2400),
    elapsed: Some(7676),
    wav: Some(12345),
    allow: true,
};

fn insert(db: &Connection, events: &[Event]) -> Result<()> {
    let mut stmt =
        db.prepare("INSERT INTO ledger_audio_events VALUES (?,?,?,?,?,?,?,?,?,?,?,?)")?;
    for e in events {
        let receipt = if e.receipt == 0 {
            String::new()
        } else {
            sha(&format!("receipt:{}", e.receipt))
        };
        stmt.execute(params![
            e.generation,
            sha(&format!("call:{}", e.call)),
            sha(&format!("owner:{}", e.owner)),
            receipt,
            e.at,
            e.project,
            e.kind,
            e.outcome,
            e.requested,
            e.elapsed,
            e.wav,
            e.allow,
        ])?;
    }
    Ok(())
}

fn marker(db: &Connection, value: Value) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO ledger_meta(key,value) VALUES ('audio_coverage_v1',?)",
        [value],
    )?;
    Ok(())
}

fn install(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    usage_ledger::audio::install(&tx)?;
    tx.commit()?;
    Ok(())
}

fn setup(events: &[Event]) -> Result<(Connection, TempDir)> {
    let (db, dir) = database()?;
    install(&db)?;
    marker(&db, json!({"status":"complete"}))?;
    insert(&db, events)?;
    Ok((db, dir))
}

#[test]
fn optional_schema_and_coverage_are_read_only_and_fail_closed() -> Result<()> {
    let (db, _dir) = database()?;
    db.execute_batch("DROP TABLE IF EXISTS ledger_audio_events")?;
    marker(&db, json!({"status":"complete"}))?;
    db.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    let (html, legacy) = audio(&db, &filter()?)?;
    assert!(html.is_empty());
    assert_eq!(
        legacy["coverage"],
        json!({"status":"unknown","complete":false})
    );
    assert_eq!(legacy["projects"], json!([]));
    assert!(legacy["summary"]["estimate"].is_null());
    assert!(!usage_ledger::audio::available(&db)?);
    db.execute_batch(
        "COMMIT; PRAGMA query_only=OFF; DELETE FROM ledger_meta WHERE key='audio_coverage_v1'",
    )?;
    install(&db)?;
    let unsupported = (html, legacy);
    assert_eq!(audio(&db, &filter()?)?, unsupported);
    marker(&db, json!({"status":"pending"}))?;
    assert!(audio(&db, &filter()?)?.0.is_empty());
    insert(&db, &[CLIP])?;
    for status in ["partial", "pending", "complete"] {
        marker(&db, json!({"status":status,"ignored":"discarded metadata"}))?;
        let (html, p) = audio(&db, &filter()?)?;
        assert_eq!(
            p["coverage"],
            json!({"status":status,"complete":status=="complete"})
        );
        assert_eq!(
            html.contains("coverage is incomplete"),
            status != "complete"
        );
        assert!(!html.contains("discarded metadata"));
        assert!(html.starts_with(r#"<section class="section audio-activity""#));
        assert!(html.ends_with("</section>"));
    }
    for invalid in [
        "{",
        r#"["complete"]"#,
        r#"{"status":{"complete":null}}"#,
        r#"{"status":"pending","status":"complete"}"#,
    ] {
        db.execute(
            "UPDATE ledger_meta SET value=? WHERE key='audio_coverage_v1'",
            [invalid],
        )?;
        let (html, p) = audio(&db, &filter()?)?;
        assert!(html.is_empty());
        assert_eq!(p["coverage"]["status"], "unknown");
    }
    // The writer requires ledger_meta. A read-only projection can have the
    // exact table without metadata, but that alone cannot attest coverage.
    let bare = Connection::open_in_memory()?;
    assert!(install(&bare).is_err());
    assert!(!usage_ledger::audio::available(&bare)?);
    bare.execute_batch(include_str!("../../ledger/src/audio.sql"))?;
    bare.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    assert!(usage_ledger::audio::available(&bare)?);
    assert_eq!(audio(&bare, &filter()?)?, unsupported);
    Ok(())
}

#[test]
fn projection_and_html_keep_requests_elapsed_and_proxy_separate() -> Result<()> {
    let (db, _dir) = setup(&[
        CLIP,
        Event {
            generation: 4,
            call: 99,
            receipt: 99,
            ..CLIP
        },
    ])?;
    db.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    let (html, p) = audio(&db, &filter()?)?;
    let summary = json!({
        "operation_count":1,"generate_count":1,"extend_count":0,"succeeded_count":1,
        "attempted_count":0,"unverified_count":0,"failed_count":0,"output_count":1,
        "requested_count":1,"requested_ms":2400,"elapsed_ms":7676,"elapsed_count":1,
        "unpriced_output_count":0,
        "estimate":{"output_count":1,"requested_ms":2400,"output_tokens":48,
            "api_usd":0.003072,"credits":0.0768}
    });
    assert_eq!(
        p,
        json!({
            "coverage":{"status":"complete","complete":true},
            "summary":summary,
            "projects":[{"project_key":"a","label":"A&B <script>","summary":summary}]
        })
    );
    for part in [
        "Audio Generation",
        "Completed clips",
        "Requested duration",
        "2.4 s",
        "7.676 s",
        "Tool elapsed",
        "est. $0.003072",
        "est. 0.0768",
        "A&amp;B &lt;script&gt;",
        "Estimated audio output (Realtime equivalent)",
        "not verified clip length",
        "not measured usage or account debits",
    ] {
        assert!(html.contains(part), "missing {part}");
    }
    assert!(!html.contains("<script>") && !html.contains("section image-activity"));
    for secret in ["call:1", "owner:1", "receipt:1"] {
        assert!(!html.contains(&sha(secret)) && !p.to_string().contains(&sha(secret)));
    }
    Ok(())
}

#[test]
fn only_verified_new_seconds_are_eligible_even_for_extensions() -> Result<()> {
    let extension = Event {
        kind: "extend",
        requested: Some(100),
        ..CLIP
    };
    let (db, _dir) = setup(&[extension])?;
    let (html, p) = audio(&db, &filter()?)?;
    assert!(html.contains("0.1 s") && html.contains("$0.000128"));
    assert_eq!(
        p["summary"]["estimate"],
        json!({
            "output_count":1,"requested_ms":100,"output_tokens":2,"api_usd":0.000128,"credits":0.0032
        })
    );
    db.execute("UPDATE ledger_audio_events SET allow_estimate=0", [])?;
    insert(
        &db,
        &[
            Event {
                call: 2,
                receipt: 2,
                allow: false,
                ..CLIP
            },
            Event {
                call: 3,
                receipt: 3,
                requested: None,
                elapsed: None,
                ..CLIP
            },
        ],
    )?;
    let (html, p) = audio(&db, &filter()?)?;
    let s = &p["summary"];
    assert_eq!(s["extend_count"], 1);
    assert_eq!(s["output_count"], 3);
    assert_eq!(s["unpriced_output_count"], 3);
    assert_eq!(s["requested_ms"], 2500);
    assert_eq!(s["requested_count"], 2);
    assert_eq!(s["elapsed_count"], 2);
    assert!(s["estimate"].is_null());
    assert!(html.contains("3 unpriced") && html.contains("15.352 s"));
    assert!(!html.contains('$') && !html.contains("credits") && !html.contains("est."));
    Ok(())
}

#[test]
fn mixed_projects_price_only_eligible_outputs_and_sum_before_display() -> Result<()> {
    let (db, _dir) = setup(&[
        CLIP,
        Event {
            project: 2,
            call: 2,
            receipt: 2,
            kind: "extend",
            requested: Some(180_000),
            elapsed: Some(0),
            ..CLIP
        },
        Event {
            project: 2,
            call: 3,
            receipt: 3,
            requested: Some(100),
            allow: false,
            elapsed: None,
            ..CLIP
        },
        Event {
            project: 2,
            call: 4,
            receipt: 0,
            outcome: "failed",
            wav: None,
            elapsed: Some(1),
            ..CLIP
        },
    ])?;
    db.execute("UPDATE ledger_projects SET label='' WHERE project_id=2", [])?;
    let (html, p) = audio(&db, &filter()?)?;
    let s = &p["summary"];
    assert_eq!(s["operation_count"], 4);
    assert_eq!(s["output_count"], 3);
    assert_eq!(s["unpriced_output_count"], 1);
    assert_eq!(s["requested_ms"], 182_500);
    assert_eq!(s["elapsed_ms"], 7677);
    assert_eq!(s["elapsed_count"], 3);
    assert_eq!(
        s["estimate"],
        json!({
            "output_count":2,"requested_ms":182400,"output_tokens":3648,"api_usd":0.233472,"credits":5.8368
        })
    );
    assert_eq!(p["projects"][0]["project_key"], "b");
    assert_eq!(p["projects"][0]["label"], "Unassigned");
    assert_eq!(p["projects"][1]["summary"]["estimate"]["output_tokens"], 48);
    assert_eq!(html.matches(r#"class="image-activity-project""#).count(), 2);
    assert!(html.contains("182.4 s requested for 2 clips"));
    assert!(html.contains("1 unpriced") && html.contains("7.677 s"));
    let (_, scoped) = audio(
        &db,
        &Filter {
            projects: &["b".into()],
            ..filter()?
        },
    )?;
    assert_eq!(scoped["summary"], p["projects"][0]["summary"]);
    assert_eq!(scoped["summary"]["elapsed_ms"], 1);
    Ok(())
}

#[test]
fn overflowing_elapsed_is_an_error_not_a_wrapped_or_partial_total() -> Result<()> {
    let huge = Event {
        elapsed: Some(i64::MAX),
        ..CLIP
    };
    let (db, _dir) = setup(&[
        huge,
        Event {
            call: 2,
            receipt: 2,
            ..huge
        },
        Event {
            call: 3,
            receipt: 3,
            ..huge
        },
    ])?;
    assert!(
        audio(&db, &filter()?)
            .unwrap_err()
            .to_string()
            .contains("elapsed overflow")
    );
    Ok(())
}
