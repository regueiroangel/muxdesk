//! Backups: the originals muxdesk kept, to put back or to free their space.
//! `docs/dev/rune-ui.md`, "Backups". Both actions ask first, with count and size; Cancel has the
//! focus, and the delete dialog says what deleting means.

use std::collections::HashSet;

use rune::{El, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, TextInput};

use crate::format;
use crate::model::*;
use crate::shell::{self, Room};
use crate::state::{JobKind, Load, State};
use crate::theme::{self, space};
use crate::widgets::{self, Blank, When};

#[derive(Default)]
pub(crate) struct Screen {
    list: Load<Vec<Backup>>,
    ticked: HashSet<BackupId>,
    search: TextEdit,
    /// The question on screen, until it is answered. Nothing happens before.
    confirm: Option<Pending>,
    /// What could not be done last time, name and reason, listed on the page.
    failures: Vec<(String, String)>,
}

/// One of the two questions, with what it was about when it was asked.
struct Pending {
    delete: bool,
    ids: Vec<BackupId>,
    count: usize,
    bytes: u64,
}

/// Runs each time the person comes here. Ask for the list here: it changes behind this screen.
pub(crate) fn entered(s: &mut State, _tx: &mut Tx) {
    if !matches!(s.backups.list, Load::Waiting) {
        load(s);
    }
}

/// True while the question about backups stands: behind it nothing reacts.
pub(crate) fn has_question(s: &State) -> bool {
    s.backups.confirm.is_some()
}

fn load(s: &mut State) {
    s.backups.list = Load::Waiting;
    let reply = s.reply(|s, answer: crate::Result<Vec<Backup>>, _| {
        s.backups.list = answer.into();
        let known: HashSet<BackupId> = s
            .backups
            .list
            .ready()
            .map(|list| list.iter().map(|b| b.id.clone()).collect())
            .unwrap_or_default();
        s.backups.ticked.retain(|id| known.contains(id));
    });
    s.backend.backups(reply);
}

impl Screen {
    /// The backups on show: the search filters by name.
    fn shown(&self) -> Vec<&Backup> {
        let wanted = self.search.text.trim().to_lowercase();
        self.list
            .ready()
            .map(|list| {
                list.iter()
                    .filter(|b| wanted.is_empty() || b.name.to_lowercase().contains(&wanted))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The ticked ones an action works on.
    fn chosen(&self, restorable_only: bool) -> (Vec<BackupId>, u64) {
        let shown: HashSet<&BackupId> = self.shown().iter().map(|b| &b.id).collect();
        self.list
            .ready()
            .map(|list| {
                list.iter()
                    .filter(|b| {
                        self.ticked.contains(&b.id)
                            && shown.contains(&b.id)
                            && (!restorable_only || b.restorable)
                    })
                    .fold((Vec::new(), 0), |(mut ids, mut bytes), b| {
                        ids.push(b.id.clone());
                        bytes += b.size_bytes;
                        (ids, bytes)
                    })
            })
            .unwrap_or((Vec::new(), 0))
    }
}

/// True while another job is writing files: the actions wait.
fn writing(s: &State) -> bool {
    s.jobs
        .iter()
        .any(|j| matches!(j.kind, JobKind::Apply | JobKind::Clip))
}

// Actions -------------------------------------------------------------------------------------------

fn ask(s: &mut State, delete: bool, tx: &mut Tx) {
    let (ids, bytes) = s.backups.chosen(!delete);
    if ids.is_empty() {
        return;
    }
    s.backups.confirm = Some(Pending {
        delete,
        count: ids.len(),
        bytes,
        ids,
    });
    tx.focus_when_shown("confirm-cancel", true);
}

fn answer(s: &mut State, yes: bool, _tx: &mut Tx) {
    let Some(pending) = s.backups.confirm.take() else {
        return;
    };
    if !yes {
        // Nothing happens on cancel.
        return;
    }
    let ids = pending.ids;
    let delete = pending.delete;
    let reply = s.reply(
        move |s, answer: crate::Result<BackupReport>, tx| match answer {
            Ok(report) => {
                let size = format::size(s.lang(), report.freed_bytes);
                s.say(
                    match (delete, s.lang()) {
                        (false, Lang::En) => format!("{} restored.", s.lang().videos(report.done)),
                        (false, Lang::Es) => {
                            format!("{} restaurados.", s.lang().videos(report.done))
                        }
                        (true, Lang::En) => {
                            format!("{} deleted, {size} freed.", s.lang().videos(report.done))
                        }
                        (true, Lang::Es) => format!(
                            "{} borrados, {size} liberados.",
                            s.lang().videos(report.done)
                        ),
                    },
                    tx,
                );
                if !delete && report.done > 0 {
                    // The videos are the old ones again.
                    s.reread(tx);
                }
                s.backups.failures = report.failed;
                s.backups.ticked.clear();
                load(s);
            }
            Err(error) => s.fail(&error, tx),
        },
    );
    if delete {
        s.backend.delete_backups(ids, reply);
    } else {
        s.backend.restore_backups(ids, reply);
    }
}

// Drawing -------------------------------------------------------------------------------------------

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let content = match &s.backups.list {
        Load::Empty | Load::Waiting => widgets::waiting(
            s.t("Looking for backups", "Buscando copias"),
            "",
            None,
            None,
            k,
        ),
        Load::Failed(error) => {
            let (body, detail) = shell::error_text(s, error);
            Blank {
                title: s.t("The backups cannot be listed", "No se pueden listar las copias"),
                body: &body,
                detail: &detail,
                action: Some(
                    Button::new(s.t("Try again", "Probar otra vez"))
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State| load(s))
                        .build(k)
                        .key("backups-retry"),
                ),
            }
            .build(k)
        }
        Load::Ready(list) if list.is_empty() => Blank {
            title: s.t("No originals kept", "No hay originales guardados"),
            body: s.t(
                "They appear when a change is applied with “Keep the originals as .bak”. Until then there is nothing to put back.",
                "Aparecen cuando se aplica un cambio con «Conservar los originales como .bak». Hasta entonces no hay nada que recuperar.",
            ),
            detail: "",
            action: None,
        }
        .build(k),
        Load::Ready(_) => table(s, k, room),
    };
    overlay(s, k, layer);
    col()
        .key("backups")
        .w_full()
        .gap(space::M)
        .child(content.grow(1.0).min_h(0.0))
        .when(!s.backups.failures.is_empty(), |c| c.child(failures(s, k)))
}

/// The list, its totals and the two actions.
fn table(s: &State, k: &Kit, room: Room) -> El {
    let all = s.backups.list.ready().map_or(0, |l| l.len());
    let total = s
        .backups
        .list
        .ready()
        .map_or(0, |l| l.iter().map(|b| b.size_bytes).sum());
    let busy = writing(s);
    let (restore_ids, _) = s.backups.chosen(true);
    let (delete_ids, _) = s.backups.chosen(false);
    let headline = format!(
        "{}, {}",
        s.lang().n(
            all,
            ["original kept", "originals kept"],
            ["original guardado", "originales guardados"]
        ),
        format::size(s.lang(), total),
    );
    col()
        .w_full()
        .gap(space::M)
        .child(
            text(headline)
                .key("backups-headline")
                .role("heading")
                .font(theme::headline(k, room.narrow()))
                .color(k.c.text_base)
                .wrap()
                .max_w_full(),
        )
        .child(actions(s, k, busy, restore_ids.len(), delete_ids.len()))
        .child(
            widgets::panel(k)
                .key("backups-panel")
                .grow(1.0)
                .min_h(0.0)
                .child(if s.backups.shown().is_empty() {
                    no_match(s, k)
                } else {
                    rows(s, k, room).padding(space::S)
                }),
        )
}

fn actions(s: &State, k: &Kit, busy: bool, restore: usize, delete: usize) -> El {
    let why = if busy {
        s.t(
            "Files are being written right now.",
            "Se están escribiendo archivos ahora mismo.",
        )
    } else {
        s.t("Tick backups first.", "Marca copias primero.")
    };
    let search = TextInput::new(&s.backups.search)
        .placeholder(s.t("Search", "Buscar"))
        .label(s.t("Search backups", "Buscar copias"))
        .width(Some(240.0))
        .on_edit(|s: &mut State| &mut s.backups.search)
        .build(k)
        .key("backups-search");
    row()
        .key("backups-actions")
        .w_full()
        .gap(space::S)
        .items_center()
        .flex_wrap()
        .child(
            Button::new(s.t("Restore", "Restaurar").to_owned() + " " + &restore.to_string())
                .variant(ButtonVariant::Neutral)
                .disabled(busy || restore == 0)
                .help(why.to_owned())
                .on_press(|s: &mut State, tx: &mut Tx| ask(s, false, tx))
                .build(k)
                .key("backups-restore"),
        )
        .child(
            Button::new(s.t("Delete", "Borrar").to_owned() + " " + &delete.to_string())
                .variant(ButtonVariant::Danger)
                .disabled(busy || delete == 0)
                .help(why.to_owned())
                .on_press(|s: &mut State, tx: &mut Tx| ask(s, true, tx))
                .build(k)
                .key("backups-delete"),
        )
        .child(el().grow(1.0))
        .child(search)
}

/// One row per backup: tick, name, when it was made and how much it takes.
fn rows(s: &State, k: &Kit, room: Room) -> El {
    let list = col().w_full().gap(2.0);
    let backups = s.backups.shown();
    list.children(backups.iter().map(|b| one(s, k, room, b)))
}

fn one(s: &State, k: &Kit, room: Room, backup: &Backup) -> El {
    let id = backup.id.clone();
    let ticked = s.backups.ticked.contains(&backup.id);
    let made = backup.made_at.map(|at| when(s.lang(), at));
    let made = made.as_deref().unwrap_or("");
    let name = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(backup.name.clone())
                .font(k.ty.text_small)
                .color(if backup.restorable {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })
                .truncate_middle()
                .help_when_truncated(&backup.name)
                .shrink()
                .min_w(0.0),
        )
        .when(!backup.restorable, |c| {
            c.child(small(
                s.t(
                    "an older copy, only to delete",
                    "una copia antigua, solo para borrar",
                ),
                k,
            ))
        });
    let tick = Checkbox::new(ticked)
        .label(backup.name.clone())
        .hide_label()
        .on_toggle(move |s: &mut State| {
            if s.backups.ticked.contains(&id) {
                s.backups.ticked.remove(&id);
            } else {
                s.backups.ticked.insert(id.clone());
            }
        })
        .build(k)
        .key(format!("backup-{}", backup.id.0));
    if room.narrow() {
        row()
            .key(format!("backup-row-{}", backup.id.0))
            .w_full()
            .gap(space::S)
            .items_start()
            .py(4.0)
            .child(tick.self_start())
            .child(col().grow(1.0).min_w(0.0).child(name).child(small(
                &format!("{made} · {}", format::size(s.lang(), backup.size_bytes)),
                k,
            )))
    } else {
        row()
            .key(format!("backup-row-{}", backup.id.0))
            .w_full()
            .gap(space::M)
            .items_center()
            .py(4.0)
            .child(tick)
            .child(name)
            .child(
                text(made.to_owned())
                    .font(theme::digits(k.ty.text_small))
                    .color(k.c.text_muted)
                    .w(120.0),
            )
            .child(
                text(format::size(s.lang(), backup.size_bytes))
                    .font(theme::digits(k.ty.text_small))
                    .color(k.c.text_muted)
                    .w(90.0),
            )
    }
}

fn no_match(s: &State, k: &Kit) -> El {
    Blank {
        title: s.t("No backup matches", "Ninguna copia coincide"),
        body: s.t(
            "Search looks at the names of the videos.",
            "La búsqueda mira los nombres de los vídeos.",
        ),
        detail: "",
        action: Some(
            Button::new(s.t("Show all backups", "Ver todas las copias"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State| s.backups.search.clear())
                .build(k)
                .key("backups-clear-search"),
        ),
    }
    .build(k)
    .grow(1.0)
}

fn failures(s: &State, k: &Kit) -> El {
    let lines: Vec<El> = s
        .backups
        .failures
        .iter()
        .map(|(name, reason)| {
            col()
                .w_full()
                .child(
                    text(name.clone())
                        .font(k.ty.text_small)
                        .color(k.c.text_base),
                )
                .child(small(reason, k))
        })
        .collect();
    col()
        .key("backups-failures")
        .w_full()
        .gap(space::XS)
        .child(
            text(s.t("Not done:", "Sin hacer:"))
                .font(k.ty.text_small_medium)
                .color(k.c.danger.fg),
        )
        .children(lines)
}

fn small(content: &str, k: &Kit) -> El {
    text(content)
        .font(k.ty.text_xsmall)
        .color(k.c.text_muted)
        .wrap()
        .max_w_full()
}

/// `3 Oct, 21:40`, from seconds since 1970, in UTC.
fn when(lang: Lang, made_at: u64) -> String {
    const MONTHS_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const MONTHS_ES: [&str; 12] = [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ];
    let days = (made_at / 86_400) as i64;
    // Howard Hinnant's civil_from_days, so no calendar crate is needed.
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097); // The era and year are not shown, only the day.

    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as usize - 1;
    let (h, m) = (made_at / 3_600 % 24, made_at / 60 % 60);
    let months = match lang {
        Lang::En => MONTHS_EN,
        Lang::Es => MONTHS_ES,
    };
    format!("{day} {}, {h:02}:{m:02}", months[month])
}

// The question ---------------------------------------------------------------------------------------

fn overlay(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(pending) = &s.backups.confirm else {
        return;
    };
    let count = pending.count;
    let size = format::size(s.lang(), pending.bytes);
    let title = match (pending.delete, s.lang()) {
        (false, Lang::En) => format!(
            "Restore {}?",
            s.lang()
                .n(count, ["original", "originals"], ["original", "originales"])
        ),
        (false, Lang::Es) => format!(
            "¿Restaurar {}?",
            s.lang().n(
                count,
                ["original", "originales"],
                ["original", "originales"]
            )
        ),
        (true, Lang::En) => format!(
            "Delete {}?",
            s.lang()
                .n(count, ["backup", "backups"], ["copia", "copias"])
        ),
        (true, Lang::Es) => format!(
            "¿Borrar {}?",
            s.lang()
                .n(count, ["backup", "backups"], ["copia", "copias"])
        ),
    };
    let body = if pending.delete {
        match s.lang() {
            Lang::En => format!(
                "{count} {} of {size}. They are deleted for good and undo is no longer possible. If the original video is missing, its backup is kept.",
                s.lang().videos(count)
            ),
            Lang::Es => format!(
                "{} de {size}. Se borran para siempre y ya no se podrá deshacer. Si falta el vídeo original, su copia se conserva.",
                s.lang().videos(count)
            ),
        }
    } else {
        match s.lang() {
            Lang::En => format!(
                "{count} {} of {size}. The .bak originals replace the cleaned versions, which are lost.",
                s.lang().videos(count)
            ),
            Lang::Es => format!(
                "{} de {size}. Los originales .bak sustituyen a las versiones limpias, que se pierden.",
                s.lang().videos(count)
            ),
        }
    };
    rune_kit::Dialog::alert("backups-confirm", title)
        .open(true)
        .fit()
        .body_padded(true)
        .description(body)
        .close_label(s.t("Cancel", "Cancelar"))
        .on_close_tx(|s: &mut State, tx: &mut Tx| answer(s, false, tx))
        .footer(
            row()
                .key("confirm-buttons")
                .w_full()
                .gap(space::S)
                .justify_end()
                .child(
                    Button::new(s.t("Cancel", "Cancelar"))
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State, tx: &mut Tx| answer(s, false, tx))
                        .build(k)
                        .key("confirm-cancel"),
                )
                .child(
                    Button::new(if pending.delete {
                        s.t("Delete for good", "Borrar para siempre")
                    } else {
                        s.t("Restore originals", "Restaurar originales")
                    })
                    .variant(if pending.delete {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Submit
                    })
                    .on_press(|s: &mut State, tx: &mut Tx| answer(s, true, tx))
                    .build(k)
                    .key("confirm-yes"),
                ),
        )
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_date_reads_like_a_person_writes_it() {
        assert_eq!(when(Lang::En, 1_790_000_000), "21 Sep, 14:13");
        assert_eq!(when(Lang::Es, 1_790_000_000), "21 sep, 14:13");
        assert_eq!(when(Lang::En, 1_790_000_000 + 3_600), "21 Sep, 15:13");
        // The day after a year's turn.
        assert_eq!(when(Lang::En, 1_767_225_599), "31 Dec, 23:59");
        assert_eq!(when(Lang::En, 1_767_225_600), "1 Jan, 00:00");
    }
}
