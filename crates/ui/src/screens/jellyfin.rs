//! Jellyfin: address, key and what to refresh. A dialog opened from Settings.
//! `docs/dev/rune-ui.md`, "Jellyfin". Test connection answers in place, with what is typed, not
//! only what is saved. The key is typed but never shown more than asked for, and never leaves
//! the field in a log or a notice.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Dialog, Kit, TextInput};

use crate::model::*;
use crate::shell::Room;
use crate::state::{Load, State};
use crate::theme::space;
use crate::widgets;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Test {
    #[default]
    /// Nothing asked yet.
    Idle,
    /// Round: an older answer that arrives late is dropped.
    Testing(u64),
    Said(String),
    Failed(crate::Error),
}

#[derive(Default)]
pub(crate) struct Screen {
    pub open: bool,
    /// What the person typed; it reaches the settings only through Save.
    url: TextEdit,
    key: TextEdit,
    library: TextEdit,
    refresh_after: bool,
    show_key: bool,
    test: Test,
    round: u64,
}

pub(crate) fn is_open(s: &State) -> bool {
    s.jellyfin.open
}

/// Opens with the saved connection in the fields.
pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let screen = &mut s.jellyfin;
    let saved = match &s.options.jellyfin {
        Load::Ready(settings) => settings.clone(),
        _ => JellyfinSettings::default(),
    };
    screen.url = TextEdit::new(&saved.url);
    screen.key = TextEdit::new(&saved.api_key);
    screen.library = TextEdit::new(&saved.library_id);
    screen.refresh_after = saved.refresh_after_changes;
    screen.show_key = false;
    screen.test = Test::Idle;
    screen.open = true;
    tx.focus_when_shown("jf-url", true);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.jellyfin.open = false;
    tx.focus_when_shown("jellyfin-change", false);
}

/// What the fields say now, trimmed as the backend keeps it.
fn draft(s: &State) -> JellyfinSettings {
    JellyfinSettings {
        refresh_after_changes: s.jellyfin.refresh_after,
        url: s.jellyfin.url.text.trim().to_owned(),
        api_key: s.jellyfin.key.text.trim().to_owned(),
        library_id: s.jellyfin.library.text.trim().to_owned(),
    }
}

pub(crate) fn overlay(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) {
    if !s.jellyfin.open {
        return;
    }
    let width = (room.width - 2.0 * room.margin()).min(560.0);
    let mut dialog = Dialog::new("jellyfin", s.t("Jellyfin", "Jellyfin"))
        .open(true)
        .width(width)
        .fit()
        .body_padded(true)
        .close_label(s.t("Close", "Cerrar"))
        .on_close_tx(|s: &mut State, tx: &mut Tx| close(s, tx))
        .child(content(s, k));
    dialog = dialog.on_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| match ev.key {
        Key::Escape => {
            close(s, tx);
            true
        }
        _ => false,
    });
    dialog.build(k, layer);
}

fn content(s: &State, k: &Kit) -> El {
    col()
        .key("jellyfin-dialog")
        .w_full()
        .shrink()
        .min_w(0.0)
        .gap(space::L)
        .child(field(
            s,
            k,
            "jf-url",
            s.t("Server address", "Dirección del servidor"),
            &s.jellyfin.url,
            "http://192.168.1.10:8096",
            None,
        ))
        .child(field(
            s,
            k,
            "jf-key",
            s.t("API key", "Clave de API"),
            &s.jellyfin.key,
            s.t(
                "Paste the key from Jellyfin",
                "Pega aquí la clave de Jellyfin",
            ),
            Some(key_trailing(s, k)),
        ))
        .child(field(
            s,
            k,
            "jf-library",
            s.t("Library ID (optional)", "ID de biblioteca (opcional)"),
            &s.jellyfin.library,
            s.t("Empty: the whole library", "Vacío: toda la biblioteca"),
            None,
        ))
        .child(
            Checkbox::new(s.jellyfin.refresh_after)
                .label(s.t(
                    "Refresh the library after changes",
                    "Actualizar la biblioteca después de los cambios",
                ))
                .on_toggle(|s: &mut State| s.jellyfin.refresh_after = !s.jellyfin.refresh_after)
                .build(k)
                .key("jf-refresh-after"),
        )
        .child(test_row(s, k))
        .child(small(
            s.t(
                "The API key is stored in muxdesk's local settings (jellyfin.toml).",
                "La clave de API se guarda en los ajustes locales de muxdesk (jellyfin.toml).",
            ),
            k,
        ))
        .child(footer(s, k))
}

fn field(
    s: &State,
    k: &Kit,
    key: &'static str,
    label: &str,
    edit: &TextEdit,
    placeholder: &str,
    trailing: Option<El>,
) -> El {
    let mut input = TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .on_edit(move |s: &mut State| match key {
            "jf-url" => &mut s.jellyfin.url,
            "jf-key" => &mut s.jellyfin.key,
            _ => &mut s.jellyfin.library,
        })
        .on_change(|s: &mut State, _| s.jellyfin.test = Test::Idle);
    if key == "jf-key" {
        // The key is masked until Show, and never Undo, copy, IME or accessibility text.
        input = input.secure().revealed(s.jellyfin.show_key);
    }
    if let Some(trailing) = trailing {
        input = input.trailing(trailing);
    }
    input.build(k).key(key.to_owned())
}

/// Show or hide the key. The field keeps its text; only the mask changes.
fn key_trailing(s: &State, k: &Kit) -> El {
    let label = if s.jellyfin.show_key {
        s.t("Hide", "Ocultar")
    } else {
        s.t("Show", "Mostrar")
    };
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut State| s.jellyfin.show_key = !s.jellyfin.show_key)
        .build(k)
        .key("jf-show-key")
}

/// Test connection, with what is typed. The answer stands under the fields.
fn test_row(s: &State, k: &Kit) -> El {
    let testing = matches!(s.jellyfin.test, Test::Testing(_));
    row()
        .key("jf-test-row")
        .w_full()
        .gap(space::M)
        .items_start()
        .child(
            Button::new(if testing {
                s.t("Testing…", "Probando…")
            } else {
                s.t("Test connection", "Probar conexión")
            })
            .variant(ButtonVariant::Neutral)
            .disabled(testing)
            .on_press(|s: &mut State, tx: &mut Tx| start_test(s, tx))
            .build(k)
            .key("jf-test"),
        )
        .child(status(s, k).grow(1.0).min_w(0.0))
}

fn status(s: &State, k: &Kit) -> El {
    match &s.jellyfin.test {
        Test::Idle => el(),
        Test::Testing(_) => small(s.t("Asking the server…", "Preguntando al servidor…"), k),
        Test::Said(name) => {
            let sentence = match s.lang() {
                Lang::En => format!("Connected to {name}."),
                Lang::Es => format!("Conectado a {name}."),
            };
            text(sentence)
                .font(k.ty.text_small)
                .color(k.c.success.fg)
                .wrap()
                .max_w_full()
        }
        Test::Failed(error) => {
            let (body, detail) = crate::shell::error_text(s, error);
            col()
                .gap(2.0)
                .child(small(&body, k))
                .children((!detail.is_empty()).then(|| small(&detail, k)))
        }
    }
}

fn start_test(s: &mut State, _tx: &mut Tx) {
    let round = s.jellyfin.round + 1;
    s.jellyfin.round = round;
    s.jellyfin.test = Test::Testing(round);
    let asked = draft(s);
    let reply = s.reply(move |s, answer: crate::Result<String>, _| {
        // Only the newest test counts: what was typed may have moved on.
        if s.jellyfin.round != round {
            return;
        }
        s.jellyfin.test = match answer {
            Ok(name) => Test::Said(name),
            Err(error) => Test::Failed(error),
        };
    });
    s.backend.test_jellyfin(asked, reply);
}

fn footer(s: &State, k: &Kit) -> El {
    row()
        .key("jf-footer")
        .w_full()
        .gap(space::S)
        .justify_end()
        .child(
            Button::new(s.t("Cancel", "Cancelar"))
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, tx: &mut Tx| close(s, tx))
                .build(k)
                .key("jf-cancel"),
        )
        .child(
            widgets::primary(s.t("Save", "Guardar"))
                .on_press(|s: &mut State, tx: &mut Tx| save(s, tx))
                .build(k)
                .key("jf-save"),
        )
}

fn save(s: &mut State, _tx: &mut Tx) {
    let settings = draft(s);
    let for_when_saved = settings.clone();
    let reply = s.reply(move |s, answer: crate::Result<()>, tx| {
        // The saved settings are what was on the fields, whatever else moved meanwhile.
        match answer {
            Ok(()) => {
                s.options.jellyfin = Load::Ready(for_when_saved);
                s.say(
                    s.t("Jellyfin settings saved.", "Ajustes de Jellyfin guardados.")
                        .to_owned(),
                    tx,
                );
                close(s, tx);
            }
            Err(error) => s.fail(&error, tx),
        }
    });
    s.backend.save_jellyfin(settings, reply);
}

fn small(content: &str, k: &Kit) -> El {
    text(content)
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .max_w_full()
}
