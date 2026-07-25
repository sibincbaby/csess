use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub session_id: String,
    pub short: String,
    pub name: String,
    pub cwd: String,
    pub last_active: DateTime<Utc>,
    pub created: Option<DateTime<Utc>>,
    pub message_count: usize,
    pub git_branch: String,
    pub version: String,
    pub size_bytes: u64,
    pub file_path: String,
}

/// Parse a single session file. Returns Ok(None) when the file holds no session data.
pub fn parse_session(path: &Path) -> Result<Option<Session>> {
    let meta = fs::metadata(path)?;
    let size_bytes = meta.len();
    let last_active: DateTime<Utc> = meta.modified()?.into();

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);

    let mut cwd = String::new();
    let mut git_branch = String::new();
    let mut version = String::new();
    let mut ai_title: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut first_prompt: Option<String> = None;
    let mut created: Option<DateTime<Utc>> = None;
    let mut message_count = 0usize;

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let typ = v.get("type").and_then(|t| t.as_str()).unwrap_or("");

        if is_synthetic_entry(&v) {
            continue;
        }

        if cwd.is_empty() {
            if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
                cwd = c.to_string();
            }
        }
        if git_branch.is_empty() {
            if let Some(b) = v.get("gitBranch").and_then(|b| b.as_str()) {
                git_branch = b.to_string();
            }
        }
        if version.is_empty() {
            if let Some(ver) = v.get("version").and_then(|x| x.as_str()) {
                version = ver.to_string();
            }
        }
        if created.is_none() {
            if let Some(ts) = v.get("timestamp").and_then(|t| t.as_str()) {
                if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                    created = Some(dt.with_timezone(&Utc));
                }
            }
        }

        match typ {
            "ai-title" => {
                if let Some(s) = v.get("aiTitle").and_then(|s| s.as_str()) {
                    if !s.trim().is_empty() {
                        ai_title = Some(s.trim().to_string());
                    }
                }
            }
            "summary" => {
                if let Some(s) = v.get("summary").and_then(|s| s.as_str()) {
                    if !s.trim().is_empty() {
                        summary = Some(s.trim().to_string());
                    }
                }
            }
            "user" => {
                message_count += 1;
                let is_sidechain = v
                    .get("isSidechain")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let is_meta = v.get("isMeta").and_then(|b| b.as_bool()).unwrap_or(false);
                if first_prompt.is_none() && !is_sidechain && !is_meta {
                    if let Some(text) = extract_user_text(&v) {
                        let t = text.trim();
                        if !t.is_empty() && !is_meta_text(t) {
                            first_prompt = Some(t.to_string());
                        }
                    }
                }
            }
            "assistant" => {
                message_count += 1;
            }
            "attachment" | "system" => {
                if let Some(content) = extra_user_content(&v) {
                    message_count += 1;
                    if first_prompt.is_none() {
                        if let Some(text) = value_as_text(content) {
                            let t = text.trim();
                            if !t.is_empty() && !is_meta_text(t) {
                                first_prompt = Some(t.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if cwd.is_empty()
        && ai_title.is_none()
        && summary.is_none()
        && first_prompt.is_none()
        && message_count == 0
    {
        return Ok(None);
    }

    let name = ai_title
        .or(summary)
        .or(first_prompt)
        .unwrap_or_else(|| "(no name)".to_string());
    let short = session_id.chars().take(8).collect();

    Ok(Some(Session {
        session_id,
        short,
        name,
        cwd,
        last_active,
        created,
        message_count,
        git_branch,
        version,
        size_bytes,
        file_path: path.to_string_lossy().to_string(),
    }))
}

/// The four token counters Anthropic bills on, summed from one or more
/// assistant turns' `message.usage`.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
}

impl TokenUsage {
    pub fn add(&mut self, other: &TokenUsage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_creation_tokens += other.cache_creation_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
    }
}

/// Sum each assistant entry's token usage, grouped by model. Reads `message.usage`'s
/// four flat counters directly — the same fields Anthropic bills on — ignoring the
/// nested per-iteration/service-tier detail. The `model:"<synthetic>"` resume reply
/// carries no real usage, but is skipped explicitly for the same reason `parse_session`
/// drops it from `message_count`.
///
/// `since`/`until` filter by each *message's own* timestamp (same bounds
/// semantics as `filter::time_filter`: `ts >= since`, `ts < until`), not just
/// the session-level `last_active` used to pick which sessions to even open —
/// so `--stats --period today` counts only today's tokens even for a session
/// that started earlier and is still active now. A message missing a
/// timestamp is excluded if a window was requested (can't verify it's in
/// range), included when no window was requested at all.
///
/// Known limitation: a session whose *last* activity falls outside an
/// `until` bound is dropped entirely by the session-level pre-filter before
/// this function ever sees it — so an explicit `--until` (or `--period
/// yesterday`) can still under-count a session that starts inside the window
/// and continues past it. Fixing that fully needs decoupling candidate
/// selection from the window, which is more than this warrants today.
pub fn token_usage(
    path: &Path,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Result<HashMap<String, TokenUsage>> {
    let file = fs::File::open(path)?;
    let mut by_model: HashMap<String, TokenUsage> = HashMap::new();
    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("assistant") || is_synthetic_entry(&v) {
            continue;
        }
        if since.is_some() || until.is_some() {
            let ts = v
                .get("timestamp")
                .and_then(|x| x.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc));
            match ts {
                Some(ts) => {
                    if since.is_some_and(|s| ts < s) || until.is_some_and(|u| ts >= u) {
                        continue;
                    }
                }
                None => continue,
            }
        }
        let msg = match v.get("message") {
            Some(m) => m,
            None => continue,
        };
        let usage = match msg.get("usage") {
            Some(u) => u,
            None => continue,
        };
        let model = msg
            .get("model")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown")
            .to_string();
        let entry = by_model.entry(model).or_default();
        entry.input_tokens += usage
            .get("input_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        entry.output_tokens += usage
            .get("output_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        entry.cache_creation_tokens += usage
            .get("cache_creation_input_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        entry.cache_read_tokens += usage
            .get("cache_read_input_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
    }
    Ok(by_model)
}

/// Tool-call facts derived from one session's assistant `tool_use` blocks —
/// everything `tool_activity` extracts in a single file pass.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ToolActivity {
    /// Distinct file paths `Edit`/`Write` calls touched, in first-seen order.
    /// `Read` doesn't count: it doesn't mean this session is responsible for
    /// the file's current state.
    pub files_touched: Vec<String>,
    /// Tool name -> number of calls, e.g. `{"Bash": 30, "Edit": 13}`.
    pub tool_use_counts: HashMap<String, usize>,
    /// Every `Bash` call's `input.command`, in call order (not deduped — a
    /// repeated command is itself a meaningful signal, unlike a repeated edit).
    pub bash_commands: Vec<String>,
}

/// Walk a session's assistant `tool_use` blocks once and pull out
/// `files_touched`/`tool_use_counts`/`bash_commands` together — one pass over
/// the file instead of three, since all three read the same blocks.
pub fn tool_activity(path: &Path) -> Result<ToolActivity> {
    let file = fs::File::open(path)?;
    let mut activity = ToolActivity::default();
    let mut seen_files = std::collections::HashSet::new();
    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
            continue;
        }
        let blocks = match v
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_array())
        {
            Some(c) => c,
            None => continue,
        };
        for block in blocks {
            if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                continue;
            }
            let name = match block.get("name").and_then(|n| n.as_str()) {
                Some(n) => n,
                None => continue,
            };
            *activity
                .tool_use_counts
                .entry(name.to_string())
                .or_insert(0) += 1;
            let input = block.get("input");
            match name {
                "Edit" | "Write" => {
                    if let Some(fp) = input
                        .and_then(|i| i.get("file_path"))
                        .and_then(|f| f.as_str())
                    {
                        if seen_files.insert(fp.to_string()) {
                            activity.files_touched.push(fp.to_string());
                        }
                    }
                }
                "Bash" => {
                    if let Some(cmd) = input
                        .and_then(|i| i.get("command"))
                        .and_then(|c| c.as_str())
                    {
                        activity.bash_commands.push(cmd.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(activity)
}

/// Pull text out of a user message whose content may be a string or text blocks.
fn extract_user_text(v: &serde_json::Value) -> Option<String> {
    value_as_text(v.get("message")?.get("content")?)
}

/// Flatten a content value (string, or array of text/image/etc. blocks) into its
/// text, joining multiple text blocks with a space. Shared by real user messages
/// and the two non-standard shapes `extra_user_content` recognizes.
fn value_as_text(content: &serde_json::Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = content.as_array() {
        let mut out = String::new();
        for block in arr {
            if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(t);
                }
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

/// Claude Code logs two kinds of genuine conversation turns outside the normal
/// `user`/`assistant` shape: a follow-up typed while a turn is still running
/// (`{"type":"attachment","attachment":{"type":"queued_command","prompt":...}}`)
/// and a local slash command's invocation echo/output
/// (`{"type":"system","subtype":"local_command","content":...}`). Returns the
/// raw content — same shape a `message.content` would have — so callers can
/// count and render it like any other user turn. `None` for every other
/// attachment/system subtype (hook echoes, token reminders, stop-hook summaries).
pub(crate) fn extra_user_content(v: &serde_json::Value) -> Option<&serde_json::Value> {
    match v.get("type").and_then(|t| t.as_str())? {
        "attachment" => {
            let att = v.get("attachment")?;
            if att.get("type").and_then(|t| t.as_str()) == Some("queued_command") {
                att.get("prompt")
            } else {
                None
            }
        }
        "system" => {
            if v.get("subtype").and_then(|s| s.as_str()) == Some("local_command") {
                v.get("content")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The `model:"<synthetic>"` "No response requested." reply Claude Code writes to
/// the `.jsonl` on non-interactive resume. It's a fake assistant turn (no real
/// inference ran), identified by the `<synthetic>` model sentinel — reliable and
/// language-independent, unlike matching the reply text.
///
/// Only this reply is dropped. Its paired "Continue from where you left off."
/// user line carries `isMeta:true`, so it flows through like any other meta turn
/// (skill-load / image-read / attachment echoes, `/loop` heartbeats) tagged
/// `is_meta` for the consumer to suppress — csess no longer special-cases it.
pub(crate) fn is_synthetic_entry(v: &serde_json::Value) -> bool {
    v.get("message")
        .and_then(|m| m.get("model"))
        .and_then(|m| m.as_str())
        == Some("<synthetic>")
}

/// Heuristic: skip command/attachment/system meta messages when naming a session.
fn is_meta_text(t: &str) -> bool {
    t.starts_with("<command-")
        || t.starts_with("<local-command")
        || t.starts_with("<bash-")
        || t.starts_with("<ide_")
        || t.starts_with("Caveat:")
        || t.starts_with("Base directory for this skill:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_usage_sums_by_model_and_skips_synthetic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"cache_creation_input_tokens\":5,\"cache_read_input_tokens\":0}}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":2,\"output_tokens\":3,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":5}}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-opus-4-8\",\"usage\":{\"input_tokens\":100,\"output_tokens\":50,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"<synthetic>\",\"content\":[{\"type\":\"text\",\"text\":\"No response requested.\"}]}}\n",
            ),
        )
        .unwrap();
        let by_model = token_usage(&p, None, None).unwrap();
        assert_eq!(by_model.len(), 2);
        let sonnet = by_model.get("claude-sonnet-5").unwrap();
        assert_eq!(sonnet.input_tokens, 12);
        assert_eq!(sonnet.output_tokens, 23);
        assert_eq!(sonnet.cache_creation_tokens, 5);
        assert_eq!(sonnet.cache_read_tokens, 5);
        let opus = by_model.get("claude-opus-4-8").unwrap();
        assert_eq!(opus.input_tokens, 100);
        assert_eq!(opus.output_tokens, 50);
    }

    #[test]
    fn token_usage_ignores_assistant_lines_without_usage() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
        )
        .unwrap();
        assert!(token_usage(&p, None, None).unwrap().is_empty());
    }

    #[test]
    fn token_usage_respects_since_and_until() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"assistant\",\"timestamp\":\"2026-07-01T00:00:00.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":10,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
                "{\"type\":\"assistant\",\"timestamp\":\"2026-07-02T00:00:00.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":100,\"output_tokens\":100,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
            ),
        )
        .unwrap();

        // no window: both messages count
        let all = token_usage(&p, None, None).unwrap();
        assert_eq!(all.get("claude-sonnet-5").unwrap().input_tokens, 110);

        // since 2026-07-02: only the second message counts
        let since = chrono::DateTime::parse_from_rfc3339("2026-07-02T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let windowed = token_usage(&p, Some(since), None).unwrap();
        assert_eq!(windowed.get("claude-sonnet-5").unwrap().input_tokens, 100);

        // until 2026-07-02 (exclusive): only the first message counts
        let until = since;
        let windowed = token_usage(&p, None, Some(until)).unwrap();
        assert_eq!(windowed.get("claude-sonnet-5").unwrap().input_tokens, 10);
    }

    #[test]
    fn tool_activity_collects_files_counts_and_bash_commands() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("session.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"/a/read.rs\"}}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/a/main.rs\"}}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Write\",\"input\":{\"file_path\":\"/a/new.rs\"}}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/a/main.rs\"}}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo test\"}}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo test\"}}]}}\n",
            ),
        )
        .unwrap();
        let activity = tool_activity(&p).unwrap();
        // Read is excluded from files_touched; main.rs deduped despite two Edit
        // calls; first-seen order kept.
        assert_eq!(
            activity.files_touched,
            vec!["/a/main.rs".to_string(), "/a/new.rs".to_string()]
        );
        assert_eq!(activity.tool_use_counts.get("Read"), Some(&1));
        assert_eq!(activity.tool_use_counts.get("Edit"), Some(&2));
        assert_eq!(activity.tool_use_counts.get("Write"), Some(&1));
        assert_eq!(activity.tool_use_counts.get("Bash"), Some(&2));
        // bash_commands is NOT deduped — the repeat is itself a signal.
        assert_eq!(
            activity.bash_commands,
            vec!["cargo test".to_string(), "cargo test".to_string()]
        );
    }

    #[test]
    fn parse_session_extracts_name_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("11111111-2222-3333-4444-555555555555.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/home/sibin/proj\",\"gitBranch\":\"main\",\"version\":\"1.0\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"Hello world\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Hi\"}]}}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        assert_eq!(s.name, "Hello world");
        assert_eq!(s.cwd, "/home/sibin/proj");
        assert_eq!(s.git_branch, "main");
        assert_eq!(s.message_count, 2);
        assert_eq!(s.short, "11111111");
    }

    #[test]
    fn parse_session_skips_synthetic_resume_entries() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("dddddddd-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"real prompt\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"reply\"}]}}\n",
                "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Continue from where you left off.\"}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"<synthetic>\",\"content\":[{\"type\":\"text\",\"text\":\"No response requested.\"}]}}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        assert_eq!(s.name, "real prompt");
        // real user + real assistant + the isMeta "Continue…" turn are counted;
        // only the `<synthetic>` reply is dropped. The meta "Continue…" line is
        // surfaced (tagged is_meta), so it counts but never wins the name.
        assert_eq!(s.message_count, 3);
    }

    #[test]
    fn parse_session_counts_non_resume_meta_turns() {
        // A generic isMeta turn (e.g. a skill-load echo) is NOT the resume pair,
        // so it's counted and surfaced — only "Continue..."/`<synthetic>` are dropped.
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("eeeeeeee-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"real prompt\"}}\n",
                "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Base directory for this skill: /home/x\"}]}}\n",
                "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Continue from where you left off.\"}]}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"model\":\"<synthetic>\",\"content\":[{\"type\":\"text\",\"text\":\"No response requested.\"}]}}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        // real prompt + skill-load meta + "Continue…" meta all counted; only the
        // `<synthetic>` reply is dropped.
        assert_eq!(s.message_count, 3);
        // no meta turn wins the name over a genuine prompt.
        assert_eq!(s.name, "real prompt");
    }

    #[test]
    fn parse_session_prefers_summary() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("aaaaaaaa-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"summary\",\"summary\":\"Refactor auth\"}\n",
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        assert_eq!(s.name, "Refactor auth");
    }

    #[test]
    fn parse_session_prefers_ai_title_over_summary_and_skips_skill_meta() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("cccccccc-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"Base directory for this skill: /home/x\"}}\n",
                "{\"type\":\"summary\",\"summary\":\"some summary\"}\n",
                "{\"type\":\"ai-title\",\"aiTitle\":\"Review LWR 127047\"}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        assert_eq!(s.name, "Review LWR 127047");
    }

    #[test]
    fn parse_session_counts_queued_command_and_local_command() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("ffffffff-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"real prompt\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"working on it\"}]}}\n",
                "{\"type\":\"attachment\",\"attachment\":{\"type\":\"queued_command\",\"prompt\":\"actually also fix the typo\"}}\n",
                "{\"type\":\"system\",\"subtype\":\"local_command\",\"content\":\"<local-command-stdout>done</local-command-stdout>\"}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        // real prompt + assistant reply + queued follow-up + local-command output, all counted.
        assert_eq!(s.message_count, 4);
        // neither non-standard shape ever wins the session name over a real prompt.
        assert_eq!(s.name, "real prompt");
    }

    #[test]
    fn parse_session_ignores_other_attachment_and_system_subtypes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("aabbccdd-0000-0000-0000-000000000000.jsonl");
        fs::write(
            &p,
            concat!(
                "{\"type\":\"attachment\",\"attachment\":{\"type\":\"hook_success\",\"content\":\"OK\"}}\n",
                "{\"type\":\"system\",\"subtype\":\"stop_hook_summary\",\"content\":\"ran 4 hooks\"}\n",
                "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            ),
        )
        .unwrap();
        let s = parse_session(&p).unwrap().unwrap();
        // only the real user message counts; hook noise contributes nothing.
        assert_eq!(s.message_count, 1);
        assert_eq!(s.name, "hi");
    }

    #[test]
    fn parse_session_skips_garbage_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("bbbbbbbb-0000-0000-0000-000000000000.jsonl");
        fs::write(&p, "not json\n\n{ broken\n").unwrap();
        assert!(parse_session(&p).unwrap().is_none());
    }
}
