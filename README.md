# muxdesk

<img src="assets/icon/muxdesk.svg" width="96" align="right" alt="">

[Español](README.es.md)

Find out which videos your server will transcode and clean up their tracks in batch, without losing quality.

Transcoding means compressing the video or audio again while you watch. It uses a lot of CPU and can make playback stutter.

![muxdesk interface with the batch view](assets/screenshots/batch.png)

## The problem

A video stutters or the server's CPU goes to 100 % because the TV cannot play it as it is. Many files come with six audio tracks and the wrong default language. Others have subtitles that are out of sync. Today you have to combine several tools to fix that.

## What you can do

- **See what plays directly.** Pick a device profile and see which files play without changes and which do not, with the reason on each file's details panel. The reasons come from the selected profile.

  ![Details panel with the compatibility reason](assets/screenshots/details.png)

- **Clean tracks in batch.** Remove tracks, change languages and flags, reorder and add external subtitles without re-encoding. You get a preview of every change and, when you apply, a `.bak` copy is kept and you can undo.

- **Fix what the verdict can fix.** `muxdesk fix` turns the verdict into a plan: it adds an audio track the device plays (AAC or AC3) next to the original, swaps image subtitles for a text one when there is one in the file or next to it, and moves MKV/WebM to MP4 when no track is lost. What would need the video re-encoded, it only reports.

- **Line up subtitles with the audio.** Adjust a subtitle's offset on the waveform: drag the subtitle strip or use auto-align. Before saving you see the nearby lines and the offset that will be applied.

  ![Waveform and subtitle panel](assets/screenshots/sync.png)

- **Preview and export a clip.** Open the preview, set the start and end and export the clip. You can copy the tracks as they are or use a preset to change the format or size.

  ![Clip preview and export](assets/screenshots/preview.png)

## Safety

- Nothing changes until you press apply. Before that you see the plan with every change, including with `--dry-run` on the command line. `apply` without `--yes` asks for confirmation.
- The original is only replaced after the new file is checked: it exists, is not empty and has the expected tracks.
- A `.bak` copy is kept next to the original by default. It can be turned off with `--no-backup` or from the interface. Undo the last batch from the interface, or any batch with `muxdesk undo`; the `⋯` menu also restores the originals or frees the space taken by the `.bak` copies, including those left by the CLI or an AI agent.
- If the original changes while the remux is being prepared or just before it is replaced, the operation is refused and the file is left alone.

## Install

Download from [Releases](https://github.com/regueiroangel/muxdesk/releases).

| File | For |
| --- | --- |
| `muxdesk-0.1.2-windows-x86_64.zip` | Windows 10/11: desktop app and command line |
| `muxdesk-0.1.2-linux-x86_64.tar.gz` | Linux: desktop app and command line (glibc 2.35 or later) |
| `muxdesk-cli-0.1.2-linux-x86_64.tar.gz` | Servers and NAS: command line only, static, no dependencies |
| `muxdesk-cli-0.1.2-linux-aarch64.tar.gz` | The same for ARM64 (Raspberry Pi 4/5 with a 64-bit system, ARM NAS) |

- **Windows:** unzip and open `muxdesk-gui.exe`. The program is not signed, so SmartScreen may ask before the first start.
- **Linux:** unpack and run `./install.sh`. It installs for your user in `~/.local`; `./install.sh --uninstall` removes it.
- **Server:** unpack and copy `muxdesk` to a folder on your `PATH`. See [muxdesk on a server](docs/server.md).

Looking and checking need nothing else. To apply changes, preview and export clips, install `ffmpeg` (Windows: `winget install Gyan.FFmpeg`). `mkvmerge` and `alass` are optional: if installed, they are used to remux MKV and to align subtitles.

The interface follows the system language, English or Spanish. Change it from the ⋯ menu, with `--lang` on the command line or with `MUXDESK_LANG`. The desktop app `muxdesk-gui` also accepts `--lang en|es` and a folder or a single video file to open on start.

### Build from source

You need Rust 1.99.1, pinned by `rust-toolchain.toml`.

```bash
cargo build --workspace --release
./target/release/muxdesk-gui
./target/release/muxdesk --help
```

## Command line

`rules/anime-es-gl.toml` and `profiles/example-custom.toml` are examples. Change them or copy their format for your own cases.

```bash
# Show available tools and compatibility profiles
muxdesk tools
muxdesk profiles

# Scan a folder, or a single file, and check compatibility against a profile
muxdesk scan ~/Videos --threads 4
muxdesk check ~/Videos --profile vaapi_modest
muxdesk check ~/Videos --profile ./profiles/example-custom.toml
muxdesk check ~/Videos/movie.mkv --profile chrome_web

# On a big library, keep the output to the verdicts you care about
muxdesk check ~/Videos --only transcode,direct_stream --limit 20
muxdesk check ~/Videos --summary
muxdesk check ~/Videos --fail-on-transcode --summary   # exit code 1 if anything would transcode

# Remove image subtitles, put the matching .srt inside and keep two audio languages
muxdesk apply ~/Videos --drop-image-subs --embed-subs --keep-audio en,es --dry-run
muxdesk apply ~/Videos --drop-image-subs --embed-subs --keep-audio en,es

# A plan from the verdict of a profile, fixing what can be fixed without re-encoding
muxdesk fix ~/Videos/movie.mkv --profile apple_tv_4k --dry-run
muxdesk fix ~/Videos --profile apple_tv_4k

# Add a converted audio track (aac or ac3) next to the original one, for a whole folder
muxdesk apply ~/Videos --add-audio aac --dry-run
muxdesk apply ~/Videos --add-audio aac

# What Jellyfin is playing right now and why it transcodes it
muxdesk jellyfin sessions
muxdesk jellyfin sessions --map /media=/mnt/media

# Put the originals back
muxdesk undo ~/Videos

# List the .bak copies and prune them when you no longer need them
muxdesk backups ~/Videos
muxdesk backups ~/Videos --prune --dry-run
muxdesk backups ~/Videos --prune --yes

# The same with a rule file
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml --dry-run
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml --yes

# Adjust an external subtitle
muxdesk sync ~/Videos/sintel.mkv ~/Videos/sintel.srt --offset-ms -350 --out ~/Videos/sintel.sync.srt
muxdesk sync ~/Videos/sintel.mkv ~/Videos/sintel.srt --auto --dry-run

# Export a clip
muxdesk clip ~/Videos/sintel.mkv --start 00:00:01 --end 00:00:03 --preset lossless --out ~/Videos/clip.mkv
```

Every command accepts `--json`, so scripts and agents can read the output. `muxdesk jellyfin status` shows the saved configuration without printing the key, and `muxdesk jellyfin sessions` shows what the server is playing right now: Jellyfin's own transcode reasons next to the verdict muxdesk gives the same file. When Jellyfin runs in Docker or on another machine, `--map SERVER_PATH=LOCAL_PATH` tells it where the file lives on your side.

## AI agents and MCP

`muxdesk mcp` starts a built-in MCP server on stdio: eleven tools, no dependencies, nothing to install. An agent can point at your machine or, over SSH, at your server:

```json
{ "mcpServers": { "muxdesk": { "command": "muxdesk", "args": ["mcp"] } } }
```

Remote: `"command": "ssh", "args": ["user@server", "muxdesk", "mcp"]`.

Apply is dry-run by default and only changes files when the agent confirms. Setup snippets for Claude Desktop, Claude Code, Codex, OpenCode and T3 Code, the tool table and the safe workflow are in [muxdesk for AI agents](docs/agents.md), and there is an Agent Skill ready to install at `skills/muxdesk/SKILL.md`.

The desktop app is still there whenever you want it: visual inspection of a library, dragging the subtitle offset on the waveform or exporting a quick clip are easier by eye.

## Speed

muxdesk reads only the headers of each file, with its own MKV and MP4 parsers, instead of starting `ffprobe` once per video.

187 real videos (337 GB) on a home server: Intel i3-3110M from 2012, 4 threads, hard disk.

| Read every file | muxdesk | `ffprobe`, one by one | `ffprobe`, 4 at a time |
| --- | --- | --- | --- |
| Already in the system cache | **0.03 s** | 28 s | 13 s |
| First read from the hard disk | **8 s** | 38 s | 18 s |

Cleaning is a stream copy, so the disk sets the pace: removing the image subtitle and adding the text one in 8 episodes of 2 GB (16 GB) took 2 minutes on a laptop with an NVMe disk.

The command line is one 2 MB file and the desktop app takes about 10 MB. Measure your own library with `muxdesk bench <folder>`.

## Limits

- The Windows build passes the automated tests on Windows, but the desktop app has been used by hand only on Linux (Fedora). There is no macOS build.
- Alignment through `alass` has not been tested yet.
- Compatibility verdicts come from profiles, not from checking the real device. If your TV or player behaves differently, adjust the profile.
- The device profiles are built from the makers' own documents and the official Jellyfin clients, with every value traced to its source in [the device profile notes](docs/dev/device-profiles.md). They have not been tested on real devices. The bitrate limit is a maximum the maker documents, compared against the average bitrate of the file, so a file can still have peaks above it.
- If the video itself is the problem, for example 10-bit HEVC on a device that does not support it, muxdesk tells you but does not convert it. It can remove or change the audio and subtitle tracks that force transcoding.
- It is not a player and does not repair damaged files. It only re-encodes when you export a clip in a format that needs it.

## Workspace, tests and license

```text
crates/core   engine: scanning, profiles, rules and remux
crates/cli    command-line binary (muxdesk)
crates/app    desktop application (muxdesk-gui)
```

Tests:

```bash
cargo test --workspace
```

License: MIT. See [LICENSE](LICENSE).
