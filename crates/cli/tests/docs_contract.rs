//! Contract between the documentation and the binaries: every tool `muxdesk mcp`
//! serves is documented, every documented tool exists, every subcommand answers
//! `--help`, and the files the docs point at are in place.

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// Every subcommand the docs show.
const SUBCOMMANDS: [&str; 12] = [
    "tools", "profiles", "scan", "check", "apply", "undo", "backups", "sync", "clip", "jellyfin",
    "bench", "mcp",
];

/// Workspace root, two levels above this crate's manifest.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_doc(relative: &str) -> String {
    fs::read_to_string(root().join(relative)).unwrap_or_else(|e| panic!("missing {relative}: {e}"))
}

/// The backticked `muxdesk_*` tool names in a text, in order, duplicates kept.
fn tool_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("`muxdesk_") {
        let after = &rest[start + 1..];
        let end = after
            .find('`')
            .expect("a tool name is never left without its closing backtick");
        names.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    names
}

fn sorted_unique(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// Ask the real `muxdesk mcp` for its tool list over stdio.
fn mcp_tools() -> (Vec<String>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_muxdesk"))
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("muxdesk mcp starts");
    let mut stdin = child.stdin.take().expect("muxdesk mcp has a stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("muxdesk mcp has a stdout"));

    let request =
        |id: i64, method: &str| json!({"jsonrpc": "2.0", "id": id, "method": method}).to_string();
    writeln!(stdin, "{}", request(1, "initialize")).expect("write initialize");
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":null}}"#
    )
    .expect("write tools/list");
    stdin.flush().expect("flush the requests");

    let mut server_name = String::new();
    for _ in 0..10 {
        let mut line = String::new();
        let read = stdout.read_line(&mut line).expect("read an answer");
        assert!(read > 0, "muxdesk mcp closed stdout before answering");
        let answer: Value = serde_json::from_str(&line).expect("a JSON-RPC line");
        if answer["id"] == 1 {
            server_name = answer["result"]["serverInfo"]["name"]
                .as_str()
                .expect("initialize carries serverInfo.name")
                .to_string();
        }
        if answer["id"] == 2 {
            let tools = answer["result"]["tools"]
                .as_array()
                .expect("tools/list carries a tools array");
            let names = tools
                .iter()
                .map(|tool| tool["name"].as_str().expect("a tool name").to_string())
                .collect();
            drop(stdin);
            stop(child);
            return (names, server_name);
        }
    }
    drop(stdin);
    stop(child);
    panic!("muxdesk mcp never answered tools/list");
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn mcp_tools_and_the_docs_agree_exactly() {
    let (served, server_name) = mcp_tools();
    assert_eq!(server_name, "muxdesk");

    let agents = read_doc("docs/agents.md");
    let table = agents
        .find("## MCP tools")
        .expect("docs/agents.md has an MCP tools section");
    let section = &agents[table..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let documented = sorted_unique(tool_names(section));
    assert_eq!(
        sorted_unique(served.clone()),
        documented,
        "the MCP tools table of docs/agents.md and the tools/list of muxdesk mcp disagree"
    );

    // Every served tool is named somewhere in the whole document too.
    let anywhere = tool_names(&agents);
    for name in &served {
        assert!(
            anywhere.contains(name),
            "{name} is served by muxdesk mcp but missing from docs/agents.md"
        );
    }

    // Names used by the agent skill must be real tools.
    let skill = read_doc("skills/muxdesk/SKILL.md");
    for name in tool_names(&skill) {
        assert!(
            served.contains(&name),
            "{name} is documented in skills/muxdesk/SKILL.md but muxdesk mcp does not serve it"
        );
    }
}

#[test]
fn every_documented_subcommand_answers_help() {
    for sub in SUBCOMMANDS {
        let output = Command::new(env!("CARGO_BIN_EXE_muxdesk"))
            .args([sub, "--help"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("muxdesk runs");
        assert!(
            output.status.success(),
            "muxdesk {sub} --help failed: {}",
            output.status
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.trim().is_empty(),
            "muxdesk {sub} --help printed nothing on stdout"
        );
    }
}

#[test]
fn packaging_and_guides_are_in_place() {
    let service = read_doc("packaging/systemd/muxdesk-nightly.service");
    for directive in [
        "ExecStart=",
        "--yes --jobs 1 --jellyfin",
        "docs/server.md",
        "muxdesk-nightly.timer",
    ] {
        assert!(
            service.contains(directive),
            "muxdesk-nightly.service lost {directive}"
        );
    }

    let timer = read_doc("packaging/systemd/muxdesk-nightly.timer");
    for directive in [
        "OnCalendar=",
        "04:30",
        "RandomizedDelaySec=15m",
        "Persistent=true",
    ] {
        assert!(
            timer.contains(directive),
            "muxdesk-nightly.timer lost {directive}"
        );
    }

    let skill = read_doc("skills/muxdesk/SKILL.md");
    for directive in [
        "muxdesk mcp",
        "confirm: true",
        "--dry-run",
        "muxdesk_plan",
        "muxdesk_apply",
    ] {
        assert!(
            skill.contains(directive),
            "skills/muxdesk/SKILL.md lost {directive}"
        );
    }

    let agents = read_doc("docs/agents.md");
    for directive in [
        "muxdesk mcp",
        "confirm: true",
        "server.md",
        "skills/muxdesk/SKILL.md",
    ] {
        assert!(
            agents.contains(directive),
            "docs/agents.md lost {directive}"
        );
    }

    let server = read_doc("docs/server.md");
    for directive in ["agents.md", "packaging/systemd/", "muxdesk mcp"] {
        assert!(
            server.contains(directive),
            "docs/server.md lost {directive}"
        );
    }
}
