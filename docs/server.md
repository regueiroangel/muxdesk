# muxdesk on a server

The command line is a single static file. It runs on any 64-bit Linux, including Alpine and NAS systems, and needs no desktop.

## Install

```bash
tar xzf muxdesk-cli-0.1.2-linux-x86_64.tar.gz
sudo install -m 755 muxdesk-cli-0.1.2-linux-x86_64/muxdesk /usr/local/bin/
muxdesk tools
```

`scan` and `check` need nothing else. `apply`, `clip` and `sync` need `ffmpeg` — `sync` only for auto-align or internal subtitles, while shifting an external `.srt` or `.ass` with `--offset-ms` works without it. `apply` also works with `mkvmerge` alone for MKV files.

## See what your server has to transcode

```bash
muxdesk check /srv/media                          # a modest server without HEVC decoding
muxdesk check /srv/media --profile generic_tv     # a regular smart TV
muxdesk check /srv/media --profile chrome_web --json > report.json
```

`scan`, `check`, `apply`, `undo` and `backups` accept a single file too, when you only care about one:

```bash
muxdesk check /srv/media/movie.mkv --profile chrome_web
```

`muxdesk profiles` lists the built-in devices. For yours, copy `profiles/example-custom.toml`, edit it and pass its path to `--profile`.

On a big library, filter the verdicts you care about and keep the output short:

```bash
muxdesk check /srv/media --only transcode,direct_stream
muxdesk check /srv/media --summary
muxdesk check /srv/media --fail-on-transcode --summary    # exit code 1 if anything would transcode
```

## Fix what a device cannot play

`muxdesk fix` builds the plan from the verdict of a profile, without re-encoding the video. It adds a converted audio track (AAC or AC3) and keeps the original, swaps image subtitles for a text one — or removes them with `--drop-image-subs` — and moves MKV/WebM to MP4 when no track is lost. Problems that only go away by re-encoding the video, like the codec, the resolution or the bitrate, it only reports.

```bash
muxdesk fix /srv/media --profile vaapi_modest --dry-run
muxdesk fix /srv/media --profile vaapi_modest
```

The original is only replaced after the new file is checked, and a `.bak` copy is kept. When the fix moves a file to MP4, the new file takes a new name (`movie.mp4`) and the old one is the backup (`movie.mkv.bak`); `muxdesk undo` puts it back.

## Clean a library

Look at the plan first. Nothing is written with `--dry-run`.

```bash
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs --dry-run
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs
```

- Every original stays next to the new file as `.bak`, so a cleaned folder takes twice the space until you delete the copies. `--no-backup` skips them, and then there is no way back.
- `muxdesk undo /srv/media/tv` puts the originals back.
- On a hard disk, `--jobs 1` is usually the fastest.
- New files keep the permissions of the original. They keep its owner too when you run muxdesk as that user or as root.

## Keep or free the `.bak` space

`muxdesk backups` lists the copies next to the originals and their metadata files:

```bash
muxdesk backups /srv/media
```

When you are happy with the result and have checked a few files, prune them. With `--dry-run` you see what would go first; only the copies muxdesk made are touched.

```bash
muxdesk backups /srv/media --prune --dry-run
muxdesk backups /srv/media --prune --yes
```

## Refresh Jellyfin

Create a key in Jellyfin (Dashboard, API Keys) and save it once. muxdesk checks it, then stores it readable only by your user.

```bash
muxdesk jellyfin login http://localhost:8096      # asks for the key
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs --yes --jellyfin
```

The URL check before saving uses `curl` for `https://` addresses, so install `curl` if your Jellyfin is behind HTTPS; a plain `http://` on the LAN needs nothing extra.

On a server, set `MUXDESK_CONFIG_DIR` so the saved key lands where the service can read it, not in your home directory. The service runs as `User=media` and the key file is written with mode `0600`, so create the directory owned by that user (mode `0750` or `0700`) and run the login as the same user:

```bash
sudo install -d -o media -g media -m 0750 /etc/muxdesk
sudo -u media MUXDESK_CONFIG_DIR=/etc/muxdesk muxdesk jellyfin login http://localhost:8096
```

Then run the command line with the same variable (the systemd unit below already sets `Environment=MUXDESK_CONFIG_DIR=/etc/muxdesk`). Without it, the key is stored per user in the configuration directory, e.g. `~/.config/muxdesk/jellyfin.toml`.

`muxdesk jellyfin status` shows the saved URL, whether a key is stored and the configured library. It never prints the key.

## See what is playing right now

`muxdesk jellyfin sessions` asks the saved server for the active sessions: the file, the client, why Jellyfin is transcoding it and the verdict muxdesk gives the same file with the profile you choose. It only reads `GET /Sessions` and never writes anything. Jellyfin may see the files at other paths, for example in Docker; tell it where they are on this machine with `--map SERVER_PATH=LOCAL_PATH`, which you can repeat:

```bash
muxdesk jellyfin sessions --profile vaapi_modest
muxdesk jellyfin sessions --map /media=/mnt/media
```

## Run it every night

Files that need no change are skipped, and a subtitle is not added again when the video already has a text one in that language, so it is safe to repeat. `--yes` answers the confirmation, because a scheduled job has no terminal.

With systemd, copy the two units from `packaging/systemd/` in the repository — inside the release archives they live in `systemd/` — and adjust the paths inside:

```bash
sudo cp packaging/systemd/muxdesk-nightly.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now muxdesk-nightly.timer
```

`journalctl -u muxdesk-nightly.service` shows the log. The timer runs at 04:30 with a random delay of up to 15 minutes, and `Persistent=true` catches up if the server was off.

The same in cron, if you prefer:

```cron
30 4 * * * MUXDESK_CONFIG_DIR=/etc/muxdesk /usr/local/bin/muxdesk apply /srv/media/tv --rule /etc/muxdesk/rule.toml --yes --jobs 1 --jellyfin >> "$HOME/muxdesk.log" 2>&1
```

The exit code is 0 when all planned remuxes succeed and 1 when any remux fails. Unreadable files are reported as warnings and left untouched. A file that fails stays as it was.

## Use it from an AI agent

`muxdesk mcp` starts a built-in MCP server on stdio, so an agent can inspect the library and clean it without you typing commands. Nothing extra to install, and it works over SSH:

```bash
ssh user@server muxdesk mcp
```

Point your agent's MCP configuration at that command, or use the CLI with `--json`. When you expose the server over SSH, set `MUXDESK_ALLOWED_ROOTS` to confine the agent to your media folders (see [AI agents](agents.md#built-in-guards)). The full setup snippets for Claude Desktop, Claude Code, Codex, OpenCode and T3 Code, the tool list and the safe workflow are in [AI agents](agents.md).
