//! Snapshot coverage and last live authority. Missing openings remain partial.
use crate::calendar::{US, micros, seconds};
use crate::db::Db;
use crate::quota::{FIELDS, LIVE, Point};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn coverage(db: &Db) -> Result<Value> {
    let mut data = Value::Null;
    db.each("select count(*), sum(g.generation_id is not null),
        sum(s.is_stale or (s.is_missing=1 and g.captured_size < s.size_bytes)),
        sum(case when s.stale_reason='paginated_history_opening_counter_unavailable'
              or (case when json_valid(p.state_json)
                  then json_type(p.state_json,'$.history_gap_ordinal')='integer' end)
            then 1 else 0 end),
        sum(s.is_missing=0 and coalesce(g.captured_size,0)<s.size_bytes),
        sum(case when s.is_missing=0 then max(0,s.size_bytes-coalesce(g.captured_size,0)) else 0 end),
        sum(case when s.is_missing=0 then s.size_bytes else 0 end),
        sum(case when s.is_missing=0 then min(s.size_bytes,coalesce(g.captured_size,0)) else 0 end),
        group_concat(case when s.is_stale or coalesce(g.captured_size,0)<s.size_bytes then
         printf('%d:%d:%d:%d:%d', s.source_id,s.is_missing,
         s.stale_reason='paginated_history_opening_counter_unavailable',g.generation_id,
         s.size_bytes>coalesce(g.captured_size,0)) end)
        from ledger_sources s left join ledger_generations g on g.source_id=s.source_id
          and g.status='trusted' left join parser_checkpoints p on p.file_key=s.source_key
        where not (s.is_missing=1 and not exists (
         select 1 from ledger_generations x where x.source_id=s.source_id
          and x.status in ('trusted','staging')))",|r|{
        let mut v=[0;8];
        for (i,n) in v.iter_mut().enumerate(){*n=r.optional(i)?.unwrap_or(0);}
        let [sources,captured,stale,gaps,files,pending,total,done]=v;
        let complete=sources==captured && stale==0 && files==0 && gaps==0;
        // CPython divides integers, not already-rounded doubles.
        ensure!(total < 1<<53 && done < 1<<53,"source size exceeds exact integer range");
        let fraction=if total<=0 { if complete {1.} else {0.} } else {(done as f64/total as f64).min(1.)};
        data=json!({"complete":complete,"fraction":fraction,"total_sources":sources,
            "captured_sources":captured,"stale_sources":stale,"history_gap_sources":gaps,
            "pending_files":files,"pending_bytes":pending,"total_bytes":total,"captured_bytes":done});
        if let Some(states) = r.nullable_text(8)? {
            let mut parts = states.split(',').collect::<Vec<_>>();
            parts.sort_unstable();
            data["source_state"] = format!("{:x}", Sha256::digest(parts.join(","))).into();
        }
        Ok(())
    })?;
    Ok(data)
}

pub fn images(db: &Db) -> Result<Value> {
    let mut status = "pending".to_string();
    let mut state = Value::Null;
    db.each(
        "select value from ledger_meta where key='image_backfill_state_v1'",
        |r| {
            state = serde_json::from_str(r.text(0)?).unwrap_or_default();
            status = state["status"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or("partial")
                .to_owned();
            Ok(())
        },
    )?;
    let completed = state["completed"].as_array().map_or(0, Vec::len);
    let unavailable = state["unavailable"].as_object().map_or(0, |v| v.len());
    let total = state["tasks_total"].as_u64().unwrap_or(0);
    Ok(json!({"status":status,"complete":status=="complete",
        "artifacts_total":state["artifacts_total"].as_u64().unwrap_or(0),
        "tasks_total":total,"tasks_completed":completed,"tasks_unavailable":unavailable,
        "pending_tasks":total.saturating_sub((completed+unavailable) as u64)}))
}

fn recovery(db: &Db) -> Result<Value> {
    let mut result = Value::Null;
    db.each("select count(*),sum(r.status='complete' and r.size_bytes=s.size_bytes and
        r.mtime_ns=s.mtime_ns and r.source_device=s.source_device and r.source_inode=s.source_inode),
        sum(r.status='unavailable' and r.size_bytes=s.size_bytes and r.mtime_ns=s.mtime_ns
            and r.source_device=s.source_device and r.source_inode=s.source_inode)
        from ledger_sources s left join quota_recovery r using(source_key)", |r|{
        let total=r.int(0)?;
        let complete=r.optional(1)?.unwrap_or(0);
        let unavailable=r.optional(2)?.unwrap_or(0);
        result=json!({"total":total,"complete":complete,"unavailable":unavailable,
            "pending":(total-complete-unavailable).max(0)});
        Ok(())
    })?;
    Ok(result)
}

pub fn probe(db: &Db, now: i64) -> Result<(Value, Vec<Point>)> {
    let mut id = None;
    let mut plan = String::new();
    let mut last = String::new();
    let mut diagnostics = "not_captured".to_string();
    let mut lifetime = None;
    db.each(
        "select read_id,timestamp,plan,diagnostics,lifetime_tokens from quota_reads
        order by read_id desc limit 1",
        |r| {
            id = Some(r.int(0)?);
            last = r.text(1)?.into();
            plan = r.text(2)?.into();
            diagnostics = r.text(3)?.into();
            lifetime = r.optional(4)?;
            Ok(())
        },
    )?;
    let mut observed = None;
    let mut stamp = String::new();
    db.each(
        "select r.read_id,r.timestamp,r.plan from quota_reads r where exists(
        select 1 from quota_provenance p where p.source_key='read:'||r.read_id
        and p.provenance='live') order by r.read_id desc limit 1",
        |r| {
            observed = Some(r.int(0)?);
            stamp = r.text(1)?.into();
            if plan.is_empty() {
                plan = r.text(2)?.into();
            }
            Ok(())
        },
    )?;
    let mut anchors = Vec::new();
    let mut names = Default::default();
    let mut age = None;
    if let Some(k) = observed {
        db.each(
            &format!(
                "select {FIELDS} from quota_observations o join quota_provenance p
            using(observation_key) where p.source_key='read:{k}' and p.provenance='live'
            order by limit_id,duration_minutes,p.rowid"
            ),
            |r| {
                anchors.push(Point::from_row(&r, &mut names, LIVE)?);
                Ok(())
            },
        )?;
        age = Some(seconds((now * US - micros(&stamp)?).max(0)));
    }
    let state = if anchors.is_empty() {
        "unavailable"
    } else if age.is_some_and(|a| a > 3600.) || id != observed {
        "stale"
    } else if !diagnostics.is_empty() {
        "partial"
    } else {
        "fresh"
    };
    let mut credits = Value::Null;
    db.each("select c.read_id,c.balance,c.has_credits,c.unlimited,r.timestamp from credit_observations c
        join quota_reads r using(read_id) where (c.balance is not null or c.unlimited=1)
        and c.diagnostic='' order by c.read_id desc limit 1",|r|{
        let fresh=Some(r.int(0)?)==id && now*US-micros(r.text(4)?)?<=3600*US;
        credits=json!({"balance":r.nullable_text(1)?,"has_credits":r.optional(2)?,
            "unlimited":r.optional(3)?,"observed_at":r.text(4)?,
            "freshness":if fresh {"fresh"}else{"stale"}});
        Ok(())
    })?;
    Ok((
        json!({"plan":plan,"active_buckets":anchors.iter().map(Point::values).collect::<Vec<_>>(),
        "last_probe_at":last,"last_observed_at":stamp,"probe_age_seconds":age,
        "probe_status":state,"diagnostics":diagnostics,"lifetime_tokens":lifetime,
        "credits":credits,"recovery":recovery(db)?}),
        anchors,
    ))
}
