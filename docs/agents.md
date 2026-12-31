# muxdesk for AI agents

muxdesk has a built-in MCP server, `muxdesk mcp`, so an agent can inspect a library and clean it without re-encoding. The server is plain JSON-RPC over stdio with no dependencies: the same binary works on your machine and, over SSH, on a server.

Every command line subcommand also accepts `--json`, so an agent without MCP can use the CLI directly.

## Connect the MCP server

Local machine:

```json
{
  "mcpServers": {
    "muxdesk": { "command": "muxdesk", "args": ["mcp"] }
  }
}
```

Remote server (nothing extra to install, muxdesk is already there):

```json
{
  "mcpServers": {
    "muxdesk": { "command": "ssh", "args": ["user@server", "muxdesk", "mcp"] }
  }
}
```

Install `muxdesk` in `/usr/local/bin` on the server (or pass its full path, such as `~/.local/bin/muxdesk`), since non-interactive SSH shells do not include `~/.local/bin` in `PATH`.

Where the snippet goes:

- **Claude Desktop:** the snippet above in `claude_desktop_config.json` (Settings, Developer, Edit Config).
- **Claude Code:** `claude mcp add muxdesk -- muxdesk mcp`.
- **Codex:** in `~/.codex/config.toml`:

  ```toml
  [mcp_servers.muxdesk]
  command = "muxdesk"
  args = ["mcp"]
  ```

- **OpenCode:** in `opencode.json`:

  ```json
  {
    "mcp": {
      "muxdesk": {
        "type": "local",
        "command": ["muxdesk", "mcp"]
      }
    }
  }
  ```

- **T3 Code:** ask the agent to add the server, or use the MCP server settings in the app, with `muxdesk mcp` as the command.

## Install the Agent Skill

`skills/muxdesk/SKILL.md` is an Agent Skill with the safe workflow: preview first, keep backups, never expose API keys. Copy the `skills/muxdesk` folder into your client's skills directory (Claude Code: `~/.claude/skills/`), and the agent will load it whenever a media library question comes up.

## MCP tools and their defaults

The inspection tools (`muxdesk_tools`, `muxdesk_profiles`, `muxdesk_scan`, `muxdesk_check`, `muxdesk_plan`) never modify media files. The mutating tools — `muxdesk_apply`, `muxdesk_undo`, `muxdesk_sync` and `muxdesk_backups` with `action: "prune"` — return a dry-run preview unless you pass `confirm: true`. `muxdesk_clip` writes only the `out` file you give it and refuses to overwrite an existing one.

| Tool | Does | Default |
| --- | --- | --- |
| `muxdesk_tools` | Detect `ffmpeg`, `ffprobe`, `mkvmerge`, `alass` | read-only |
| `muxdesk_profiles` | List built-in DirectPlay device profiles | read-only |
| `muxdesk_scan` | Inspect a file or folder, headers only | read-only |
| `muxdesk_check` | Check DirectPlay compatibility against a profile | read-only |
| `muxdesk_plan` | Build a lossless batch remux plan | always dry-run |
| `muxdesk_apply` | Execute the batch remux | dry-run plan unless `confirm: true`; keeps `.bak` |
| `muxdesk_backups` | `action: "list"` or `"prune"` | list is read-only; prune needs `confirm: true` |
| `muxdesk_undo` | Restore `.bak` backups | dry-run preview unless `confirm: true` |
| `muxdesk_sync` | Detect or apply a subtitle offset | dry-run preview unless `confirm: true` |
| `muxdesk_clip` | Export a clip with a preset | writes only the `out` file, never overwrites |
| `muxdesk_jellyfin` | `action: "status"`, `"test"` or `"refresh"` | uses the saved config; never accepts or shows a key |

### Built-in guards

- **Output stays small.** `muxdesk_scan` and `muxdesk_check` list up to 100 files unless you pass `limit`; the other lists (plans, apply outcomes, backup and undo items) cap at 200 entries, with the failures first, and add an `omitted` count.
- **No dead ends.** `muxdesk_backups` with `action: "prune"` refuses to delete a `.bak` copy whose original video no longer exists, and never touches backups made by other programs.
- **No key leaks.** `muxdesk_jellyfin` never sends the saved API key to a `url` different from the saved server, and `action: "refresh"` only works against the saved server.
- **Confined roots on a server.** Set `MUXDESK_ALLOWED_ROOTS` to restrict where the MCP server may touch files: a colon-separated list of media roots on Linux and macOS, semicolon-separated on Windows (for example `MUXDESK_ALLOWED_ROOTS=/srv/media/tv:/srv/media/movies`). Every path a tool receives must stay inside one of them. Unset, the server works wherever it runs.
- **Inspection never touches media.** The read-only tools and the `scan` and `check` CLI commands never modify media files; they may refresh the local metadata cache in your cache directory. `muxdesk_scan` with `use_cache: false` and `muxdesk scan --no-cache` bypass that cache.

## CLI with `--json`, for agents without MCP

All commands accept `--json`, and runtime errors are printed as JSON on stderr; invalid CLI arguments still print plain usage text and exit 2. `scan`, `check`, `apply`, `undo` and `backups` accept either a single video file or a directory, and so does `fix`. `fix` never re-encodes the video: it fixes what the verdict allows (audio, subtitles, container) and reports the rest. When it moves a file to MP4 the output has a new name (`movie.mp4`) and the original stays as the `.bak` (`movie.mkv.bak`). `jellyfin sessions` only reads the server; it needs the saved connection or `--url` and `--key`, and `--map SERVER_PATH=LOCAL_PATH` when the server sees the files at other paths, for example in Docker.

```bash
muxdesk tools --json

# One file, one verdict
muxdesk check ~/Movies/movie.mkv --profile chrome_web --json

# A large library, keeping the output small
muxdesk check /srv/media --profile chrome_web --summary --json
muxdesk check /srv/media --only transcode,direct_stream --json
muxdesk check /srv/media --only transcode --limit 20 --json

# Scripts: exit code 1 when anything would transcode
muxdesk check /srv/media --fail-on-transcode --summary --json

# Preview, then apply
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs --dry-run --json
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs --yes --json

# A plan from the verdict of a profile: audio, subtitles and container, without re-encoding
muxdesk fix /srv/media/movie.mkv --profile apple_tv_4k --dry-run --json
muxdesk fix /srv/media/movie.mkv --profile apple_tv_4k --yes --json

# A converted audio track next to the original
muxdesk apply /srv/media --add-audio aac --dry-run --json

# What Jellyfin is playing right now, with muxdesk's verdict on the same file
muxdesk jellyfin sessions --profile lg_webos_uhd --json
muxdesk jellyfin sessions --map /data=/srv/media --json

# Backups and undo
muxdesk backups /srv/media --json
muxdesk backups /srv/media --prune --dry-run --json
muxdesk backups /srv/media --prune --yes --json
muxdesk undo /srv/media/tv --dry-run --json

# Jellyfin, without ever touching the key
muxdesk jellyfin status --json
muxdesk jellyfin refresh --json
```

Read the skill at `skills/muxdesk/SKILL.md` before mutating anything, and see [muxdesk on a server](server.md) for the server setup.
