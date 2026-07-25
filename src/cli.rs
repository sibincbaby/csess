use crate::filter::SortKey;
use clap::Parser;

// `--version` reports the Claude Code version this release was tested against.
// Bump the literal below each release to the `version` field seen in recent
// session .jsonl files — lets us pin format drift if a future Claude Code
// release breaks parsing.
#[derive(Parser, Debug)]
#[command(
    name = "csess",
    version = concat!(
        env!("CARGO_PKG_VERSION"),
        " (verified with Claude Code 2.1.202)"
    ),
    about = "List Claude Code sessions for a folder and its subprojects"
)]
pub struct Cli {
    /// Folder to scan (default: current directory)
    pub path: Option<String>,

    /// List sessions across all Claude projects
    #[arg(short = 'g', long)]
    pub global: bool,

    /// Only the exact folder (default also scans subfolders)
    #[arg(short = 'R', long = "no-recursive")]
    pub no_recursive: bool,

    /// Fuzzy match on session name / path
    #[arg(short = 's', long)]
    pub search: Option<String>,

    /// Only sessions whose Edit/Write tool calls touched a file path containing
    /// this text (substring match; not applied with --show)
    #[arg(long, value_name = "PATH")]
    pub touched: Option<String>,

    /// Print the full transcript of one session (by id, short id, or name), or a
    /// comma-separated list of 2+ ids/short ids for a batch (exact ids only, no
    /// name matching; --before isn't allowed with a batch)
    #[arg(long, value_name = "ID_OR_NAME")]
    pub show: Option<String>,

    /// With --show: only messages older than this message uuid (scroll-up cursor)
    #[arg(long, value_name = "UUID", requires = "show")]
    pub before: Option<String>,

    /// With --show: after printing, keep running and stream new messages as
    /// they're appended (polls ~500ms). Human output repeats the "## role"
    /// blocks; --json switches to NDJSON (one compact message per line). Runs
    /// until interrupted (Ctrl-C); not supported with a batch --show
    #[arg(short = 'f', long, requires = "show")]
    pub follow: bool,

    /// Only this role's messages (applies to --show and --grep)
    #[arg(long, value_enum, value_name = "ROLE")]
    pub role: Option<Role>,

    /// Search message text: with --show filters that transcript, else scans across sessions
    #[arg(long, value_name = "TEXT")]
    pub grep: Option<String>,

    /// Lower time bound: 2026-06-01 | 7d | 24h | 30m
    #[arg(long)]
    pub since: Option<String>,

    /// Upper time bound (same formats)
    #[arg(long)]
    pub until: Option<String>,

    /// today | yesterday | week | month
    #[arg(long)]
    pub period: Option<String>,

    /// Sort key (default: active)
    #[arg(long, value_enum)]
    pub sort: Option<SortKey>,

    /// Reverse sort order
    #[arg(short = 'r', long)]
    pub reverse: bool,

    /// Limit number of results
    #[arg(short = 'n', long)]
    pub limit: Option<usize>,

    /// Session-list cursor: only sessions after this id in sort order (lazy-load next page)
    #[arg(long, value_name = "ID", conflicts_with = "show")]
    pub after: Option<String>,

    /// Token usage (input/output/cache read/cache write) for sessions in scope,
    /// grouped by model and by session — same scope as the default list
    /// (period/since/until/search/sort/limit all apply)
    #[arg(long, conflicts_with_all = ["show", "grep"])]
    pub stats: bool,

    /// Machine-readable JSON output
    #[arg(long)]
    pub json: bool,

    /// Override projects root (for testing)
    #[arg(long, hide = true)]
    pub projects_dir: Option<String>,
}

/// Message role, for `--role`.
#[derive(clap::ValueEnum, Clone, Copy, Debug)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}
