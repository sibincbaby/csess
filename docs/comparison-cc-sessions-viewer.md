# csess vs cc-sessions-viewer

Comparison snapshot, based on a source-level look at [jerrywu001/cc-sessions-viewer](https://github.com/jerrywu001/cc-sessions-viewer) (local clone at `~/my-works/cc-sessions-viewer`, v0.3.5) vs csess as of 2026-07-25.

| | **csess** (yours) | **cc-sessions-viewer** |
|---|---|---|
| **Form** | Terminal CLI, single binary | Tauri 2 + Vue 3 desktop GUI app |
| **Tech stack** | Rust only (clap, serde, chrono, rayon, comfy-table, fuzzy-matcher, dirs, anyhow) | Rust backend (Tauri, rusqlite, notify, portable-pty, ureq, chrono, uuid, objc2) + Vue3/TS frontend (110 files) |
| **Backend size** | ~1,447 lines | ~45,000 lines (`src-tauri/src/`) |
| **Agents supported** | Claude Code only | Claude Code, Codex, Antigravity CLI, opencode |
| **Core job** | List/filter/search sessions for a cwd + subprojects | Full session browser: replay, search, resume, chat, stats, export |
| **Discovery** | Two-phase: loose dir-name match → strict real-`cwd` check (`discovery.rs`) | Same trick independently — `best_project_root()` reverses the `/`→`-` encoding and verifies against real cwd |
| **Filtering** | `--period` presets, `--since`/`--until` (relative or date) | Per-project/date filters in UI (exact controls not inspected) |
| **Search** | Fuzzy (skim) over name+cwd, score-ranked | Global cross-project search (⌘⇧F), SQLite-indexed, jump-to-message |
| **Sort/pagination** | `--sort`, `-n`, `--after <id>` cursor | List UI paging (virtualized via `@tanstack/vue-virtual`) |
| **Transcript view** | `--show`, human or `--json`, `-n` tail, `--before <uuid>` cursor | Faithful replay: thinking chains, tool-call pairing, structured diffs, inline screenshots |
| **Live/real-time** | None — snapshot at read | `notify`-based fs watch, live-tails an open session |
| **Resume** | None | One-click, embedded terminal (`portable-pty`) or external (iTerm2/Warp/cmux/Ghostty/Terminal.app) |
| **In-app chat** | None | Yes — model/reasoning-effort/permission-mode pickers, no terminal needed |
| **Workspace UX** | N/A (stateless CLI invocation) | Shell tabs, split panes, drag-reorder, per-project persisted layout |
| **Git awareness** | None beyond reading `gitBranch` field | `worktrees.rs` — dedicated git worktree integration |
| **Stats/analytics** | None | Token/cost aggregation (SQLite), sliced by project/model/tool |
| **Model pricing** | None | Live pull from LiteLLM (`ureq`), browsable pricing table, auto-updates |
| **Local storage/index** | None (parses `.jsonl` fresh each run) | Bundled SQLite (`rusqlite`) for fast search/stats |
| **Bookmarks** | None | Pin folders to sidebar, per agent |
| **Mutation** | None — strictly read-only | Rename/delete synced back to the CLI's own files |
| **Trash/restore** | N/A | Soft-delete to shared trash, one-click restore |
| **Export** | `--json` only | Markdown, HTML, JSON (offline-readable) |
| **Menu bar/tray** | None | macOS tray: Today/7d/30d cost & token summary |
| **Extras** | — | Hook status tracking, desktop pet (cosmetic) |
| **Read-only guarantee** | Yes, by construction (no write paths exist) | Explicitly documented, but rename/delete do write (routed through soft-delete/trash) |
| **Distribution** | `cargo install csess`, crates.io | Native installers: `.dmg`, `.exe`/`.msi`, `.deb`/`.AppImage` |
| **License** | MIT (see `LICENSE`) | MIT |
| **Maturity** | New, personal tool | 245 GitHub stars, active, versioned releases (`v0.3.5`+) |

## Adoption candidates for csess, ranked

**csess's identity, restated (2026-07-25):** csess is a backend data provider — a programmatic
`--json` surface for AI agents and other consuming apps, plus a basic human-readable CLI view.
It is explicitly **not** a UI/rendering/export layer. That reframing rules out an entire class of
cc-sessions-viewer features regardless of merit: anything about *presenting* data (HTML/Markdown
export, human navigation conveniences like bookmarks) is out of scope by definition, because
rendering/formatting is the consuming app's job, not csess's. What's in scope is anything that
makes the JSON surface more complete, more queryable, or cheaper for another program to consume.

| Status | Feature | Why it fits a backend/agent-consumable CLI | Cost |
|---|---|---|---|
| **shipped** | Batch `--show <id1,id2,...>` | Cuts subprocess-spawn overhead when an agent wants several transcripts in one turn — a real cost in an agentic tool-call loop, unlike a human typing one command at a time. Exact/short-id only in batch mode; single-id path untouched (still fuzzy name matching); `--before` conflicts with a batch | Low-Medium |
| **shipped** | Token/cost stats (`--stats [--json]`) | Pure derived data over the same `.jsonl` already parsed — agents/apps want spend/usage without re-deriving pricing math themselves. Ships raw token counts only (input/output/cache read/cache write), grouped by model and by session — no `$` estimate, since that needs a pricing table that goes stale and a consumer already knows its own rates | Medium |
| **shipped** | `files_touched` session metadata / `--touched <path>` filter | **New idea**, not a cc-sessions-viewer feature — `Edit`/`Write` tool_use blocks already carry `input.file_path` in data csess already walks. `--touched` filters the session list (substring match, mutating calls only — `Read` excluded); `files_touched` added to `--show`'s output (both human and `--json`) | Low-Medium |
| **shipped** | `--follow` — stream new messages | Reframed from cc-sessions-viewer's live-tail: not "watch in a UI," but a subscribe primitive so a consuming app gets new turns without re-parsing/polling the whole file itself. Implemented via a ~500ms poll loop (no new dependency — deliberately skipped `notify`/inotify, unnecessary for a CLI). Human mode repeats the same `## role` blocks; `--json` switches to NDJSON (one compact message per line, since a stream has no closing bracket). Single-session only, not batch | Medium |
| considered, not prioritized | Multi-agent support (Codex/opencode/Antigravity) | **Roadmap** — fits "backend for agents/apps" only if a real consumer needs non-Claude-Code sources; build once the above is stable and only if actual demand shows up, not speculatively | High — new discovery+parser per agent format |
| skipped | `--schema` — machine-readable JSON Schema of the `--json` output | Weakest case of the five originally proposed — `schema_version` (now at 4) already gives a coarse compatibility signal, and nothing has asked for finer-grained introspection yet. Would want `schemars` (compiler-enforced, not hand-maintained) if built, which is a new dependency to justify. Wait for a real consumer (e.g. tiocodr) to ask before building | — |
| dropped | Export `--show --export md\|html` | Out of scope by definition — csess's "export" already is `--json`; formatting is the consumer's job | — |
| dropped | Bookmarks (pin folder to sidebar) | A human-navigation/UI preference, not a programmatic-consumer need — an app/agent just passes explicit paths | — |
| skip | Rename/delete/trash | Conflicts with csess's read-only guarantee — mutating real Claude session data is a philosophy change | — |
| skip | Git worktree awareness | Only matters if `.claude/projects` dirs actually diverge across worktrees in a way `discovery.rs` mishandles — verify with a real repro first | — |

All four shipped features bumped `SCHEMA_VERSION` 3→4 (new `entry_type` values, `message_count`
growing for sessions with queued/local-command turns, and the new `files_touched` field) — see
the consumer handover note given to the tiocodr integration for the exact behavioral deltas.

## Second round: reliability + more derived data (2026-07-25)

A follow-up pass, still under the same backend-for-agents framing, not from cc-sessions-viewer's
feature set — these came from asking "what would make csess more robust/complete to script
against," not from further comparison.

| Status | Feature | What it does |
|---|---|---|
| **shipped** | Structured JSON errors | Every application-level failure (`no_session_dir`, `not_found`, `ambiguous`, `invalid_args`) now prints `{"schema_version":4,"error":{"code":"...","message":"..."}}` to **stdout** when `--json` is set, instead of stderr prose — so a script parsing csess's stdout gets valid JSON on success *or* failure. `ambiguous` carries the candidate list structurally (`error.candidates`). A generic `internal_error` code covers the rare bubbled-up `anyhow` error too. Scope boundary: clap's own arg-validation errors (mutually exclusive flags) are left as clap's standard text — not worth the complexity of intercepting `Cli::parse()`. |
| **shipped** | `tool_use_counts` + `bash_commands` on `--show` | Consolidated `files_touched` into one `session::tool_activity()` walk that also tallies tool-call counts (`{"Bash":30,"Edit":13,...}`) and collects every `Bash` call's command (ordered, not deduped — repetition is itself a signal). One file pass instead of three. Human view gets a compact `tools used: Bash=30, Edit=13, ...` header line. |
| **shipped** | Time-windowed `--stats` | `token_usage` now filters by each **message's own** timestamp, not just the session-level `last_active` used to pick candidate sessions — fixes `--stats --period today` counting a whole session's history when it merely happened to still be active today. Documented, accepted limitation: an `until`-bounded window (`--period yesterday`, or an explicit `--until`) can still drop a session entirely if its last activity falls outside the window, even if some of its messages don't — fully fixing that needs decoupling candidate selection from the window, which was judged not worth the added complexity. |

Skipped this round (not pursued, not because of merit): none — all three candidates considered
were implemented.
