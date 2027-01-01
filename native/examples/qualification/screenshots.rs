//! Fixed, fictional documents decorated by the extension itself in the browser lane.
use crate::breakdown::base;
use crate::ledger::{Event, Ledger, event};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

fn ranking() -> Result<Value> {
    let fixture: Value =
        serde_json::from_str(include_str!("../../qualification/report/comparison.json"))?;
    let start =
        format!("{}T12:00:00Z", fixture["date"].as_str().unwrap()).parse::<DateTime<Utc>>()?;
    let events = fixture["events"].as_array().unwrap();
    let stamps: Vec<_> = (0..events.len())
        .map(|i| (start + Duration::seconds(i as i64)).to_rfc3339())
        .collect();
    let rows: Vec<_> = events
        .iter()
        .zip(&stamps)
        .map(|(r, stamp)| Event {
            stamp,
            project: r[0].as_str().unwrap(),
            role: r[5].as_str().unwrap(),
            cached: r[3].as_i64().unwrap(),
            output: r[4].as_i64().unwrap(),
            ..event(r[1].as_str().unwrap(), r[2].as_i64().unwrap())
        })
        .collect();
    // Keep the cost leader's root in its own pending file, independent
    // of its subagent. It is rank 13 by tokens, so its label must disappear
    // in that chart without losing the warning beside the totals.
    let mut db = Ledger::new(&rows, |tx| {
        tx.execute_batch("
            insert into ledger_sources values(2,'s2','root','dir','active','1','3',20,1,'',null,0,0,'','');
            insert into ledger_generations values(2,2,'g2',1,'trusted',10,1,'','',1,'','');
            update ledger_usage_events set generation_id=2,source_record_index=0 where task_id='Render:root';
            update ledger_usage_events set source_record_index=source_record_index-1 where generation_id=1;
            update ledger_usage_events set source_record_index=source_record_index-1 where task_id='Render:subagent';
            update ledger_generations set record_count=record_count-1 where generation_id=1;
        ")?;
        Ok(())
    })?;
    db.now = start + Duration::minutes(1);
    Ok(db.report(&base("all"))?["html"].take())
}

fn usage() -> Result<Value> {
    let start = "2026-08-17T09:00:00Z".parse::<DateTime<Utc>>()?;
    let models = ["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna", "gpt-5.5"];
    let stamps: Vec<_> = (0..16)
        .flat_map(|day| {
            (0..6).map(move |h| (start + Duration::days(day) + Duration::hours(h)).to_rfc3339())
        })
        .collect();
    let mut rows = vec![];
    for day in 0..16 {
        for (j, project) in ["Studio Atlas", "Northstar", "Meridian"]
            .into_iter()
            .enumerate()
        {
            for (k, role) in ["root", "subagent"].into_iter().enumerate() {
                let n = ((8000 + (day * 1211 + j * 3547 + k * 1793) % 14000)
                    * if k == 0 { 2 } else { 1 }) as i64;
                let output = n / 5;
                rows.push(Event {
                    project,
                    role,
                    stamp: &stamps[day * 6 + j * 2 + k],
                    output,
                    cached: n / 5,
                    write: n / 10,
                    ..event(models[(day + j + k) % 4], n - output)
                });
            }
        }
    }
    let mut db = Ledger::new(&rows, |db| {
        db.execute_batch("insert into quota_reads values(1,null,'2026-09-02T15:55:00Z','pro',null,'');
            insert into quota_observations values('sample','2026-09-02T15:55:00Z','2026-09-02T15:55:00Z',
                1,'codex','primary','pro',17,10080,1788825600,null,null);
            insert into quota_provenance values('sample','read:1','live');")?;
        Ok(())
    })?;
    db.now = "2026-09-02T16:00:00Z".parse()?;
    Ok(db.report(&base("all"))?["html"].take())
}

pub fn cases() -> Result<Value> {
    Ok(json!({"ranking":ranking()?,"usage":usage()?,
        "speed":crate::speed::fixture(false)?.report(&base("30d"))?["html"]}))
}
