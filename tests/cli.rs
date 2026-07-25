use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;

fn seed(root: &std::path::Path, dir: &str, file: &str, cwd: &str, prompt: &str) {
    let proj = root.join(dir);
    fs::create_dir_all(&proj).unwrap();
    let line = format!(
        "{{\"type\":\"user\",\"cwd\":\"{cwd}\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"{prompt}\"}}}}\n"
    );
    fs::write(proj.join(file), line).unwrap();
}

fn setup() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    seed(
        root.path(),
        "-home-sibin-my-works-demo",
        "11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl",
        "/home/sibin/my-works/demo",
        "Build the thing",
    );
    // dashed sibling: loose pre-filter includes it, cwd verify must drop it
    seed(
        root.path(),
        "-home-sibin-my-works-demo-backup",
        "22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl",
        "/home/sibin/my-works/demo-backup",
        "Sibling session",
    );
    root
}

#[test]
fn lists_sessions_as_table() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Build the thing"))
        .stdout(predicate::str::contains("11111111"))
        .stdout(predicate::str::contains("Sibling session").not());
}

#[test]
fn json_output_is_valid() {
    let root = setup();
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["schema_version"], 4);
    assert_eq!(v["sessions"][0]["name"], "Build the thing");
    assert_eq!(v["sessions"].as_array().unwrap().len(), 1);
}

#[test]
fn show_prints_transcript() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("## user"))
        .stdout(predicate::str::contains("Build the thing"));
}

#[test]
fn show_json_has_messages_with_timestamps() {
    let root = setup();
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["schema_version"], 4);
    assert_eq!(v["session_id"], "11111111-aaaa-bbbb-cccc-dddddddddddd");
    assert_eq!(v["messages"][0]["role"], "user");
    assert_eq!(v["messages"][0]["entry_type"], "user");
    assert_eq!(v["messages"][0]["content"], "Build the thing");
    assert_eq!(v["messages"][0]["timestamp"], "2026-06-16T01:00:00Z");
}

#[test]
fn show_json_passes_through_tool_result_sidecar() {
    // A tool_result user line carries a top-level `toolUseResult` sidecar
    // (structuredPatch for Edit). csess must pass it through verbatim on the
    // message's `tool_use_result` field so a UI can render the diff.
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let line = r#"{"type":"user","cwd":"/home/sibin/my-works/demo","timestamp":"2026-06-16T01:00:00.000Z","toolUseResult":{"filePath":"/home/sibin/my-works/demo/a.txt","structuredPatch":[{"oldStart":1,"oldLines":1,"newStart":1,"newLines":2,"lines":["-old","+new1","+new2"]}]},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_x","content":"ok"}]}}
"#;
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        line,
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let patch = &v["messages"][0]["tool_use_result"]["structuredPatch"][0];
    assert_eq!(patch["newLines"], 2);
    assert_eq!(patch["lines"][1], "+new1");
}

#[test]
fn show_json_passes_through_meta_and_user_type() {
    // A genuine external turn + a skill-load isMeta echo + the resume pair. csess
    // drops only the `<synthetic>` reply; both isMeta turns (skill echo AND the
    // "Continue…" line) survive tagged is_meta:true, and userType passes through
    // verbatim so a consumer classifies/suppresses them itself.
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let lines = concat!(
        "{\"type\":\"user\",\"userType\":\"external\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"real prompt\"}}\n",
        "{\"type\":\"user\",\"isMeta\":true,\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:01:00.000Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Base directory for this skill: /x\"}]}}\n",
        "{\"type\":\"user\",\"isMeta\":true,\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:02:00.000Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Continue from where you left off.\"}]}}\n",
        "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:03:00.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"<synthetic>\",\"content\":[{\"type\":\"text\",\"text\":\"No response requested.\"}]}}\n",
    );
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        lines,
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let msgs = v["messages"].as_array().unwrap();
    // genuine turn + skill-load meta + "Continue…" meta survive; only the
    // `<synthetic>` reply is dropped.
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[0]["is_meta"], false);
    assert_eq!(msgs[0]["user_type"], "external");
    assert_eq!(msgs[1]["is_meta"], true); // skill-load echo
    assert_eq!(msgs[2]["is_meta"], true); // "Continue from where you left off."
}

#[test]
fn show_limit_returns_last_n_messages() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let mut lines = String::new();
    for i in 0..5 {
        lines.push_str(&format!(
            "{{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:0{i}:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"msg{i}\"}}}}\n"
        ));
    }
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        lines,
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "-n",
            "2",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["content"], "msg3");
    assert_eq!(msgs[1]["content"], "msg4");
}

#[test]
fn show_before_returns_messages_older_than_cursor() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let mut lines = String::new();
    for i in 0..5 {
        lines.push_str(&format!(
            "{{\"type\":\"user\",\"uuid\":\"u{i}\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:0{i}:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"msg{i}\"}}}}\n"
        ));
    }
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        lines,
    )
    .unwrap();

    // cursor at msg3 → only the strictly-older msg0..=msg2 remain; -n 2 keeps the last two of those
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--before",
            "u3",
            "--json",
            "-n",
            "2",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["content"], "msg1");
    assert_eq!(msgs[1]["content"], "msg2");
}

#[test]
fn role_and_grep_filter_messages() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let lines = concat!(
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"please fix the parser\"}}\n",
        "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:01:00.000Z\",\"message\":{\"role\":\"assistant\",\"content\":\"done with the parser\"}}\n",
    );
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        lines,
    )
    .unwrap();
    let pd = root.path().to_str().unwrap();

    // --role user: only the user message survives
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--role",
            "user",
            "--json",
            "--projects-dir",
            pd,
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["role"], "user");

    // cross-session --grep (no --show): session appears with only matching messages
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--grep",
            "fix",
            "--json",
            "--projects-dir",
            pd,
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let matches = v["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    let mm = matches[0]["messages"].as_array().unwrap();
    assert_eq!(mm.len(), 1);
    assert_eq!(mm[0]["content"], "please fix the parser");
}

#[test]
fn show_json_broken_pipe_exits_clean() {
    // A reader that hangs up mid-transcript (head, less quit, a lazy-load UI)
    // must not make csess panic on the broken pipe — it should exit cleanly.
    use std::io::Read;
    use std::process::{Command, Stdio};

    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    // >64KB of output so the child is still writing when we drop the read end
    // (a single small write could fit the pipe buffer and finish before we hang up).
    let mut lines = String::new();
    for i in 0..1500 {
        lines.push_str(&format!(
            "{{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"message number {i} padded out with text to make each line reasonably long\"}}}}\n"
        ));
    }
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        lines,
    )
    .unwrap();

    let mut child = Command::new(assert_cmd::cargo::cargo_bin("csess"))
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // read a tiny prefix, then hang up by dropping the read end
    {
        let mut out = child.stdout.take().unwrap();
        let mut buf = [0u8; 64];
        let _ = out.read(&mut buf);
    }

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("panicked"),
        "csess panicked on broken pipe: {stderr}"
    );
    assert!(
        output.status.success(),
        "expected clean exit on broken pipe, got {:?}",
        output.status
    );
}

#[test]
fn show_batch_json_returns_transcripts_array() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"first session\"}}\n",
    )
    .unwrap();
    fs::write(
        proj.join("22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T02:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"second session\"}}\n",
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,22222222",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["schema_version"], 4);
    let transcripts = v["transcripts"].as_array().unwrap();
    assert_eq!(transcripts.len(), 2);
    assert_eq!(transcripts[0]["messages"][0]["content"], "first session");
    assert_eq!(transcripts[1]["messages"][0]["content"], "second session");
}

#[test]
fn show_batch_human_separates_with_divider() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"first session\"}}\n",
    )
    .unwrap();
    fs::write(
        proj.join("22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T02:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"second session\"}}\n",
    )
    .unwrap();

    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,22222222",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("first session"))
        .stdout(predicate::str::contains("second session"))
        .stdout(predicate::str::contains("---"));
}

#[test]
fn show_batch_rejects_before_cursor() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,22222222",
            "--before",
            "some-uuid",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--before"));
}

#[test]
fn show_batch_unknown_id_exits_2() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,nosuchid",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2);
}

#[test]
fn show_single_id_still_supports_fuzzy_name_match() {
    // Regression guard: batch parsing must not disturb single-query name lookup.
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "Build the",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Build the thing"));
}

#[test]
fn stats_json_aggregates_tokens_by_model_and_session() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
        ),
    )
    .unwrap();
    fs::write(
        proj.join("22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T02:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"hi again\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":7,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
        ),
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--stats",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["totals"]["input_tokens"], 15);
    assert_eq!(v["totals"]["output_tokens"], 27);
    assert_eq!(v["by_model"]["claude-sonnet-5"]["input_tokens"], 15);
    assert_eq!(v["sessions"].as_array().unwrap().len(), 2);
}

#[test]
fn stats_since_filters_at_message_granularity() {
    // A single session with one message far in the past (2020) and one from
    // this file's actual write time (handled below) — the session-level
    // last_active (file mtime, "now") must pass the --since check regardless
    // (since is set comfortably in the past, well before "now"), but --stats
    // --since must still only count the *message* that falls in the window,
    // not the 2020 one.
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2020-01-01T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"old\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2020-01-01T00:00:00.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":1000,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"recent\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T00:00:00.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":7,\"output_tokens\":7,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
        ),
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--stats",
            "--since",
            "2024-01-01",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    // only the 2026 message's 7 tokens count, not the 2020 message's 1000
    assert_eq!(v["totals"]["input_tokens"], 7);
    assert_eq!(v["totals"]["output_tokens"], 7);
}

#[test]
fn stats_conflicts_with_show_and_grep() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--stats",
            "--show",
            "11111111",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2);
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--stats",
            "--grep",
            "x",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2);
}

#[test]
fn touched_filters_sessions_by_edited_file() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"edit main\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/home/sibin/my-works/demo/src/main.rs\"}}]}}\n",
        ),
    )
    .unwrap();
    fs::write(
        proj.join("22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T02:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"edit readme\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/home/sibin/my-works/demo/README.md\"}}]}}\n",
        ),
    )
    .unwrap();

    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--touched",
            "src/main.rs",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("edit main"))
        .stdout(predicate::str::contains("edit readme").not());
}

#[test]
fn show_json_includes_files_touched() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"edit main\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/home/sibin/my-works/demo/src/main.rs\"}}]}}\n",
        ),
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let files = v["files_touched"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0], "/home/sibin/my-works/demo/src/main.rs");
}

#[test]
fn follow_streams_new_messages_after_append() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command as StdCommand, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    let session_path = proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl");
    fs::write(
        &session_path,
        "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"first\"}}\n",
    )
    .unwrap();

    let mut child = StdCommand::new(assert_cmd::cargo::cargo_bin("csess"))
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--follow",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    // give the initial --show --json replay time to print before appending
    std::thread::sleep(Duration::from_millis(200));

    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(&session_path)
        .unwrap();
    writeln!(
        f,
        "{{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:01:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"second\"}}}}"
    )
    .unwrap();
    drop(f);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut found = false;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) if line.contains("\"content\":\"second\"") => {
                found = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(found, "expected --follow to stream the appended message");
}

#[test]
fn follow_rejects_batch_show() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,22222222",
            "--follow",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--follow"));
}

#[test]
fn show_json_includes_tool_use_counts_and_bash_commands() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl"),
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/home/sibin/my-works/demo\",\"timestamp\":\"2026-06-16T01:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"run tests\"}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo test\"}}]}}\n",
            "{\"type\":\"assistant\",\"cwd\":\"/home/sibin/my-works/demo\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\",\"input\":{\"file_path\":\"/home/sibin/my-works/demo/src/main.rs\"}}]}}\n",
        ),
    )
    .unwrap();

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["tool_use_counts"]["Bash"], 1);
    assert_eq!(v["tool_use_counts"]["Edit"], 1);
    let bash_commands = v["bash_commands"].as_array().unwrap();
    assert_eq!(bash_commands.len(), 1);
    assert_eq!(bash_commands[0], "cargo test");
}

#[test]
fn show_no_match_exits_2() {
    let root = setup();
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "nope-no-such",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2);
}

#[test]
fn show_no_match_json_returns_structured_error() {
    let root = setup();
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "nope-no-such",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["schema_version"], 4);
    assert_eq!(v["error"]["code"], "not_found");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("nope-no-such"));
}

#[test]
fn show_ambiguous_json_lists_candidates() {
    let root = tempfile::tempdir().unwrap();
    let proj = root.path().join("-home-sibin-my-works-demo");
    fs::create_dir_all(&proj).unwrap();
    seed(
        root.path(),
        "-home-sibin-my-works-demo",
        "11111111-aaaa-bbbb-cccc-dddddddddddd.jsonl",
        "/home/sibin/my-works/demo",
        "Fix the login bug",
    );
    seed(
        root.path(),
        "-home-sibin-my-works-demo",
        "22222222-aaaa-bbbb-cccc-dddddddddddd.jsonl",
        "/home/sibin/my-works/demo",
        "Fix the logout bug",
    );

    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "fix the",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], "ambiguous");
    let candidates = v["error"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
}

#[test]
fn show_batch_before_conflict_json_returns_invalid_args() {
    let root = setup();
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/home/sibin/my-works/demo",
            "--show",
            "11111111,22222222",
            "--before",
            "some-uuid",
            "--json",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], "invalid_args");
}

#[test]
fn missing_projects_dir_exits_2() {
    Command::cargo_bin("csess")
        .unwrap()
        .args(["/tmp/whatever", "--projects-dir", "/nonexistent/path/xyz"])
        .assert()
        .code(2);
}

#[test]
fn missing_projects_dir_json_returns_structured_error() {
    let out = Command::cargo_bin("csess")
        .unwrap()
        .args([
            "/tmp/whatever",
            "--json",
            "--projects-dir",
            "/nonexistent/path/xyz",
        ])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], "no_session_dir");
}

#[test]
fn after_cursor_pages_the_session_list() {
    let root = tempfile::tempdir().unwrap();
    let dir = "-home-sibin-my-works-page";
    let cwd = "/home/sibin/my-works/page";
    // names "aaa"/"bbb"/"ccc" so `--sort name` gives a deterministic order
    seed(
        root.path(),
        dir,
        "aaaaaaaa-0000-0000-0000-000000000001.jsonl",
        cwd,
        "aaa",
    );
    seed(
        root.path(),
        dir,
        "bbbbbbbb-0000-0000-0000-000000000002.jsonl",
        cwd,
        "bbb",
    );
    seed(
        root.path(),
        dir,
        "cccccccc-0000-0000-0000-000000000003.jsonl",
        cwd,
        "ccc",
    );

    // page 1: first 2 by name
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            cwd,
            "--sort",
            "name",
            "-n",
            "2",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("aaa"))
        .stdout(predicate::str::contains("bbb"))
        .stdout(predicate::str::contains("ccc").not());

    // page 2: everything after the cursor (bbb's id) — just ccc
    Command::cargo_bin("csess")
        .unwrap()
        .args([
            cwd,
            "--sort",
            "name",
            "-n",
            "2",
            "--after",
            "bbbbbbbb-0000-0000-0000-000000000002",
            "--projects-dir",
            root.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("ccc"))
        .stdout(predicate::str::contains("aaa").not())
        .stdout(predicate::str::contains("bbb").not());
}
