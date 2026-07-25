use crate::session::{Session, TokenUsage};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use comfy_table::presets::UTF8_BORDERS_ONLY;
use comfy_table::Table;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};

/// Version of the --json contract. Bump on any breaking change to JSON shape
/// (field rename/removal/retype) *or* to which entries surface at all — a
/// consumer that exhaustively matches on `entry_type`, or caches/diffs
/// `message_count`, breaks the same way a rename would. Additive fields with
/// no behavior change don't require a bump.
pub const SCHEMA_VERSION: u32 = 4;

/// One candidate in an `"ambiguous"` error — enough to retry with a longer id.
#[derive(Serialize)]
struct ErrorCandidate<'a> {
    short: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<Vec<ErrorCandidate<'a>>>,
}

#[derive(Serialize)]
struct ErrorResult<'a> {
    schema_version: u32,
    error: ErrorBody<'a>,
}

/// Structured error for an application-level failure (no session dir, not
/// found, invalid flag combo, or a generic bubbled-up error) — printed to
/// stdout when `--json` is set, so a script parsing csess's stdout gets valid
/// JSON on success *or* failure. `code` is a stable, switchable identifier;
/// `message` is the same text the non-JSON path would print to stderr.
pub fn render_error_json(code: &'static str, message: impl Into<String>) -> Result<String> {
    Ok(serde_json::to_string_pretty(&ErrorResult {
        schema_version: SCHEMA_VERSION,
        error: ErrorBody {
            code,
            message: message.into(),
            candidates: None,
        },
    })?)
}

/// Structured error for an ambiguous `--show` query/id — same as
/// `render_error_json` but with `code:"ambiguous"` and the matching sessions
/// listed under `candidates` so a caller can retry with a longer id.
pub fn render_ambiguous_error_json(
    message: impl Into<String>,
    candidates: &[&Session],
) -> Result<String> {
    let candidates = candidates
        .iter()
        .map(|s| ErrorCandidate {
            short: &s.short,
            name: &s.name,
        })
        .collect();
    Ok(serde_json::to_string_pretty(&ErrorResult {
        schema_version: SCHEMA_VERSION,
        error: ErrorBody {
            code: "ambiguous",
            message: message.into(),
            candidates: Some(candidates),
        },
    })?)
}

/// The list `--json` payload: a version tag wrapping the session array.
#[derive(Serialize)]
struct SessionList<'a> {
    schema_version: u32,
    sessions: &'a [Session],
}

/// Pretty JSON of the session list, tagged with `schema_version` (always valid, even when empty).
pub fn render_json(sessions: &[Session]) -> Result<String> {
    Ok(serde_json::to_string_pretty(&SessionList {
        schema_version: SCHEMA_VERSION,
        sessions,
    })?)
}

/// Human-readable aligned table with a trailing count.
pub fn render_table(sessions: &[Session], now: DateTime<Utc>) -> String {
    let mut table = Table::new();
    table.load_preset(UTF8_BORDERS_ONLY);
    table.set_header(vec![
        "SHORT",
        "NAME",
        "LAST ACTIVE",
        "MSGS",
        "SIZE",
        "BRANCH",
        "PATH",
    ]);
    for s in sessions {
        let name = truncate(&s.name.replace('\n', " "), 50);
        table.add_row(vec![
            s.short.clone(),
            name,
            relative_time(s.last_active, now),
            s.message_count.to_string(),
            human_size(s.size_bytes),
            s.git_branch.clone(),
            truncate(&s.cwd, 45),
        ]);
    }
    format!("{table}\n{} sessions", sessions.len())
}

/// One message in a session transcript, shaped for re-rendering a chat UI.
/// `content` is the raw Anthropic content (a string, or the array of
/// text/thinking/tool_use/tool_result blocks) exactly as Claude Code logged it.
///
/// The `is_meta`/`is_sidechain`/`user_type`/`entry_type`/`tool_use_result`
/// fields are verbatim passthroughs of the raw JSONL entry keys — csess does no
/// classification, so a consumer can suppress plumbing turns and attribute
/// subagent turns itself.
#[derive(Serialize)]
pub struct Message {
    /// csess's normalized side: "user" or "assistant".
    pub role: &'static str,
    /// Raw entry-level `type` — `"user"`/`"assistant"` normally, or
    /// `"attachment"`/`"system"` for the two non-standard shapes `role`
    /// normalizes to `"user"` (a queued follow-up typed mid-turn, or a local
    /// slash command's echo/output).
    pub entry_type: String,
    pub timestamp: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Raw `isMeta` — flags injected plumbing turns (skill-load / image-read /
    /// attachment echoes). Only the synthetic resume pair is dropped upstream,
    /// so genuine meta turns reach here tagged `true` for the consumer to suppress.
    pub is_meta: bool,
    /// Raw `isSidechain` — marks subagent (Task/Agent) turns.
    pub is_sidechain: bool,
    /// Raw `userType` (e.g. "external" for genuine human input). Absent when the
    /// entry omits it (typically assistant turns).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_type: Option<String>,
    pub content: Value,
    /// Raw `toolUseResult` sidecar Claude Code logs alongside a tool_result
    /// message (`structuredPatch` for Edit/Write, `stdout`/`stderr` for Bash,
    /// etc). Passed through verbatim so a UI can render diffs/output; only
    /// present on tool-result-carrying user messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_result: Option<Value>,
}

/// Full session object plus its messages, for `--show --json`.
#[derive(Serialize)]
struct Transcript<'a> {
    schema_version: u32,
    session_id: &'a str,
    name: &'a str,
    cwd: &'a str,
    created: Option<DateTime<Utc>>,
    git_branch: &'a str,
    version: &'a str,
    message_count: usize,
    /// Distinct file paths this session's Edit/Write tool calls touched, in
    /// first-seen order (see `session::tool_activity`).
    files_touched: Vec<String>,
    /// Tool name -> call count, e.g. `{"Bash": 30, "Edit": 13}`.
    tool_use_counts: HashMap<String, usize>,
    /// Every Bash call's command, in call order (not deduped).
    bash_commands: Vec<String>,
    messages: Vec<Message>,
}

/// Filter applied to a session's messages: by `role` and/or a case-insensitive
/// substring `grep` over the flattened (human-readable) message text.
#[derive(Clone, Copy, Default)]
pub struct MsgFilter<'a> {
    pub role: Option<&'a str>,
    pub grep: Option<&'a str>,
}

/// Collect a session's matching messages with no paging — for cross-session `--grep`.
pub fn collect_filtered(path: &str, filter: MsgFilter) -> Result<Vec<Message>> {
    collect_messages(path, None, None, filter)
}

/// Parse one already-decoded JSONL entry into a `Message`, or `None` if it's not
/// a real turn (unrecognized `type`, missing content, or the `<synthetic>` resume
/// reply). Shared by the whole-file reader (`collect_messages`) and `--follow`'s
/// incremental line-at-a-time reader (`poll_new_messages`), so both recognize
/// the exact same shapes.
fn line_to_message(v: &Value) -> Option<Message> {
    let type_str = v.get("type").and_then(|t| t.as_str());
    let (role, content) = match type_str {
        Some("user") => (
            "user",
            v.get("message").and_then(|m| m.get("content")).cloned(),
        ),
        Some("assistant") => (
            "assistant",
            v.get("message").and_then(|m| m.get("content")).cloned(),
        ),
        Some("attachment") | Some("system") => {
            ("user", crate::session::extra_user_content(v).cloned())
        }
        _ => return None,
    };
    let content = content?;
    if crate::session::is_synthetic_entry(v) {
        return None;
    }
    let timestamp = v
        .get("timestamp")
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let uuid = v
        .get("uuid")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    let is_meta = v.get("isMeta").and_then(|b| b.as_bool()).unwrap_or(false);
    let is_sidechain = v
        .get("isSidechain")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let user_type = v
        .get("userType")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    Some(Message {
        role,
        entry_type: type_str.unwrap_or_default().to_string(),
        timestamp,
        uuid,
        is_meta,
        is_sidechain,
        user_type,
        content,
        tool_use_result: v.get("toolUseResult").cloned(),
    })
}

/// Walk the .jsonl and pull out user/assistant messages with their timestamps.
/// `filter` (role/grep) is applied first, then `before` (a message uuid) drops it
/// and everything after — a scroll-up cursor; `limit` keeps only the last N (the tail).
fn collect_messages(
    path: &str,
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<Vec<Message>> {
    let file = fs::File::open(path).with_context(|| format!("opening {path}"))?;
    let mut msgs = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(m) = line_to_message(&v) {
            msgs.push(m);
        }
    }
    if let Some(r) = filter.role {
        msgs.retain(|m| m.role == r);
    }
    if let Some(pat) = filter.grep {
        let pat = pat.to_lowercase();
        msgs.retain(|m| {
            flatten_content(&m.content).is_some_and(|t| t.to_lowercase().contains(&pat))
        });
    }
    if let Some(cur) = before {
        if let Some(i) = msgs.iter().position(|m| m.uuid.as_deref() == Some(cur)) {
            msgs.truncate(i);
        }
    }
    if let Some(n) = limit {
        let start = msgs.len().saturating_sub(n);
        msgs.drain(..start);
    }
    Ok(msgs)
}

/// Read whatever complete new lines have been appended to `path` since `*offset`,
/// parse each into a `Message` (via `line_to_message`), advance `*offset` past
/// exactly the complete lines consumed (a trailing partial line — the file mid-
/// write — is left for the next poll), and apply `filter`. Used by `--follow`.
pub fn poll_new_messages(path: &str, offset: &mut u64, filter: MsgFilter) -> Result<Vec<Message>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).with_context(|| format!("opening {path}"))?;
    let len = file.metadata()?.len();
    if len <= *offset {
        return Ok(Vec::new());
    }
    file.seek(SeekFrom::Start(*offset))?;
    let mut buf = String::new();
    file.read_to_string(&mut buf)
        .with_context(|| format!("reading {path}"))?;
    let mut lines: Vec<&str> = buf.split('\n').collect();
    lines.pop(); // trailing "" after the last '\n' (complete) or a partial line (incomplete) — either way, not yet consumed
    let consumed: u64 = lines.iter().map(|l| l.len() as u64 + 1).sum();
    *offset += consumed;
    let mut msgs: Vec<Message> = lines
        .into_iter()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let v: Value = serde_json::from_str(line).ok()?;
            line_to_message(&v)
        })
        .collect();
    if let Some(r) = filter.role {
        msgs.retain(|m| m.role == r);
    }
    if let Some(pat) = filter.grep {
        let pat = pat.to_lowercase();
        msgs.retain(|m| {
            flatten_content(&m.content).is_some_and(|t| t.to_lowercase().contains(&pat))
        });
    }
    Ok(msgs)
}

/// Format one message the same way `render_transcript` renders each turn, or
/// `None` if it flattens to empty text (e.g. an image-only turn with no
/// caption) — shared by the full replay and `--follow`'s incremental output.
pub fn render_message_block(m: &Message) -> Option<String> {
    let text = flatten_content(&m.content)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(match m.timestamp {
        Some(ts) => format!("\n## {} · {}\n{}\n", m.role, ts.to_rfc3339(), text),
        None => format!("\n## {}\n{}\n", m.role, text),
    })
}

/// Full conversation transcript for a single session, header followed by each message.
pub fn render_transcript(
    s: &Session,
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<String> {
    let mut out = format!("# {}\n", s.name.replace('\n', " "));
    out.push_str(&format!("id: {}\n", s.session_id));
    out.push_str(&format!("cwd: {}\n", s.cwd));
    if let Some(c) = s.created {
        out.push_str(&format!("created: {}\n", c.to_rfc3339()));
    }
    out.push_str(&format!("messages: {}\n", s.message_count));
    let activity = crate::session::tool_activity(std::path::Path::new(&s.file_path))?;
    if !activity.files_touched.is_empty() {
        out.push_str(&format!(
            "files touched: {}\n",
            activity.files_touched.join(", ")
        ));
    }
    if !activity.tool_use_counts.is_empty() {
        let mut counts: Vec<(&String, &usize)> = activity.tool_use_counts.iter().collect();
        counts.sort_by_key(|(name, _)| name.as_str());
        let summary = counts
            .iter()
            .map(|(name, n)| format!("{name}={n}"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("tools used: {summary}\n"));
    }

    for m in collect_messages(&s.file_path, limit, before, filter)? {
        if let Some(block) = render_message_block(&m) {
            out.push_str(&block);
        }
    }
    Ok(out)
}

/// Build one session's `Transcript` without serializing it — shared by the
/// single-session and batch `--show --json` paths.
fn build_transcript<'a>(
    s: &'a Session,
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<Transcript<'a>> {
    let activity = crate::session::tool_activity(std::path::Path::new(&s.file_path))?;
    Ok(Transcript {
        schema_version: SCHEMA_VERSION,
        session_id: &s.session_id,
        name: &s.name,
        cwd: &s.cwd,
        created: s.created,
        git_branch: &s.git_branch,
        version: &s.version,
        message_count: s.message_count,
        files_touched: activity.files_touched,
        tool_use_counts: activity.tool_use_counts,
        bash_commands: activity.bash_commands,
        messages: collect_messages(&s.file_path, limit, before, filter)?,
    })
}

/// Structured JSON for a single session's transcript (session metadata + messages).
pub fn render_transcript_json(
    s: &Session,
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<String> {
    Ok(serde_json::to_string_pretty(&build_transcript(
        s, limit, before, filter,
    )?)?)
}

/// `--show` with 2+ comma-separated ids: each session's transcript rendered in
/// turn, separated by a divider — no new per-message rendering, just repeats
/// `render_transcript` per session.
pub fn render_transcript_batch(
    sessions: &[&Session],
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<String> {
    let mut out = String::new();
    for (i, s) in sessions.iter().enumerate() {
        if i > 0 {
            out.push_str("\n---\n\n");
        }
        out.push_str(&render_transcript(s, limit, before, filter)?);
    }
    Ok(out)
}

/// Wrapper for batch `--show --json`: `{"schema_version":N,"transcripts":[...]}`.
#[derive(Serialize)]
struct TranscriptBatch<'a> {
    schema_version: u32,
    transcripts: Vec<Transcript<'a>>,
}

/// Structured JSON for a batch `--show`: one `Transcript` per requested session.
pub fn render_transcript_batch_json(
    sessions: &[&Session],
    limit: Option<usize>,
    before: Option<&str>,
    filter: MsgFilter,
) -> Result<String> {
    let transcripts = sessions
        .iter()
        .map(|s| build_transcript(s, limit, before, filter))
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_string_pretty(&TranscriptBatch {
        schema_version: SCHEMA_VERSION,
        transcripts,
    })?)
}

/// A session plus its matching messages, for cross-session `--grep`.
pub struct SessionHits<'a> {
    pub session: &'a Session,
    pub messages: Vec<Message>,
}

/// Cross-session grep, human view: one block per session, each match a one-line snippet.
pub fn render_grep(hits: &[SessionHits], now: DateTime<Utc>) -> String {
    let mut out = String::new();
    let total: usize = hits.iter().map(|h| h.messages.len()).sum();
    for h in hits {
        out.push_str(&format!(
            "{}  {}  ({}, {})\n",
            h.session.short,
            truncate(&h.session.name.replace('\n', " "), 50),
            relative_time(h.session.last_active, now),
            h.messages.len(),
        ));
        for m in &h.messages {
            let snippet = flatten_content(&m.content)
                .map(|t| truncate(&t.replace('\n', " "), 120))
                .unwrap_or_default();
            out.push_str(&format!("  [{}] {}\n", m.role, snippet));
        }
    }
    out.push_str(&format!("{total} matches in {} sessions", hits.len()));
    out
}

/// Cross-session grep, JSON view.
#[derive(Serialize)]
struct GrepSession<'a> {
    session_id: &'a str,
    short: &'a str,
    name: &'a str,
    cwd: &'a str,
    messages: &'a [Message],
}

#[derive(Serialize)]
struct GrepResult<'a> {
    schema_version: u32,
    matches: Vec<GrepSession<'a>>,
}

pub fn render_grep_json(hits: &[SessionHits]) -> Result<String> {
    let matches = hits
        .iter()
        .map(|h| GrepSession {
            session_id: &h.session.session_id,
            short: &h.session.short,
            name: &h.session.name,
            cwd: &h.session.cwd,
            messages: &h.messages,
        })
        .collect();
    Ok(serde_json::to_string_pretty(&GrepResult {
        schema_version: SCHEMA_VERSION,
        matches,
    })?)
}

/// One session's per-file usage (as returned by `session::token_usage`), paired
/// with the session it belongs to — the input to both `--stats` renderers.
pub struct SessionUsage<'a> {
    pub session: &'a Session,
    pub by_model: HashMap<String, TokenUsage>,
}

fn session_total(u: &SessionUsage) -> TokenUsage {
    let mut total = TokenUsage::default();
    for usage in u.by_model.values() {
        total.add(usage);
    }
    total
}

/// Token usage, human view: one row per session plus a totals footer.
pub fn render_stats_table(usages: &[SessionUsage]) -> String {
    let mut table = Table::new();
    table.load_preset(UTF8_BORDERS_ONLY);
    table.set_header(vec![
        "SHORT", "NAME", "INPUT", "OUTPUT", "CACHE W", "CACHE R",
    ]);
    let mut totals = TokenUsage::default();
    for u in usages {
        let s = session_total(u);
        totals.add(&s);
        table.add_row(vec![
            u.session.short.clone(),
            truncate(&u.session.name.replace('\n', " "), 50),
            s.input_tokens.to_string(),
            s.output_tokens.to_string(),
            s.cache_creation_tokens.to_string(),
            s.cache_read_tokens.to_string(),
        ]);
    }
    format!(
        "{table}\nTOTAL  input={} output={} cache_write={} cache_read={}  ({} sessions)",
        totals.input_tokens,
        totals.output_tokens,
        totals.cache_creation_tokens,
        totals.cache_read_tokens,
        usages.len()
    )
}

/// Token usage, JSON view.
#[derive(Serialize)]
struct SessionStats<'a> {
    session_id: &'a str,
    short: &'a str,
    name: &'a str,
    #[serde(flatten)]
    usage: TokenUsage,
}

#[derive(Serialize)]
struct StatsResult<'a> {
    schema_version: u32,
    totals: TokenUsage,
    by_model: HashMap<String, TokenUsage>,
    sessions: Vec<SessionStats<'a>>,
}

pub fn render_stats_json(usages: &[SessionUsage]) -> Result<String> {
    let mut totals = TokenUsage::default();
    let mut by_model: HashMap<String, TokenUsage> = HashMap::new();
    let mut sessions = Vec::with_capacity(usages.len());
    for u in usages {
        let s = session_total(u);
        totals.add(&s);
        for (model, usage) in &u.by_model {
            by_model.entry(model.clone()).or_default().add(usage);
        }
        sessions.push(SessionStats {
            session_id: &u.session.session_id,
            short: &u.session.short,
            name: &u.session.name,
            usage: s,
        });
    }
    Ok(serde_json::to_string_pretty(&StatsResult {
        schema_version: SCHEMA_VERSION,
        totals,
        by_model,
        sessions,
    })?)
}

/// Flatten content into readable text; tool calls/results/thinking become bracketed markers.
/// Used only for the human-readable text view — JSON keeps the raw content blocks.
fn flatten_content(content: &Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    let mut parts = Vec::new();
    for block in content.as_array()? {
        match block.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(|x| x.as_str()) {
                    parts.push(t.to_string());
                }
            }
            Some("thinking") => {
                let t = block.get("thinking").and_then(|x| x.as_str()).unwrap_or("");
                parts.push(format!("[thinking]\n{t}"));
            }
            Some("tool_use") => {
                let name = block.get("name").and_then(|x| x.as_str()).unwrap_or("tool");
                let input = block
                    .get("input")
                    .map(|i| serde_json::to_string(i).unwrap_or_default())
                    .unwrap_or_default();
                parts.push(format!("[tool_use: {name}] {input}"));
            }
            Some("tool_result") => {
                let body = tool_result_text(block.get("content"));
                parts.push(format!("[tool_result] {body}"));
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

/// Flatten a tool_result's `content` (string, or array of text blocks) into one string.
fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Bytes as a compact human-readable size (e.g. 12.3K, 4.5M).
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "K", "M", "G"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}{}", UNITS[0])
    } else {
        format!("{size:.1}{}", UNITS[unit])
    }
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let cut = max.saturating_sub(1);
    let head: String = chars[..cut].iter().collect();
    format!("{head}…")
}

fn relative_time(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let d = now.signed_duration_since(then);
    let secs = d.num_seconds();
    if secs < 0 {
        return "in future".to_string();
    }
    if secs < 60 {
        return "just now".to_string();
    }
    if d.num_minutes() < 60 {
        return format!("{}m ago", d.num_minutes());
    }
    if d.num_hours() < 24 {
        return format!("{}h ago", d.num_hours());
    }
    let days = d.num_days();
    if days < 30 {
        return format!("{days}d ago");
    }
    if days < 365 {
        return format!("{}mo ago", days / 30);
    }
    format!("{}y ago", days / 365)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn sample() -> Session {
        Session {
            session_id: "11111111-x".into(),
            short: "11111111".into(),
            name: "Build the thing".into(),
            cwd: "/home/sibin/demo".into(),
            last_active: Utc.with_ymd_and_hms(2026, 6, 16, 10, 0, 0).unwrap(),
            created: None,
            message_count: 4,
            git_branch: "main".into(),
            version: "1.0".into(),
            size_bytes: 10,
            file_path: "/x".into(),
        }
    }

    #[test]
    fn poll_new_messages_waits_for_a_complete_trailing_line() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"first\"}}\n",
        )
        .unwrap();
        let mut offset = fs::metadata(&p).unwrap().len();

        // nothing new yet
        let msgs =
            poll_new_messages(p.to_str().unwrap(), &mut offset, MsgFilter::default()).unwrap();
        assert!(msgs.is_empty());

        // append a partial line (no trailing newline yet — file mid-write)
        {
            let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
            write!(f, "{{\"type\":\"user\",\"message\":{{\"role\":\"user\"").unwrap();
        }
        let msgs =
            poll_new_messages(p.to_str().unwrap(), &mut offset, MsgFilter::default()).unwrap();
        assert!(msgs.is_empty(), "must not consume an incomplete line");

        // complete the line
        {
            let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
            writeln!(f, ",\"content\":\"second\"}}}}").unwrap();
        }
        let msgs =
            poll_new_messages(p.to_str().unwrap(), &mut offset, MsgFilter::default()).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, serde_json::json!("second"));

        // offset now sits exactly at EOF — nothing left to consume
        let msgs =
            poll_new_messages(p.to_str().unwrap(), &mut offset, MsgFilter::default()).unwrap();
        assert!(msgs.is_empty());
        assert_eq!(offset, fs::metadata(&p).unwrap().len());
    }

    #[test]
    fn collect_filtered_surfaces_queued_command_and_local_command() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"real prompt\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"working on it\"}]}}\n",
                "{\"type\":\"attachment\",\"attachment\":{\"type\":\"queued_command\",\"prompt\":\"also fix the typo\"}}\n",
                "{\"type\":\"system\",\"subtype\":\"local_command\",\"content\":\"<local-command-stdout>done</local-command-stdout>\"}\n",
            ),
        )
        .unwrap();
        let msgs = collect_filtered(p.to_str().unwrap(), MsgFilter::default()).unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[2].role, "user");
        assert_eq!(msgs[2].entry_type, "attachment");
        assert_eq!(msgs[2].content, serde_json::json!("also fix the typo"));
        assert_eq!(msgs[3].role, "user");
        assert_eq!(msgs[3].entry_type, "system");
        assert_eq!(
            msgs[3].content,
            serde_json::json!("<local-command-stdout>done</local-command-stdout>")
        );
    }

    #[test]
    fn collect_filtered_ignores_other_attachment_and_system_subtypes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"attachment\",\"attachment\":{\"type\":\"hook_success\",\"content\":\"OK\"}}\n",
                "{\"type\":\"system\",\"subtype\":\"stop_hook_summary\",\"content\":\"ran 4 hooks\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            ),
        )
        .unwrap();
        let msgs = collect_filtered(p.to_str().unwrap(), MsgFilter::default()).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, serde_json::json!("hi"));
    }

    #[test]
    fn json_contains_name() {
        let out = render_json(&[sample()]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["schema_version"], 4);
        assert_eq!(v["sessions"][0]["name"], "Build the thing");
    }

    #[test]
    fn table_has_short_and_footer() {
        let now = Utc.with_ymd_and_hms(2026, 6, 16, 12, 0, 0).unwrap();
        let out = render_table(&[sample()], now);
        assert!(out.contains("11111111"));
        assert!(out.contains("Build the thing"));
        assert!(out.contains("1 sessions"));
    }

    #[test]
    fn human_size_scales() {
        assert_eq!(human_size(512), "512B");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0M");
    }

    #[test]
    fn truncate_and_relative() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello", 3), "he…");
        let now = Utc.with_ymd_and_hms(2026, 6, 16, 12, 0, 0).unwrap();
        let then = Utc.with_ymd_and_hms(2026, 6, 16, 10, 0, 0).unwrap();
        assert_eq!(relative_time(then, now), "2h ago");
    }
}
