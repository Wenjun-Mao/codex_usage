//! An additional capability for managed capture. Keep the released epoch
//! contract byte-for-byte: private review snapshots still use its readers.
use crate::schema::{self, Catalog, Object, SCHEMA};
use anyhow::{Result, ensure};
use rusqlite::{Connection, functions::FunctionFlags};
use std::sync::LazyLock;

pub(crate) const PREFIX: &str = "usage_native_v3_";
pub(super) const PENDING: &str = "native_v3_pending";
pub(super) const ACTIVE: &str = "native_v3_adopted";
pub(super) const FUNCTION: &str = "codex_usage_native_v3";

// The Python dashboard publishes disposable indexes, HTML and issued commands
// on its own SQLite copies. It never needs a capture, parser or metadata write.
const REPORT_CACHE: &[&str] = &[
    "allowance_event_costs",
    "allowance_report_cache",
    "rendered_reports",
    "speed_html_cache",
    "speed_report_cache",
];

static GUARDS: LazyLock<Vec<Object>> = LazyLock::new(|| {
    let mut guards = Vec::new();
    for obj in &SCHEMA.guards {
        let table = &obj.table;
        if REPORT_CACHE.contains(&table.as_str()) {
            continue;
        }
        let op = obj.name.rsplit_once('_').expect("frozen operation").1;
        assert!(matches!(op, "insert" | "update" | "delete"));
        let name = format!("{PREFIX}{table}_{op}");
        let sql = format!(
            "CREATE TRIGGER \"{name}\" BEFORE {op} ON \"{table}\" WHEN {FUNCTION}() IS NOT 1 \
             BEGIN SELECT RAISE(ABORT, 'native Codex Usage collector required'); END"
        );
        guards.push(Object {
            kind: "trigger".into(),
            table: table.clone(),
            name,
            sql,
        });
    }
    guards
});

pub(crate) fn adopted(db: &Connection, catalog: &Catalog) -> Result<bool> {
    let states: i64 = db.query_row(
        "select count(*) from main.ledger_meta where key glob 'native_v3_*'",
        [],
        |r| r.get(0),
    )?;
    if states == 0 && catalog.triggers(&[PREFIX]).is_empty() {
        return Ok(false);
    }
    ensure!(
        states == 1
            && super::receipt::stored(db)?.is_some()
            && catalog.complete(&GUARDS, &[PREFIX]),
        "native ledger adoption or writer guards are missing or changed"
    );
    Ok(true)
}

pub(super) fn authorize(db: &Connection, valid: impl Fn() -> bool + Send + 'static) -> Result<()> {
    db.create_scalar_function(
        FUNCTION,
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        move |_| Ok(valid()),
    )?;
    Ok(())
}

pub(super) fn install(db: &Connection, receipt: &str) -> Result<()> {
    // Install the optional accounting trackers once here: a dashboard copy
    // must not have to promote itself to a metadata writer on its first report.
    crate::ensure_allowance_tracking(db)?;
    db.execute(
        "insert into main.ledger_meta(key,value) values (?1,?2)",
        [PENDING, receipt],
    )?;
    schema::install(db, &GUARDS)?;
    crate::audio::adopt(db)?;
    Catalog::read(db)?.validate(db)
}
