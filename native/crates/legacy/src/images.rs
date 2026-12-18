//! Schema 8 predates images, but targeted parser copies can also carry
//! content-free operations. Do not search the filesystem for model evidence.
use anyhow::{Context, Result, ensure};
use regex::Regex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    confidence: String,
    raw_identity: String,
    source: String,
    #[serde(default)]
    version: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    cached_image_input_tokens: Option<i64>,
    cached_text_input_tokens: Option<i64>,
    image_input_tokens: Option<i64>,
    image_output_tokens: Option<i64>,
    text_input_tokens: Option<i64>,
    text_output_tokens: Option<i64>,
    total_tokens: Option<i64>,
}

fn model(evidence: &[Evidence]) -> Result<(String, String, &str)> {
    static MODEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(gpt-image-2(?:\.5)?)(?:-(sunburst|flare))?(?:-\d{4}-\d{2}-\d{2})?$").unwrap()
    });
    let mut rank = (0, 0);
    let (mut raw, mut version) = ("", "");
    for item in evidence {
        let source = match item.source.as_str() {
            "response_usage" => 4,
            "tool_invocation" => 3,
            "signed_c2pa" => 2,
            "activity_inference" => 1,
            _ => anyhow::bail!("invalid legacy image source"),
        };
        let confidence = match item.confidence.as_str() {
            "exact" => 3,
            "high" => 2,
            "low" => 1,
            _ => anyhow::bail!("invalid legacy image confidence"),
        };
        if (source, confidence) > rank {
            rank = (source, confidence);
            raw = item.raw_identity.trim();
            version = item.version.trim();
        }
    }
    let normalized = raw.to_ascii_lowercase();
    let (family, variant) = if normalized == "gpt-image" {
        (
            match version {
                "2" | "2.0" => "gpt-image-2",
                "2.5" => "gpt-image-2.5",
                _ => "unknown",
            },
            "unknown",
        )
    } else if let Some(m) = MODEL.captures(&normalized) {
        (
            m.get(1).unwrap().as_str(),
            m.get(2).map_or("unknown", |s| s.as_str()),
        )
    } else {
        ("unknown", "unknown")
    };
    Ok((family.into(), variant.into(), raw))
}

pub fn publish(db: &Connection, key: &str, generation: i64) -> Result<()> {
    let mut stmt = db.prepare_cached(
        "select tool_call_id,timestamp,timestamp_us,task_id,root_task_id,
        usage_role,coalesce(nullif(project_key,''),'unknown'),project_label,evidence_json,usage_json
        from image_operations where file_key=? order by tool_call_id",
    )?;
    let mut rows = stmt.query([key])?;
    while let Some(row) = rows.next()? {
        let text = |i: usize| row.get_ref(i)?.as_str().context("invalid image field");
        let evidence: Vec<Evidence> = serde_json::from_str(text(8)?)?;
        let usage: Usage = serde_json::from_str(text(9)?)?;
        let (family, variant, raw) = model(&evidence)?;
        let (task, root, role, at) = (text(3)?, text(4)?, text(5)?, text(1)?);
        let micros = chrono::DateTime::parse_from_rfc3339(at)?.timestamp_micros();
        ensure!(
            micros == row.get::<_, i64>(2)?,
            "inconsistent image timestamp"
        );
        let project: i64 = db
            .prepare_cached(
                "insert into ledger_projects(project_key,label,aliases_json,repository_url)
            values(?1,coalesce(nullif(?2,''),?1),'[]','') on conflict(project_key) do update set
            label=excluded.label returning project_id",
            )?
            .query_row((text(6)?, text(7)?), |r| r.get(0))?;
        let parent = if task == root { "" } else { root };
        db.prepare_cached("insert into ledger_tasks(task_id,parent_task_id,usage_role,title,project_id,cwd,first_seen_at,last_seen_at)
            values(?1,?2,?3,?1,?4,'',?5,?5) on conflict(task_id) do update set
            project_id=excluded.project_id,last_seen_at=max(ledger_tasks.last_seen_at,excluded.last_seen_at)")?
            .execute((task,parent,role,project,at))?;
        db.prepare_cached("insert into ledger_image_events(generation_id,tool_call_id,timestamp,timestamp_us,
            task_id,root_task_id,usage_role,turn_id,project_id,kind,outcome,output_count,output_width,
            output_height,output_format,quality,model_family,model_variant,model_raw_identity,evidence_json,usage_json)
            select ?,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,?,
            kind,outcome,output_count,output_width,output_height,output_format,quality,?,?,?,?,?
            from image_operations where file_key=? and tool_call_id=?")?.execute(params![
                generation,project,family,variant,raw,serde_json::to_string(&evidence)?,
                serde_json::to_string(&usage)?,key,text(0)?])?;
    }
    Ok(())
}
