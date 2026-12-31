# muxdesk on a server

The command line is a single static file. It runs on any 64-bit Linux, including Alpine and NAS systems, and needs no desktop.

## Install

```bash
tar xzf muxdesk-cli-0.1.0-linux-x86_64.tar.gz
sudo install -m 755 muxdesk-cli-0.1.0-linux-x86_64/muxdesk /usr/local/bin/
muxdesk tools
```

`scan` and `check` need nothing else. `apply`, `sync` and `clip` need `ffmpeg`; `apply` also works with `mkvmerge` alone for MKV files.

## See what your server has to transcode

```bash
muxdesk check /srv/media                          # a modest server without HEVC decoding
muxdesk check /srv/media --profile generic_tv     # a regular smart TV
muxdesk check /srv/media --profile chrome_web --json > report.json
```

`muxdesk profiles` lists the built-in devices. For yours, copy `profiles/example-custom.toml`, edit it and pass its path to `--profile`.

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

## Refresh Jellyfin

Create a key in Jellyfin (Dashboard, API Keys) and save it once. muxdesk checks it, then stores it readable only by your user.

```bash
muxdesk jellyfin login http://localhost:8096      # asks for the key
muxdesk apply /srv/media/tv --drop-image-subs --embed-subs --yes --jellyfin
```

## Run it every night

Files that need no change are skipped, and a subtitle is not added again when the video already has a text one in that language, so it is safe to repeat. `--yes` answers the confirmation, because a scheduled job has no terminal.

```cron
30 4 * * * /usr/local/bin/muxdesk apply /srv/media/tv --rule /etc/muxdesk/rule.toml --yes --jobs 1 --jellyfin >> "$HOME/muxdesk.log" 2>&1
```

The exit code is 0 when everything went well and 1 when any file failed. A file that fails stays as it was.
