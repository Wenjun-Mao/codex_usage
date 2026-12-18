use crate::{args::Command, fixture::Fixture, print_json};
use anyhow::Result;
use serde_json::{Value, json};
use std::{io::Write, time::Instant};

pub struct Timing {
    start: Instant,
    last: Instant,
    elapsed: Value,
    pub stats: Value,
}

pub fn rounded(value: f64) -> f64 {
    // Decimal formatting rounds the binary value directly, without an
    // intermediate multiplication which could move a half-way case.
    format!("{value:.6}").parse().unwrap()
}

impl Timing {
    pub fn new() -> Self {
        let start = Instant::now();
        Self {
            start,
            last: start,
            elapsed: json!({"inventory":0.0,"usage_refresh":0.0,"transition_refresh":0.0,
                "range_query":0.0,"aggregation_render":0.0,"total_cli":0.0}),
            stats: json!({}),
        }
    }
    pub fn mark(&mut self, name: &str) {
        let now = Instant::now();
        self.elapsed[name] = json!(rounded((now - self.last).as_secs_f64()));
        self.last = now;
    }

    pub fn finish(mut self, home: &Fixture, command: &Command, err: &mut dyn Write) -> Result<()> {
        let Some(options) = command.options() else {
            return Ok(());
        };
        if let Some(path) = &options.parallel_audit {
            let data = serial_audit(self.stats["file_errors"].as_u64().unwrap_or_default());
            home.publish(path, |out| print_json(out, data))?;
        }
        let Some(path) = &options.timing_output else {
            return Ok(());
        };
        self.elapsed["total_cli"] = json!(rounded(self.start.elapsed().as_secs_f64()));
        let mut cache = json!({});
        for field in [
            "files_total",
            "files_current",
            "files_archived",
            "files_parsed",
            "files_full_parsed",
            "files_appended",
            "append_fallbacks",
            "source_bytes_read",
            "files_reused",
            "files_removed",
            "files_missing_retained",
            "file_errors",
            "legacy_cleanup_errors",
            "cache_errors",
            "worker_infrastructure_errors",
            "worker_serial_fallbacks",
        ] {
            cache[field] = json!(self.stats[field].as_u64().unwrap_or(0));
        }
        for field in ["rebuilt", "direct_fallback"] {
            cache[field] = json!(self.stats[field].as_bool().unwrap_or(false));
        }
        let payload = json!({"version":2,"command":command.name(),"cache":cache,
            "phases_seconds":self.elapsed,"total_seconds":self.elapsed["total_cli"]});
        if let Err(e) = home.publish(path, |out| print_json(out, payload)) {
            writeln!(err, "codex-usage: timing sidecar unavailable: {e}")?;
        }
        Ok(())
    }
}

fn serial_audit(errors: u64) -> Value {
    let serial = |n: u64| {
        json!({"resolved_worker_count":1,"worker_pids":[],"max_concurrency":0,
        "used_serial_fallback":false,"infrastructure_error":"","span_count":0,"file_error_count":n})
    };
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        s => s,
    };
    let machine = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        s => s,
    };
    json!({"version":1,"parent_pid":std::process::id(),"sys_platform":platform,
        "machine":machine,"usage_run":serial(errors),"transition_run":serial(0)})
}
