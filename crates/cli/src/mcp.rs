//! MCP server over stdio: one JSON-RPC 2.0 message per line, no dependencies.
//!
//! stdout carries only protocol messages. Every tool that writes needs
//! `confirm: true` and answers with a preview without it; `muxdesk_clip` is the
//! exception because it only creates a new file and never overwrites one.
//!
//! With `MUXDESK_ALLOWED_ROOTS` set, every path argument has to be inside its folders.

use crate::TrackEdits;
use crate::ops::{self, Refresh, SyncRequest, SyncTarget};
use muxdesk_core::{
    ClipPreset, ClipRequest, CompatStatus, JellyfinConfig, MediaFile, MetadataCache,
    ToolAvailability, builtin_profiles, export_clip, find_all_backups, find_backups,
    jellyfin_status, load_jellyfin_config, normalize_language, parse_timecode, test_connection,
    trigger_library_refresh,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// Offered to clients that ask for a version we do not know, or for none.
const DEFAULT_PROTOCOL: &str = "2025-03-26";
/// Longest request accepted, so a line that never ends cannot use up the memory.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Folders the client may touch, separated like in `PATH`. Unset means anywhere.
const ALLOWED_ROOTS_ENV: &str = "MUXDESK_ALLOWED_ROOTS";
const DEFAULT_PROFILE: &str = "vaapi_modest";
/// Files listed when the caller sets no `limit`, to keep a big library readable.
const DEFAULT_LIMIT: usize = 100;
/// Entries listed by the tools without a `limit`.
const MAX_ITEMS: usize = 200;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

const INSTRUCTIONS: &str = "\
muxdesk inspects video libraries and fixes their tracks without re-encoding.

Safe workflow:
1. muxdesk_check (or muxdesk_scan) to see what a device cannot play directly and why. \
On big libraries start with summary_only: true, then narrow down with only and limit.
2. muxdesk_plan with the track changes. It never writes. Show the plan to the user.
3. muxdesk_apply with the same arguments plus confirm: true, once the user agrees. \
Originals are kept as .bak copies unless keep_backup is false.
4. muxdesk_check again to verify the result.
5. muxdesk_jellyfin with action: \"refresh\" so the media server notices the new files.
6. muxdesk_undo puts the originals back. muxdesk_backups lists the copies and, only when \
the user no longer needs them, deletes them to free space.

Tools that write do nothing without confirm: true and return a preview instead. \
Prefer absolute paths: relative ones start at the folder where the server was launched. \
Every path can be a folder or a single file. Languages are codes or names such as en, es or ja.";

/// Answer requests until the client closes stdin.
pub fn serve() -> Result<(), String> {
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        // Bytes instead of `lines()`: one bad character must not end the session.
        let read = (&mut input)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Ok(());
        }
        let response = if read > MAX_LINE_BYTES && !line.ends_with(b"\n") {
            input.skip_until(b'\n').map_err(|e| e.to_string())?;
            let message = format!("Parse error: the message is over {MAX_LINE_BYTES} bytes");
            Some(rpc_error(&Value::Null, PARSE_ERROR, &message))
        } else if line.trim_ascii().is_empty() {
            None
        } else {
            handle_line(&line)
        };
        let Some(response) = response else {
            continue;
        };
        let mut stdout = std::io::stdout().lock();
        let sent = writeln!(stdout, "{response}").and_then(|()| stdout.flush());
        if let Err(e) = sent {
            return if e.kind() == std::io::ErrorKind::BrokenPipe {
                Ok(())
            } else {
                Err(e.to_string())
            };
        }
    }
}

fn handle_line(line: &[u8]) -> Option<Value> {
    match serde_json::from_slice::<Value>(line) {
        Err(e) => Some(rpc_error(
            &Value::Null,
            PARSE_ERROR,
            &format!("Parse error: {e}"),
        )),
        // Protocol 2025-03-26 lets clients group messages.
        Ok(Value::Array(batch)) if !batch.is_empty() => {
            let answers: Vec<_> = batch.iter().filter_map(handle_message).collect();
            (!answers.is_empty()).then_some(Value::Array(answers))
        }
        Ok(message) => handle_message(&message),
    }
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// `None` for notifications, which must not be answered.
fn handle_message(message: &Value) -> Option<Value> {
    let id = message.get("id");
    let valid_id = matches!(
        id,
        None | Some(Value::Null | Value::String(_) | Value::Number(_))
    );
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !valid_id {
        return Some(rpc_error(&Value::Null, INVALID_REQUEST, "Invalid Request"));
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // An answer to something we never asked, not a request.
        if message.get("result").is_some() || message.get("error").is_some() {
            return None;
        }
        let id = id.unwrap_or(&Value::Null);
        return Some(rpc_error(id, INVALID_REQUEST, "Invalid Request"));
    };
    let id = id?;
    let params = message.get("params").unwrap_or(&Value::Null);
    Some(match method {
        "initialize" => rpc_result(id, initialize(params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({"tools": tool_list()})),
        "tools/call" => call_tool(id, params),
        other => rpc_error(id, METHOD_NOT_FOUND, &format!("Method not found: {other}")),
    })
}

fn initialize(params: &Value) -> Value {
    let version = params["protocolVersion"]
        .as_str()
        .filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(version))
        .unwrap_or(DEFAULT_PROTOCOL);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "muxdesk", "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

/// What a tool answers. `failed` marks a job that ran and went wrong in part, so
/// the caller still gets the details.
struct Reply {
    value: Value,
    failed: bool,
}

impl From<Value> for Reply {
    fn from(value: Value) -> Self {
        Self {
            value,
            failed: false,
        }
    }
}

type ToolResult = Result<Reply, String>;
type Tool = fn(&Arguments) -> ToolResult;

fn find_tool(name: &str) -> Option<Tool> {
    Some(match name {
        "muxdesk_tools" => |_| Ok(ops::tools_json()?.into()),
        "muxdesk_profiles" => |_| Ok(json!({"profiles": builtin_profiles()}).into()),
        "muxdesk_scan" => scan,
        "muxdesk_check" => check,
        "muxdesk_plan" => |args| plan(args, false),
        "muxdesk_apply" => |args| plan(args, args.flag("confirm", false)?),
        "muxdesk_backups" => backups,
        "muxdesk_undo" => undo,
        "muxdesk_sync" => sync,
        "muxdesk_clip" => clip,
        "muxdesk_jellyfin" => jellyfin,
        _ => return None,
    })
}

fn call_tool(id: &Value, params: &Value) -> Value {
    let Some(name) = params["name"].as_str() else {
        return rpc_error(id, INVALID_PARAMS, "Missing tool name");
    };
    let Some(tool) = find_tool(name) else {
        return rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {name}"));
    };
    let empty = Map::new();
    let map = match &params["arguments"] {
        Value::Null => &empty,
        Value::Object(map) => map,
        _ => return rpc_error(id, INVALID_PARAMS, "arguments must be an object"),
    };
    let args = Arguments(map);
    let run = || {
        args.reject_unknown(name)?;
        tool(&args)
    };
    // A bug on one strange file should not end the agent's whole session.
    let outcome = catch_unwind(AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err(format!("internal error in {name}; see stderr")));
    let reply = outcome.unwrap_or_else(|err| Reply {
        value: json!({"ok": false, "error": err}),
        failed: true,
    });
    rpc_result(
        id,
        json!({
            "content": [{"type": "text", "text": format!("{:#}", reply.value)}],
            "structuredContent": reply.value,
            "isError": reply.failed,
        }),
    )
}

/// Tool arguments. A wrong type is an error, never a silent default: ignoring a
/// misspelled filter could change more files than intended.
struct Arguments<'a>(&'a Map<String, Value>);

impl Arguments<'_> {
    fn reject_unknown(&self, tool: &str) -> Result<(), String> {
        let tools = tool_list();
        let known = tools
            .iter()
            .find(|t| t["name"] == tool)
            .and_then(|t| t["inputSchema"]["properties"].as_object());
        let Some(known) = known else {
            return Ok(());
        };
        match self.0.keys().find(|key| !known.contains_key(*key)) {
            None => Ok(()),
            Some(key) => {
                let valid: Vec<_> = known.keys().map(String::as_str).collect();
                Err(format!(
                    "unknown argument '{key}' for {tool}; valid arguments: {}",
                    valid.join(", ")
                ))
            }
        }
    }

    fn get<T>(
        &self,
        key: &str,
        expected: &str,
        read: impl Fn(&Value) -> Option<T>,
    ) -> Result<Option<T>, String> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => read(value)
                .map(Some)
                .ok_or_else(|| format!("'{key}' must be {expected}")),
        }
    }

    fn text(&self, key: &str) -> Result<Option<String>, String> {
        self.get(key, "a non-empty string", |v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
        })
    }

    fn required(&self, key: &str) -> Result<String, String> {
        self.text(key)?
            .ok_or_else(|| format!("missing required argument '{key}'"))
    }

    fn flag(&self, key: &str, default: bool) -> Result<bool, String> {
        Ok(self
            .get(key, "true or false", Value::as_bool)?
            .unwrap_or(default))
    }

    fn integer(&self, key: &str) -> Result<Option<i64>, String> {
        self.get(key, "an integer", |v| {
            // Some clients send every number as a float.
            v.as_i64().or_else(|| {
                v.as_f64()
                    .filter(|n| n.fract() == 0.0 && n.abs() < 9e15)
                    .map(|n| n as i64)
            })
        })
    }

    fn count<T: TryFrom<i64>>(&self, key: &str) -> Result<Option<T>, String> {
        self.integer(key)?
            .map(|n| T::try_from(n).map_err(|_| format!("'{key}' is out of range")))
            .transpose()
    }

    /// An array of strings, or one string separated by commas.
    fn list(&self, key: &str) -> Result<Vec<String>, String> {
        let list = self.get(key, "a list of strings", |v| match v {
            Value::String(text) => Some(text.split(',').map(str::to_string).collect()),
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        })?;
        let mut list = list.unwrap_or_default();
        list.retain(|item| !item.trim().is_empty());
        Ok(list)
    }

    /// The only way to read a path, so none escapes `MUXDESK_ALLOWED_ROOTS`.
    fn optional_path(&self, key: &str) -> Result<Option<PathBuf>, String> {
        let path = self.text(key)?.map(PathBuf::from);
        if let Some(path) = &path {
            check_allowed(key, path)?;
        }
        Ok(path)
    }

    fn required_path(&self, key: &str) -> Result<PathBuf, String> {
        self.optional_path(key)?
            .ok_or_else(|| format!("missing required argument '{key}'"))
    }

    fn path(&self) -> Result<PathBuf, String> {
        self.required_path("path")
    }

    fn recursive(&self) -> Result<bool, String> {
        self.flag("recursive", true)
    }

    fn track_edits(&self) -> Result<TrackEdits, String> {
        let relabel = match self.0.get("relabel") {
            Some(Value::Object(pairs)) => pairs
                .iter()
                .map(|(from, to)| {
                    let to = to.as_str().ok_or("'relabel' values must be strings")?;
                    Ok((normalize_language(from), normalize_language(to)))
                })
                .collect::<Result<_, String>>()?,
            _ => self
                .list("relabel")?
                .iter()
                .map(|pair| {
                    crate::parse_relabel(pair)
                        .map_err(|_| format!("'relabel' needs FROM=TO, got '{pair}'"))
                })
                .collect::<Result<_, String>>()?,
        };
        Ok(TrackEdits {
            keep_audio: self.list("keep_audio")?,
            drop_audio: self.list("drop_audio")?,
            keep_subs: self.list("keep_subs")?,
            drop_subs: self.list("drop_subs")?,
            drop_image_subs: self.flag("drop_image_subs", false)?,
            embed_subs: self.flag("embed_subs", false)?,
            default_audio: self.text("default_audio")?,
            default_subs: self.text("default_subs")?,
            audio_order: self.list("audio_order")?,
            sub_order: self.list("sub_order")?,
            forced_subs: self.text("forced_subs")?,
            ext_sub_lang: self.text("ext_sub_lang")?,
            relabel,
        })
    }
}

fn check_allowed(key: &str, path: &Path) -> Result<(), String> {
    let Some(allowed) = std::env::var_os(ALLOWED_ROOTS_ENV).filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    // A root that does not exist allows nothing, instead of lifting the limit.
    let roots: Vec<_> = std::env::split_paths(&allowed)
        .filter(|root| !root.as_os_str().is_empty())
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    if is_inside(path, &roots) {
        return Ok(());
    }
    Err(format!(
        "'{key}' is outside the folders allowed by {ALLOWED_ROOTS_ENV}: {}",
        path.display()
    ))
}

/// Whether `path` is in one of `roots`, which are canonical, after following links and `..`.
fn is_inside(path: &Path, roots: &[PathBuf]) -> bool {
    // A bare file name has an empty parent, which cannot be resolved.
    let Ok(path) = std::path::absolute(path) else {
        return false;
    };
    let inside = |path: &Path| {
        resolve(path).is_some_and(|real| roots.iter().any(|root| real.starts_with(root)))
    };
    // Files are replaced and get their backups where the path says, not where a link
    // leads, so the folder that holds a file has to be allowed as well.
    inside(&path) && (path.is_dir() || path.parent().is_some_and(inside))
}

/// The real location of an absolute `path`, whose last parts may not exist yet. `None` when it
/// cannot be known: a broken link, a `..` after a missing folder, no permission.
fn resolve(path: &Path) -> Option<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        match existing.canonicalize() {
            Ok(real) => {
                return Some(
                    missing
                        .iter()
                        .rev()
                        .fold(real, |path, name| path.join(name)),
                );
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) if existing.symlink_metadata().is_ok() => return None,
            Err(_) => {}
        }
        missing.push(existing.file_name()?.to_os_string());
        existing.pop();
    }
}

/// Shorten a list for the agent, failures first. Returns how many were left out.
fn capped(mut items: Vec<Value>) -> (Vec<Value>, usize) {
    items.sort_by_key(|item| item["error"].is_null());
    let omitted = items.len().saturating_sub(MAX_ITEMS);
    items.truncate(MAX_ITEMS);
    (items, omitted)
}

fn cap_field(value: &mut Value, field: &str) {
    if let Value::Array(items) = value[field].take() {
        let (items, omitted) = capped(items);
        value[field] = json!(items);
        value["omitted"] = json!(omitted);
    }
}

fn scan(args: &Arguments) -> ToolResult {
    let use_cache = args.flag("use_cache", true)?;
    let limit = args.count("limit")?.unwrap_or(DEFAULT_LIMIT);
    let summary_only = args.flag("summary_only", false)?;
    let cache = use_cache
        .then(|| MetadataCache::open_default().ok())
        .flatten();
    let mut res = ops::scan(
        &args.path()?,
        args.recursive()?,
        use_cache,
        None,
        cache.as_ref(),
    )?;
    let total = res.files.len();
    let mut value = json!({
        "total": total,
        "summary": library_summary(&res.files),
        "cache_hits": res.cache_hits,
        "elapsed_ms": res.elapsed_ms as u64,
        "errors": ops::errors_json(&res.errors),
    });
    if !summary_only {
        res.files.truncate(limit);
        value["omitted"] = json!(total - res.files.len());
        value["files"] = json!(ops::printable(res.files));
    }
    Ok(value.into())
}

/// How many files have each container, codec and language.
fn library_summary(files: &[MediaFile]) -> Value {
    fn tally<'a>(names: impl Iterator<Item = Vec<&'a str>>) -> BTreeMap<&'a str, usize> {
        let mut counts = BTreeMap::new();
        for mut in_file in names {
            in_file.sort_unstable();
            in_file.dedup();
            for name in in_file {
                *counts.entry(name).or_default() += 1;
            }
        }
        counts
    }
    json!({
        "size_bytes": files.iter().map(|f| f.size_bytes).sum::<u64>(),
        "duration_ms": files.iter().filter_map(|f| f.duration_ms).sum::<u64>(),
        "containers": tally(files.iter().map(|f| vec![f.container.as_str()])),
        "video_codecs": tally(
            files.iter().map(|f| f.video_tracks.iter().map(|t| t.codec.as_str()).collect())
        ),
        "audio_codecs": tally(
            files.iter().map(|f| f.audio_tracks.iter().map(|t| t.codec.as_str()).collect())
        ),
        "audio_languages": tally(
            files.iter().map(|f| f.audio_tracks.iter().map(|t| t.language.as_str()).collect())
        ),
        "subtitle_languages": tally(
            files.iter().map(|f| f.subtitle_tracks.iter().map(|t| t.language.as_str()).collect())
        ),
    })
}

fn check(args: &Arguments) -> ToolResult {
    let profile = args
        .text("profile")?
        .unwrap_or_else(|| DEFAULT_PROFILE.to_string());
    let profile_path = Path::new(&profile);
    if profile_path.is_file() || profile_path.components().count() > 1 {
        check_allowed("profile", profile_path)?;
    }
    let only = args
        .list("only")?
        .iter()
        .map(|status| {
            CompatStatus::parse_filter(status).ok_or_else(|| {
                format!(
                    "unknown status '{status}'; use direct_play, direct_stream, transcode or unknown"
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let limit = args.count("limit")?.unwrap_or(DEFAULT_LIMIT);
    let summary_only = args.flag("summary_only", false)?;
    let check = ops::check(&args.path()?, &profile, args.recursive()?)?;
    let mut value = check.summary_json();
    if !summary_only {
        let rows = check.matching(&only);
        value["matching"] = json!(rows.len());
        value["omitted"] = json!(rows.len().saturating_sub(limit));
        value["files"] = rows.iter().take(limit).map(ops::report_json).collect();
    }
    Ok(value.into())
}

/// `muxdesk_plan`, and `muxdesk_apply` when `execute` is true.
fn plan(args: &Arguments, execute: bool) -> ToolResult {
    let rule_path = args.optional_path("rule_path")?;
    let mut rule = args.track_edits()?.into_rule(rule_path.as_deref())?;
    // Giving up the way back has to be asked for here, not inherited from a file.
    rule.keep_backup = args.flag("keep_backup", true)?;
    let jobs = args.count("jobs")?.unwrap_or(2);
    let refresh = args.flag("jellyfin_refresh", false)?;

    let batch = ops::plan_batch(&args.path()?, args.recursive()?, rule)?;
    let changed = batch.changed();
    let mut value = json!({
        "dry_run": !execute,
        "rule": batch.rule,
        "total_files": batch.plans.len(),
        "changed_files": changed.len(),
        "errors": ops::errors_json(&batch.errors),
    });

    if !execute {
        // Files without changes only matter when there is a warning to read.
        value["plans"] = batch
            .plans
            .iter()
            .filter(|p| p.has_changes || !p.warnings.is_empty())
            .map(|p| {
                json!({
                    "source_path": p.source_path.display().to_string(),
                    "file_name": p.file_name,
                    "has_changes": p.has_changes,
                    "diff_lines": p.diff_lines,
                    "warnings": p.warnings,
                })
            })
            .collect();
        cap_field(&mut value, "plans");
        value["message"] = json!(if changed.is_empty() {
            "No file would change."
        } else {
            "Preview only: no file was modified. Call muxdesk_apply with the same arguments and confirm: true to apply it."
        });
        return Ok(value.into());
    }

    let outcomes = batch.run(&changed, jobs);
    let succeeded = outcomes.iter().filter(|o| o.succeeded).count();
    let failed = outcomes.len() - succeeded;
    value["succeeded"] = json!(succeeded);
    value["failed"] = json!(failed);
    value["outcomes"] = outcomes
        .iter()
        .map(|o| {
            json!({
                "source_path": o.source_path.display().to_string(),
                "engine": o.engine.as_str(),
                "succeeded": o.succeeded,
                "backup_path": o.backup_path.as_ref().map(|p| p.display().to_string()),
                "error": o.error,
            })
        })
        .collect();
    cap_field(&mut value, "outcomes");
    let saved = refresh.then(|| JellyfinConfig {
        enabled: true,
        ..load_jellyfin_config()
    });
    value["jellyfin"] = Refresh::after_batch(saved, succeeded).json();
    Ok(Reply {
        value,
        failed: failed > 0,
    })
}

fn backups(args: &Arguments) -> ToolResult {
    let prune = match args.text("action")?.as_deref() {
        None | Some("list") => false,
        Some("prune") => true,
        Some(other) => return Err(format!("unknown action '{other}'; use list or prune")),
    };
    let confirm = args.flag("confirm", false)?;
    let path = args.path()?;
    ops::ensure_path_exists(&path)?;
    let found = find_all_backups(&path, args.recursive()?);
    let results = (prune && confirm).then(|| ops::prune_all(&found));
    let mut value = ops::backups_json(&found, prune, results.as_deref());
    cap_field(&mut value, "items");
    if prune && !confirm {
        value["message"] = json!(
            "Preview only: nothing was deleted. Pruning cannot be undone; call again with confirm: true to delete these backups for good."
        );
    }
    let failed = value["failed"] != 0;
    Ok(Reply { value, failed })
}

fn undo(args: &Arguments) -> ToolResult {
    let confirm = args.flag("confirm", false)?;
    let path = args.path()?;
    ops::ensure_path_exists(&path)?;
    let found = find_backups(&path, args.recursive()?);
    let results = confirm.then(|| ops::restore_all(&found));
    let mut value = ops::undo_json(&found, results.as_deref());
    cap_field(&mut value, "items");
    if !confirm {
        value["message"] = json!(
            "Preview only: nothing was restored. Call again with confirm: true to put these originals back; the cleaned versions are discarded."
        );
    }
    let failed = value["failed"] != 0;
    Ok(Reply { value, failed })
}

fn sync(args: &Arguments) -> ToolResult {
    let out = args.optional_path("out")?;
    let subtitle = args.optional_path("subtitle")?;
    let target = match (args.count("internal_sub")?, subtitle) {
        (Some(_), Some(_)) => return Err("give subtitle or internal_sub, not both".to_string()),
        (Some(_), None) if out.is_some() => {
            return Err(
                "'out' only works with an external subtitle; an internal one is shifted inside the video, which keeps a .bak copy"
                    .to_string(),
            );
        }
        (Some(index), None) => SyncTarget::Internal(index),
        (None, Some(subtitle)) => SyncTarget::External {
            subtitle,
            out,
            overwrite: args.flag("overwrite", false)?,
        },
        (None, None) => return Err("give subtitle or internal_sub".to_string()),
    };
    let auto = args.flag("auto", false)?;
    let confirm = args.flag("confirm", false)?;
    let report = ops::sync(&SyncRequest {
        video: args.required_path("video")?,
        target,
        offset_ms: args.integer("offset_ms")?.filter(|_| !auto),
        audio_stream: args.count("audio_stream")?.unwrap_or(0),
        max_search_ms: args
            .count::<u32>("max_search_ms")?
            .map_or(15_000, i64::from),
        dry_run: !confirm,
    })?;
    let mut value = report.json();
    if !confirm {
        value["message"] = json!(
            "Preview only: no file was modified. nearby_cues already have the offset applied. Call again with confirm: true to write it."
        );
    }
    Ok(value.into())
}

fn clip(args: &Arguments) -> ToolResult {
    let time = |key: &str| {
        let text = args.get(key, "a time such as 00:01:30 or seconds", |v| match v {
            Value::String(text) => Some(text.clone()),
            Value::Number(seconds) => Some(seconds.to_string()),
            _ => None,
        })?;
        parse_timecode(&text.ok_or_else(|| format!("missing required argument '{key}'"))?)
    };
    let preset = match args.required("preset")?.as_str() {
        "lossless" => ClipPreset::LosslessCopy,
        "discord10mb" => ClipPreset::Discord10Mb,
        "shorts" => ClipPreset::Shorts9x16,
        "vaapi_safe" | "vaapi-safe" => ClipPreset::H264VaapiSafe,
        other => {
            return Err(format!(
                "unknown preset '{other}'; use lossless, discord10mb, shorts or vaapi_safe"
            ));
        }
    };
    let request = ClipRequest {
        source_path: args.required_path("video")?,
        output_path: args.required_path("out")?,
        start_ms: time("start")?,
        end_ms: time("end")?,
        preset,
        audio_stream_index: args.count("audio_stream")?,
        subtitle_stream_index: None,
        use_hw_if_available: !args.flag("no_hw", false)?,
    };
    let tools = ToolAvailability::detect_fast();
    let outcome = ops::clip_result(export_clip(&request, &tools, None, None))?;
    Ok(ops::clip_json(&outcome).into())
}

fn jellyfin(args: &Arguments) -> ToolResult {
    let mut cfg = load_jellyfin_config();
    let other_server = match args.text("url")? {
        Some(url) => {
            if url.contains(|c: char| c.is_whitespace() || c.is_control()) {
                return Err("'url' cannot contain spaces".to_string());
            }
            // Sending the saved key wherever a prompt says would hand it to a stranger.
            ops::use_server(&mut cfg, url)
        }
        None => false,
    };
    if let Some(id) = args.text("library_id")? {
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("'library_id' may only contain letters, digits and dashes".to_string());
        }
        cfg.library_id = Some(id);
    }
    let action = args.required("action")?;
    match action.as_str() {
        "status" => serde_json::to_value(jellyfin_status(&load_jellyfin_config()))
            .map(Reply::from)
            .map_err(|e| e.to_string()),
        "test" => Ok(json!({"ok": true, "message": test_connection(&cfg)?}).into()),
        "refresh" if other_server => Err(
            "refresh only works with the saved server; the user can change it with `muxdesk jellyfin login <url>`"
                .to_string(),
        ),
        "refresh" => Ok(json!({"ok": true, "message": trigger_library_refresh(&cfg)?}).into()),
        other => Err(format!("unknown action '{other}'; use status, test or refresh")),
    }
}

fn languages(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": description})
}

fn string(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn boolean(default: bool, description: &str) -> Value {
    json!({"type": "boolean", "default": default, "description": description})
}

fn library_path() -> Value {
    string("Absolute path of a folder or of a single video file")
}

fn recursive() -> Value {
    boolean(true, "Enter subfolders")
}

/// The changes shared by `muxdesk_plan` and `muxdesk_apply`.
fn rule_properties(extra: Value) -> Value {
    let mut properties = json!({
        "path": library_path(),
        "recursive": recursive(),
        "rule_path": string("Rule file (.toml or .json) to start from; the other arguments are added on top"),
        "keep_audio": languages("Keep only these audio languages. A video is never left without audio"),
        "drop_audio": languages("Remove these audio languages"),
        "keep_subs": languages("Keep only these subtitle languages"),
        "drop_subs": languages("Remove these subtitle languages"),
        "drop_image_subs": boolean(false, "Remove image subtitles (PGS, VobSub), which force the server to re-encode the video"),
        "embed_subs": boolean(false, "Put the matching external .srt/.ass/.vtt files inside the video"),
        "default_audio": string("Make this audio language the default track"),
        "default_subs": string("Make this subtitle language the default track"),
        "forced_subs": string("Mark the subtitles in this language as forced"),
        "audio_order": languages("Order of the audio tracks by language; the rest go after"),
        "sub_order": languages("Order of the subtitle tracks by language; the rest go after"),
        "relabel": languages("Language corrections applied before anything else, as FROM=TO, for example und=es"),
        "ext_sub_lang": string("Language of the external subtitles whose file name does not say it"),
    });
    if let (Some(all), Value::Object(extra)) = (properties.as_object_mut(), extra) {
        all.extend(extra);
    }
    properties
}

fn tool(name: &str, description: &str, required: &[&str], properties: Value) -> Value {
    let read_only = matches!(
        name,
        "muxdesk_tools" | "muxdesk_profiles" | "muxdesk_scan" | "muxdesk_check" | "muxdesk_plan"
    );
    let destructive = matches!(
        name,
        "muxdesk_apply" | "muxdesk_backups" | "muxdesk_undo" | "muxdesk_sync"
    );
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive},
    })
}

fn tool_list() -> Vec<Value> {
    vec![
        tool(
            "muxdesk_tools",
            "Show which external programs are installed (ffmpeg, ffprobe, mkvmerge, alass), with their paths and versions. Changing tracks needs ffmpeg or mkvmerge. Read-only.",
            &[],
            json!({}),
        ),
        tool(
            "muxdesk_profiles",
            "List the built-in device profiles that muxdesk_check accepts, with the containers, codecs, bit depth, HDR and audio channels each one plays. Read-only.",
            &[],
            json!({}),
        ),
        tool(
            "muxdesk_scan",
            "Read the headers of every video under a folder, or of one video: container, duration, video, audio and subtitle tracks with languages and flags, and the external subtitles that match. Also returns counts per codec and language. Use muxdesk_check to know what plays on a device. Read-only.",
            &["path"],
            json!({
                "path": library_path(),
                "recursive": recursive(),
                "use_cache": boolean(true, "Reuse what is known about files that did not change"),
                "limit": {"type": "integer", "minimum": 0, "default": DEFAULT_LIMIT, "description": "Most files to list; 'omitted' tells how many were left out"},
                "summary_only": boolean(false, "Return only the totals, without the list of files"),
            }),
        ),
        tool(
            "muxdesk_check",
            "Tell which videos a device plays directly and why the others do not. Statuses: direct_play (as is), direct_stream (cheap: new container or audio only), transcode (the server must re-encode the video), unknown (the file does not say enough). The counts always cover every file. Read-only.",
            &["path"],
            json!({
                "path": library_path(),
                "profile": {"type": "string", "default": DEFAULT_PROFILE, "description": "Built-in profile id (chrome_web, iphone_safari, generic_tv, vaapi_modest) or path to a .toml/.json profile"},
                "recursive": recursive(),
                "only": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["direct_play", "direct_stream", "transcode", "unknown"]},
                    "description": "List only the files with these statuses",
                },
                "summary_only": boolean(false, "Return only the counts. Best first call on a big library"),
                "limit": {"type": "integer", "minimum": 0, "default": DEFAULT_LIMIT, "description": "Most files to list; 'omitted' tells how many were left out"},
            }),
        ),
        tool(
            "muxdesk_plan",
            "Preview the track changes that muxdesk_apply would make, file by file. Never writes. Lists only the files that would change or that have a warning. Pass at least one change or a rule_path, otherwise nothing changes.",
            &["path"],
            rule_properties(json!({})),
        ),
        tool(
            "muxdesk_apply",
            "Change the tracks of the videos without re-encoding: remove, reorder, relabel or mark tracks and embed subtitles. Replaces each file and keeps the original as .bak. Only runs with confirm: true; otherwise it returns the same preview as muxdesk_plan. Show the plan to the user before confirming. Can take minutes on big files.",
            &["path"],
            rule_properties(json!({
                "confirm": boolean(false, "Must be true to modify the files"),
                "keep_backup": boolean(true, "Keep each original as .bak so muxdesk_undo can restore it. False deletes the originals for good"),
                "jobs": {"type": "integer", "minimum": 1, "maximum": 4, "default": 2, "description": "Files processed at once; 1 is best on a hard disk"},
                "jellyfin_refresh": boolean(false, "Refresh Jellyfin afterwards with the saved connection"),
            })),
        ),
        tool(
            "muxdesk_backups",
            "List the .bak copies muxdesk keeps next to the videos and the space they take, or delete them. Pruning needs confirm: true and cannot be undone. Backups made by other programs are never touched.",
            &["path"],
            json!({
                "path": string("Absolute path of a folder, a video or a .bak file"),
                "action": {"type": "string", "enum": ["list", "prune"], "default": "list", "description": "list only shows the backups; prune deletes them"},
                "recursive": recursive(),
                "confirm": boolean(false, "Must be true for prune to delete anything"),
            }),
        ),
        tool(
            "muxdesk_undo",
            "Put back the originals from the newest .bak copy of each video, discarding the cleaned version. Only runs with confirm: true; otherwise it returns a preview. Refuses files that changed after muxdesk wrote them.",
            &["path"],
            json!({
                "path": string("Absolute path of a folder, a video or a .bak file"),
                "recursive": recursive(),
                "confirm": boolean(false, "Must be true to restore the files"),
            }),
        ),
        tool(
            "muxdesk_sync",
            "Shift a subtitle that is out of sync, by a given offset or by detecting it from the audio. Works on an external .srt/.ass/.ssa (subtitle) or on a track inside the video (internal_sub). Only writes with confirm: true; otherwise it returns the offset, its confidence and nearby lines. An external subtitle is replaced without a backup unless out is given; an internal one keeps a .bak of the video.",
            &["video"],
            json!({
                "video": string("Absolute path of the video"),
                "subtitle": string("Absolute path of the external subtitle"),
                "internal_sub": {"type": "integer", "minimum": 0, "description": "Zero-based subtitle track inside the video, instead of subtitle"},
                "offset_ms": {"type": "integer", "description": "Milliseconds to add: positive delays the text, negative advances it. Without it the offset is detected"},
                "auto": boolean(false, "Detect the offset even if offset_ms is given"),
                "audio_stream": {"type": "integer", "minimum": 0, "default": 0, "description": "Zero-based audio track to listen to"},
                "max_search_ms": {"type": "integer", "minimum": 0, "default": 15000, "description": "Widest offset to look for"},
                "out": string("Write the shifted external subtitle here (.srt, .ass, .ssa or .vtt) instead of replacing it"),
                "overwrite": boolean(false, "Let out replace a file that already exists"),
                "confirm": boolean(false, "Must be true to write the result"),
            }),
        ),
        tool(
            "muxdesk_clip",
            "Export a piece of a video to a new file. Never overwrites: it fails if out exists. Presets: lossless (copy, cuts at keyframes), discord10mb (H.264 under 10 MB), shorts (vertical 1080x1920), vaapi_safe (H.264 8-bit that plays anywhere).",
            &["video", "start", "end", "preset", "out"],
            json!({
                "video": string("Absolute path of the source video"),
                "start": string("Start time: HH:MM:SS.mmm, MM:SS, seconds or 1500ms"),
                "end": string("End time, in the same formats"),
                "preset": {"type": "string", "enum": ["lossless", "discord10mb", "shorts", "vaapi_safe", "vaapi-safe"], "description": "Export preset; vaapi-safe is the same as vaapi_safe"},
                "out": string("Absolute path of the new file"),
                "audio_stream": {"type": "integer", "minimum": 0, "description": "Zero-based audio track to include"},
                "no_hw": boolean(false, "Do not use hardware encoding even when available"),
            }),
        ),
        tool(
            "muxdesk_jellyfin",
            "Jellyfin connection: status (what is saved, never the API key), test (is the server reachable and the key valid) or refresh (make it look for changes). Uses the connection saved with `muxdesk jellyfin login`, which the user runs in a terminal; API keys are never accepted here.",
            &["action"],
            json!({
                "action": {"type": "string", "enum": ["status", "test", "refresh"], "description": "What to do"},
                "url": string("Server to test instead of the saved one. The saved API key is not sent to a different server"),
                "library_id": string("Library or item ID to refresh instead of the whole server"),
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_tool_can_be_called_and_the_schemas_are_consistent() {
        let tools = tool_list();
        assert_eq!(tools.len(), 11);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert!(find_tool(name).is_some(), "{name}");
            let schema = &tool["inputSchema"];
            for key in schema["required"].as_array().unwrap() {
                let key = key.as_str().unwrap();
                assert!(schema["properties"][key].is_object(), "{name}.{key}");
            }
        }
    }

    #[test]
    fn arguments_reject_wrong_types_instead_of_guessing() {
        let value = json!({
            "confirm": "true", "jobs": 2.0, "half": 1.5, "langs": "en, es", "bad": [1],
            "none": null, "negative": -1,
        });
        let args = Arguments(value.as_object().unwrap());
        assert!(args.flag("confirm", false).is_err());
        assert_eq!(args.count::<usize>("jobs"), Ok(Some(2)));
        assert!(args.integer("half").is_err());
        assert!(args.count::<usize>("negative").is_err());
        assert_eq!(args.list("langs").unwrap().len(), 2);
        assert!(args.list("bad").is_err());
        assert_eq!(args.flag("none", true), Ok(true));
        assert!(args.required("missing").is_err());
    }

    #[test]
    fn long_lists_keep_the_failures() {
        let mut items = vec![json!({"error": null}); MAX_ITEMS + 5];
        items.push(json!({"error": "disk full"}));
        let (items, omitted) = capped(items);
        assert_eq!((items.len(), omitted), (MAX_ITEMS, 6));
        assert_eq!(items[0]["error"], "disk full");
    }
}
