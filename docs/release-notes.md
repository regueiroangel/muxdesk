Fixes for servers, agents and the desktop app: a hardened command line, safer outputs, and subtitle sync that now survives any encoding.

## Unreleased

- New command `muxdesk fix`: turns the verdict of a device profile into a lossless plan. It adds a compatible audio track (AAC or AC3) next to the original, swaps image subtitles for a text one (`--drop-image-subs` removes them instead) and moves MKV/WebM to MP4 when no track is lost. What would still need the video re-encoded it only reports. After a move to MP4 the file has a new name and the old one stays as the `.bak`; undo restores it.
- `muxdesk apply --add-audio aac|ac3` adds a converted audio track to a whole folder.
- `muxdesk jellyfin sessions` lists the active playback sessions, Jellyfin's own transcode reasons next to muxdesk's verdict for the same file, with `--map SERVER_PATH=LOCAL_PATH` for servers that see the files at other paths.
- Six built-in device profiles, researched from the makers' documents and the official Jellyfin clients: Apple TV 4K, Chromecast with Google TV 4K, Chromecast 3rd Gen, Fire TV Stick 4K Max, LG webOS TV 4K and Samsung Tizen TV 4K. They are not tested on real devices; the sources, the bitrate limits and the open questions are in `docs/dev/device-profiles.md`.

## Downloads

- **Windows:** `muxdesk-0.1.2-windows-x86_64.zip`. Unzip and open `muxdesk-gui.exe`. It is not signed, so SmartScreen may ask first.
- **Linux desktop:** `muxdesk-0.1.2-linux-x86_64.tar.gz`. Unpack and run `./install.sh`.
- **Server or NAS:** `muxdesk-cli-0.1.2-linux-x86_64.tar.gz`, or `aarch64` for ARM64. One static file; guides in `server.md` and `agents.md`.

Install `ffmpeg` to apply changes, preview and export clips.

## New in 0.1.2

### Servers and agents

- The systemd unit now runs as the user that owns the media and reads the Jellyfin key from `/etc/muxdesk` with `MUXDESK_CONFIG_DIR`, instead of root's home; the Windows app gets the same config-folder lookup fixed.
- The command line hardens the Jellyfin URL, key and header handling, so the saved key is never sent anywhere but the saved server.
- `sync --out` refuses to overwrite a different existing file unless `--overwrite` (`overwrite: true` in MCP) is passed, and only accepts subtitle extensions.
- The MCP server negotiates `protocolVersion`, validates every JSON-RPC message and caps line size, and `MUXDESK_ALLOWED_ROOTS` confines remote agents to the media roots you list.

### Core

- Subtitle sync preserves accents and cue settings in Windows-1252/Latin-1 and UTF-16 files, not only UTF-8.
- Subtitle matching finds the right file in flat folders that hold several shows.
- MP4 fixes: the right default audio track and cover-art parsing.
- Discord long clips respect the 10 MB bitrate budget, and VAAPI exports work with odd dimensions.
- Remux accepts files that are not UTF-8.

### Desktop app

- One job runs at a time, event IDs no longer repeat, and cancelling a scan keeps what it already found.
- Keyboard shortcuts respect open dialogs, and Jellyfin settings use a draft so closing without Save discards edits.
- The preview is faster: it no longer extracts the waveform first.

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
- `packaging/systemd/` has a service and a timer for a nightly cleanup. The archives include them in `systemd/`.

## Known limits

- The Windows build passes the automated tests, but nobody has used the desktop app by hand on Windows yet. Reports are welcome.
- It does not convert the video itself: if the codec is the problem, it only tells you.
- There is no macOS build.
