# Working on the Rune interface

What a screen should look like is in [rune-ui.md](rune-ui.md). What it must do is in
[rune-parity.md](rune-parity.md). The library (`crates/ui/src/screens/library/`) is the example: when
in doubt, do what it does.

## Commands

```sh
export CARGO_BUILD_JOBS=4            # other people use this computer
unset DISPLAY WAYLAND_DISPLAY        # nothing here may open a window
cargo test -p muxdesk-ui             # rules and clicks, no window
cargo test -p muxdesk-desktop        # the real backend over videos made by ffmpeg
scripts/ui-shots.sh plan narrow es   # pictures in target/ui-shots/, names with all these words
cargo check -p muxdesk-ui --target wasm32-unknown-unknown
```

Never run `muxdesk-desktop` to look at something: it opens a window on somebody's screen.

## Build a screen

Each screen is one file in `crates/ui/src/screens/` with a `Screen` struct (its state), `view` and,
if it has a tab, `entered`. The way in exists already. To fill one in:

1. Read its section in `rune-ui.md` and its items in `rune-parity.md`.
2. Put what it remembers in `Screen`. Anything the backend answers is a `Load<T>`: empty, waiting,
   ready or failed. Draw all four: `widgets::waiting`, `widgets::Blank`, your content.
3. Ask with `s.reply(..)` for short calls and `s.job(..)` for long ones. Check in the answer that it is
   still wanted: compare the request or the job id, as `plan::open` and `State::open_library` do.
4. Layout from `room.narrow()` and `room.wide()`, colours from `k.c` and `theme`, space from
   `theme::space`. One `widgets::primary` button per screen at most.
5. Give every control a `.key("clean-apply")`: tests and pictures find it by key.
6. Dialogs push to `layer` from an `overlay` function, and `shell::dialog_open` must know them.
7. A warning about an unfulfilled `expect(dead_code)` means you are the first to use that piece.
   Delete the attribute.

## Fill in a backend method

The trait is `crates/ui/src/backend.rs`. All its methods exist. `crates/desktop/src/backend/mod.rs`
passes each one to a function in `changes.rs`, `media.rs`, `clips.rs`, `jellyfin.rs` or `settings.rs`
that returns `not_yet()`. Write that function; `mod.rs` stays as it is.

- It already runs on a worker thread. Block as long as you need.
- `s.media(&id)?` gives the `muxdesk-core` file behind an id.
- Text from `muxdesk-core`: wrap the call in `s.speaking(lang, || ..)`. It sets the language of this thread only; threads you start yourself do not get it.
- Long work gets `control`: pass `control.flag()` as the cancel flag, call `control.progress(..)`
  freely, and return `Err(ErrorKind::Cancelled.into())` when stopped.
- Errors: pick the `ErrorKind` a person could act on; put the technical text in `detail`.
- Converting types belongs in `adapt.rs`.
- Tests never touch the person's settings or cache: `Store::new(None)`, `Local::with_cache(.., None)`.

A new method needs five places: the trait, `Local`, `Fixture` and the list in `Studio` (both in
`crates/ui/src/fixture.rs`) and the function. Ask first whether an existing one covers it.

## Text

`s.t("Apply", "Aplicar")` where it is used; `lang.n(count, [one, many], [uno, muchos])` for counts;
`match s.lang()` with `format!` when words move around. Shared words (verdicts, layers, errors) are in
`i18n.rs`. Reasons are in `why.rs`. Write both languages at once and look at the narrow Spanish picture.

## Picture

Add a line to `crates/ui/examples/shots/<screen>.rs`:

```rust
shot("clean-empty", Scene::Normal, FOLDER, &[Do::Click("tab-clean")]),
```

One per state. It is drawn wide and narrow, in both languages and themes. Open the files and look for
cut text, overflow, and grey on grey. Data comes from `Fixture`; dates in it are fixed.
Where the inside of a video matters (picture, sound, lines), use `studio(..)` with a `Media`: it says
which parts wait or fail. Its voices are 740 ms later than its lines.

## Test

A file per screen in `crates/ui/tests/`, with the person from `support`:

```rust
let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
p.click("details-fix");
assert_eq!(p.asked("plan fix 1"), 1);
p.sees("There is no plan to show");
```

Test what a person does and what the backend is asked. Rules without a screen (sorting, times) are
unit tests next to the code.

## Traps in Rune

The version is pinned in the root `Cargo.toml`. Its docs on the web may describe another one; read
`~/.cargo/git/checkouts/rune-*/f99fdb1/`.

**Layout**
- Nothing shrinks by itself. Long text needs `.shrink().min_w(0.0)` and `.truncate()` or `.wrap()`, and
  every parent up to the fixed width needs `.min_w(0.0)`.
- A scroller works only if each parent up to the window has `.min_h(0.0)`.
- `.center()` places children; `.align(Align::Center)` centres the lines of a text. Usually both.
- In the tree column of a table use `.grow(1.0)`, not `.w_full()`: the indent pushes it out.

**Controls**
- `TableState::new().key("x")` names the table for `reveal` and for focus. `Table::key` alone breaks
  `reveal` in silence.
- To empty a text field call `edit.clear()`. A new `TextEdit` in its place makes the focused field deaf.
- Escape in a text field only leaves it. For more, use `TextInput::on_key_preview`.
- `ButtonVariant::Contrast` has a gradient. Ours is `Submit`, through `widgets::primary`.
- A `Select` looks like a field only with `SelectAppearance::Field`.
- `SegmentedControl::fit()` makes equal segments; `.width(Some(w))` fits them to their labels, which
  Spanish needs.
- `Progress::label` draws the label. For screen readers only, put `.label` on what `build` returns.
- A choice in a menu keeps the menu open, and what is behind it leaves the accessibility tree: a test
  presses Escape before it looks there.
- A callback given to `on_ready` can run more than once: clone what it takes.

**Colour**
- `Color::mix` works in linear light: 5 % of a bright colour on a dark one is already a lot.

**Without a window**
- Rune ignores `--snap` in a build without its `tooling` feature and opens a real window. We use
  `HeadlessStepper` and `headless_runtime_with_on_ready` instead, with `DISPLAY` unset.
- The window size of a headless run is global to the process: draw in several processes, not threads.
  Tests are fine because each file uses one runtime at a time per thread.
- `rt.click(key)` panics when the element is out of view, and it should: a person could not click it.
- `accessibility_json()` is the best view of a screen in a failing test.

**System**
- `tx.open_folder` fails on Linux without a portal. We fall back to our own dialog (`browse`).
- `Ctrl` and `Cmd` both arrive as `Key::Command('o')`.
