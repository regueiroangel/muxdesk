# muxdesk

[Español](README.md)

Find out which videos your server will transcode and clean up their tracks in batch, without losing quality.

Transcoding means compressing the video or audio again while you watch. It uses a lot of CPU and can make playback stutter.

![muxdesk interface with the batch view](assets/screenshots/batch.png)

## The problem

A video stutters or the server's CPU goes to 100 % because the TV cannot play it as it is. Many files come with six audio tracks and the wrong default language. Others have subtitles that are out of sync. Today you have to combine several tools to fix that.

## What you can do

- **See what plays directly.** Pick a device profile and see which files play without changes and which do not, with the reason on each file's details panel. The reasons come from the selected profile.

  ![Details panel with the compatibility reason](assets/screenshots/details.png)

- **Clean tracks in batch.** Remove tracks, change languages and flags, reorder and add external subtitles without re-encoding. You get a preview of every change and, when you apply, a `.bak` copy is kept and you can undo.

- **Line up subtitles with the audio.** Adjust a subtitle's offset on the waveform: drag the subtitle strip or use auto-align. Before saving you see the nearby lines and the offset that will be applied.

  ![Waveform and subtitle panel](assets/screenshots/sync.png)

- **Preview and export a clip.** Open the preview, set the start and end and export the clip. You can copy the tracks as they are or use a preset to change the format or size.

  ![Clip preview and export](assets/screenshots/preview.png)

## Safety

- Nothing changes until you press apply. Before that you see the plan with every change, including with `--dry-run` on the command line. `apply` without `--yes` asks for confirmation.
- The original is only replaced after the new file is checked: it exists, is not empty and has the expected tracks.
- A `.bak` copy is kept next to the original by default. It can be turned off with `--no-backup` or from the interface. In the interface you can undo the last batch.
- If the original changes while the remux is being prepared or just before it is replaced, the operation is refused and the file is left alone.

## Installation and building from source

There are no published binaries or packages. Build from source.

You need Rust 1.99.1, pinned by `rust-toolchain.toml`, and Cargo. `ffmpeg` is needed to apply changes, to preview and to export clips. `mkvmerge` and `alass` are optional; if installed, they are used to remux MKV and for subtitle auto-align.

From the project root:

```bash
cargo build --workspace --release
./target/release/muxdesk-gui
./target/release/muxdesk --help
```

## Command line

The binaries are placed in `target/release/`. If they are not on your `PATH`, use `./target/release/muxdesk`.

`rules/anime-es-gl.toml` and `profiles/example-custom.toml` are examples. Change them or copy their format for your own cases.

```bash
# Show available tools and compatibility profiles
muxdesk tools
muxdesk profiles

# Scan a folder and check compatibility against a profile
muxdesk scan ~/Videos --threads 4
muxdesk check ~/Videos --profile vaapi_modest
muxdesk check ~/Videos --profile ./profiles/example-custom.toml

# Preview the plan without touching anything and then apply it
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml --dry-run
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml
muxdesk apply ~/Videos --rule ./rules/anime-es-gl.toml --yes

# Adjust an external subtitle
muxdesk sync ~/Videos/sintel.mkv ~/Videos/sintel.srt --offset-ms -350 --out ~/Videos/sintel.sync.srt
muxdesk sync ~/Videos/sintel.mkv ~/Videos/sintel.srt --auto --dry-run

# Export a clip
muxdesk clip ~/Videos/sintel.mkv --start 00:00:01 --end 00:00:03 --preset lossless --out ~/Videos/clip.mkv
```

## Speed and size

On an NVMe disk, with 2,000 MKV files already in the system cache, scanning from the command line takes 0.03 s and uses at most 16 MB of memory. The command-line binary is 1.8 MB and the desktop app is about 10 MB.

## Limits

- Tested on Linux (Fedora) only. Windows and macOS have not been tested.
- The `mkvmerge` and `alass` paths have not been tested yet.
- The interface is in Spanish only.
- Compatibility verdicts come from profiles, not from checking the real device. If your TV or player behaves differently, adjust the profile.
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
