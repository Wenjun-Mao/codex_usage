//! Standalone Codex Usage CLI with explicit profile selection. No ambient home,
//! agent transport, background services, or live quota probes.
mod args;
mod capture;
mod diagnostics;
mod export;
mod fixture;
mod projects;
mod storage;
mod summary;
mod threads;

use anyhow::{Result, ensure};
use args::{Cli, Command, Transitions};
use chrono::{DateTime, Utc};
use clap::Parser;
use diagnostics::Timing;
use fixture::Fixture;
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
};
use usage_query::{Query, Selection};

/// Includes argv[0]. User-facing failures are printed once and exit with 2.
pub fn run(args: Vec<OsString>) -> Result<i32> {
    let sandbox = std::env::var_os("CODEX_USAGE_NATIVE_SANDBOX");
    run_with_io(
        args,
        sandbox.as_deref().map(Path::new),
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    )
}

pub fn run_with_io(
    args: Vec<OsString>,
    sandbox: Option<&Path>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    let cli = match Cli::try_parse_from(args) {
        Ok(args) => args,
        Err(e) => {
            if e.use_stderr() {
                write!(err, "{e}")?;
                return Ok(2);
            }
            write!(out, "{e}")?;
            return Ok(0);
        }
    };
    match execute(cli, sandbox, Utc::now(), out, err) {
        Ok(()) => Ok(0),
        Err(e) => {
            writeln!(err, "codex-usage: {}", terminal(&format!("{e:#}")))?;
            Ok(2)
        }
    }
}

fn print_json(out: &mut dyn Write, mut value: Value) -> Result<()> {
    value.sort_all_objects();
    serde_json::to_writer_pretty(&mut *out, &value)?;
    writeln!(out)?;
    Ok(())
}

fn terminal(s: &str) -> String {
    s.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

struct Request {
    fixture: Fixture,
    query: Query,
    selection: Selection,
}

impl Request {
    fn new(cli: &Cli, sandbox: Option<&Path>, now: DateTime<Utc>) -> Result<Self> {
        let fixture = Fixture::open(cli, sandbox)?;
        let mut query = Query::new();
        if let Some(options) = cli.command.options() {
            let projects = projects::normalize(&options.project_key, &fixture);
            if !projects.is_empty() {
                query.insert("project_key".into(), projects);
            }
        }
        let dates = match &cli.command {
            Command::Summary { dates, .. } => Some((dates, "today")),
            Command::Report { dates, theme, .. } => {
                if let Some(theme) = theme {
                    query.insert("theme".into(), vec![theme.clone()]);
                }
                Some((dates, "30d"))
            }
            _ => None,
        };
        let mut range = "all";
        if let Some((dates, default)) = dates {
            range = dates.range.as_deref().unwrap_or(default);
            for (key, date) in [
                ("start_date", &dates.start_date),
                ("end_date", &dates.end_date),
            ] {
                if let Some(value) = date {
                    query.insert(key.into(), vec![value.clone()]);
                }
            }
        }
        query.insert("range".into(), vec![range.into()]);
        let selection = Selection::parse(&query, &fixture.settings, now)?;
        Ok(Self {
            fixture,
            query,
            selection,
        })
    }

    fn projects(&self) -> &[String] {
        self.query.get("project_key").map_or(&[], Vec::as_slice)
    }

    fn preflight(&self, command: &Command) -> Result<()> {
        let target = match command {
            Command::Summary { csv, .. } => csv.clone().filter(|p| p != Path::new("-")),
            Command::Report { output, .. } => Some(self.report_path(output.as_deref())),
            _ => None,
        };
        let primary = target
            .as_deref()
            .map(|p| self.fixture.output(p))
            .transpose()?;
        if let Some(options) = command.options() {
            let audit = options
                .parallel_audit
                .as_deref()
                .map(|p| self.fixture.output(p))
                .transpose()?;
            let timing = options
                .timing_output
                .as_deref()
                .map(|p| self.fixture.destination(p))
                .transpose()?;
            let mut seen = std::collections::HashSet::new();
            for dest in [primary, audit, timing].into_iter().flatten() {
                ensure!(
                    seen.insert(dest),
                    "sidecars and output must be different files"
                );
            }
        }
        Ok(())
    }

    fn report_path(&self, output: Option<&Path>) -> std::path::PathBuf {
        if self.fixture.standalone && output.is_none() {
            return self.fixture.scratch.join("exports/report.html");
        }
        output
            .map(Path::to_owned)
            .unwrap_or_else(|| self.fixture.home.join("output/report.html"))
    }

    fn report(
        &self,
        path: &Path,
        stats: &Value,
        output: Option<&Path>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let dest = self.report_path(output);
        let response = usage_dashboard::Dashboard::default().read_only(
            path,
            &self.fixture.settings,
            &self.query,
            self.selection.now,
        )?;
        let html = export::standalone(self, path, stats, &response)?;
        self.fixture
            .publish(&dest, |file| Ok(file.write_all(html.as_bytes())?))?;
        writeln!(out, "Wrote {}", terminal(&dest.to_string_lossy()))?;
        Ok(())
    }

    fn usage(
        &self,
        command: &Command,
        timing: &mut Timing,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<()> {
        let path = self.fixture.cache();
        let mut writer = usage_ledger::open_writer(&path)?;
        let _lease = usage_ledger::try_lock_refresh(&path)?;
        timing.stats = capture::refresh(&mut writer, self)?;
        if matches!(command, Command::Report { .. }) {
            usage_signals::recover(&mut writer, &self.fixture.home)?;
        }
        drop(writer);
        timing.mark("usage_refresh");
        for (key, message) in [
            ("file_errors", "files with capture errors"),
            ("pending_files", "files with pending records"),
        ] {
            if let Some(n) = timing.stats[key].as_u64().filter(|n| *n > 0) {
                writeln!(err, "codex-usage: {n} {message}; usage may be incomplete")?;
            }
        }
        if let Command::Report { output, .. } = command {
            return self.report(&path, &timing.stats, output.as_deref(), out);
        }
        let mut reader = usage_ledger::open_reader(&path)?;
        let tx = reader.transaction()?;
        match command {
            Command::Summary { by, json, csv, .. } => {
                let summary = summary::Summary::read(&tx, &self.selection, *by, *json)?;
                tx.commit()?;
                timing.mark("range_query");
                if *json {
                    return print_json(out, summary.payload(self, &timing.stats));
                }
                match csv {
                    Some(p) if p == Path::new("-") => summary.csv(out),
                    Some(p) => self.fixture.publish(p, |file| summary.csv(file)),
                    None => summary.terminal(out, &self.selection.kind, &timing.stats),
                }
            }
            Command::Transitions(Transitions::Suggest { json }) => {
                projects::suggest(&tx, &self.fixture, &timing.stats, *json, out)
            }
            Command::Threads { json, .. } => threads::render(&tx, self, *json, out),
            _ => unreachable!(),
        }
    }
}

fn execute(
    cli: Cli,
    sandbox: Option<&Path>,
    now: DateTime<Utc>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<()> {
    let mut timing = Timing::new();
    let request = Request::new(&cli, sandbox, now)?;
    request.preflight(&cli.command)?;
    timing.mark("inventory");
    match &cli.command {
        Command::Storage(action) => storage::run(action, &request, &mut timing, out, err)?,
        command => request.usage(command, &mut timing, out, err)?,
    }
    out.flush()?;
    timing.mark("aggregation_render");
    timing.finish(&request.fixture, &cli.command, err)
}
