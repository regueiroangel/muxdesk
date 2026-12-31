//! Choosing a folder inside the app: always on the web, and on desktops without a folder dialog.
//! `docs/dev/rune-ui.md`, "Choose a folder". Places on top, folders as a list, how many videos are
//! in this one, and Return enters while Backspace goes up.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use crate::model::*;
use crate::shell::{self, Room};
use crate::state::{Load, State};
use crate::theme::space;
use crate::widgets::{self, Blank, When};

#[derive(Default)]
pub(crate) struct Screen {
    pub open: bool,
    listing: Load<DirListing>,
    /// How deep we are, for Backspace to undo in one step.
    parent: Option<String>,
    /// What was asked for last, for Try again.
    asked: Option<String>,
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    s.browse.open = true;
    // A folder that is open already is where a person looks for the next one.
    let start = s.library.library.ready().map(|l| l.folder.clone());
    look(s, start, tx);
}

/// Asks for a folder. `None`: the backend starts where a person would.
fn look(s: &mut State, path: Option<String>, _tx: &mut Tx) {
    s.browse.listing = Load::Waiting;
    s.browse.asked = path.clone();
    let reply = s.reply(|s, answer: crate::Result<DirListing>, _| match answer {
        Ok(listing) => {
            s.browse.parent = listing.parent.clone();
            s.browse.listing = Load::Ready(listing);
        }
        Err(error) => s.browse.listing = Load::Failed(error),
    });
    s.backend.list_dir(path, reply);
}

pub(crate) fn is_open(s: &State) -> bool {
    s.browse.open
}

/// Goes into `folder`, or up one when there is none.
fn into(s: &mut State, folder: Option<String>, tx: &mut Tx) {
    look(s, folder, tx);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.browse.open = false;
    tx.focus_when_shown("open-folder", false);
}

/// Reads this folder into the library and closes the dialog.
fn choose(s: &mut State, tx: &mut Tx) {
    let Some(listing) = s.browse.listing.ready() else {
        return;
    };
    let path = listing.path.clone();
    s.browse.open = false;
    s.open_library(path, tx);
}

/// Keys of the dialog, while it is open: Backspace goes up.
pub(crate) fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.browse.open {
        return false;
    }
    if ev.key == Key::Backspace {
        let up = s.browse.parent.clone();
        into(s, up, tx);
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) {
    if !s.browse.open {
        return;
    }
    let width = (room.width - 2.0 * room.margin()).min(560.0);
    Dialog::new("browse", s.t("Open a folder", "Abrir una carpeta"))
        .open(true)
        .width(width)
        .fit()
        .body_padded(true)
        .close_label(s.t("Close", "Cerrar"))
        .on_close_tx(|s: &mut State, tx: &mut Tx| close(s, tx))
        .on_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| on_key(s, ev, tx))
        .child(content(s, k))
        .build(k, layer);
}

fn content(s: &State, k: &Kit) -> El {
    match &s.browse.listing {
        Load::Empty | Load::Waiting => widgets::waiting(
            s.t("Looking for folders", "Buscando carpetas"),
            "",
            None,
            None,
            k,
        ),
        Load::Failed(error) => {
            let (body, detail) = shell::error_text(s, error);
            Blank {
                title: s.t("The folder cannot be read", "No se puede leer la carpeta"),
                body: &body,
                detail: &detail,
                action: Some(
                    Button::new(s.t("Try again", "Probar otra vez"))
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            into(s, s.browse.asked.clone(), tx);
                        })
                        .build(k)
                        .key("browse-retry"),
                ),
            }
            .build(k)
        }
        Load::Ready(listing) => body(s, k, listing),
    }
}

fn body(s: &State, k: &Kit, listing: &DirListing) -> El {
    let here = row()
        .key("browse-here")
        .w_full()
        .gap(space::S)
        .items_center()
        .child(
            text(listing.path.clone())
                .key("browse-path")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .truncate_middle()
                .help_when_truncated(&listing.path)
                .shrink()
                .min_w(0.0)
                .grow(1.0),
        );
    let mut places = row()
        .key("browse-places")
        .w_full()
        .gap(space::S)
        .flex_wrap()
        .child(
            Button::new(s.t("Home", "Carpeta personal"))
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, tx: &mut Tx| into(s, None, tx))
                .build(k)
                .key("browse-home"),
        );
    if let Some(parent) = &listing.parent {
        places = places.child(
            Button::new(s.t("Up", "Arriba"))
                .variant(ButtonVariant::Ghost)
                .help(s.t("Up one folder (Backspace)", "Subir una carpeta (Retroceso)"))
                .on_press({
                    let parent = parent.clone();
                    move |s: &mut State, tx: &mut Tx| into(s, Some(parent.clone()), tx)
                })
                .build(k)
                .key("browse-up"),
        );
    }
    col()
        .key("browse-body")
        .w_full()
        .shrink()
        .min_w(0.0)
        .gap(space::S)
        .child(here)
        .child(places)
        .child(
            col()
                .key("browse-list")
                .w_full()
                .max_h(360.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(listing.folders.iter().enumerate().map(|(i, (name, path))| {
                    row()
                        .key(format!("browse-row-{i}"))
                        .w_full()
                        .gap(space::S)
                        .items_center()
                        .child(
                            Button::new(name.clone())
                                .variant(ButtonVariant::Ghost)
                                .on_press({
                                    let path = path.clone();
                                    move |s: &mut State, tx: &mut Tx| {
                                        into(s, Some(path.clone()), tx)
                                    }
                                })
                                .build(k)
                                .key(format!("browse-folder-{i}"))
                                .help(
                                    s.t("Enter this folder", "Entrar en esta carpeta")
                                        .to_owned(),
                                ),
                        )
                        .child(el().grow(1.0))
                }))
                .when(listing.folders.is_empty(), |c| {
                    c.child(
                        text(s.t("No folders in here", "Aquí no hay carpetas"))
                            .font(k.ty.text_small)
                            .color(k.c.text_muted),
                    )
                }),
        )
        .child(
            row()
                .key("browse-footer")
                .w_full()
                .gap(space::S)
                .items_center()
                .child(
                    text(how_many(s, listing))
                        .key("browse-count")
                        .font(k.ty.text_small)
                        .color(k.c.text_muted)
                        .wrap()
                        .max_w_full()
                        .shrink()
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(
                    widgets::primary(s.t("Open this folder", "Abrir esta carpeta"))
                        .on_press(|s: &mut State, tx: &mut Tx| choose(s, tx))
                        .build(k)
                        .key("browse-open"),
                ),
        )
}

fn how_many(s: &State, listing: &DirListing) -> String {
    match listing.videos {
        0 => s
            .t("No videos in this one.", "Aquí no hay vídeos.")
            .to_owned(),
        n => format!(
            "{}.",
            s.lang().n(
                n,
                ["video in this one", "videos in this one"],
                ["vídeo aquí", "vídeos aquí"]
            )
        ),
    }
}
