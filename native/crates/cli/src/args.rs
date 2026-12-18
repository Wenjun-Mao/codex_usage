use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "codex-usage",
    about = "Analyze local Codex session token usage in an explicit profile."
)]
pub struct Cli {
    /// Codex home within the selected profile. Required for temporary trials.
    #[arg(long, global = true)]
    pub codex_home: Option<PathBuf>,
    /// Override the profile settings JSON.
    #[arg(long, global = true, alias = "settings-path")]
    pub settings: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Print usage summary.
    Summary {
        #[command(flatten)]
        options: Common,
        #[command(flatten)]
        dates: Dates,
        #[arg(long, value_enum, default_value = "day")]
        by: Group,
        /// Print machine-readable JSON.
        #[arg(long, conflicts_with = "csv")]
        json: bool,
        /// Write CSV to a new file, or stdout when no path is provided.
        #[arg(long, num_args=0..=1, default_missing_value="-")]
        csv: Option<PathBuf>,
    },
    /// Write a self-contained HTML report.
    Report {
        #[command(flatten)]
        options: Common,
        #[command(flatten)]
        dates: Dates,
        #[arg(long, value_parser=["auto","day","night"])]
        theme: Option<String>,
        /// New file (standalone default: exports/report.html in the profile).
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// List Codex threads.
    Threads {
        #[command(flatten)]
        options: Common,
        #[arg(long)]
        json: bool,
    },
    /// Inspect inferred project transitions.
    #[command(subcommand)]
    Transitions(Transitions),
    /// Inspect local Codex storage state.
    #[command(subcommand)]
    Storage(Storage),
}

#[derive(Subcommand)]
pub enum Transitions {
    /// Suggest project transitions.
    Suggest {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum Storage {
    /// Print a local Codex storage snapshot.
    Snapshot {
        #[command(flatten)]
        options: Common,
        #[arg(long)]
        json: bool,
    },
    /// Analyze compacted-history amplification for one task tree.
    Analyze {
        /// Root task-tree ID from storage snapshot.
        #[arg(long)]
        tree_id: String,
        #[arg(long)]
        json: bool,
        /// Emit line-delimited progress events to stderr.
        #[arg(long)]
        progress_json: bool,
    },
}

#[derive(Args, Default)]
pub struct Common {
    /// IANA timezone, e.g. America/Toronto.
    #[arg(long)]
    pub timezone: Option<String>,
    /// Filter by project key. Repeat to include multiple projects.
    #[arg(long)]
    pub project_key: Vec<String>,
    /// Disable automatic project transition inference.
    #[arg(long)]
    pub no_auto_transitions: bool,
    #[arg(long, hide = true)]
    pub timing_output: Option<PathBuf>,
    #[arg(long, hide = true)]
    pub parallel_audit: Option<PathBuf>,
}

#[derive(Args)]
pub struct Dates {
    /// Calendar range (summary defaults to today, report to 30d).
    #[arg(long, value_parser=["today","yesterday","7d","30d","month","all","custom"])]
    pub range: Option<String>,
    /// Inclusive local date (YYYY-MM-DD) for custom ranges.
    #[arg(long)]
    pub start_date: Option<String>,
    /// Inclusive local date (YYYY-MM-DD) for custom ranges.
    #[arg(long)]
    pub end_date: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Group {
    Day,
    Hour,
    Project,
    Model,
    Session,
}

impl Group {
    pub fn name(self) -> String {
        self.to_possible_value().unwrap().get_name().to_owned()
    }
}

impl Command {
    pub fn options(&self) -> Option<&Common> {
        match self {
            Self::Threads { options, .. }
            | Self::Summary { options, .. }
            | Self::Report { options, .. }
            | Self::Storage(Storage::Snapshot { options, .. }) => Some(options),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Threads { .. } => "threads",
            Self::Summary { .. } => "summary",
            Self::Report { .. } => "report",
            Self::Transitions(_) => "transitions",
            Self::Storage(_) => "storage",
        }
    }
}
