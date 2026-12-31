First public version of muxdesk: see which videos your TV, browser, phone or server can play directly, and clean their tracks in batch without re-encoding.

## Downloads

- **Windows:** `muxdesk-0.1.0-windows-x86_64.zip`. Unzip and open `muxdesk-gui.exe`. It is not signed, so SmartScreen may ask first.
- **Linux desktop:** `muxdesk-0.1.0-linux-x86_64.tar.gz`. Unpack and run `./install.sh`.
- **Server or NAS:** `muxdesk-cli-0.1.0-linux-x86_64.tar.gz`, or `aarch64` for ARM64. One static file; guide in `server.md`.

Install `ffmpeg` to apply changes, preview and export clips.

## What it does

- Tells you which files a device plays directly, and why the others need re-encoding.
- Removes tracks, sets languages and defaults, and puts external subtitles inside, for a whole season at once. Keeps a `.bak` and can undo.
- Lines up late subtitles on the waveform.
- Exports clips.
- Refreshes Jellyfin when it finishes.
- Interface in English and Spanish.

## Known limits

- The Windows build passes the automated tests, but nobody has used the desktop app by hand on Windows yet. Reports are welcome.
- It does not convert the video itself: if the codec is the problem, it only tells you.
- There is no macOS build.
