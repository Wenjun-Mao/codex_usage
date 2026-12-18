use crate::{Request, args::Group, diagnostics::rounded, projects::Transitions, terminal};
use anyhow::Result;
use chrono::SecondsFormat;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Write};
use usage_account::PRICING_AS_OF;
use usage_query::{Selection, Totals};
use usage_view::{credits, number};

struct Row {
    key: String,
    label: String,
    totals: Totals,
}

pub struct Summary {
    total: Totals,
    rows: Vec<Row>,
    transitions: Vec<Value>,
    group: Group,
}

impl Summary {
    pub fn read(db: &Connection, s: &Selection, group: Group, metadata: bool) -> Result<Self> {
        let prices = usage_account::price_book(db)?;
        let mut total = Totals::default();
        let mut rows = Vec::<Row>::new();
        let mut index = HashMap::new();
        let mut transitions = Transitions::read(db, metadata && s.transitions)?;
        usage_query::visit(db, s, &prices, |e| {
            let calendar;
            let (key, label) = match group {
                Group::Day | Group::Hour => {
                    let stamp = e.instant.with_timezone(&s.timezone);
                    let fmt = if matches!(group, Group::Day) {
                        "%Y-%m-%d"
                    } else {
                        "%Y-%m-%d %H:00"
                    };
                    calendar = stamp.format(fmt).to_string();
                    (calendar.as_str(), calendar.as_str())
                }
                Group::Session => (e.task, e.task),
                Group::Model => (e.model, e.model),
                Group::Project => (e.project.key.as_str(), e.project.label.as_str()),
            };
            let i = if let Some(&i) = index.get(key) {
                i
            } else {
                let i = rows.len();
                rows.push(Row {
                    key: key.into(),
                    label: label.into(),
                    totals: Totals::default(),
                });
                index.insert(key.to_owned(), i);
                i
            };
            rows[i].totals.add(&e.value);
            total.add(&e.value);
            transitions.observe(e.task, e.project);
            Ok(())
        })?;
        match group {
            Group::Day | Group::Hour => rows.sort_by(|a, b| a.key.cmp(&b.key)),
            // Stable ties retain source order, not alphabetic order.
            _ => rows.sort_by_key(|r| std::cmp::Reverse(r.totals.total())),
        }
        Ok(Self {
            total,
            rows,
            group,
            transitions: transitions.selected(),
        })
    }

    pub fn payload(&self, request: &Request, stats: &Value) -> Value {
        let s = &request.selection;
        let generated = s
            .now
            .with_timezone(&s.timezone)
            .to_rfc3339_opts(SecondsFormat::Micros, false);
        let roots = &request.fixture.roots;
        let rows = self
            .rows
            .iter()
            .map(|r| {
                let mut v = payload(&r.totals);
                v["key"] = json!(r.key);
                v["label"] = json!(r.label);
                v
            })
            .collect::<Vec<_>>();
        json!({"generated_at":generated,"pricing_as_of":PRICING_AS_OF,"pricing_method":"effective_dated",
            "range":s.kind,"group_by":self.group.name(),"project_keys":request.projects(),
            "project_transitions":self.transitions,"sessions_dirs":roots,"storage_roots":roots,
            "files_scanned":stats["files_current"],"files_archived":stats["files_archived"],
            "files_retained_missing":stats["files_missing_retained"],"total":payload(&self.total),"rows":rows})
    }

    pub fn csv(&self, out: &mut dyn Write) -> Result<()> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .from_writer(out);
        w.write_record([
            "key",
            "label",
            "record_count",
            "total_tokens",
            "input_tokens",
            "cached_input_tokens",
            "cache_write_input_tokens",
            "ordinary_input_tokens",
            "uncached_input_tokens",
            "output_tokens",
            "reasoning_output_tokens",
            "cost_usd",
            "codex_credits",
            "unpriced_tokens",
            "credit_unpriced_tokens",
        ])?;
        for row in &self.rows {
            let t = &row.totals;
            let [input, read, write, output, reasoning, total] = t.tokens;
            let uncached = (input - read).max(0);
            w.serialize((
                &row.key,
                &row.label,
                t.responses,
                total,
                input,
                read,
                write,
                (uncached - write).max(0),
                uncached,
                output,
                reasoning,
                format!("{:.6}", t.usd),
                format!("{:.6}", t.credits),
                t.unpriced(),
                t.unknown_credits,
            ))?;
        }
        w.flush()?;
        Ok(())
    }

    pub fn terminal(&self, out: &mut dyn Write, range: &str, stats: &Value) -> Result<()> {
        writeln!(
            out,
            "Codex usage summary ({range}, by {})",
            self.group.name()
        )?;
        write!(out, "Files scanned: {}", stats["files_current"])?;
        if stats["files_archived"] != 0 {
            write!(
                out,
                " | Archived files included: {}",
                stats["files_archived"]
            )?;
        }
        if stats["files_missing_retained"] != 0 {
            write!(
                out,
                " | Retained missing files: {} | Newer token details may be unavailable until source files are restored",
                stats["files_missing_retained"]
            )?;
        }
        writeln!(
            out,
            " | Usage events: {} | Pricing table as of: {PRICING_AS_OF}",
            self.total.responses
        )?;
        writeln!(out, "Pricing uses rates effective at each usage event.\n")?;
        line(out, "TOTAL", &self.total)?;
        writeln!(
            out,
            "\n{:<34} {:>14} {:>14} {:>14} {:>14} {:>14} {:>11} {:>12} {:>14} {:>14}",
            "Label",
            "Total",
            "Input",
            "Cache Read",
            "Cache Write",
            "Output",
            "Cost",
            "Credits",
            "API Excl.",
            "No Credit"
        )?;
        for row in &self.rows {
            line(out, &row.label, &row.totals)?;
        }
        Ok(())
    }
}

fn line(out: &mut dyn Write, label: &str, t: &Totals) -> Result<()> {
    let [input, read, write, output, _, total] = t.tokens;
    writeln!(
        out,
        "{:<34.34} {:>14} {:>14} {:>14} {:>14} {:>14} ${:>10.4} {:>12} {:>14} {:>14}",
        terminal(label),
        number(total),
        number(input),
        number(read),
        number(write),
        number(output),
        t.usd,
        credits(t.credits),
        number(t.unpriced()),
        number(t.unknown_credits)
    )?;
    Ok(())
}

fn payload(t: &Totals) -> Value {
    let [input, read, write, output, reasoning, total] = t.tokens;
    let uncached = (input - read).max(0);
    let [i, r, w, o] = t.usd_parts;
    let [ci, cr, cw, co] = t.credit_parts;
    let api = t.unknown_usd_parts;
    let credit = t.unknown_credit_parts;
    json!({
        "record_count":t.responses,
        "usage":{"input_tokens":input,"cached_input_tokens":read,"cache_write_input_tokens":write,
            "ordinary_input_tokens":(uncached-write).max(0),"uncached_input_tokens":uncached,
            "output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":total},
        "cost":{"uncached_input_usd":rounded(i+w),"ordinary_input_usd":rounded(i),
            "cached_input_usd":rounded(r),"cache_write_input_usd":rounded(w),"output_usd":rounded(o),
            "total_usd":rounded(t.usd),"unpriced_tokens":t.unpriced(),
            "unpriced_ordinary_input_tokens":api[0],"unpriced_cached_input_tokens":api[1],
            "unpriced_cache_write_input_tokens":api[2],"unpriced_output_tokens":api[3]},
        "credits":{"uncached_input_credits":rounded(t.uncached_credits),"ordinary_input_credits":rounded(ci),
            "cached_input_credits":rounded(cr),"cache_write_input_credits":rounded(cw),"output_credits":rounded(co),
            "total_credits":rounded(t.credits),"unpriced_tokens":t.unknown_credits,
            "unpriced_ordinary_input_tokens":credit[0],"unpriced_cached_input_tokens":credit[1],
            "unpriced_cache_write_input_tokens":credit[2],"unpriced_output_tokens":credit[3]}
    })
}
