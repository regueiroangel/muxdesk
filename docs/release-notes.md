Adds a built-in MCP server for AI agents, `--json` across every CLI command, single-file operations, `.bak` backup management, systemd server units, and desktop GUI parity.

## Downloads

- **Windows:** `muxdesk-0.1.1-windows-x86_64.zip`. Unzip and open `muxdesk-gui.exe`. It is not signed, so SmartScreen may ask first.
- **Linux desktop:** `muxdesk-0.1.1-linux-x86_64.tar.gz`. Unpack and run `./install.sh`.
- **Server or NAS:** `muxdesk-cli-0.1.1-linux-x86_64.tar.gz`, or `aarch64` for ARM64. One static file; guides in `server.md` and `agents.md`.

Install `ffmpeg` to apply changes, preview and export clips.

## What it does

- Tells you which files a device plays directly, and why the others need re-encoding.
- Removes tracks, sets languages and defaults, and puts external subtitles inside, for a whole season at once. Keeps a `.bak` and can undo.
- Lines up late subtitles on the waveform.
- Exports clips.
- Refreshes Jellyfin when it finishes.
- Interface in English and Spanish. The desktop app `muxdesk-gui` accepts `--lang <en|es>` and a folder or a single video file to open on start, and its `⋯` menu can restore the originals or clean up the `.bak` copies, including those created by the CLI or AI agents.

## For servers and agents

- `muxdesk mcp` is a built-in MCP server: eleven tools over stdio, no dependencies. An agent can inspect and clean the library from your machine or over SSH (`ssh user@server muxdesk mcp`). Guide in `docs/agents.md`; agent skill in `skills/muxdesk/SKILL.md`.
- Every command accepts `--json`, and `scan`, `check`, `apply`, `undo` and `backups` work on a single file or a whole folder.
- `muxdesk backups` lists the `.bak` copies and prunes them safely.
- `muxdesk check` takes `--only` to filter by verdict, `--summary` to keep the output short, and `--fail-on-transcode` to use it from a script.
- `muxdesk jellyfin status` shows the saved configuration without ever printing the key.
- `packaging/systemd/` has a service and a timer for a nightly cleanup. The archives include them.

## Known limits

- The Windows build passes the automated tests, but nobody has used the desktop app by hand on Windows yet. Reports are welcome.
- It does not convert the video itself: if the codec is the problem, it only tells you.
- There is no macOS build.
