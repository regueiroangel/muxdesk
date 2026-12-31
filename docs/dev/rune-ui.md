# muxdesk on Rune: design

For the person who runs a media server at home. They come with one question: *which of my videos
will make the server sweat, why, and can I fix it?* The library answers it in one screen. Everything
else opens from a video and comes back to it.

Read with [rune-howto.md](rune-howto.md) (how to build a screen) and
[rune-parity.md](rune-parity.md) (what must exist before `crates/app` goes).

## The idea

A video file is a stack: a picture, a sound and a text, inside a box. The app icon already draws it.
Here it does work:

- **The stack** is the picture of every "why": three bars with the guilty one lit in its colour, or
  the box lit when the container is to blame. One glance down the column says "it is always the
  audio".
- **The same three colours** mark tracks in the details, changes in a plan, and lanes in sync. They
  mean *layer* and nothing else.
- Everything around them is grey, like an editing room. Purple is only for the action a screen is
  about. Green, amber and red are only verdicts.

No cards inside cards, no icons that repeat a word, no capitals for labels, no motion except what
answers a click.

## Tokens

All in `crates/ui/src/theme.rs`. A colour anywhere else is a mistake.

| Use | Light | Dark |
| --- | --- | --- |
| Page | `#dfe1e5` | `#26282d` |
| Panel | `#f3f4f6` | `#32353b` |
| Top bar, wells | `#e7e9ec` | `#292b30` |
| Dialog, menu | `#fbfbfc` | `#393c43` |
| Text, muted, faint | `#1f2227` `#50565f` `#686e78` | `#f1f0ee` `#b8bbc2` `#9a9ea7` |
| Main action | `#6a3fd0` | `#7f56e0` |
| Video, audio, subtitles | `#9141ac` `#1c71d8` `#b58900` | `#c878d4` `#62a0ea` `#f6d32d` |

| Verdict | Shape | Light | Dark |
| --- | --- | --- | --- |
| Direct | disc | `#2b8a4b` | `#6fcf97` |
| Light conversion | diamond | `#c27c00` | `#ecb85a` |
| Transcode | square | `#cb3a30` | `#ff8f86` |
| Unverified | broken ring | `#747a84` | `#a6a9b0` |

- **A verdict is always shape and word**; colour only helps. Where there is no room for the word, it
  is in the label for screen readers and in the tooltip.
- **Type:** Inter, from Rune. Headline 20/27 semibold (17/23 narrow), one per page. Names 14 medium.
  Everything else 13; second lines and technical text 12. Columns of numbers use equal-width digits
  (`theme::digits`).
- **Space:** 4, 8, 12, 16, 24 (`theme::space`). Corners: 10 panel, 6 control, 4 small.
- **Rows:** 34 high; 54 with two lines when narrow. Controls 32, in rows 26.
- Tests in `theme.rs` fail if text or a track colour loses contrast in either theme.

### Width

| Width | Layout |
| --- | --- |
| under 720 (`room.narrow()`) | One column. Table with File and Fix. Details take the place of the list. |
| 720 to 1079 | Full table. Details still take the place of the list. |
| 1080 and up (`room.wide()`) | Details at the side, 340 wide. |
| 1440, 1700 | The table adds the video column, then languages. |

Smallest window 400 × 480. A screen decides from `Room`, never from pixels of its own.

### Keyboard and focus

- Tab goes through controls in reading order. The focus ring is the kit's; never hide it.
- The table is one stop: arrows move, Return or Space opens the preview, Left and Right close and
  open a group.
- A focused control gets its keys first, then the dialog, then `shell::on_key`, then the screen.
- Escape undoes the last thing that hides something: menu, dialog, details, search, filter.
- Dialogs trap focus and give it back. Nothing behind them reacts.

| Key | Does |
| --- | --- |
| Ctrl+O | Open a folder |
| Ctrl+F | Search |
| Ctrl+R, F5 | Read the folder again |
| Ctrl+A | Tick every video on show |
| Ctrl+1 to 4 | Library, Clean tracks, Backups, Settings |
| Space | Preview the selected video |
| Ctrl+Shift+S | Sync the selected video, and back to the library |
| Left, Right | On the sync screen, the offset by 50 ms, with Shift by 500. On the sound, the moment by 1 s, with Shift by 10 s. In the preview, the moment by 1 s, with Shift by 5 s |
| +, − | Zoom of the time line |
| I, O | Start and end of the clip, in the preview |

### Words

- Plain English and Spanish, written together at the place of use: `s.t("Fix", "Arreglar")`. Neither
  is a translation of the other: each says it as a person would.
- Short sentences. Say what happened and what to do next. No "please", no "sorry", no "oops".
- A button says what happens: "Apply to 6 files", not "OK". The word stays the same all the way:
  *Fix*, *Fix 6*, *Fixed 6 files*.
- Spanish runs about a third longer. Every screen gets a narrow Spanish picture before it is done.
- Technical text (paths, tool output) goes under the sentence, smaller, never instead of it.
- Count with `lang.n`. Write sizes and times with `format`: Spanish uses a decimal comma.

## Shell

```
+----------------------------------------------------------------------------------+
| ≡  [Library] Clean tracks  Backups  Settings      Writing files 3 / 6 ▓▓░ Cancel ⋯ |
+----------------------------------------------------------------------------------+
| page                                                                             |
|                                                                    [notice   ×]  |
+----------------------------------------------------------------------------------+
narrow: no mark; the running job goes to a second line under the tabs
```

- Four sections. Review changes, Sync and Clip are pages opened from a video, with a way back; the
  Library tab stays lit. Preview, Jellyfin and Choose a folder are dialogs.
- **One place for running work.** Any job shows here with progress and Cancel, wherever the person
  goes. A screen may show it too, larger.
- `⋯` has read again, theme and language: things a person changes while looking at the list.
- **Notices** say what ended while the person may be elsewhere. Success leaves after 5 seconds; an
  error stays until closed. Never a notice for something visible on the page.

## Library

```
7 of 25 videos play directly on [Living room TV v]            | Harbour Lights - S02E03.mkv
+------------+-------------+----------------------+--------+  | MKV  H.264 1080p  44:11  1.6 GB
| ● 7 Direct | ◆ 5 Light   | ■ 11 Transcode       | ◌ 2    |  | +--------------------------+
+▔▔▔▔▔▔▔▔▔▔▔▔+▔▔▔▔▔▔▔▔▔▔▔▔▔+▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔+▔▔▔▔▔▔▔▔+  | | ■ Transcode              |
[Open folder] /srv/media/Video ⟳  [Search   ] [Series|Folder|–]| | ≡ PGS subtitles are images|
File                     Verdict       Why                Fix  | |   The Spanish subtitle…  |
v □ Harbour Lights  ●6 ◆5 ■1                          [Fix 6]  | | ≡ DTS 5.1 not supported  |
    □ S01E01 Low Tide    ● Direct                              | | [   See how to fix it   ]|
    □ S02E01 Low Tide    ◆ Light conv. ≡ DTS 5.1 not…  [Fix]   | +--------------------------+
v □ Kumo no Machi   ■8  ≡ H.264 10-bit not supported           | Playing now on Google TV
    □ S01E01             ■ Transcode   ≡ H.264 10-bit… No fix  | Jellyfin says: ■ Transcode
□ Select all                                                   | [Preview] [Sync] [Cut a clip]
                                                               | ▌Video  ▌Audio  ▌Subtitles
```

```
narrow (480)
7 of 25 videos play directly on
[Living room TV        v]
| ● 7    | ◆ 5       | ■ 11        | ◌ 2       |
| Direct | Light c…  | Transcode   | Unverified|
[Open folder] /srv/media/Video ⟳
[Search        ] [Series|Folder|No groups]
File                                      Fix
 □ S02E01  Low Tide
   ◆ DTS 5.1 not supported               [Fix]
□ Select all                          [Details]
```

**The headline is the answer and its question.** The device is part of the sentence because every
verdict depends on it.

**One control for counts and filter.** The four segments are the counts, the proportion bar and the
filter at once. Choosing one shows only those and greys the others; choosing it again shows all.
Counts follow the search but not the filter, so there is always a way out. A verdict with no videos in
the library has no segment.

**Why** is one line: the stack, the worst reason, and "+1" when there are more. The rest is in the
tooltip and in the details. The words come from a code (`why.rs`), so they fit the column in both
languages; the long sentence comes from `muxdesk-core`.

**Fix** never writes. It asks for a plan and opens Review changes. It is on the row, on the group
("Fix 6": how many of them have a fix), on the ticked videos and in the details.

| Verdict | Fix column | Details |
| --- | --- | --- |
| Direct | empty | Nothing to do |
| Only container, audio or subtitles in the way | **Fix** | "See how to fix it" |
| The picture itself | "No fix" | It would have to be re-encoded and lose quality; another device or another copy |
| Details missing | "No fix" | The file does not say enough; try it on the device |
| Cannot be read | "No fix" | Copy or download it again |

**Groups** by series (from the file name, or the folder when the name has only the number), by folder,
or none; remembered. A group row says its name, its verdict counts, the reason when at least half
of it shares one, and its Fix. Inside a series a row says "S02E03  Fog Signal", not the file name. Videos of
no series come last, under "Films and other videos". Sorting orders videos inside each group.

**Selecting and ticking differ.** Selecting shows details. Ticking collects videos for Fix and Clean
tracks, and survives filters and another scan.

**Jellyfin's own reasons** stand right under our verdict, when that video is playing now: "Playing now
on Google TV / Jellyfin says: Transcode" and its reasons. Ours is what should happen; theirs is what
does. They are never mixed. Without Jellyfin there is nothing there.

| State | Shows |
| --- | --- |
| Nothing open | "Open your videos", what the app does, **Open folder** |
| Reading, first time | Count, bar, current file, Cancel |
| Reading again | The old list stays; progress in the top bar |
| No videos in it | Which types it looks for, the folder, **Open folder** |
| No match | What search looks at, "Show all videos" |
| Error | What happened, the technical line, Try again, **Open folder** |
| No ffmpeg | One line over the table: looking works, changing does not |

## Details

At the side when wide, instead of the list otherwise. In this order: name and facts, verdict with
every reason and the way out, Jellyfin, actions, tracks by layer. Built.

## Review changes

The only door to writing. Fix, Clean tracks and Save offset all end here.

```
< Back to the library
Fix 6 videos for Living room TV
Nothing is re-encoded except audio. Needs 2.1 GB free while it works.
+-----------------------------------------------------------------------+
| Harbour Lights - S02E03 - Fog Signal.mkv        ■ Transcode  to ● Direct |
|   ▌+ Add      AAC 5.1 from the DTS 5.1 track                              |
|   ▌~ Change   Spanish PGS subtitle: off by default                       |
| Harbour Lights - S02E04 - …                     ◆ Light      to ● Direct |
|   ▌+ Add      AAC 5.1 from the DTS 5.1 track                              |
+-----------------------------------------------------------------------+
2 more videos stay as they are.
[x] Keep the originals as .bak     Files at once [1 v]     [Apply to 6 files]
```

```
narrow: verdict change under the name; the bar at the bottom in two lines, Apply full width
```

- Each change: sign and word (+ Add, – Remove, ~ Change, ↕ Reorder), layer colour, one sentence.
- Without backups, Apply asks once more: how many files, how much, and that it is final. The button is
  "Apply and delete originals", and Cancel has the focus.
- Any change of files, options or folder makes a new plan. `PlanOutdated` from the backend: say so,
  ask again by itself, and let the person look again.
- While it writes: same list, each video with waiting, bar, done or failed. Cancel finishes safely.
- After: "Fixed 5 of 6 files", failed ones first with their reason and "View log", **Undo** when there
  are backups, "Back to the library".

| State | Shows |
| --- | --- |
| Loading | "Working out the changes" |
| Empty | "Nothing to change", way back |
| Error | "There is no plan to show", why |
| Missing tool | The plan, Apply off, which program and what for |
| Busy | The plan, Apply off, what is running |

## Clean tracks

Choose what stays; see the effect at once. The left side is the rule, the right side the plan's list
from Review changes, live.

```
Clean tracks in 12 ticked videos                 [Load rule] [Save rule]
▌Audio to keep                 | What will change in 9 videos
  [x] Spanish   12 of 12       |  Harbour Lights - S01E01.mkv
  [x] English   11 of 12       |    ▌– Remove  French AC-3 2.0
  [ ] French     4 of 12       |    ▌~ Change  Spanish becomes the default
  Default [Spanish v]          |  …
▌Subtitles to keep             |
  [x] Spanish …                |
  Default [No preference v]    |
> More options                 | 3 videos stay as they are.
                                            [Review 9 files]
narrow: rule first, "What will change" under it, button fixed at the bottom
```

- More options: image subtitles, one default only, embed separate files and their language, rename a
  language, order of languages.
- It works on the ticked videos. None ticked: "Tick videos in the library first" and a button there.
- "Review 9 files" opens Review changes with this plan. There is no second Apply.
- States: nothing ticked; working out (keep the old list, muted); nothing would change ("Untick a
  language or choose a default"); error.

## Backups

```
4 originals kept, 5.9 GB
[Restore 2] [Delete 2]                                       [Search      ]
□ Video                           Made            Size
■ Harbour Lights - S01E01.mkv     3 Oct, 21:40    1.4 GB
□ Harbour Lights - S01E04.mkv     3 Oct, 21:52    1.7 GB   an older copy, only to delete
narrow: date and size on a second line
```

- Both actions ask first, with count and size. Restore: "The cleaned versions are lost." Delete: "This
  is final", danger button, Cancel focused.
- Empty: "No originals kept" and when they appear. Loading: "Looking for backups". Error: as always.
- Afterwards: a notice with how many and how much space, failures listed on the page.

## Settings

One column, 640 wide at most, five groups with a heading each. A change is saved at once.

```
Devices      Living room TV   (built in)
             My projector     from a file            [Remove]
             [Add from a file]
Look         Theme [System|Light|Dark]   Language [English|Español]
Jellyfin     Attic, http://192.0.2.10:8096           [Change]
Programs     ffmpeg found   mkvmerge found   alass not found: alignment is rougher
About        Version, licence, where settings are kept
```

### Jellyfin

A dialog. Address, API key (hidden, Show), library (optional), "Refresh the library after changes".
Test connection answers in place: "Connected to Attic", or why not. Save, Cancel. Refresh now lives in
Settings next to Change.

## Sync subtitles

The whole window, because it is one long look at one thing.

```
< Back   Harbour Lights - S02E03.mkv      Audio [English v]  Subtitle [Spanish SRT v]
+-------------------------------------------+  Lines near 12:04
|                                           |   12:01  Did you hear that?
|              video frame                  |  >12:04  It came from the lighthouse.
|                                           |   12:09  Nobody has been up there…
|     It came from the lighthouse.          |
+-------------------------------------------+  Offset [ +740 ] ms
  12:00      12:02      12:04      12:06       [-500][-50][+50][+500] [Reset]
▌▂▃▅▇▅▃▁▁▂▅▇▇▅▂▁▁▁▃▅▇▅▃▂▁▁▁  audio, blue        [Align automatically]
▌[Did you hear that?] [It came from the…]      Found +740 ms, 82% sure
  drag the strip to move it                     [Use it] [Discard]
                                               [Save +740 ms]
narrow: frame, waveform and strip, offset row, lines, buttons; selectors under the title
```

- Dragging the strip, or the sound with Shift, changes the offset; frame, lines and number follow at
  once. Dragging the waveform moves in time; the wheel zooms at the pointer, and so does a pinch; a
  click sets the moment. Arrows nudge 50 ms, with Shift 500.
- Under the time line: how to use it in one sentence, how much time is on screen, and a zoom control
  for people without a wheel.
- Sound under a line is in full blue, sound without one is faded. A wrong offset shows at a glance.
- It opens on the first line, about 18 seconds wide: there is something to compare from the start.
- In a narrow window Save stays at the bottom while the rest scrolls.
- The subtitle on the frame is where a viewer will see it: the picture is the proof.
- Automatic alignment only proposes. "Save +740 ms" names what it saves and opens Review changes.
- Leaving with an unsaved offset asks: save, discard or stay. So does everything else that would lose
  it: tabs, reading the folder again, another folder, another subtitle.
- Leaving stops what is being read and lets go of it. Each video starts from zero.

| State | Shows |
| --- | --- |
| Reading audio | Progress and Cancel where the waveform will be: it comes whole at the end. Lines and offset already work |
| Reading was cancelled | The same place says so and offers to read it |
| No subtitle | "This video has no subtitles", way back |
| Image subtitles | In the list, off, "images: cannot be moved" |
| Waveform or subtitle fails | Its own lane says why, with Try again; the other keeps working |
| No ffmpeg | Which program is missing and what for; a separate subtitle still moves |
| No video selected | It says so, way back |
| No alass | A note under Align automatically: it is approximate without it |

## Preview

A dialog over any page.

```
Harbour Lights - S02E03.mkv                                  x
+------------------------------------------------------------+
|                      frame + subtitle                      |
+------------------------------------------------------------+
 ───────────────●─────────────────────────   12:04 / 44:11
[-5 s] [-1 s] [+1 s] [+5 s]  [Listen 3 s]   Audio [v]  Subtitle [v]
[Start here (I)] [End here (O)]   11:58 to 12:21, 23 s   [Cut a clip]
narrow: buttons wrap to three lines
```

- One frame at a time: while one is on its way only the newest wish waits. The old frame stays, so the
  dialog never blinks.
- It opens a tenth of the way in, because the first picture of a film is often black, or at the start
  mark when there is one.
- A mark on the wrong side of the other one takes its place. Marks stay after closing, for "Cut a
  clip", until another video is opened. That button is the main one once both marks are there.
- States: first frame (grey, "Getting the picture"), error on the frame, "playing" on Listen.

## Cut a clip

```
< Back   Cut a clip from Harbour Lights - S02E03.mkv
Start [11:58.200]   End [12:21.000]   23 s               [See in preview]
Audio  [Main track v]
Format (•) Same quality     cuts at the nearest key frame
       ( ) Under 10 MB      for Discord, about 3,200 kbps
       ( ) Vertical         1080 × 1920
       ( ) Compatible       H.264 and AAC, for old devices
Save as [/srv/media/Video/…_clip.mp4]
                                                          [Export clip]
narrow: the same column
```

- It writes a new file and never touches the video, so it needs no plan.
- Errors stand under the field they are about; Export says why it is off.
- Progress in place and in the top bar. After: path, size, length, "Cut another".

## Choose a folder

Inside the app: always on the web, and on desktops without a folder dialog. Places on top, folders as a
list, how many videos are in this one, **Open this folder**. Return enters, Backspace goes up.

## Crates

```
crates/core      engine                 no interface
crates/cli       command line, MCP      core
crates/app       today's app (egui)     core          goes when the parity list is done
crates/ui        every screen           Rune          desktop and wasm32
crates/desktop   muxdesk-desktop        ui + core     implements Backend on threads
```

Two new crates, because there are exactly two lines that the compiler should guard:

- **`crates/ui` cannot reach a file, a program or the network.** It has no dependency that could, and it
  builds for `wasm32-unknown-unknown`. Everything comes through one trait, `Backend`.
- **`crates/desktop` is one implementation of that trait.** The web app will be another, over HTTP, and
  will need no change in a screen.

The model types live in `crates/ui`, not in a third crate: the only one who needs them without the
screens would be a server, and it can depend on `muxdesk-ui` types or get them split out that day.

**Nothing changes a video without a plan.** `Backend::apply` takes a `PlanId`, not files. The only way
to get one is `Backend::plan`, whose answer is on screen. The backend keeps the plan with the size and
date of each file and refuses with `PlanOutdated` if one changed.

**The interface makes the job ids**, so an answer that arrives before the call returns still finds its
job. Late answers of an old request are recognised and dropped.

**Errors have a kind.** The interface writes the sentence for it in the person's language; the
technical text travels along as `detail`.

`muxdesk-cli` does not depend on Rune: neither new crate is below it.
