//! What scripts and AI agents rely on: `--json`, single files and the MCP server.

use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary library with its own settings and cache, away from the user's.
struct Library {
    root: PathBuf,
    home: PathBuf,
}

impl Library {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "muxdesk_agents_{label}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let (root, home) = (base.join("media"), base.join("home"));
        fs::create_dir_all(&root).expect("create library");
        fs::create_dir_all(&home).expect("create home");
        Self { root, home }
    }

    fn video(&self, name: &str) -> PathBuf {
        self.encode(name, "libx264")
    }

    fn encode(&self, name: &str, codec: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).expect("create folder");
        let status = Command::new("ffmpeg")
            .args(
                "-y -loglevel error -f lavfi -i testsrc=duration=2:size=160x120:rate=24".split(' '),
            )
            .args("-f lavfi -i sine=frequency=440:duration=2".split(' '))
            .args([
                "-c:v",
                codec,
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&path)
            .status()
            .expect("spawn ffmpeg");
        assert!(status.success());
        path
    }

    /// Set through `MUXDESK_CONFIG_DIR`, the only way that works on every system.
    fn config_dir(&self) -> PathBuf {
        self.home.join("cfg")
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_muxdesk"));
        cmd.env("MUXDESK_LANG", "en")
            .env("HOME", &self.home)
            .env("MUXDESK_CONFIG_DIR", self.config_dir())
            .env("XDG_CACHE_HOME", self.home.join("cache"));
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("spawn muxdesk")
    }

    /// Run with `--json` and parse stdout, which must hold nothing else.
    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(&[args, &["--json"]].concat());
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}\n{}", text(&out.stdout)))
    }

    /// Send every message at once to `muxdesk mcp` and return its answers.
    fn mcp_raw(&self, input: &[u8]) -> Vec<Value> {
        self.mcp_with(self.command(), input)
    }

    fn mcp_with(&self, mut server: Command, input: &[u8]) -> Vec<Value> {
        let mut child = server
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mcp");
        // Feed stdin from a thread while `wait_with_output` drains stdout and stderr,
        // so a full pipe cannot block both sides.
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        let writer = std::thread::spawn(move || stdin.write_all(&input).expect("send"));
        let out = child.wait_with_output().expect("mcp output");
        writer.join().expect("stdin writer");
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stdout)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
            .collect()
    }

    fn mcp(&self, messages: &[Value]) -> Vec<Value> {
        self.mcp_raw(&lines(messages))
    }

    fn try_tool(&self, name: &str, arguments: Value) -> Value {
        let answers = self.mcp(&[call(1, name, arguments)]);
        assert_eq!(answers.len(), 1);
        let result = answers[0]["result"].clone();
        let content = result["content"][0]["text"].as_str().expect("text content");
        assert_eq!(
            serde_json::from_str::<Value>(content).expect("JSON text"),
            result["structuredContent"]
        );
        result
    }

    fn tool(&self, name: &str, arguments: Value) -> Value {
        let result = self.try_tool(name, arguments);
        assert_eq!(result["isError"], false, "{name}: {result}");
        result["structuredContent"].clone()
    }

    fn tool_error(&self, name: &str, arguments: Value) -> String {
        let result = self.try_tool(name, arguments);
        assert_eq!(result["isError"], true, "{name}: {result}");
        result["structuredContent"]["error"]
            .as_str()
            .expect("error text")
            .to_string()
    }

    fn save_jellyfin(&self, url: &str) {
        let dir = self.config_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("jellyfin.toml"),
            format!("enabled = true\nbase_url = \"{url}\"\napi_key = \"{SECRET}\"\n"),
        )
        .unwrap();
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.root.parent().unwrap());
    }
}

const SECRET: &str = "s3cret-key";
const SRT: &str = "1\n00:00:00,200 --> 00:00:01,000\nHello\n";

/// A server that answers one request, and what it received.
fn serve_one() -> (String, std::thread::JoinHandle<String>) {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let request = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        text(&buf[..n])
    });
    (url, request)
}

fn lines(messages: &[Value]) -> Vec<u8> {
    let lines: String = messages.iter().map(|m| format!("{m}\n")).collect();
    lines.into_bytes()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn call(id: u32, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": name, "arguments": arguments}})
}

fn json_error(out: &Output) -> String {
    assert!(!out.status.success());
    let last = text(&out.stderr).lines().last().unwrap_or("").to_string();
    let value: Value = serde_json::from_str(&last).unwrap_or_else(|e| panic!("{e}: {last}"));
    assert_eq!(value["ok"], false);
    value["error"].as_str().unwrap().to_string()
}

#[test]
fn json_flag_works_before_and_after_the_command() {
    let lib = Library::new("flag");
    lib.video("a.mp4");
    lib.video("b.mp4");
    let root = s(&lib.root);
    let after = lib.json(&["scan", root]);
    let before = lib.run(&["--json", "scan", root]);
    let before: Value = serde_json::from_slice(&before.stdout).expect("json");
    assert_eq!(after.as_array().unwrap().len(), 2);
    assert_eq!(before[0]["path"], after[0]["path"]);
    assert_eq!(
        lib.json(&["scan", root, "--limit", "1"])
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let shown = text(&lib.run(&["scan", root, "--limit", "1"]).stdout);
    assert!(
        shown.contains("Scanned 2 files") && shown.contains("1 more file"),
        "{shown}"
    );

    let failed = lib.run(&["--json", "scan", "/does/not/exist"]);
    assert!(json_error(&failed).contains("/does/not/exist"));
    assert!(failed.stdout.is_empty());
}

#[test]
fn informative_commands_print_json() {
    let lib = Library::new("info");
    lib.video("a.mp4");
    assert_eq!(lib.json(&["tools"])["ffmpeg"]["available"], true);
    let profiles = lib.json(&["profiles"]);
    assert!(
        profiles
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "vaapi_modest")
    );
    let bench = lib.json(&["bench", s(&lib.root)]);
    assert_eq!(bench["cold"]["files"], 1);
    assert_eq!(bench["warm"]["cache_hits"], 1);
}

#[test]
fn check_filters_summarizes_and_fails_on_transcode() {
    let lib = Library::new("check");
    let good = lib.video("good.mp4");
    let bad = lib.encode("bad.mkv", "ffv1");
    let root = s(&lib.root);

    let all = lib.json(&["check", root]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(all[0]["report"]["status"], "transcode");

    let only = lib.json(&["check", root, "--only", "remux,TRANSCODE"]);
    assert_eq!(only.as_array().unwrap().len(), 1);
    assert_eq!(only[0]["file_name"], "bad.mkv");
    assert_eq!(
        lib.json(&["check", root, "--limit", "1"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        !lib.run(&["check", root, "--only", "nonsense"])
            .status
            .success()
    );

    let summary = lib.json(&["check", root, "--summary"]);
    assert_eq!(summary["profile"]["id"], "vaapi_modest");
    assert_eq!(summary["total"], 2);
    assert_eq!(summary["counts"]["direct_play"], 1);
    assert_eq!(summary["counts"]["transcode"], 1);
    assert_eq!(summary["errors"], json!([]));

    // Fails after printing, whatever the filter shows.
    let args = [
        "check",
        root,
        "--fail-on-transcode",
        "--only",
        "direct_play",
        "--json",
    ];
    let failed = lib.run(&args);
    assert!(json_error(&failed).contains("1 file(s)"));
    let printed: Value = serde_json::from_slice(&failed.stdout).expect("json");
    assert_eq!(printed.as_array().unwrap().len(), 1);

    // Single files.
    let one = lib.run(&["check", s(&good), "--fail-on-transcode"]);
    assert!(one.status.success(), "{}", text(&one.stderr));
    let human = lib.run(&["check", s(&bad), "--fail-on-transcode", "--summary"]);
    assert!(!human.status.success());
    let shown = text(&human.stdout);
    assert!(
        shown.contains("Transcode=1") && !shown.contains("bad.mkv"),
        "{shown}"
    );
}

#[test]
fn a_single_file_goes_through_apply_backups_and_undo() {
    let lib = Library::new("single");
    let video = lib.video("a.mp4");
    let other = lib.video("b.mp4");
    let (original, untouched) = (fs::read(&video).unwrap(), fs::read(&other).unwrap());
    let path = s(&video);

    let plan = lib.json(&["apply", path, "--relabel", "und=en", "--dry-run"]);
    assert_eq!(plan["dry_run"], true);
    assert_eq!(
        (&plan["total_files"], &plan["changed_files"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(plan["plans"][0]["has_changes"], true);
    assert_eq!(fs::read(&video).unwrap(), original);

    let refused = lib.run(&["apply", path, "--relabel", "und=en", "--json"]);
    assert!(json_error(&refused).contains("--yes"));
    assert!(refused.stdout.is_empty());
    assert_eq!(fs::read(&video).unwrap(), original);

    let applied = lib.json(&["apply", path, "--relabel", "und=en", "--yes"]);
    assert_eq!(
        (&applied["succeeded"], &applied["failed"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(applied["outcomes"][0]["succeeded"], true);
    assert_eq!(applied["jellyfin"], Value::Null);
    assert_eq!(fs::read(&other).unwrap(), untouched);

    let again = lib.json(&["apply", path, "--relabel", "und=en", "--yes"]);
    assert_eq!(
        (&again["changed_files"], &again["outcomes"]),
        (&json!(0), &json!([]))
    );

    // A second change leaves an older backup behind.
    lib.json(&["apply", path, "--relabel", "en=es", "--yes"]);
    let listed = lib.json(&["backups", path]);
    assert_eq!(listed["total_backups"], 2);
    let first = s(&video).to_string() + ".bak";
    assert_eq!(listed["items"][0]["backup"], first);
    assert_eq!(lib.json(&["backups", &first])["total_backups"], 1);

    let preview = lib.json(&["undo", path, "--dry-run"]);
    assert_eq!(
        (&preview["dry_run"], &preview["total_backups"]),
        (&json!(true), &json!(1))
    );
    assert!(json_error(&lib.run(&["undo", path, "--json"])).contains("--yes"));
    for _ in 0..2 {
        let undone = lib.json(&["undo", path, "--yes"]);
        assert_eq!(
            (&undone["restored"], &undone["failed"]),
            (&json!(1), &json!(0))
        );
    }
    assert_eq!(fs::read(&video).unwrap(), original);
    assert_eq!(lib.json(&["undo", path, "--yes"])["total_backups"], 0);

    let text_file = lib.root.join("notes.txt");
    fs::write(&text_file, "x").unwrap();
    assert!(json_error(&lib.run(&["apply", s(&text_file), "--json"])).contains("notes.txt"));
}

#[test]
fn prune_needs_permission_and_only_deletes_our_backups() {
    let lib = Library::new("prune");
    let video = lib.video("Season 1/a.mp4");
    let foreign = lib.root.join("mine.mkv.bak");
    fs::write(&foreign, "x").unwrap();
    let root = s(&lib.root);
    lib.json(&["apply", root, "--relabel", "und=en", "--yes"]);
    let cleaned = fs::read(&video).unwrap();
    let backup = PathBuf::from(format!("{}.bak", s(&video)));

    assert_eq!(
        lib.json(&["backups", root, "--no-recursive"])["total_backups"],
        0
    );
    let preview = lib.json(&["backups", root, "--prune", "--dry-run"]);
    assert_eq!(
        (&preview["total_backups"], &preview["pruned"]),
        (&json!(1), &json!(0))
    );
    let refused = lib.run(&["backups", root, "--prune", "--json"]);
    assert!(json_error(&refused).contains("--yes"));
    // Without --prune, --yes alone deletes nothing.
    lib.json(&["backups", root, "--yes"]);
    assert!(backup.is_file());

    let size = fs::metadata(&backup).unwrap().len();
    let pruned = lib.json(&["backups", root, "--prune", "--yes"]);
    assert_eq!(
        (&pruned["pruned"], &pruned["freed_bytes"]),
        (&json!(1), &json!(size))
    );
    assert!(!backup.exists() && foreign.exists());
    assert_eq!(fs::read_dir(video.parent().unwrap()).unwrap().count(), 1);
    assert_eq!(fs::read(&video).unwrap(), cleaned);
    let none = lib.run(&["backups", root]);
    assert!(text(&none.stdout).contains("No muxdesk backups"));
}

#[test]
fn new_track_options_reach_the_rule() {
    let lib = Library::new("edits");
    lib.video("a.mp4");
    let plan = lib.json(&[
        "apply",
        s(&lib.root),
        "--dry-run",
        "--audio-order",
        "ja,es",
        "--sub-order",
        "es,en",
        "--forced-subs",
        "es",
        "--ext-sub-lang",
        "gl",
    ]);
    let rule = &plan["rule"];
    assert_eq!(rule["preferred_audio_order"], json!(["jpn", "spa"]));
    assert_eq!(rule["preferred_subtitle_order"], json!(["spa", "eng"]));
    assert_eq!(rule["forced_subtitle_language"], "spa");
    assert_eq!(rule["external_subtitle_default_language"], "glg");
}

#[test]
fn sync_and_clip_print_only_json() {
    let lib = Library::new("sync");
    let video = lib.video("a.mp4");
    let srt = lib.root.join("a.srt");
    fs::write(&srt, SRT).unwrap();

    let auto = lib.json(&["sync", s(&video), s(&srt), "--auto", "--dry-run"]);
    assert_eq!(auto["dry_run"], true);
    assert!(auto["confidence"].is_number());
    assert_eq!(fs::read_to_string(&srt).unwrap(), SRT);

    let moved = lib.json(&["sync", s(&video), s(&srt), "--offset-ms", "+500"]);
    assert_eq!(
        (&moved["offset_ms"], &moved["shifted_cues"]),
        (&json!(500), &json!(1))
    );
    assert!(fs::read_to_string(&srt).unwrap().contains("00:00:00,700"));

    // A mixed-up output must not replace the movie with text.
    let original = fs::read(&video).unwrap();
    let args = [
        "sync",
        s(&video),
        s(&srt),
        "--offset-ms",
        "1",
        "--out",
        s(&video),
        "--json",
    ];
    assert!(json_error(&lib.run(&args)).contains("a.mp4"));
    assert_eq!(fs::read(&video).unwrap(), original);

    let out = lib.root.join("clip.mp4");
    let args = [
        "clip",
        s(&video),
        "--start",
        "0",
        "--end",
        "1",
        "--preset",
        "lossless",
        "--out",
        s(&out),
        "--json",
    ];
    let clip = lib.run(&args);
    assert!(
        clip.status.success() && clip.stderr.is_empty(),
        "{}",
        text(&clip.stderr)
    );
    let value: Value = serde_json::from_slice(&clip.stdout).expect("json");
    assert_eq!(value["size_bytes"], fs::metadata(&out).unwrap().len());
}

#[test]
fn jellyfin_status_never_shows_the_key() {
    let lib = Library::new("jellyfin");
    assert_eq!(lib.json(&["jellyfin", "status"])["configured"], false);
    lib.save_jellyfin("http://nas:8096/");
    let status = lib.json(&["jellyfin", "status"]);
    assert_eq!(status["base_url"], "http://nas:8096");
    assert_eq!(
        (&status["configured"], &status["has_api_key"]),
        (&json!(true), &json!(true))
    );
    let human = text(&lib.run(&["jellyfin", "status"]).stdout);
    let tool = lib.tool("muxdesk_jellyfin", json!({"action": "status"}));
    assert_eq!(tool, status);
    for shown in [human, status.to_string()] {
        assert!(
            shown.contains("http://nas:8096") && !shown.contains(SECRET),
            "{shown}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn one_file_with_an_odd_name_does_not_break_the_json() {
    use std::os::unix::ffi::OsStrExt;
    let lib = Library::new("odd");
    let video = lib.video("a.mp4");
    let odd = lib.root.join(std::ffi::OsStr::from_bytes(b"b\xFF.mp4"));
    fs::rename(&video, &odd).unwrap();
    lib.video("c.mp4");
    let root = s(&lib.root);
    assert_eq!(lib.json(&["scan", root]).as_array().unwrap().len(), 2);
    assert_eq!(lib.json(&["check", root]).as_array().unwrap().len(), 2);
    let original = fs::read(&odd).unwrap();
    let applied = lib.json(&["apply", root, "--relabel", "und=en", "--yes"]);
    assert_eq!(
        (&applied["succeeded"], &applied["failed"]),
        (&json!(2), &json!(0))
    );
    assert_ne!(fs::read(&odd).unwrap(), original);
    let scanned = lib.json(&["scan", root]);
    for file in scanned.as_array().unwrap() {
        assert_eq!(file["audio_tracks"][0]["language"], "eng", "{file}");
    }
}

#[test]
fn mcp_follows_the_protocol() {
    let lib = Library::new("protocol");
    let answers = lib.mcp(&[
        json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "method": "notifications/whatever"}),
        json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "nope/nope"}),
        call(5, "muxdesk_nope", json!({})),
        json!({"jsonrpc": "2.0", "id": 6, "method": "initialize"}),
        json!({"jsonrpc": "2.0", "id": 7}),
    ]);
    let ids: Vec<_> = answers.iter().map(|a| a["id"].clone()).collect();
    assert_eq!(json!(ids), json!(["a", 2, 3, 4, 5, 6, 7]));
    assert!(answers.iter().all(|a| a["jsonrpc"] == "2.0"));

    let hello = &answers[0]["result"];
    assert_eq!(hello["protocolVersion"], "2025-06-18");
    assert_eq!(
        hello["capabilities"],
        json!({"tools": {"listChanged": false}})
    );
    assert_eq!(hello["serverInfo"]["name"], "muxdesk");
    assert!(
        hello["instructions"]
            .as_str()
            .unwrap()
            .contains("confirm: true")
    );
    assert_eq!(answers[1]["result"], json!({}));
    let tools = answers[2]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 11);
    assert!(tools.iter().all(|t| t["inputSchema"]["type"] == "object"));
    assert_eq!(answers[3]["error"]["code"], -32601);
    assert_eq!(answers[4]["error"]["code"], -32602);
    assert_eq!(answers[5]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answers[6]["error"]["code"], -32600);
}

#[test]
fn mcp_survives_garbage_and_answers_batches() {
    let lib = Library::new("garbage");
    let answers = lib.mcp_raw(
        b"not json\n\n\xFF\xFE\n[]\n[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"},{\"jsonrpc\":\"2.0\",\"method\":\"x\"}]\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}",
    );
    assert_eq!(answers.len(), 5, "{answers:?}");
    assert_eq!(answers[0]["error"]["code"], -32700);
    assert_eq!(answers[1]["error"]["code"], -32700);
    assert_eq!(answers[2]["error"]["code"], -32600);
    assert_eq!(answers[3].as_array().unwrap().len(), 1);
    assert_eq!(answers[4]["id"], 2);
}

#[test]
fn mcp_library_workflow_only_writes_when_confirmed() {
    let lib = Library::new("workflow");
    let video = lib.video("a.mp4");
    lib.encode("bad.mkv", "ffv1");
    let original = fs::read(&video).unwrap();
    let root = s(&lib.root);

    assert_eq!(
        lib.tool("muxdesk_tools", json!({}))["ffmpeg"]["available"],
        true
    );
    let profiles = lib.tool("muxdesk_profiles", json!({}));
    assert!(profiles["profiles"].as_array().unwrap().len() >= 4);

    let scan = lib.tool("muxdesk_scan", json!({"path": root, "limit": 1}));
    assert_eq!((&scan["total"], &scan["omitted"]), (&json!(2), &json!(1)));
    assert_eq!(scan["summary"]["containers"], json!({"mkv": 1, "mp4": 1}));
    let brief = lib.tool("muxdesk_scan", json!({"path": root, "summary_only": true}));
    assert!(brief.get("files").is_none());

    let check = lib.tool(
        "muxdesk_check",
        json!({"path": root, "only": ["transcode"]}),
    );
    assert_eq!(
        (&check["total"], &check["matching"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(check["files"][0]["file_name"], "bad.mkv");

    let edit = json!({"path": s(&video), "relabel": ["und=en"]});
    let plan = lib.tool("muxdesk_plan", edit.clone());
    assert_eq!(
        (&plan["dry_run"], &plan["changed_files"]),
        (&json!(true), &json!(1))
    );
    let unconfirmed = lib.tool("muxdesk_apply", edit.clone());
    assert_eq!(unconfirmed["dry_run"], true);
    assert!(
        unconfirmed["message"]
            .as_str()
            .unwrap()
            .contains("confirm: true")
    );
    // muxdesk_plan never writes, not even when asked to.
    let mut confirmed = edit.clone();
    confirmed["confirm"] = json!(true);
    assert!(
        lib.tool_error("muxdesk_plan", confirmed.clone())
            .contains("confirm")
    );
    let mut as_text = edit;
    as_text["confirm"] = json!("true");
    lib.tool_error("muxdesk_apply", as_text);
    assert_eq!(fs::read(&video).unwrap(), original);

    let answers = lib.mcp(&[call(1, "muxdesk_apply", confirmed)]);
    let applied = &answers[0]["result"]["structuredContent"];
    assert_eq!(
        (&applied["succeeded"], &applied["failed"]),
        (&json!(1), &json!(0))
    );
    assert_ne!(fs::read(&video).unwrap(), original);

    let listed = lib.tool("muxdesk_backups", json!({"path": root}));
    assert_eq!(listed["total_backups"], 1);
    let prune = lib.tool("muxdesk_backups", json!({"path": root, "action": "prune"}));
    assert_eq!(
        (&prune["dry_run"], &prune["pruned"]),
        (&json!(true), &json!(0))
    );

    let preview = lib.tool("muxdesk_undo", json!({"path": root}));
    assert_eq!(
        (&preview["dry_run"], &preview["total_backups"]),
        (&json!(true), &json!(1))
    );
    let undone = lib.tool("muxdesk_undo", json!({"path": root, "confirm": true}));
    assert_eq!(undone["restored"], 1);
    assert_eq!(fs::read(&video).unwrap(), original);

    lib.tool(
        "muxdesk_apply",
        json!({"path": root, "relabel": {"und": "en"}, "confirm": true}),
    );
    let pruned = lib.tool(
        "muxdesk_backups",
        json!({"path": root, "action": "prune", "confirm": true}),
    );
    assert_eq!(
        (&pruned["pruned"], &pruned["failed"]),
        (&json!(2), &json!(0))
    );
}

/// ffmpeg reads its stdin while it works. The stand-in drains it before running the
/// real one, so any request it could reach would be lost.
#[cfg(unix)]
#[test]
fn ffmpeg_does_not_swallow_the_requests_queued_behind_a_remux() {
    use std::os::unix::fs::PermissionsExt;
    let lib = Library::new("queue");
    let video = lib.video("a.mp4");
    let bin = lib.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let shim = bin.join("ffmpeg");
    let script = "#!/bin/sh\ncat >/dev/null\nPATH=\"${PATH#*:}\" exec ffmpeg \"$@\"\n";
    fs::write(&shim, script).unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", s(&bin), std::env::var("PATH").unwrap());

    let edit = json!({"path": s(&video), "relabel": ["und=en"], "confirm": true});
    let mut queue = vec![call(1, "muxdesk_apply", edit)];
    // More than the server reads ahead, so most of it still waits in the pipe.
    queue.extend((2..900).map(|id| json!({"jsonrpc": "2.0", "id": id, "method": "ping"})));
    let mut server = lib.command();
    server.env("PATH", path);
    let answers = lib.mcp_with(server, &lines(&queue));
    assert_eq!(answers[0]["result"]["structuredContent"]["succeeded"], 1);
    assert_eq!(answers.len(), queue.len());
}

#[test]
fn mcp_reports_bad_calls_as_tool_errors() {
    let lib = Library::new("errors");
    let root = s(&lib.root);
    for (name, arguments, expected) in [
        ("muxdesk_scan", json!({}), "path"),
        (
            "muxdesk_scan",
            json!({"path": "/does/not/exist"}),
            "/does/not/exist",
        ),
        (
            "muxdesk_plan",
            json!({"path": root, "keep_subtitles": ["en"]}),
            "keep_subs",
        ),
        (
            "muxdesk_check",
            json!({"path": root, "only": ["bad"]}),
            "direct_play",
        ),
        (
            "muxdesk_check",
            json!({"path": root, "profile": "no-such"}),
            "no-such",
        ),
        (
            "muxdesk_backups",
            json!({"path": root, "action": "burn"}),
            "prune",
        ),
        (
            "muxdesk_plan",
            json!({"path": root, "relabel": ["und"]}),
            "FROM=TO",
        ),
        (
            "muxdesk_jellyfin",
            json!({"action": "test", "api_key": "x"}),
            "api_key",
        ),
    ] {
        let error = lib.tool_error(name, arguments.clone());
        assert!(error.contains(expected), "{name} {arguments}: {error}");
    }
}

#[test]
fn mcp_sync_and_clip() {
    let lib = Library::new("mcp_sync");
    let video = lib.video("a.mp4");
    let srt = lib.root.join("a.srt");
    fs::write(&srt, SRT).unwrap();

    let shift = json!({"video": s(&video), "subtitle": s(&srt), "offset_ms": 500});
    let preview = lib.tool("muxdesk_sync", shift.clone());
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["nearby_cues"][0]["start_ms"], 700);
    assert_eq!(fs::read_to_string(&srt).unwrap(), SRT);
    let mut confirmed = shift;
    confirmed["confirm"] = json!(true);
    assert_eq!(lib.tool("muxdesk_sync", confirmed)["shifted_cues"], 1);
    assert!(fs::read_to_string(&srt).unwrap().contains("00:00:00,700"));
    // Detecting the offset must not print anything outside the protocol.
    let auto = lib.tool(
        "muxdesk_sync",
        json!({"video": s(&video), "subtitle": s(&srt)}),
    );
    assert!(auto["confidence"].is_number());

    let out = lib.root.join("clip.mp4");
    let clip =
        json!({"video": s(&video), "start": 0, "end": "1", "preset": "lossless", "out": s(&out)});
    assert!(
        lib.tool("muxdesk_clip", clip.clone())["size_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(lib.tool_error("muxdesk_clip", clip).contains("clip.mp4"));
}

#[test]
fn mcp_sends_the_jellyfin_key_only_to_the_saved_server() {
    let lib = Library::new("key");

    let (stranger, request) = serve_one();
    lib.save_jellyfin("http://127.0.0.1:9");
    lib.tool(
        "muxdesk_jellyfin",
        json!({"action": "test", "url": stranger}),
    );
    assert!(!request.join().unwrap().contains(SECRET));
    lib.tool_error(
        "muxdesk_jellyfin",
        json!({"action": "refresh", "url": stranger}),
    );

    let (saved, request) = serve_one();
    lib.save_jellyfin(&saved);
    let answer = lib.tool(
        "muxdesk_jellyfin",
        json!({"action": "refresh", "url": saved}),
    );
    let request = request.join().unwrap();
    assert!(request.starts_with("POST /Library/Refresh") && request.contains(SECRET));
    assert!(!answer.to_string().contains(SECRET));
    let injected = json!({"action": "refresh", "library_id": "x HTTP/1.1\r\nEvil: 1"});
    lib.tool_error("muxdesk_jellyfin", injected);
}

#[test]
fn cli_sends_the_jellyfin_key_only_to_the_saved_server() {
    let lib = Library::new("cli_key");
    let video = lib.video("a.mp4");
    lib.save_jellyfin("http://127.0.0.1:9");

    for action in ["test", "refresh"] {
        let (stranger, request) = serve_one();
        lib.json(&["jellyfin", action, "--url", &stranger]);
        assert!(!request.join().unwrap().contains(SECRET), "{action}");
    }
    let (stranger, request) = serve_one();
    let args = ["apply", s(&video), "--relabel", "und=en", "--yes"];
    let applied = lib.json(&[&args[..], &["--jellyfin", "--jellyfin-url", &stranger]].concat());
    assert_eq!(applied["jellyfin"]["refreshed"], true);
    let request = request.join().unwrap();
    assert!(request.starts_with("POST /Library/Refresh") && !request.contains(SECRET));

    // A key given for that server is used.
    let (stranger, request) = serve_one();
    lib.json(&["jellyfin", "test", "--url", &stranger, "--key", "other"]);
    let request = request.join().unwrap();
    assert!(request.contains("other") && !request.contains(SECRET));

    // The saved server written another way is still the saved server.
    let (saved, request) = serve_one();
    lib.save_jellyfin(&saved);
    lib.json(&["jellyfin", "test", "--url", &format!("{saved}/")]);
    assert!(request.join().unwrap().contains(SECRET));
}

#[test]
fn jellyfin_login_enables_the_connection() {
    let lib = Library::new("login");
    let (url, request) = serve_one();
    let mut child = lib
        .command()
        .args(["jellyfin", "login", &url, "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn login");
    let key = format!("{SECRET}\n");
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(key.as_bytes()).unwrap());
    let out = child.wait_with_output().expect("login output");
    writer.join().expect("stdin writer");
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        text(&out.stderr)
    );
    assert!(!text(&out.stdout).contains(SECRET));
    assert!(request.join().unwrap().contains(SECRET));

    let status = lib.json(&["jellyfin", "status"]);
    assert_eq!(status["base_url"], url);
    assert_eq!(
        (&status["enabled"], &status["configured"]),
        (&json!(true), &json!(true))
    );
}

#[test]
fn sync_output_never_replaces_the_wrong_file() {
    let lib = Library::new("sync_out");
    let video = lib.video("a.mp4");
    let srt = lib.root.join("a.srt");
    fs::write(&srt, SRT).unwrap();
    let shift = |extra: &[&str]| {
        let args = ["sync", s(&video), s(&srt), "--offset-ms", "500", "--json"];
        lib.run(&[&args[..], extra].concat())
    };

    for name in [".bashrc", "config.toml", "run.sh", ".srt", "b.mkv"] {
        let out = lib.root.join(name);
        for extra in [
            &["--out", s(&out)][..],
            &["--out", s(&out), "--overwrite"],
            &["--out", s(&out), "--dry-run"],
        ] {
            assert!(json_error(&shift(extra)).contains(name));
        }
        assert!(!out.exists(), "{name}");
    }

    let new = lib.root.join("new.srt");
    assert!(shift(&["--out", s(&new)]).status.success());
    assert!(fs::read_to_string(&new).unwrap().contains("00:00:00,700"));
    assert_eq!(fs::read_to_string(&srt).unwrap(), SRT);

    let other = lib.root.join("other.SRT");
    fs::write(&other, "mine").unwrap();
    assert!(json_error(&shift(&["--out", s(&other)])).contains("--overwrite"));
    let mut call = json!({
        "video": s(&video), "subtitle": s(&srt), "offset_ms": 500, "out": s(&other), "confirm": true,
    });
    let error = lib.tool_error("muxdesk_sync", call.clone());
    assert!(error.contains("overwrite: true"), "{error}");
    assert_eq!(fs::read_to_string(&other).unwrap(), "mine");
    call["overwrite"] = json!(true);
    lib.tool("muxdesk_sync", call);
    assert!(fs::read_to_string(&other).unwrap().contains("00:00:00,700"));
    fs::write(&other, "mine").unwrap();
    assert!(shift(&["--out", s(&other), "--overwrite"]).status.success());
    assert!(fs::read_to_string(&other).unwrap().contains("00:00:00,700"));

    // The subtitle itself, however its path is written, is an in-place sync.
    let same = lib.root.join("..").join("media").join("a.srt");
    assert!(shift(&["--out", s(&same)]).status.success());
    assert!(fs::read_to_string(&srt).unwrap().contains("00:00:00,700"));
}

#[test]
fn sync_rejects_options_that_contradict_the_internal_subtitle() {
    let lib = Library::new("sync_flags");
    let video = lib.root.join("a.mkv");
    let srt = lib.root.join("a.srt");
    fs::write(&video, "x").unwrap();
    fs::write(&srt, SRT).unwrap();
    let out = lib.root.join("b.srt");
    let internal = ["--internal-sub", "0", "--offset-ms", "1", "--json"];
    let both = lib.run(&[&["sync", s(&video), s(&srt)], &internal[..]].concat());
    assert!(json_error(&both).contains("not both"));
    let with_out = lib.run(&[&["sync", s(&video), "--out", s(&out)], &internal[..]].concat());
    assert!(json_error(&with_out).contains("--out"));
    assert_eq!(fs::read(&video).unwrap(), b"x");
    assert_eq!(fs::read_to_string(&srt).unwrap(), SRT);
    assert!(!out.exists());
}

#[test]
fn mcp_negotiates_the_protocol_version() {
    let lib = Library::new("versions");
    for (asked, answered) in [
        (json!("2025-06-18"), "2025-06-18"),
        (json!("2025-03-26"), "2025-03-26"),
        (json!("2024-11-05"), "2024-11-05"),
        (json!("2099-01-01"), "2025-03-26"),
        (json!("nonsense"), "2025-03-26"),
        (json!(7), "2025-03-26"),
    ] {
        let answers = lib.mcp(&[json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": asked}})]);
        assert_eq!(answers[0]["result"]["protocolVersion"], answered, "{asked}");
    }
}

#[test]
fn mcp_rejects_invalid_envelopes() {
    let lib = Library::new("envelope");
    let bad = [
        json!({"id": 1, "method": "ping"}),
        json!({"jsonrpc": "1.0", "id": 1, "method": "ping"}),
        json!({"jsonrpc": 2.0, "id": 1, "method": "ping"}),
        json!({"method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": true, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": [1], "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": {"a": 1}, "method": "ping"}),
        json!("ping"),
    ];
    let answers = lib.mcp(&bad);
    assert_eq!(answers.len(), bad.len());
    for (sent, answer) in bad.iter().zip(&answers) {
        assert_eq!(answer["error"]["code"], -32600, "{sent}");
        assert_eq!(answer["error"]["message"], "Invalid Request", "{sent}");
        assert!(answer.get("id").is_some_and(Value::is_null), "{sent}");
    }
    let good = lib.mcp(&[
        json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": "x", "method": "ping"}),
    ]);
    assert!(good.iter().all(|a| a["result"] == json!({})));
}

#[test]
fn mcp_refuses_endless_lines_and_goes_on() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let lib = Library::new("long_line");
    let ping = |id: u32| json!({"jsonrpc": "2.0", "id": id, "method": "ping"}).to_string();
    let padded = |id: u32, length: usize| {
        let mut line = ping(id).into_bytes();
        line.resize(length, b' ');
        line.push(b'\n');
        line
    };
    // As long as allowed, too long by one byte, much too long, and without an end.
    let mut input = [padded(1, LIMIT), padded(2, LIMIT + 1)].concat();
    input.extend(padded(3, 3 * LIMIT));
    input.extend(format!("{}\n", ping(4)).into_bytes());
    input.extend(vec![b'x'; 2 * LIMIT]);
    let answers = lib.mcp_raw(&input);
    assert_eq!(answers.len(), 5);
    assert_eq!(
        (&answers[0]["id"], &answers[3]["id"]),
        (&json!(1), &json!(4))
    );
    for refused in [1, 2, 4] {
        assert_eq!(answers[refused]["error"]["code"], -32700);
        assert_eq!(answers[refused]["id"], Value::Null);
    }
}

#[test]
fn mcp_stays_inside_the_allowed_roots() {
    let lib = Library::new("roots");
    let video = lib.video("a.mp4");
    let srt = lib.root.join("a.srt");
    fs::write(&srt, SRT).unwrap();
    let outside = lib.home.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let (movie, sub) = (outside.join("b.mp4"), outside.join("b.srt"));
    fs::copy(&video, &movie).unwrap();
    fs::write(&sub, SRT).unwrap();
    let rule = outside.join("rule.toml");
    fs::write(&rule, "name = \"private\"\n").unwrap();
    // Its name starts like the allowed folder.
    let sibling = lib.root.with_file_name("media-private");
    fs::create_dir_all(&sibling).unwrap();

    let ask = |roots: &[&Path], name: &str, arguments: &Value| {
        let mut server = lib.command();
        server.current_dir(&lib.root).env(
            "MUXDESK_ALLOWED_ROOTS",
            std::env::join_paths(roots).unwrap(),
        );
        let answers = lib.mcp_with(server, &lines(&[call(1, name, arguments.clone())]));
        answers[0]["result"].clone()
    };
    let root = [lib.root.as_path()];
    let up = lib.root.join("..").join("home").join("outside");
    let new = |folder: &Path| folder.join("new.srt");
    let clip = |out: &Path| json!({"video": s(&video), "start": 0, "end": 1, "preset": "lossless", "out": s(out)});
    let shift = |video: &Path, sub: &Path, out: &Path| json!({"video": s(video), "subtitle": s(sub), "offset_ms": 1, "out": s(out), "confirm": true});

    for (name, key, arguments) in [
        ("muxdesk_scan", "path", json!({"path": s(&outside)})),
        ("muxdesk_scan", "path", json!({"path": s(&up)})),
        ("muxdesk_scan", "path", json!({"path": ".."})),
        ("muxdesk_scan", "path", json!({"path": s(&sibling)})),
        ("muxdesk_scan", "path", json!({"path": "/does/not/exist"})),
        ("muxdesk_check", "path", json!({"path": s(&movie)})),
        (
            "muxdesk_check",
            "profile",
            json!({"path": s(&lib.root), "profile": s(&rule)}),
        ),
        ("muxdesk_plan", "path", json!({"path": s(&movie)})),
        (
            "muxdesk_plan",
            "rule_path",
            json!({"path": s(&lib.root), "rule_path": s(&rule)}),
        ),
        (
            "muxdesk_apply",
            "path",
            json!({"path": s(&movie), "relabel": ["und=en"], "confirm": true}),
        ),
        ("muxdesk_backups", "path", json!({"path": s(&outside)})),
        (
            "muxdesk_undo",
            "path",
            json!({"path": s(&outside), "confirm": true}),
        ),
        (
            "muxdesk_sync",
            "video",
            shift(&movie, &srt, &new(&lib.root)),
        ),
        (
            "muxdesk_sync",
            "subtitle",
            shift(&video, &sub, &new(&lib.root)),
        ),
        ("muxdesk_sync", "out", shift(&video, &srt, &new(&outside))),
        ("muxdesk_sync", "out", shift(&video, &srt, &new(&up))),
        ("muxdesk_clip", "out", clip(&up.join("c.mp4"))),
        ("muxdesk_clip", "out", clip(&outside.join("c.mp4"))),
    ] {
        let result = ask(&root, name, &arguments);
        let error = result["structuredContent"]["error"].as_str().unwrap_or("");
        assert!(
            error.starts_with(&format!("'{key}' is outside")),
            "{name} {arguments}: {result}"
        );
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 3);
    assert_eq!(fs::read_to_string(&sub).unwrap(), SRT);
    assert!(!new(&lib.root).exists());

    let made = lib.root.join("c.mp4");
    let detour = lib.root.join("..").join("media").join("detour.srt");
    for (name, arguments) in [
        ("muxdesk_scan", json!({"path": s(&lib.root)})),
        ("muxdesk_scan", json!({"path": "a.mp4"})),
        (
            "muxdesk_check",
            json!({"path": s(&video), "profile": "chrome_web"}),
        ),
        ("muxdesk_sync", shift(&video, &srt, &detour)),
        ("muxdesk_clip", clip(&made)),
    ] {
        let result = ask(&root, name, &arguments);
        assert_eq!(result["isError"], false, "{name} {arguments}: {result}");
    }
    assert!(made.is_file() && lib.root.join("detour.srt").is_file());

    // Several folders, and one that does not exist: it allows nothing.
    let scan = json!({"path": s(&outside)});
    assert_eq!(
        ask(&[root[0], &outside], "muxdesk_scan", &scan)["isError"],
        false
    );
    let gone = lib.home.join("gone");
    assert_eq!(ask(&[&gone], "muxdesk_scan", &scan)["isError"], true);
}

#[cfg(unix)]
#[test]
fn links_do_not_lead_out_of_the_allowed_roots() {
    use std::os::unix::fs::symlink;
    let lib = Library::new("links");
    let video = lib.video("a.mp4");
    let (inside, outside) = (lib.root.join("a.srt"), lib.home.join("b.srt"));
    fs::write(&inside, SRT).unwrap();
    fs::write(&outside, SRT).unwrap();
    let to_file = lib.root.join("file.srt");
    let to_folder = lib.root.join("folder");
    let broken = lib.root.join("broken.srt");
    let back = lib.home.join("back.srt");
    symlink(&outside, &to_file).unwrap();
    symlink(&lib.home, &to_folder).unwrap();
    symlink(lib.home.join("missing.srt"), &broken).unwrap();
    symlink(&inside, &back).unwrap();
    for subtitle in [&to_file, &to_folder.join("b.srt"), &broken, &back] {
        let mut server = lib.command();
        server.env("MUXDESK_ALLOWED_ROOTS", &lib.root);
        let shift =
            json!({"video": s(&video), "subtitle": s(subtitle), "offset_ms": 1, "confirm": true});
        let answers = lib.mcp_with(server, &lines(&[call(1, "muxdesk_sync", shift)]));
        let error = answers[0]["result"]["structuredContent"]["error"].to_string();
        assert!(
            error.contains("'subtitle' is outside"),
            "{subtitle:?}: {error}"
        );
    }
    assert!(back.is_symlink());
    assert_eq!(fs::read_to_string(&outside).unwrap(), SRT);
}

#[test]
fn both_spellings_of_the_vaapi_preset_work_everywhere() {
    let lib = Library::new("preset");
    let video = lib.video("a.mp4");
    for name in ["vaapi-safe", "vaapi_safe"] {
        let out = lib.root.join(format!("{name}-cli.mp4"));
        let range = ["--start", "0", "--end", "1", "--no-hw", "--preset", name];
        let clip = lib.json(&[&["clip", s(&video), "--out", s(&out)], &range[..]].concat());
        assert_eq!(clip["preset"], "H264VaapiSafe");
        let out = lib.root.join(format!("{name}-mcp.mp4"));
        let clip = lib.tool(
            "muxdesk_clip",
            json!({"video": s(&video), "start": 0, "end": 1, "preset": name, "out": s(&out), "no_hw": true}),
        );
        assert_eq!(clip["preset"], "H264VaapiSafe");
    }
}
