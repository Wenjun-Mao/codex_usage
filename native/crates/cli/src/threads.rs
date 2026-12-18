use crate::{Request, fixture::regular, print_json, terminal};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};
use usage_query::Project;

fn stamp(entry: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(entry["updated_at"].as_str()?)
        .ok()
        .map(|d| d.to_utc())
}

fn index(home: &Path) -> Result<HashMap<String, Value>> {
    let path = home.join("session_index.jsonl");
    let mut entries = HashMap::new();
    if !regular(&path)? {
        return Ok(entries);
    }
    let mut reader = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(1024 * 1024)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n == 1024 * 1024 && !line.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if let Some(id) = v["id"].as_str().filter(|s| !s.is_empty())
            && entries.get(id).is_none_or(|e| stamp(&v) >= stamp(e))
        {
            entries.insert(id.to_owned(), v);
        }
    }
    Ok(entries)
}

#[derive(Default)]
struct Source {
    remaining: u64,
    metadata: Option<Value>,
    project: Project,
    latest: Option<DateTime<Utc>>,
    turn: String,
    tokens: i64,
    selected: bool,
}

fn sources(db: &Connection) -> Result<Vec<Source>> {
    let mut stmt=db.prepare("select g.record_count,m.session_id,m.file_path,m.memory_mode,
        m.has_base_instructions,m.session_bytes,m.project_key,m.project_label,m.project_aliases_json,s.mtime_ns
        from ledger_generations g join ledger_sources s using(source_id)
        left join session_metadata m on m.file_key=s.source_key and not m.is_missing
        where g.status='trusted' order by s.source_key")?;
    let mut rows = stmt.query([])?;
    let mut sources = vec![];
    while let Some(row) = rows.next()? {
        let mut source = Source {
            remaining: u64::try_from(row.get::<_, i64>(0)?)?,
            ..Default::default()
        };
        if let Some(id) = row.get::<_, Option<String>>(1)? {
            let mtime = DateTime::<Utc>::from_timestamp_nanos(row.get(9)?);
            source.metadata = Some(json!({
                "thread_id":id,"session_path":row.get::<_,String>(2)?,
                "memory_mode":row.get::<_,String>(3)?,"has_base_instructions":row.get::<_,bool>(4)?,
                "session_bytes":u64::try_from(row.get::<_,i64>(5)?)?,"updated_at":iso(mtime,true)
            }));
            source.project = Project {
                key: row.get(6)?,
                label: row.get(7)?,
                aliases: serde_json::from_str(row.get_ref(8)?.as_str()?)?,
                git: false,
            };
        }
        sources.push(source);
    }
    Ok(sources)
}

fn iso(t: DateTime<Utc>, z: bool) -> String {
    let fmt = if t.timestamp_subsec_micros() == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Micros
    };
    t.to_rfc3339_opts(fmt, z)
}

fn list(db: &Connection, request: &Request) -> Result<Vec<Value>> {
    let mut files = sources(db)?;
    let mut selection = request.selection.clone();
    let filter = std::mem::take(&mut selection.projects);
    ensure!(selection.kind == "all", "threads require all history");
    // The unfiltered all-time visitor walks trusted generations in source-key
    // order, including retained sources. Consume each extent before filtering.
    let mut iter = files.iter_mut().peekable();
    usage_query::visit(db, &selection, &usage_account::price_book(db)?, |e| {
        while iter.peek().is_some_and(|f| f.remaining == 0) {
            iter.next();
        }
        let source = iter
            .peek_mut()
            .context("unexpected event beyond trusted extents")?;
        source.remaining -= 1;
        source.tokens += e.value.total();
        source.selected |= e.project.selected(&filter);
        if (Some(e.instant), e.turn, &e.project.key, &e.project.label)
            > (
                source.latest,
                source.turn.as_str(),
                &source.project.key,
                &source.project.label,
            )
        {
            source.latest = Some(e.instant);
            e.turn.clone_into(&mut source.turn);
            source.project = e.project.clone();
        }
        Ok(())
    })?;
    ensure!(iter.all(|f| f.remaining == 0), "incomplete trusted extents");
    let entries = index(&request.fixture.home)?;
    let mut ids = HashMap::new();
    let mut threads = Vec::<Value>::new();
    for source in files {
        let Some(mut row) = source.metadata else {
            continue;
        };
        let p = source.project;
        if !source.selected && !p.selected(&filter) {
            continue;
        }
        let id = row["thread_id"].as_str().unwrap().to_owned();
        let entry = entries.get(&id).unwrap_or(&Value::Null);
        let title = [
            entry["thread_name"].as_str(),
            entry["title"].as_str(),
            Some(&p.label),
        ]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty())
        .unwrap_or(&id);
        row["title"] = json!(title);
        if let Some(updated) = entry["updated_at"].as_str().filter(|v| !v.is_empty()) {
            row["updated_at"] = json!(updated);
        } else if let Some(time) = source.latest {
            row["updated_at"] = json!(iso(time, false));
        }
        row["project_key"] = json!(p.key);
        row["project_label"] = json!(p.label);
        row["project_aliases"] = json!(p.aliases);
        row["total_tokens"] = json!(source.tokens);
        if let Some(&i) = ids.get(&id) {
            if stamp(&row) >= stamp(&threads[i]) {
                threads[i] = row;
            }
        } else {
            ids.insert(id, threads.len());
            threads.push(row);
        }
    }
    threads.sort_by_cached_key(|t| std::cmp::Reverse(stamp(t)));
    Ok(threads)
}

pub fn render(db: &Connection, request: &Request, json: bool, out: &mut dyn Write) -> Result<()> {
    let threads = list(db, request)?;
    if json {
        return print_json(
            out,
            json!({"project_keys":request.projects(),"threads":threads}),
        );
    }
    for thread in threads {
        let fields = ["thread_id", "title", "project_label", "updated_at"]
            .map(|k| terminal(thread[k].as_str().unwrap()));
        writeln!(out, "{}", fields.join("\t"))?;
    }
    Ok(())
}
