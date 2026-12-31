# What the Rune app must do before `crates/app` goes

Everything a person can see or do in `muxdesk-gui`, one line each: 207 items. `crates/app` is deleted
when every box is ticked, and not before.

- The file and line say where it lives today, from `crates/app/src/`, at commit `10b0d30`.
- _Built_ (84 items) means the code exists in `crates/ui` and `crates/desktop` and works without a
  window. Tick the box only after trying it in a real window on a real folder.
- "New app:" marks a difference on purpose. The box means the new behaviour, as written.
- An item that is dropped gets its box ticked and the reason in its line. Numbers are never reused.

## Start and window

New home: `crates/desktop/src/main.rs`, `crates/desktop/src/options.rs`, `crates/ui/src/shell.rs`.

- [ ] **P-001** `muxdesk-gui [FOLDER or VIDEO]` opens it at start (desktop entry "Open with"). `main.rs:319` _Built._
- [ ] **P-002** `--lang en|es` and `--lang=es` choose the language for this run; an unknown language is ignored. `main.rs:33` _Built._
- [ ] **P-003** After `--` everything is a path; unknown flags never stop the start; only the first path counts; paths may be invalid UTF-8. `main.rs:32` _Built._
- [ ] **P-004** Opening a video opens its folder and selects the video. `state.rs:1132` _Built._
- [ ] **P-005** If a search or filter would hide the video just opened, both are cleared. `state.rs:1019` _Built._
- [ ] **P-006** The window title is translated and follows a language change (main.rs:304). New app: `muxdesk`, the same in both languages. `main.rs:51` _Built._
- [ ] **P-007** App id `muxdesk`, app icon, first size, smallest size. New app: 1280 × 800, down to 400 × 480. `main.rs:326` _Built._
- [ ] **P-008** Drop a folder or a video on the window to open it. `main.rs:94` _Built._
- [ ] **P-009** The window keeps drawing while work runs in the background and is idle otherwise. `main.rs:309` _Built._
- [ ] **P-010** Fixed dark theme. The new app has light, dark and system, and remembers the choice. `ui/mod.rs:211` _Built._

## Keyboard

New home: `shell::on_key` and `on_key` of each screen.

- [ ] **P-011** Ctrl+O opens a folder. `main.rs:99` _Built._
- [ ] **P-012** Ctrl+F goes to the search field (topbar.rs:248). `main.rs:102` _Built._
- [ ] **P-013** F5 and Ctrl+R read the folder again. `main.rs:105` _Built._
- [ ] **P-014** Ctrl+Shift+S opens and closes subtitle sync, not while typing. `main.rs:108`
- [ ] **P-015** Up and Down move the selection and scroll to it, only when no control needs the arrows (main.rs:112). `state.rs:981` _Built._
- [ ] **P-016** Ctrl+A ticks every visible video, not while typing. `main.rs:119` _Built._
- [ ] **P-017** Escape cancels a scan; with none running it clears the search. `main.rs:129` _Built._
- [ ] **P-018** Space opens the preview of the selected video. `main.rs:136` _Built._
- [ ] **P-019** Space belongs to the focused button, field or select first; the table does not count as one. `ui/mod.rs:414` _Built._
- [ ] **P-020** Behind an open dialog no shortcut and no drop reacts. `main.rs:78` _Built._
- [ ] **P-021** I and O in the preview set the start and end of the clip, not while typing. `main.rs:80`
- [ ] **P-022** Escape closes the preview; the other dialogs close themselves with it. `main.rs:86` _Built._

## Folder and scan

New home: `screens/library/mod.rs`, `backend/library.rs`.

- [ ] **P-023** Open folder uses the system folder dialog. `state.rs:1060` _Built._
- [ ] **P-024** Open folder button, with its shortcut in the tooltip. `ui/topbar.rs:41` _Built._
- [ ] **P-025** Path of the open folder, shortened in the middle, whole in a tooltip. `ui/topbar.rs:58` _Built._
- [ ] **P-026** Refresh reads the same folder again. `state.rs:1219` _Built._
- [ ] **P-027** Opening another folder replaces a running scan; late answers of the old one are ignored. `state.rs:1144` _Built._
- [ ] **P-028** A path that does not exist says so and names it. `state.rs:1147` _Built._
- [ ] **P-029** The scan runs in the background, folders inside included, and reuses what the metadata cache knows. `state.rs:1200` _Built._
- [ ] **P-030** First scan: files found, processed and taken from the cache, a progress bar and Cancel. New app: read and found, without the cache count. `ui/table.rs:270` _Built._
- [ ] **P-031** Before the first file is found it says it is looking for files. `ui/table.rs:279` _Built._
- [ ] **P-032** Reading again keeps the table and shows progress in line, with the file being opened and Cancel. `ui/table.rs:401` _Built._
- [ ] **P-033** A cancelled scan keeps the list there was. `state.rs:1244` _Built._
- [ ] **P-034** A file that cannot be read is listed as unverified with the reason. `state.rs:2783` _Built._
- [ ] **P-035** After a scan the selection stays if the file is still there, else the first one. `state.rs:2843` _Built._
- [ ] **P-036** The folder is read again after changes, undo, restore, saved offset, only if it is still the open one. `state.rs:1228`
- [ ] **P-037** After each scan the backups in the folder are listed in the background. `state.rs:1468`
- [ ] **P-038** Nothing open: what the app does, Open folder, "or drop it here". `ui/table.rs:327` _Built._
- [ ] **P-039** A folder without videos says so and offers another one. `ui/table.rs:353` _Built._
- [ ] **P-040** No match for search and filter says so, with a button that clears both. `ui/table.rs:374` _Built._
- [ ] **P-041** Reading a folder is refused while files are being written, with the reason. `state.rs:804`

## Overview and filters

New home: `screens/library/mod.rs`, `screens/library/status_filter.rs`.

- [ ] **P-042** Headline: how many videos play without re-encoding on the chosen device. `ui/table.rs:55` _Built._
- [ ] **P-043** The headline has its own words for a single video, playing or not. `ui/table.rs:42` _Built._
- [ ] **P-044** Device selector with all profiles; the choice judges every file again without reading them. `ui/table.rs:98` _Built._
- [ ] **P-045** The first device is Generic TV. `state.rs:787` _Built._
- [ ] **P-046** Filter by verdict with a count each; choosing the same one again shows all. `ui/table.rs:130` _Built._
- [ ] **P-047** "All" and the total. New: choosing the active verdict again, and the total in the headline. `ui/table.rs:76` _Built._
- [ ] **P-048** A verdict with no videos is not offered. `ui/table.rs:86` _Built._
- [ ] **P-049** Proportion bar of the four verdicts with a tooltip. New: the same control as the filter. `ui/table.rs:181` _Built._
- [ ] **P-050** Search while typing by name, codec and language. `ui/topbar.rs:230` _Built._
- [ ] **P-051** Button to clear the search. `ui/topbar.rs:218`
- [ ] **P-052** Notice when ffmpeg is missing: browsing works, changes do not. `ui/table.rs:221` _Built._

## Table

New home: `screens/library/table.rs`.

- [ ] **P-053** Columns go away as the window narrows: size, length, subtitles, video. New app: audio and subtitles first, then video; under 720 only File and Fix. `ui/table.rs:442` _Built._
- [ ] **P-054** Verdict column: shape, word and colour; tooltip with every reason (ui/mod.rs:264). New app: the reasons are the tooltip of the new Why column. `ui/table.rs:492` _Built._
- [ ] **P-055** File column: name shortened in the middle keeping the episode number (ui/mod.rs:322), whole in a tooltip. `ui/table.rs:498` _Built._
- [ ] **P-056** Length column. `ui/table.rs:504` _Built._
- [ ] **P-057** Size column. `ui/table.rs:511` _Built._
- [ ] **P-058** Video column: codec, resolution, bit depth, HDR (ui/mod.rs:183); "Unreadable" with the reason in a tooltip. New app: codec and resolution; the rest in the details, "unreadable" in Why. `ui/table.rs:518` _Built._
- [ ] **P-059** Audio column: a chip per language, the default one stronger, tooltip with codec, channels and title. New app: plain codes, the same tooltip. `ui/table.rs:736` _Built._
- [ ] **P-060** Subtitles column: a chip per language, separate files outlined, tooltip with codec, image-based, file name. New app: plain codes, the same tooltip. `ui/table.rs:765` _Built._
- [ ] **P-061** "No audio" and "No subtitles" when there are none. New app: an empty cell, "No tracks" in the details. `ui/table.rs:762` _Built._
- [ ] **P-062** Sort by name, length, size, video or verdict, both directions, from the column headers. `state.rs:884` _Built._
- [ ] **P-063** Double-click on a row opens the preview. `ui/table.rs:717` _Built._
- [ ] **P-064** Click on a row selects it. `ui/table.rs:714` _Built._
- [ ] **P-065** Checkbox per row, apart from the selection. `ui/table.rs:723` _Built._
- [ ] **P-066** Select all visible and how many are ticked. `ui/table.rs:830` _Built._
- [ ] **P-067** Clear selection. `ui/table.rs:850` _Built._
- [ ] **P-068** "Clean tracks" opens the cleaning screen for the ticked videos. `ui/table.rs:862` _Built._
- [ ] **P-069** Hint: double-click or Space to preview. `ui/table.rs:875`
- [ ] **P-070** Ticks survive another scan while the file exists. `state.rs:2876` _Built._

## Details

New home: `screens/library/details.rs`.

- [ ] **P-071** With nothing selected it asks to select a video. `ui/detail.rs:20` _Built._
- [ ] **P-072** Whole file name. `ui/detail.rs:44` _Built._
- [ ] **P-073** Container, length and size. `ui/detail.rs:55` _Built._
- [ ] **P-074** Verdict in words with its colour. `ui/detail.rs:234` _Built._
- [ ] **P-075** Every reason, as a sentence. `ui/detail.rs:261` _Built._
- [ ] **P-076** With no reasons: the device supports everything in it. `ui/detail.rs:255` _Built._
- [ ] **P-077** Unreadable: it may be damaged or incomplete, plus the technical reason. `ui/detail.rs:245` _Built._
- [ ] **P-078** Preview button. `ui/detail.rs:73` _Built._
- [ ] **P-079** Sync subtitles button. `ui/detail.rs:87` _Built._
- [ ] **P-080** Video tracks: codec, bit depth, HDR, resolution, frame rate, title. New app: only the first one, without title. `ui/detail.rs:125` _Built._
- [ ] **P-081** Audio tracks: language, codec, channels, title, default, forced. `ui/detail.rs:147` _Built._
- [ ] **P-082** Subtitle tracks inside: language, codec, image-based, title, default, forced. `ui/detail.rs:168` _Built._
- [ ] **P-083** Subtitles in separate files: language and forced; the file name too.. `ui/detail.rs:184` _Built._
- [ ] **P-084** Attached files by name. New app: count, names in a tooltip. `ui/detail.rs:197` _Built._
- [ ] **P-085** Resizable side panel with tabs Details, Clean tracks and Clip. New app: a fixed panel and separate screens. `main.rs:219` _Built._

## Clean tracks

New home: `screens/clean.rs`.

- [ ] **P-086** Languages to keep, audio: one checkbox per language found, with how many videos have it (batch.rs:101). `ui/batch.rs:293`
- [ ] **P-087** Languages to keep, subtitles: the same. `ui/batch.rs:304`
- [ ] **P-088** Counts and languages come from the ticked videos. `ui/batch.rs:28`
- [ ] **P-089** Default audio: a language or "No preference". `ui/batch.rs:317`
- [ ] **P-090** Default subtitles: a language or "No preference". `ui/batch.rs:328`
- [ ] **P-091** Embed matching .srt and .ass files. `ui/batch.rs:365`
- [ ] **P-092** Advanced options are folded away. `ui/batch.rs:381`
- [ ] **P-093** Remove image subtitles (PGS, VobSub). `ui/batch.rs:390`
- [ ] **P-094** Keep a single default track. `ui/batch.rs:404`
- [ ] **P-095** Keep a backup copy (.bak), on at start, and what it is for. `ui/batch.rs:418`
- [ ] **P-096** Rename a language tag: from and to. `ui/batch.rs:434`
- [ ] **P-097** Order of audio languages. `ui/batch.rs:475`
- [ ] **P-098** Order of subtitle languages. `ui/batch.rs:489`
- [ ] **P-099** Language for separate subtitles without a tag. `ui/batch.rs:503`
- [ ] **P-100** Files in parallel, 1 to 4, with the note about SSDs (batch.rs:539). `ui/batch.rs:517`
- [ ] **P-101** Load rule from TOML or JSON; the form takes its values; notices for loaded and failed (state.rs:2723). `state.rs:1089`
- [ ] **P-102** Save rule to TOML, suggested name, notices for saved and failed (state.rs:2737). `state.rs:1106`
- [ ] **P-103** Options of a loaded rule that the form does not show are kept when it is saved. `state.rs:268`

## Review and apply

New home: `screens/plan.rs`.

- [ ] **P-104** What will change, live: per video, one line per change with its kind. `ui/batch.rs:659`
- [ ] **P-105** Nothing ticked: it asks to tick files. `ui/batch.rs:690`
- [ ] **P-106** Ticked but nothing changes: it says what to do. `ui/batch.rs:701`
- [ ] **P-107** Only the first 60 videos at once, with a button for more. `ui/batch.rs:656`
- [ ] **P-108** How many videos stay as they are. `ui/batch.rs:773`
- [ ] **P-109** The plan is worked out again after any change of options, ticks or folder. `state.rs:1255`
- [ ] **P-110** Apply button with the number of files; the button is the only way to write. `ui/batch.rs:945`
- [ ] **P-111** Why Apply is off: tools being looked for, no ffmpeg or mkvmerge, another write running, nothing to change. `ui/batch.rs:839`
- [ ] **P-112** Notice when ffmpeg does the work because mkvmerge is missing. `ui/batch.rs:938`
- [ ] **P-113** Notes next to the button: no re-encoding, and whether there will be a backup. `ui/batch.rs:996`
- [ ] **P-114** Applying without backups asks first, with files and size, in words that say it is final. `ui/batch.rs:198`
- [ ] **P-115** That question is withdrawn if the plan, folder or ticks changed since. `state.rs:1293`
- [ ] **P-116** Progress: file n of m, name, stage, bar for all and bar for the file. `ui/batch.rs:794`
- [ ] **P-117** Cancel an apply safely: the file being written keeps its original. `state.rs:1411`
- [ ] **P-118** Result: done, failed, cancelled. `ui/batch.rs:869`
- [ ] **P-119** List of failed files with the reason. `ui/batch.rs:905`
- [ ] **P-120** Log of the last run per file, shown and hidden. `ui/batch.rs:561`
- [ ] **P-121** Undo the last run from its backups (state.rs:1420). `ui/batch.rs:964`
- [ ] **P-122** After a run with changes, Jellyfin refreshes its library if that is on. `state.rs:2636`
- [ ] **P-123** Notices when a run ends or is cancelled. `state.rs:2902`
- [ ] **P-124** One write at a time: run, undo, offset, clip and scan block each other with a reason each. `state.rs:794`

## Backups

New home: `screens/backups.rs`.

- [ ] **P-125** Restore the backups of the folder, with how many; off with a reason during a write. `ui/topbar.rs:145`
- [ ] **P-126** Delete the backups, with how many and their size; off with a reason during a write. `ui/topbar.rs:160`
- [ ] **P-127** Restoring asks first: how many, size, and that cleaned versions are lost. `ui/topbar.rs:279`
- [ ] **P-128** Deleting asks first: how many, size, and that it is final. `ui/topbar.rs:306`
- [ ] **P-129** A backup whose video is missing is never deleted, and the question says so. `ui/topbar.rs:317`
- [ ] **P-130** Result of an undo or restore: files restored, not restored, first reason. `state.rs:2959`
- [ ] **P-131** Result of deleting: backups, space freed, not deleted, first reason. `state.rs:2989`

## Subtitle sync

New home: `screens/sync.rs`.

- [ ] **P-132** File name and length at the top. `ui/waveform_sync.rs:165`
- [ ] **P-133** Retry loading the waveform and the subtitle. `ui/waveform_sync.rs:188`
- [ ] **P-134** Close, with its shortcut. `ui/waveform_sync.rs:179`
- [ ] **P-135** No video selected: it says so. `ui/waveform_sync.rs:154`
- [ ] **P-136** Choose the audio track; "No audio tracks". `ui/waveform_sync.rs:25`
- [ ] **P-137** Choose the subtitle: inside tracks and separate files, image-based ones marked and not usable. `ui/waveform_sync.rs:73`
- [ ] **P-138** A sensible subtitle is chosen by itself. `state.rs:417`
- [ ] **P-139** Waveform progress and cancel; what is read so far stays (state.rs:1588). `ui/waveform_sync.rs:239`
- [ ] **P-140** A waveform read before opens at once from the cache. `state.rs:1838`
- [ ] **P-141** "Loading subtitle". `ui/waveform_sync.rs:269`
- [ ] **P-142** Waveform error and subtitle error, each with its text. `ui/waveform_sync.rs:277`
- [ ] **P-143** One line on how to use it. `ui/waveform_sync.rs:299`
- [ ] **P-144** Waveform with subtitle lines over it and in a strip under it, with their text. `ui/waveform_sync.rs:634`
- [ ] **P-145** Time ruler that follows the zoom. `ui/waveform_sync.rs:1004`
- [ ] **P-146** Wheel zooms at the pointer. `ui/waveform_sync.rs:663`
- [ ] **P-147** Dragging the waveform moves in time. `ui/waveform_sync.rs:711`
- [ ] **P-148** Dragging the strip, or Shift and drag, changes the offset. `ui/waveform_sync.rs:687`
- [ ] **P-149** A click puts the cursor at that moment. `ui/waveform_sync.rs:723`
- [ ] **P-150** Offset field in milliseconds, up to one hour either way. `ui/waveform_sync.rs:317`
- [ ] **P-151** Buttons for ±50 and ±500 ms. `ui/waveform_sync.rs:342`
- [ ] **P-152** Reset the offset to 0. `ui/waveform_sync.rs:358`
- [ ] **P-153** Zoom slider with its value. `ui/waveform_sync.rs:370`
- [ ] **P-154** Align automatically; why it is off. `ui/waveform_sync.rs:403`
- [ ] **P-155** Note that it is better with alass when alass is missing. `ui/waveform_sync.rs:478`
- [ ] **P-156** Proposal: offset, confidence, method, notes; Accept or Discard. `ui/waveform_sync.rs:491`
- [ ] **P-157** An accepted proposal still has to be saved. `ui/waveform_sync.rs:525`
- [ ] **P-158** Alignment error and result of the last save. `ui/waveform_sync.rs:536`
- [ ] **P-159** "Save +250 ms offset": the button names the offset; why it is off. `ui/waveform_sync.rs:429`
- [ ] **P-160** An inside track is saved without re-encoding, with a backup. `state.rs:2029`
- [ ] **P-161** A separate file is saved with a .bak copy; the result names it. `state.rs:2080`
- [ ] **P-162** Lines near the cursor with the offset on; a click goes to one; loading and none have their text. `ui/waveform_sync.rs:563`
- [ ] **P-163** Each video starts from zero: offset, proposal, cursor and results do not carry over. `state.rs:1612`
- [ ] **P-164** Closed, it lets go of its memory. `state.rs:1649`

## Preview

New home: `screens/preview.rs`.

- [ ] **P-165** Dialog with the file name, current moment and length. `ui/preview_modal.rs:69`
- [ ] **P-166** Video frame, whole and in proportion. `ui/preview_modal.rs:118`
- [ ] **P-167** Texts while the frame comes and when tools are being looked for. `ui/preview_modal.rs:110`
- [ ] **P-168** Error when there is no frame; when only the last one failed the old one stays with a note (preview_modal.rs:231). `ui/preview_modal.rs:163`
- [ ] **P-169** Subtitle over the picture, with the offset being tried. `ui/preview_modal.rs:201`
- [ ] **P-170** Timeline to any moment; frames are asked for one at a time after a short pause (state.rs:2188). `ui/preview_modal.rs:243`
- [ ] **P-171** Buttons for 5 and 1 seconds back and forward. `ui/preview_modal.rs:271`
- [ ] **P-172** Listen to 3 seconds with the chosen audio, in an outside player; needs ffmpeg, says so. `ui/preview_modal.rs:288`
- [ ] **P-173** Notices when the sound is being prepared, ends or fails. `state.rs:2296`
- [ ] **P-174** Choose audio and subtitle there. `ui/preview_modal.rs:334`
- [ ] **P-175** Start and End marks with their shortcut in the tooltip. `ui/preview_modal.rs:356`
- [ ] **P-176** Marked range and its length. `ui/preview_modal.rs:413`
- [ ] **P-177** "Export clip" goes to the clip screen with the range. `ui/preview_modal.rs:420`

## Clip

New home: `screens/clip.rs`.

- [ ] **P-178** No video selected: it says so. `ui/clips.rs:46`
- [ ] **P-179** Name and length of the video, or unknown length. `ui/clips.rs:66`
- [ ] **P-180** Start and end as text; bad times and an end before the start are explained (state.rs:2396). `ui/clips.rs:85`
- [ ] **P-181** Length of the clip. `ui/clips.rs:121`
- [ ] **P-182** Audio track, or automatic. `ui/clips.rs:147`
- [ ] **P-183** Format with one line on each: copy, Discord, vertical, compatible. `ui/clips.rs:192`
- [ ] **P-184** Estimated bitrate for Discord, or that the range is needed. `ui/clips.rs:233`
- [ ] **P-185** File to write, editable; suggested from video and format (state.rs:2355); suggest again. `ui/clips.rs:255`
- [ ] **P-186** Export, with progress, stage and cancel (state.rs:2509). `ui/clips.rs:293`
- [ ] **P-187** Why Export is off: no ffmpeg, bad range, no path, another write. `ui/clips.rs:320`
- [ ] **P-188** Result: path, size and length; cancelled; or error with technical details. `ui/clips.rs:343`

## Jellyfin

New home: `screens/jellyfin.rs`, opened from Settings.

- [ ] **P-189** Opens from the menu. `ui/topbar.rs:179`
- [ ] **P-190** Refresh the library after each run, on or off. `ui/clips.rs:454`
- [ ] **P-191** Server address. `ui/clips.rs:482`
- [ ] **P-192** API key, hidden, with a button to show it. `ui/clips.rs:499`
- [ ] **P-193** Library ID, optional; empty means the whole library. `ui/clips.rs:524`
- [ ] **P-194** Save, with notices. `ui/clips.rs:535`
- [ ] **P-195** Test connection, says it is testing and the result (state.rs:2575). `ui/clips.rs:543`
- [ ] **P-196** Refresh now, says it is refreshing and the result; an empty address is refused (state.rs:2600). `ui/clips.rs:553`
- [ ] **P-197** Where the key is kept. `ui/clips.rs:581`
- [ ] **P-198** Test and refresh use what is typed, not only what is saved. `state.rs:2579`

## Settings and what is remembered

New home: `screens/settings.rs`, `backend/settings.rs`.

- [ ] **P-199** English or Español from the menu, the current one marked. `ui/topbar.rs:187` _Built._
- [ ] **P-200** A language change writes verdicts, profiles and plans again and is remembered in the shared language file. `state.rs:858` _Built._
- [ ] **P-201** Add a device profile from TOML or JSON; it is chosen at once; notices for loaded and failed (state.rs:2705). `state.rs:1072`
- [ ] **P-202** Jellyfin settings are kept in `jellyfin.toml`. `state.rs:2543`
- [ ] **P-203** Remembered between runs: metadata cache. `state.rs:1200` _Built._
- [ ] **P-204** Remembered between runs: waveforms. `state.rs:1838`
- [ ] **P-205** Not remembered: device, sort, filters, folder, ticks. New app: remembers device, grouping, theme and folder. `state.rs:626` _Built._
- [ ] **P-206** Tools (ffmpeg, ffprobe, mkvmerge, alass) are looked for at start without holding the window. `state.rs:626` _Built._

## Notices

New home: `crates/ui/src/shell.rs`, `crates/ui/src/state.rs`.

- [ ] **P-207** Notices stack in a corner, success or error, and go away by themselves. New app: errors stay until closed. `main.rs:149` _Built._
