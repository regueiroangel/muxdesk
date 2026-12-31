---
name: muxdesk
description: Inspect media libraries with muxdesk to see what a Jellyfin server, TV, browser or phone will transcode, and fix it losslessly in batch. Use when the user asks about playback stuttering or transcoding on a media server, cleaning audio/subtitle tracks in MKV/MP4 files, aligning subtitles, exporting clips, or managing the .bak backups, on the local machine or a remote server over SSH.
---

# muxdesk

muxdesk reads video headers with its own parsers and tells you which files a device plays directly. It can then remove, reorder, relabel and re-flag audio and subtitle tracks in batch without re-encoding, keeping a `.bak` copy of every original.

## Choose an interface

- **MCP, `muxdesk mcp`**: preferred when the agent has MCP. A zero-dependency stdio server, no extra install. For a remote server, point the client at `ssh user@server muxdesk mcp` and run everything over SSH; there, set `MUXDESK_ALLOWED_ROOTS` to confine the agent to the media folders it may touch.
- **CLI with `--json`**: when there is no MCP client, or for one-off commands. Every subcommand accepts `--json` and prints runtime errors as JSON on stderr; invalid arguments still show plain usage text and exit 2. Useful flags for large libraries: on `check`, `--only transcode,direct_stream` and `--summary` to keep the list short; `--limit N` works on `scan` and `check`. `--summary` always covers every file, so it ignores `--only` and `--limit`.

## Safe workflow

Follow this order. Preview before you change anything.

1. `muxdesk tools --json` — confirm what is installed (`ffmpeg`, `ffprobe`, `mkvmerge`, `alass`).
2. `muxdesk check <path> --profile <id> --summary --json` (or `muxdesk_check`) — see the verdicts. Drill into the transcode and direct-stream cases with `--only transcode,direct_stream`.
3. Plan: `muxdesk apply <path> ... --dry-run --json` (or `muxdesk_plan`) — read-only, shows every change.
4. Apply: `muxdesk apply <path> ... --yes --json` (or `muxdesk_apply` with `confirm: true`) — keeps `.bak` copies by default.
5. Verify: run `check` again on the same profile.
6. If Jellyfin is in use: `muxdesk jellyfin refresh --json` (or `muxdesk_jellyfin` with `action: "refresh"`).
7. After the user confirms the results are good: `muxdesk backups <path> --prune --yes --json` to free the `.bak` space, or `muxdesk undo <path> --yes --json` to go back.

## Safety rules

- Never pass `--no-backup` unless the user explicitly asks for it. There is no way back then.
- Never mutate without a preview: `--dry-run` (or a `muxdesk_plan` / dry-run MCP call) first, then apply.
- Never print or pass a Jellyfin API key in prompts or arguments. The key is stored once on the host with `muxdesk jellyfin login`; `muxdesk jellyfin status` reports whether it is saved without showing it, and the MCP tools never accept keys.
- On big libraries use `--summary`, `--only` and `--limit` to stay token-efficient; list a single file instead of a folder when you only care about one.
- Scheduled or unattended runs: `--yes` replaces the confirmation prompt. Prefer `--jobs 1` on hard disks.
