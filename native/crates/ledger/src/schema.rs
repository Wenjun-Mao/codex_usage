//! The checked-in oracle is data, not a build script. In particular, preserve
//! SQLite's stored trigger text verbatim; Python compares that text for equality.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Debug, Deserialize)]
pub(crate) struct Object {
    pub kind: String,
    pub name: String,
    pub table: String,
    pub sql: String,
}

#[derive(Deserialize)]
pub(crate) struct Contract {
    schema_meta: Vec<(String, String)>,
    ledger_meta: Vec<(String, String)>,
    pub base: Vec<Object>,
    pub guards: Vec<Object>,
    pub dashboard: Vec<Object>,
    pub live: Vec<Object>,
    pub windows: Vec<Object>,
    pub continuity: Vec<Object>,
    pub window_contract: String,
    pub history_contract: String,
}

pub(crate) static SCHEMA: LazyLock<Contract> = LazyLock::new(|| {
    serde_json::from_str(include_str!("schema7.json")).expect("frozen schema-7 contract")
});

pub(crate) struct Catalog(HashMap<String, (String, String, String)>);

impl Catalog {
    pub fn read(db: &Connection) -> Result<Self> {
        let mut stmt = db.prepare(
            "select type,name,tbl_name,sql from main.sqlite_schema where sql is not null",
        )?;
        let mut objects = HashMap::new();
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            ensure!(
                objects
                    .insert(r.get(1)?, (r.get(0)?, r.get(2)?, r.get(3)?))
                    .is_none(),
                "conflicting ledger schema names"
            );
        }
        Ok(Self(objects))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub fn matches(&self, obj: &Object) -> bool {
        self.0.get(&obj.name).is_some_and(|(kind, table, sql)| {
            *kind == obj.kind && *table == obj.table && *sql == obj.sql
        })
    }

    pub fn triggers(&self, prefixes: &[&str]) -> Vec<&str> {
        self.0
            .iter()
            .filter_map(|(name, (kind, _, _))| {
                (kind == "trigger" && prefixes.iter().any(|p| name.starts_with(p)))
                    .then_some(name.as_str())
            })
            .collect()
    }

    pub fn complete(&self, group: &[Object], prefixes: &[&str]) -> bool {
        group.iter().all(|o| self.matches(o))
            && self.triggers(prefixes).len() == group.iter().filter(|o| o.kind == "trigger").count()
    }

    pub fn version(&self, db: &Connection) -> Result<i64> {
        if self.0.is_empty() {
            let cookie: i64 = db.query_row("pragma main.schema_version", [], |r| r.get(0))?;
            let pages: i64 = db.query_row("pragma main.page_count", [], |r| r.get(0))?;
            ensure!(cookie == 0 && pages <= 1, "not an empty ledger file");
            return Ok(0);
        }
        ensure!(
            self.exists("ledger_meta"),
            "usage ledger metadata is missing"
        );
        let version = number(db, "schema_version")?;
        ensure!(
            version > 0 && version <= super::SCHEMA_VERSION,
            "unsupported ledger schema {version}"
        );
        super::revision(db)?;
        Ok(version)
    }

    pub fn validate(&self, db: &Connection) -> Result<()> {
        ensure!(
            self.version(db)? == super::SCHEMA_VERSION,
            "ledger requires a quiescent migration"
        );
        ensure!(
            number(db, "accounting_writer_epoch")? == super::WRITER_EPOCH,
            "unsupported ledger writer epoch"
        );
        ensure!(
            self.complete(&SCHEMA.guards, &["codex_writer_"]),
            "ledger writer guards are missing or changed"
        );
        ensure!(
            parser_versions(db)? == ("11".into(), "8".into()),
            "incompatible ledger parser; refusing cache reset"
        );
        for obj in &SCHEMA.base {
            if !self.exists(&obj.name) && optional_index(obj) {
                continue;
            }
            ensure!(
                self.matches(obj),
                "missing or incompatible schema object: {}",
                obj.name
            );
        }
        for obj in &SCHEMA.live {
            ensure!(
                !self.exists(&obj.name) || self.matches(obj),
                "incompatible live quota index"
            );
        }
        let managed = super::rollout::adopted(db, self)?;
        self.validate_triggers()?;
        super::audio::validate(db, managed)?;
        validate_roles(db)
    }

    pub fn validate_triggers(&self) -> Result<()> {
        // The guard namespace was checked separately, byte for byte. A
        // disposable tracker may have an older definition, but must not fire
        // on metadata or caches touched by migration and tracking repair.
        for (name, (kind, table, _)) in &self.0 {
            if kind != "trigger"
                || name.starts_with("codex_writer_")
                || name.starts_with(super::rollout::PREFIX)
            {
                continue;
            }
            let known_target = SCHEMA
                .dashboard
                .iter()
                .chain(&SCHEMA.windows)
                .chain(&SCHEMA.continuity)
                .any(|o| o.kind == "trigger" && o.table == *table);
            ensure!(
                known_target
                    && [
                        "dashboard_preparation_",
                        "quota_replacement_guard_",
                        "allowance_windows_",
                        "allowance_usage_continuity_",
                    ]
                    .iter()
                    .any(|p| name.starts_with(p)),
                "unrecognized ledger trigger: {name}"
            );
        }
        Ok(())
    }
}

pub(crate) fn optional_index(obj: &Object) -> bool {
    matches!(
        obj.name.as_str(),
        "usage_records_invalid_role_idx" | "storage_files_invalid_role_idx"
    )
}

pub(crate) fn number(db: &Connection, key: &str) -> Result<i64> {
    let s: String = db
        .query_row(
            "select value from main.ledger_meta where key=?1",
            [key],
            |r| r.get(0),
        )
        .optional()?
        .with_context(|| format!("ledger missing {key}"))?;
    let n: i64 = s.parse().with_context(|| format!("invalid ledger {key}"))?;
    ensure!(n >= 0 && n.to_string() == s, "invalid ledger {key}");
    Ok(n)
}

pub(crate) fn parser_versions(db: &Connection) -> Result<(String, String)> {
    let get = |key| {
        db.query_row(
            "select value from main.schema_meta where key=?1",
            [key],
            |r| r.get::<_, String>(0),
        )
    };
    ensure!(
        get("project_transition_version")? == "2",
        "unsupported project transition version"
    );
    Ok((get("schema_version")?, get("parser_version")?))
}

pub(crate) fn validate_roles(db: &Connection) -> Result<()> {
    for table in ["usage_records", "storage_files"] {
        let sql = format!(
            "select 1 from {table} where coalesce(usage_role, '') not in ('root', 'subagent') limit 1"
        );
        ensure!(!db.prepare(&sql)?.exists([])?, "invalid {table} role");
    }
    Ok(())
}

pub(crate) fn install(db: &Connection, objects: &[Object]) -> Result<()> {
    for obj in objects {
        db.execute(&obj.sql, [])
            .with_context(|| format!("installing {}", obj.name))?;
    }
    Ok(())
}

pub(crate) fn fresh(db: &Connection) -> Result<()> {
    ensure!(
        !db.is_autocommit(),
        "schema installation requires a transaction"
    );
    install(db, &SCHEMA.base)?;
    for (key, value) in &SCHEMA.schema_meta {
        db.execute("insert into schema_meta values (?,?)", [key, value])?;
    }
    for (key, value) in &SCHEMA.ledger_meta {
        db.execute("insert into ledger_meta values (?,?)", [key, value])?;
    }
    install(db, &SCHEMA.guards)
}
