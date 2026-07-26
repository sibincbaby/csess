---
title: csess — Architecture & Project Reference
description: How csess discovers, parses, filters, and renders Claude Code session logs — the full pipeline, module map, and non-obvious design decisions.
tags:
  - architecture
  - rust
  - cli
  - reference
source_commit: 1ac7695
profile: internal/standard
---
# csess — Architecture & Project Reference

`csess` is a Rust CLI that lists [Claude Code](https://claude.com/claude-code) sessions for a folder and its subprojects, and prints one session's full transcript, by reading the per-session `*.jsonl` logs Claude stores under `~/.claude/projects/`. It is built for speed and for being called by an agent with `--json` — see [README](../README.md) for install/usage and [SKILL](../SKILL.md) for the agent-facing contract.

This page documents the code: the pipeline, each module, and the decisions that aren't obvious from a first read. Every claim links to the source it came from.

## What it does, in one breath

Claude stores each project's sessions in a directory named by encoding the real cwd with `/` → `-` (so `/home/sibin/my-works` → `-home-sibin-my-works`). `csess` finds the directories that belong to the target folder, parses every `.jsonl` inside them in parallel, filters/sorts/pages the result, and renders it as a table (human) or `schema_version`-tagged JSON (machine). A second mode, `--show`, renders one session's conversation instead of the list.

## Architecture at a glance

```mermaid
flowchart TD
  Args["CLI args via clap"] --> Root["projects_root: ~/.claude/projects"]
  Root --> Pre["Phase 1 dir_matches: loose encoded pre-filter"]
  Pre --> Files["gather *.jsonl files"]
  Files --> Parse["parse_session per file, parallel via rayon"]
  Parse --> Strict["Phase 2 path_under: strict real-cwd check"]
  Strict --> Mode{which mode}
  Mode -->|--show| Show["render one transcript / batch / follow"]
  Mode -->|list| Filt["time, touched, search, sort, cursor, limit"]
  Filt --> Out{output kind}
  Out -->|--grep| Grep["cross-session message search"]
  Out -->|--stats| Stats["token usage by model + session"]
  Out -->|default| List["table or JSON list"]
```

The whole flow is the numbered steps of `run()` in [src/main.rs](../src/main.rs); each module owns one stage.

## The pipeline (`run()` in `main.rs`)

1. **Resolve root + target.** `projects_root` finds `~/.claude/projects` (or a test override); `resolve_target` + `encode_path` turn the target folder into its dashed encoding. (`discovery` module.)
2. **Phase 1 — candidate dirs.** Scan the root, keep dirs whose encoded name passes the loose `dir_matches` pre-filter (or all dirs under `--global`).
3. **Gather files.** Collect every `*.jsonl` under the candidate dirs.
4. **Parse in parallel.** `files.par_iter()` runs `parse_session` per file via `rayon`; malformed files warn to stderr and are skipped, never fatal.
5. **Phase 2 — strict filter.** Drop sessions whose real `cwd` (read from inside the file) isn't actually under the target — this corrects Phase 1's deliberate over-inclusion (`path_under`).
6. **Branch: `--show`.** If set, hand off to `show_session` and return — the list steps below don't run.
7. **Time filter.** Resolve `--period` first, then let explicit `--since`/`--until` override, then retain sessions in `[since, until)` (`filter::time_filter`).
8. **`--touched` filter.** Re-scan each surviving candidate's file for `Edit`/`Write` targets containing the needle. Run *after* the cheap metadata filters to minimize file re-scans.
9. **`--search`.** Fuzzy-rank by score over `name + cwd` (skim matcher); score order is preserved unless an explicit `--sort` is given.
10. **Sort.** Explicit `--sort`, else default `active` (most-recent first) unless a search set score order.
11. **`--after` cursor + `--limit`.** Drop everything up to and including the `--after` id in the current order, then truncate to N.
12. **Output branch.** `--grep` (cross-session search), `--stats` (token usage), or the default table/JSON list.

## Module map

| Module | Owns | Key symbols |
|---|---|---|
| [cli.rs](../src/cli.rs) | Flag definitions (clap derive) | `Cli`, `Role` |
| [discovery.rs](../src/discovery.rs) | Locating the right project dirs | `encode_path`, `dir_matches`, `path_under`, `resolve_target` |
| [session.rs](../src/session.rs) | Parsing one `.jsonl` into a `Session` | `parse_session`, `token_usage`, `tool_activity`, `is_synthetic_entry` |
| [filter.rs](../src/filter.rs) | Time bounds, fuzzy search, sort | `parse_when`, `period_bounds`, `time_filter`, `search`, `sort_sessions` |
| [output.rs](../src/output.rs) | Rendering (table / JSON / transcript / grep / stats) | `render_table`, `render_json`, `render_transcript`, `collect_messages`, `poll_new_messages` |
| [main.rs](../src/main.rs) | Wiring the pipeline + error/exit handling | `run`, `show_session`, `follow_session`, `print_out`, `fail` |

## The core trick — two-phase discovery

The encoded-name scheme is **lossy**: a real dir `my-works-backup` and a subdir `my-works/backup` can both encode to a name that looks like it belongs to `my-works`. The encoded name genuinely can't distinguish them; only the real `cwd` stored inside the `.jsonl` can. So discovery is deliberately split in two, in [discovery.rs](../src/discovery.rs):

1. `dir_matches` — a loose, fast pre-filter on the encoded dir name. It *over-includes* dashed siblings on purpose.
2. `path_under` — a strict, component-wise check against each session's real `cwd`, dropping the false positives.

> [!WARNING]
> Never collapse these into one step or "fix" the over-inclusion in Phase 1 — the information to distinguish the cases only exists in the real `cwd`. The `path_under_excludes_dashed_sibling` test in [discovery.rs](../src/discovery.rs) guards this exact case (`my-works` must not match `my-works-backup`).

## Parsing a session (`session.rs`)

`parse_session` in [session.rs](../src/session.rs) scans a `.jsonl` line by line and tolerates malformed lines (skips them rather than failing). Notable behavior:

- **Metadata is first-wins.** `cwd` / `gitBranch` / `version` / first `timestamp` (as `created`) come from whichever line carries them first. `last_active` is the **file mtime**, not parsed from content.
- **Name derivation, in priority order:** `ai-title` → `summary` → first *real* user prompt → `(no name)`. `is_meta_text` skips `<command-*>` / `<bash-*>` / `Caveat:` / skill-load lines so a name comes from a genuine prompt, never plumbing.
- **Message counting** tallies `user` + `assistant` turns, plus two non-standard genuine turns that `extra_user_content` recognizes: a `queued_command` attachment (a follow-up typed mid-turn) and a `local_command` system echo. Other attachment/system subtypes (hook echoes, token reminders) contribute nothing.
- **Empty files** (no cwd, no name material, no messages) return `Ok(None)` and drop out.

### Synthetic / meta entries

On non-interactive resume Claude Code writes two placeholder turns: an `isMeta:true` "Continue from where you left off." user line and a `model:"<synthetic>"` "No response requested." assistant reply. `is_synthetic_entry` drops **only the `<synthetic>` reply** — matched on that model sentinel, which is reliable and language-independent (unlike matching the reply text). Everything else with `isMeta:true` is **surfaced**, tagged `is_meta:true`, so consumers classify/suppress it themselves. The same predicate is used in both `parse_session` (for `message_count`) and `collect_messages` in [output.rs](../src/output.rs) (for the transcript) — keep both call sites on that one function.

### Token usage & tool activity

Two extra single-pass readers over a file, used by `--stats` and `--touched`:

- `token_usage` sums the four counters Anthropic bills on (`input` / `output` / `cache_creation` / `cache_read`) from each assistant turn's `message.usage`, grouped by model. With a `--since`/`--until` window it filters by *each message's own* timestamp, so `--stats --period today` counts only today's tokens even in a session that started earlier. **Known limitation** (documented on the function): a session whose *last* activity falls outside an `until` bound is dropped by the session-level pre-filter before `token_usage` runs, so an explicit `--until` can still under-count a session that spans the window edge.
- `tool_activity` walks assistant `tool_use` blocks once and returns `files_touched` (distinct `Edit`/`Write` paths, first-seen order — `Read` deliberately excluded), `tool_use_counts`, and `bash_commands` (not deduped — a repeated command is itself signal).

## Filtering, searching, sorting (`filter.rs`)

In [filter.rs](../src/filter.rs): `parse_when` accepts relative (`30m` / `24h` / `7d`) or absolute (`YYYY-MM-DD`) bounds; `period_bounds` maps `today` / `yesterday` / `week` / `month` to a `(since, until)` pair. Precedence is **period preset first, then explicit `--since`/`--until` override**. `search` is fuzzy (skim matcher) over `name + cwd`, returning score-ranked results; when `--search` is active and no explicit `--sort` was given, score order is preserved instead of re-sorting.

## Output & paging (`output.rs`)

[output.rs](../src/output.rs) holds every renderer. The list is a `comfy-table` view with relative times and a trailing count, or `--json` emits the full `Session` structs.

**Transcripts.** `--show` renders one session via `collect_messages`, which supports two drift-free cursors:

- `-n` / `--limit` tails to the last N messages.
- `--before <uuid>` pages *backwards*: drop that message and everything after it, then apply `-n`. A stable scroll-up cursor for a lazy-loading chat UI.

The session **list** has the same idea via `--after <id>` (step 11 of the pipeline): drop everything up to and including that session in the current sort order, then limit. Both cursors are **keyed by id/uuid, not offset**, so a row bumping position between page fetches never dups or skips. Unknown id is a no-op.

**`--follow`.** After replaying, `follow_session` polls the file every ~500ms; `poll_new_messages` advances a byte offset past only *complete* lines (a trailing partial line — the file mid-write — is left for the next poll) and streams new turns. `line_to_message` is shared by the whole-file reader and the incremental reader so both recognize the exact same shapes.

**Broken pipe.** Rust ignores `SIGPIPE`, so a naive `println!` panics when `head`/`less`/a UI hangs up mid-transcript. `print_out` in [main.rs](../src/main.rs) writes through `writeln!` and exits cleanly on `BrokenPipe` instead.

## The JSON contract

Every machine-readable payload is wrapped with `schema_version` (currently **4**, `SCHEMA_VERSION` in [output.rs](../src/output.rs)). Even errors are structured: with `--json`, an application failure prints a `{ schema_version, error: { code, message, candidates? } }` object to **stdout** (not stderr), so a script parsing csess's stdout gets valid JSON on success *or* failure. An ambiguous `--show` match carries the candidate list under `error.candidates`.

> [!NOTE]
> Bump `SCHEMA_VERSION` on any breaking change to JSON shape (field rename/removal/retype) **or** to which entries surface at all — a consumer that exhaustively matches on `entry_type`, or diffs `message_count`, breaks the same way a rename would. Purely additive fields don't require a bump.

### Per-message passthrough fields

The `Message` struct passes several raw JSONL keys through verbatim — csess does **no** classification, leaving it to the consumer: `is_meta`, `is_sidechain` (subagent/Task turns), `user_type`, `entry_type` (raw entry `type`), and `tool_use_result` (the `structuredPatch`/`stdout`/`stderr` sidecar Claude logs beside a tool result, so a UI can render diffs/output).

## Concurrency note

Parsing runs in parallel across files via `rayon` (`par_iter` in [main.rs](../src/main.rs)). Keep `parse_session`, `token_usage`, and `tool_activity` free of shared mutable state so this stays safe.

## Build, test, release

Canonical commands and the release process live in [CLAUDE.md](../CLAUDE.md); the short version:

```bash
cargo build --release      # strip + lto (see Cargo.toml)
cargo test                 # in-module unit tests + tests/cli.rs integration
cargo fmt --check && cargo clippy -- -D warnings && cargo test   # definition of done
cargo install --path . --force   # update the user's ~/.cargo/bin/csess
```

- **Errors** use `anyhow::Result`; `main` prints `error: {e:#}` and exits non-zero. No `unwrap`/`expect` outside tests.
- **Releases** are cut by pushing a `v*` tag (musl + gnu binaries + crates.io publish via GitHub Actions). Bump `Cargo.toml` version, update [CHANGELOG.md](../CHANGELOG.md), and the "verified with Claude Code X.Y.Z" literal in [cli.rs](../src/cli.rs).
- **`--projects-dir`** is a hidden flag that overrides the projects root; the integration tests in `tests/cli.rs` depend on it to seed a temp root.

## Related docs

- [README](../README.md) — install, usage, flags, JSON fields.
- [SKILL](../SKILL.md) — when and how an agent should call `csess`.
- [CHANGELOG](../CHANGELOG.md) — version history (schema_version bumps noted).
- [Comparison: cc-sessions-viewer](./comparison-cc-sessions-viewer.md) — how csess relates to the alternative.
