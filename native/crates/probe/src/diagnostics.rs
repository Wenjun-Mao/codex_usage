//! Opt-in support bundle. Inspect a single snapshot without building a report.
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use usage_account::diagnostics::{Lookup, MAX_BYTES, MAX_PACES, cached, estimate, pace, scalars};

fn evidence(db: &Connection, revision: i64, complete: bool) -> Result<Value> {
    let cold = json!({"state":"not_generated","paces":[]});
    if !db
        .prepare(
            "select 1 from sqlite_schema where type='table' and name='allowance_report_cache'",
        )?
        .exists([])?
    {
        return Ok(cold);
    }
    match cached(db, revision, complete)? {
        Lookup::Cached(native) => return Ok(native),
        Lookup::Invalid => return Ok(cold),
        Lookup::Absent => (),
    }
    let Some(report_key) = usage_account::legacy_report_revision() else {
        return Ok(cold);
    };
    let row = db
        .query_row(
            "select rowid, json_array_length(report_json,'$.report.windows'),
            json_array_length(report_json,'$.captures'),
            case when typeof(json_extract(report_json,'$.report.headline'))='integer'
                 then json_extract(report_json,'$.report.headline') end
        from main.allowance_report_cache
        where ledger_revision=? and pricing_revision=? and coverage_complete=?
          and case when json_valid(report_json) then
              json_type(report_json,'$.report.windows')='array'
              and json_type(report_json,'$.captures')='array'
              and json_type(report_json,'$.report.paces')='array'
              and coalesce(json_type(report_json,'$.report.headline'),'null') in ('integer','null')
              and (json_type(report_json,'$.format') is null or
                   json_extract(report_json,'$.format')='allowance-window-references-3')
          end",
            (revision, report_key, complete),
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((id, windows, captures, headline)) = row else {
        return Ok(cold);
    };
    let mut result = json!({"state":"cached","window_count":windows,"capture_count":captures});
    if let Some(i) = headline {
        if !(0..windows).contains(&i) {
            return Ok(cold);
        }
        let raw: Option<String> = db.query_row(
            "select case when json_type(report_json,?1)='object'
                and octet_length(json_extract(report_json,?1))<=?2
                then json_extract(report_json,?1) end
            from main.allowance_report_cache where rowid=?3",
            (
                format!("$.report.windows[{i}].estimate"),
                MAX_BYTES as i64,
                id,
            ),
            |r| r.get(0),
        )?;
        let Some(v) = raw.and_then(|text| serde_json::from_str(&text).ok()) else {
            return Ok(cold);
        };
        result["headline_estimate"] = estimate(&v);
    }
    // Leave captures and windows in SQLite. Count all paces but only decode
    // the first 24. Arrays are stored in series order and then pace order.
    let mut stmt = db.prepare(
        "select case when p.type='object' and octet_length(p.value)<=? then p.value end,
            count(*) over ()
        from main.allowance_report_cache c
        cross join json_each(c.report_json,'$.report.paces') s
        cross join json_each(case when s.type='array' then s.value else '[null]' end) p
        where c.rowid=?
        order by s.key,p.key limit ?",
    )?;
    let mut rows = stmt.query((MAX_BYTES as i64, id, MAX_PACES as i64))?;
    let mut total = 0_i64;
    let mut paces = Vec::new();
    while let Some(r) = rows.next()? {
        total = r.get(1)?;
        let Some(v) = r
            .get_ref(0)?
            .as_str()
            .ok()
            .and_then(|s| serde_json::from_str(s).ok())
        else {
            return Ok(cold);
        };
        paces.push(pace(&v));
    }
    result["omitted_paces"] = (total - i64::try_from(paces.len())?).into();
    result["paces"] = paces.into();
    Ok(result)
}

fn snapshot(db: &Connection) -> Result<Value> {
    let now = Utc::now();
    let revision = usage_ledger::revision(db)?;
    let complete = usage_account::coverage(db)?["complete"]
        .as_bool()
        .context("missing ledger coverage")?;
    let status = usage_account::allowance(db, now.timestamp())?;
    let code = match status["diagnostics"].as_str().unwrap_or("") {
        "" => "none",
        known @ ("probe_failed" | "probe_unavailable" | "not_captured" | "none") => known,
        _ => "other",
    };
    let mut data = json!({
        "schema_version":1,"version":crate::VERSION,"generated_at":crate::model::stamp(now),
        "scope":"Account-wide; cached allowance calculations, not live capture or a bill",
        "ledger_revision":revision,"coverage_complete":complete,
        "probe":scalars(&status,"plan probe_status last_probe_at last_observed_at"),
        "probe_code":code,
        "recovery":scalars(&status["recovery"],"total complete pending unavailable"),
        "evidence":evidence(db,revision,complete)?,
    });
    loop {
        let text = serde_json::to_string_pretty(&data)?;
        if text.len() <= MAX_BYTES {
            return Ok(json!({"schema_version":1,"text":text}));
        }
        let e = &mut data["evidence"];
        ensure!(
            e["paces"].as_array_mut().and_then(Vec::pop).is_some(),
            "allowance diagnostics exceeded support limit"
        );
        e["omitted_paces"] = (e["omitted_paces"].as_u64().unwrap_or_default() + 1).into();
    }
}

pub fn diagnostics(db: &Connection) -> Result<Value> {
    if !db.is_autocommit() {
        return snapshot(db);
    }
    let tx = db.unchecked_transaction()?;
    let result = snapshot(&tx)?;
    tx.commit()?;
    Ok(result)
}
