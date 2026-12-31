//! The library: every video of a folder, whether it plays directly, why not and what to do.
//! `docs/dev/rune-ui.md`, "Library". This is the screen to copy from.

mod details;
mod rows;
mod status_filter;
mod table;

use std::collections::HashSet;

use rune::{El, FileDialogOptions, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, SegmentedLook, Select, SelectAppearance, TableState, TextInput,
};

pub(crate) use rows::common_reasons;
use rows::{Query, Row, Rows};

use crate::i18n;
use crate::model::*;
use crate::screens::{plan, preview};
use crate::shell::{self, Room};
use crate::state::{JobKind, Load, Page, State};
use crate::theme::{self, space};
use crate::widgets::{self, Blank, When};

pub(crate) struct Screen {
    pub library: Load<Library>,
    pub profiles: Vec<Profile>,
    /// What was asked for last, to read it again.
    pub folder: Option<String>,
    /// The scan whose answer counts. An older one that answers late is ignored.
    pub scan: Option<JobId>,
    pub rows: Rows,
    /// Changes with `rows`, so the table knows when to look at them again.
    pub version: u64,
    pub table: TableState,
    pub search: TextEdit,
    pub only: Option<Status>,
    pub closed: HashSet<String>,
    pub ticked: HashSet<FileId>,
    pub selected: Option<FileId>,
    /// Details on top of the table, where there is no room beside it.
    pub details_open: bool,
    pub device_open: bool,
    pub live: Vec<LiveSession>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            library: Load::Empty,
            profiles: Vec::new(),
            folder: None,
            scan: None,
            rows: Rows::default(),
            version: 0,
            table: TableState::new().key("library-table"),
            search: TextEdit::new(""),
            only: None,
            closed: HashSet::new(),
            ticked: HashSet::new(),
            selected: None,
            details_open: false,
            device_open: false,
            live: Vec::new(),
        }
    }
}

impl Screen {
    pub(crate) fn files(&self) -> &[MediaFile] {
        self.library.ready().map_or(&[], |l| &l.files)
    }

    pub(crate) fn file(&self, id: &FileId) -> Option<&MediaFile> {
        self.files().iter().find(|f| f.id == *id)
    }

    pub(crate) fn selected(&self) -> Option<&MediaFile> {
        self.file(self.selected.as_ref()?)
    }

    /// Works out the rows again. Call it after anything they depend on changes.
    pub(crate) fn rebuild(&mut self, settings: &Settings) {
        self.rows = rows::build(
            self.files(),
            &Query {
                search: self.search.text.trim(),
                only: self.only,
                sort: self.table.sort(),
                group_by: settings.group_by,
                closed: &self.closed,
                lang: settings.lang,
            },
        );
        self.version += 1;
    }

    fn select(&mut self, id: Option<FileId>) {
        match &id {
            Some(id) => self.table.select(id.0.clone()),
            None => {
                self.table.clear_selection();
                self.table.clear_cursor();
            }
        }
        self.selected = id;
    }

    /// Files a bulk action works on: the ticked ones that can be fixed.
    fn fixable(&self, among: impl Fn(&MediaFile) -> bool) -> Vec<FileId> {
        self.files()
            .iter()
            .filter(|f| f.verdict.fix == Fix::Possible && among(f))
            .map(|f| f.id.clone())
            .collect()
    }
}

// Asking the backend ------------------------------------------------------------------------------

impl State {
    pub(crate) fn load_profiles(&mut self) {
        self.backend.profiles(
            self.lang(),
            self.reply(|s, answer: crate::Result<Vec<Profile>>, tx| match answer {
                Ok(profiles) => {
                    // A device that is gone must not stay chosen.
                    let known = |id: &String| profiles.iter().any(|p| p.id == *id);
                    if s.settings.profile.as_ref().is_none_or(|id| !known(id)) {
                        s.settings.profile = profiles.first().map(|p| p.id.clone());
                    }
                    s.library.profiles = profiles;
                }
                Err(error) => s.fail(&error, tx),
            }),
        );
    }

    /// Reads a folder, or the folder of a video. What is on screen stays until the answer comes.
    pub(crate) fn open_library(&mut self, path: String, tx: &mut Tx) {
        self.page = Page::Library;
        self.read_library(path, tx);
    }

    fn read_library(&mut self, path: String, tx: &mut Tx) {
        if let Some(running) = self.library.scan.take() {
            self.cancel(running);
        }
        if !matches!(self.library.library, Load::Ready(_)) {
            self.library.library = Load::Waiting;
        }
        self.library.folder = Some(path.clone());
        let ask = self.ask();
        let job = self.job(JobKind::Scan, |s, id, answer, tx| {
            if s.library.scan != Some(id) {
                return;
            }
            s.library.scan = None;
            s.scanned(answer, tx);
            plan::library_read(s, tx);
        });
        self.library.scan = Some(job.id);
        self.backend.scan(path, ask, job);
        tx.instant();
    }

    pub(crate) fn rescan(&mut self, tx: &mut Tx) {
        if let Some(folder) = self.library.folder.clone() {
            self.open_library(folder, tx);
        }
    }

    /// Reads the folder again after files changed, without taking the person to it. False: no
    /// folder is open.
    pub(crate) fn reread(&mut self, tx: &mut Tx) -> bool {
        let Some(folder) = self.library.folder.clone() else {
            return false;
        };
        self.read_library(folder, tx);
        true
    }

    fn scanned(&mut self, answer: crate::Result<Library>, tx: &mut Tx) {
        tx.instant();
        let had_one = matches!(self.library.library, Load::Ready(_));
        let library = match answer {
            Ok(library) => library,
            Err(error) if had_one => {
                // The old list is still good. Say what happened and keep it.
                self.library.folder = self.library.library.ready().map(|l| l.folder.clone());
                self.fail(&error, tx);
                return;
            }
            Err(error) if error.kind == crate::ErrorKind::Cancelled => {
                self.library.library = Load::Empty;
                self.library.folder = None;
                return;
            }
            Err(error) => {
                self.library.library = Load::Failed(error);
                return;
            }
        };
        let screen = &mut self.library;
        let same = screen
            .library
            .ready()
            .is_some_and(|l| l.folder == library.folder);
        if !same {
            screen.closed.clear();
            screen.ticked.clear();
        }
        // A video someone just opened must be in view.
        if !same || library.opened.is_some() {
            screen.only = None;
            screen.search.clear();
        }
        let known: HashSet<&FileId> = library.files.iter().map(|f| &f.id).collect();
        screen.ticked.retain(|id| known.contains(id));
        let keep = library
            .opened
            .clone()
            .or_else(|| screen.selected.take())
            .filter(|id| known.contains(id));
        let folder = library.folder.clone();
        screen.folder = Some(folder.clone());
        screen.library = Load::Ready(library);
        screen.rebuild(&self.settings);
        let keep = keep.or_else(|| {
            let first = self.library.rows.rows.iter().find_map(|row| match row {
                Row::File(i) => Some(*i),
                Row::Group(_) => None,
            })?;
            Some(self.library.files().get(first)?.id.clone())
        });
        self.library.select(keep.clone());
        if let Some(id) = keep {
            self.library.table.reveal(id.0, tx);
        }
        self.set(|x| x.last_folder = Some(folder));
        self.load_live();
    }

    /// Judges the open library again after the device or the language changes.
    pub(crate) fn evaluate(&mut self) {
        if self.library.library.ready().is_none() {
            return;
        }
        let asked = self.ask();
        self.backend.evaluate(
            asked.clone(),
            self.reply(move |s, answer, tx| {
                if s.ask() != asked {
                    return;
                }
                match answer {
                    Ok(verdicts) => {
                        if let Some(library) = s.library.library.ready_mut() {
                            for (file, (id, verdict)) in library.files.iter_mut().zip(verdicts) {
                                if file.id == id {
                                    file.verdict = verdict;
                                }
                            }
                        }
                        s.library.rebuild(&s.settings);
                    }
                    Err(error) => s.fail(&error, tx),
                }
            }),
        );
    }

    /// Who is watching what. No Jellyfin, no news: a failure here is not worth a notice.
    fn load_live(&mut self) {
        self.backend.live_sessions(
            self.lang(),
            self.reply(|s, answer, _| s.library.live = answer.unwrap_or_default()),
        );
    }
}

pub(crate) fn choose_folder(s: &mut State, tx: &mut Tx) {
    if !s.backend.capabilities().local_files {
        crate::screens::browse::open(s, tx);
        return;
    }
    let options = FileDialogOptions {
        title: s
            .t("Open a folder of videos", "Abrir una carpeta de vídeos")
            .to_owned(),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |s: &mut State, answer, tx| match answer {
        Ok(Some(path)) => s.open_library(path.to_string_lossy().into_owned(), tx),
        Ok(None) => {}
        // Some Linux desktops have no folder dialog.
        Err(_) => crate::screens::browse::open(s, tx),
    });
}

/// Keys of this screen. True: used.
pub(crate) fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Command('f') => tx.focus("search", true),
        Key::Command('a') if !tx.text_focused() => tick_all(s, true),
        Key::Escape => return escape(s, tx),
        Key::Text(t) if t == " " && tx.focused().is_none_or(is_table) => {
            let Some(id) = s.library.selected.clone() else {
                return false;
            };
            preview::open(s, id, tx);
        }
        _ => return false,
    }
    true
}

fn is_table(key: &str) -> bool {
    key == "library-table"
}

/// Escape undoes the last thing that hides something: details, then the search, then the filter.
fn escape(s: &mut State, tx: &mut Tx) -> bool {
    if s.library.details_open {
        s.library.details_open = false;
    } else if let Some(scan) = s.library.scan {
        s.cancel(scan);
    } else if !s.library.search.text.is_empty() || s.library.only.is_some() {
        clear_filters(s);
        tx.blur();
    } else {
        return false;
    }
    true
}

fn clear_filters(s: &mut State) {
    s.library.search.clear();
    s.library.only = None;
    s.library.rebuild(&s.settings);
}

fn tick_all(s: &mut State, on: bool) {
    let ids: Vec<FileId> = s
        .library
        .rows
        .shown
        .iter()
        .filter_map(|&i| Some(s.library.files().get(i)?.id.clone()))
        .collect();
    tick(s, ids, on);
}

fn tick(s: &mut State, ids: Vec<FileId>, on: bool) {
    for id in ids {
        if on {
            s.library.ticked.insert(id);
        } else {
            s.library.ticked.remove(&id);
        }
    }
    s.library.version += 1;
}

// Drawing -----------------------------------------------------------------------------------------

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let screen = &s.library;
    match &screen.library {
        Load::Empty => return empty(s, k),
        Load::Waiting => return loading(s, k),
        Load::Failed(error) => return failed(s, error, k),
        Load::Ready(library) if library.files.is_empty() => return no_videos(s, k),
        Load::Ready(_) => {}
    }
    if screen.details_open && !room.wide() {
        return details::full(s, k);
    }
    let list = col()
        .key("list")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(space::M)
        .child(headline(s, k, room, layer))
        .when(!s.tools.ffmpeg || !s.tools.ffprobe, |c| {
            c.child(missing_tools(s, k))
        })
        .child(status_filter::view(s, k, room))
        .child(tools_row(s, k, room))
        .child(
            widgets::panel(k)
                .key("table-panel")
                .grow(1.0)
                .min_h(0.0)
                .child(if screen.rows.rows.is_empty() {
                    no_match(s, k)
                } else {
                    table::view(s, k, room)
                })
                .child(selection_bar(s, k, room)),
        );
    if room.wide() {
        row()
            .items_stretch()
            .gap(space::L)
            .child(list)
            .child(details::side(s, k))
    } else {
        col().child(list.w_full().min_h(0.0))
    }
}

/// "14 of 26 videos play directly on [Living room TV]": the answer and its question in one line.
fn headline(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let counts = s.library.files().iter().fold([0; 4], |mut n, f| {
        n[f.verdict.status as usize] += 1;
        n
    });
    let (direct, total) = (counts[0], s.library.files().len());
    let sentence = match (s.lang(), total) {
        (Lang::En, 1) if direct == 1 => "This video plays directly on".to_owned(),
        (Lang::En, 1) => "This video does not play directly on".to_owned(),
        (Lang::Es, 1) if direct == 1 => "Este vídeo se ve directamente en".to_owned(),
        (Lang::Es, 1) => "Este vídeo no se ve directamente en".to_owned(),
        (Lang::En, _) => format!("{direct} of {total} videos play directly on"),
        (Lang::Es, _) => format!("{direct} de {total} vídeos se ven directamente en"),
    };
    let names: Vec<&str> = s.library.profiles.iter().map(|p| p.name.as_str()).collect();
    let current = s
        .library
        .profiles
        .iter()
        .find(|p| Some(&p.id) == s.settings.profile.as_ref())
        .map(|p| p.name.as_str());
    let device = Select::new("device", &names)
        .label(s.t("Device", "Dispositivo"))
        .appearance(SelectAppearance::Field)
        .width(if room.narrow() { 200.0 } else { 220.0 })
        .current(current)
        .open(s.library.device_open)
        .on_toggle(|s: &mut State| s.library.device_open = !s.library.device_open)
        .on_close(|s: &mut State| s.library.device_open = false)
        .on_choose(|s: &mut State, name: &str, _: &mut Tx| {
            s.library.device_open = false;
            let chosen = s.library.profiles.iter().find(|p| p.name == name);
            let id = chosen.map(|p| p.id.clone());
            s.set(|x| x.profile = id);
        })
        .build(k, layer);
    row()
        .key("headline")
        .w_full()
        .gap(space::S)
        .items_center()
        .flex_wrap()
        .child(
            text(sentence)
                .key("headline-text")
                .role("heading")
                .font(theme::headline(k, room.narrow()))
                .color(k.c.text_base)
                .wrap()
                .max_w_full(),
        )
        .child(device)
}

/// Folder, search and grouping.
fn tools_row(s: &State, k: &Kit, room: Room) -> El {
    let folder = s.library.library.ready().map_or("", |l| l.folder.as_str());
    let folder = row()
        .key("folder")
        .gap(space::XS)
        .items_center()
        .min_w(0.0)
        .child(
            Button::new(s.t("Open folder", "Abrir carpeta"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State, tx: &mut Tx| choose_folder(s, tx))
                .build(k)
                .key("open-folder")
                .help(s.t(
                    "Open a folder of videos (Ctrl+O)",
                    "Abrir una carpeta de vídeos (Ctrl+O)",
                )),
        )
        .child(
            text(folder)
                .key("folder-path")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .truncate_middle()
                .help_when_truncated(folder)
                .px(space::S)
                .shrink()
                .min_w(0.0),
        )
        .child(
            IconButton::new(&theme::REFRESH)
                .variant(IconButtonVariant::Ghost)
                .label(s.t("Read the folder again", "Volver a leer la carpeta"))
                .help(s.t(
                    "Read the folder again (F5)",
                    "Volver a leer la carpeta (F5)",
                ))
                .on_press(|s: &mut State, tx: &mut Tx| s.rescan(tx))
                .build(k)
                .key("refresh"),
        );
    let hint = if room.narrow() {
        s.t("Search", "Buscar")
    } else {
        s.t(
            "Search name, codec or language",
            "Buscar nombre, códec o idioma",
        )
    };
    let search = TextInput::new(&s.library.search)
        .placeholder(hint)
        .label(s.t("Search videos", "Buscar vídeos"))
        .on_edit(|s: &mut State| &mut s.library.search)
        .on_change(|s: &mut State, _: &mut Tx| s.library.rebuild(&s.settings))
        // Without this, the first Escape would only leave the field.
        .on_key_preview(|s: &mut State, ev, _| {
            let clear = ev.key == Key::Escape && !s.library.search.text.is_empty();
            if clear {
                s.library.search.clear();
                s.library.rebuild(&s.settings);
            }
            clear
        })
        .build(k)
        .key("search");
    let options = [GroupBy::Series, GroupBy::Folder, GroupBy::Nothing];
    let labels = [
        s.t("Series", "Serie"),
        s.t("Folder", "Carpeta"),
        s.t("No groups", "Sin grupos"),
    ];
    let group = SegmentedControl::new(
        &labels,
        options.iter().position(|g| *g == s.settings.group_by),
    )
    .key("group-by")
    .label(s.t("Group by", "Agrupar por"))
    .segment_key(0, "group-series")
    .segment_key(1, "group-folder")
    .segment_key(2, "group-none")
    .look(SegmentedLook::recessed(k))
    .on_pick(move |s: &mut State, i, _| s.set(|x| x.group_by = options[i]));
    let group = if room.narrow() {
        group.width(Some(236.0)).build(k)
    } else {
        group.fit().build(k)
    };
    if room.narrow() {
        col().w_full().gap(space::S).child(folder.w_full()).child(
            row()
                .w_full()
                .gap(space::S)
                .items_center()
                .child(search.grow(1.0).min_w(0.0))
                .child(group),
        )
    } else {
        row()
            .key("tools")
            .w_full()
            .gap(space::M)
            .items_center()
            .child(folder.grow(1.0))
            .child(search.w(260.0))
            .child(group)
    }
}

fn missing_tools(s: &State, k: &Kit) -> El {
    Callout::warning()
        .title(s.t(
            "ffmpeg is missing",
            "Falta ffmpeg",
        ))
        .description(s.t(
            "You can see the library, but not preview, fix or cut videos. Install ffmpeg and open muxdesk again.",
            "Puedes ver la biblioteca, pero no previsualizar, arreglar ni cortar vídeos. Instala ffmpeg y vuelve a abrir muxdesk.",
        ))
        .build(k)
        .key("missing-tools")
}

/// Under the table: what is ticked and what can be done with it. Always there, so ticking the
/// first video does not move the table.
fn selection_bar(s: &State, k: &Kit, room: Room) -> El {
    let ticked = s.library.ticked.len();
    let shown = s.library.rows.shown.len();
    let all = shown > 0
        && s.library.rows.shown.iter().all(|&i| {
            s.library
                .files()
                .get(i)
                .is_some_and(|f| s.library.ticked.contains(&f.id))
        });
    let bar = row()
        .key("selection-bar")
        .w_full()
        .h(44.0)
        .px(space::M)
        .gap(space::S)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(
            rune_kit::Checkbox::new(all)
                .indeterminate(ticked > 0 && !all)
                .disabled(shown == 0)
                .label(if ticked == 0 {
                    s.t("Select all", "Seleccionar todo").to_owned()
                } else {
                    s.lang().n(
                        ticked,
                        ["selected", "selected"],
                        ["seleccionado", "seleccionados"],
                    )
                })
                .on_toggle(move |s: &mut State| tick_all(s, !all))
                .build(k)
                .key("select-all"),
        );
    if ticked == 0 {
        // On a small window the selected video needs a way to its details.
        return match s.library.selected() {
            Some(_) if !room.wide() => bar.child(el().grow(1.0)).child(
                Button::new(s.t("Details", "Detalles"))
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| s.library.details_open = true)
                    .build(k)
                    .key("show-details"),
            ),
            _ => bar,
        };
    }
    let fixable = s.library.fixable(|f| s.library.ticked.contains(&f.id));
    let fix = match s.lang() {
        Lang::En => format!("Fix {}", fixable.len()),
        Lang::Es => format!("Arreglar {}", fixable.len()),
    };
    bar.child(
        Button::new(s.t("Clear", "Deseleccionar"))
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| {
                s.library.ticked.clear();
                s.library.version += 1;
            })
            .build(k)
            .key("clear-ticks"),
    )
    .child(el().grow(1.0))
    .child(
        Button::new(s.t("Clean tracks", "Limpiar pistas"))
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State, tx: &mut Tx| shell::go(s, Page::Clean, tx))
            .build(k)
            .key("clean-ticked"),
    )
    .when(!fixable.is_empty(), |bar| {
        bar.child(
            widgets::primary(fix)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State, tx: &mut Tx| fix_files(s, fixable.clone(), tx))
                .build(k)
                .key("fix-ticked"),
        )
    })
}

/// Every Fix button ends here: it asks for a plan and shows it. Nothing is written.
pub(crate) fn fix_files(s: &mut State, files: Vec<FileId>, tx: &mut Tx) {
    let ask = s.ask();
    plan::open(s, PlanRequest::Fix { files, ask }, tx);
}

// The states without a table ------------------------------------------------------------------------

fn open_button(s: &State, k: &Kit) -> El {
    widgets::primary(s.t("Open folder", "Abrir carpeta"))
        .on_press(|s: &mut State, tx: &mut Tx| choose_folder(s, tx))
        .build(k)
        .key("open-folder")
}

fn empty(s: &State, k: &Kit) -> El {
    let body = if s.backend.capabilities().local_files {
        s.t(
            "Open a folder, or drop one here. muxdesk reads it and says which videos your device plays directly. It changes nothing.",
            "Abre una carpeta o suéltala aquí. muxdesk la lee y te dice qué vídeos reproduce tu dispositivo directamente. No cambia nada.",
        )
    } else {
        s.t(
            "Open a folder. muxdesk reads it and says which videos your device plays directly. It changes nothing.",
            "Abre una carpeta. muxdesk la lee y te dice qué vídeos reproduce tu dispositivo directamente. No cambia nada.",
        )
    };
    Blank {
        title: s.t("Open your videos", "Abre tus vídeos"),
        body,
        detail: "",
        action: Some(open_button(s, k)),
    }
    .build(k)
}

fn loading(s: &State, k: &Kit) -> El {
    let job = s.jobs.iter().find(|j| Some(j.id) == s.library.scan);
    let title = match job.map(|j| (j.progress.done, j.progress.total)) {
        Some((done, Some(total))) => match s.lang() {
            Lang::En => format!("Reading {done} of {total} videos"),
            Lang::Es => format!("Leyendo {done} de {total} vídeos"),
        },
        _ => s.t("Looking for videos", "Buscando vídeos").to_owned(),
    };
    widgets::waiting(
        &title,
        job.map_or("", |j| j.progress.item.as_str()),
        job.and_then(shell::fraction),
        s.library.scan.map(|id| {
            Button::new(s.t("Cancel", "Cancelar"))
                .variant(ButtonVariant::Neutral)
                .on_press(move |s: &mut State| s.cancel(id))
                .build(k)
                .key("scan-cancel")
        }),
        k,
    )
}

fn failed(s: &State, error: &crate::Error, k: &Kit) -> El {
    let (body, detail) = shell::error_text(s, error);
    let folder = s.library.folder.as_deref().unwrap_or_default();
    let title = match s.lang() {
        Lang::En => format!("{folder} cannot be opened"),
        Lang::Es => format!("No se puede abrir {folder}"),
    };
    let retry = Button::new(s.t("Try again", "Probar otra vez"))
        .variant(ButtonVariant::Neutral)
        .on_press(|s: &mut State, tx: &mut Tx| s.rescan(tx))
        .build(k)
        .key("retry");
    Blank {
        title: &title,
        body: &body,
        detail: &detail,
        action: Some(row().gap(space::S).child(retry).child(open_button(s, k))),
    }
    .build(k)
}

fn no_videos(s: &State, k: &Kit) -> El {
    Blank {
        title: s.t("No videos in this folder", "No hay vídeos en esta carpeta"),
        body: s.t(
            "muxdesk looks for MKV, MP4, M4V, MOV, WebM, AVI, TS and M2TS files, also in the folders inside.",
            "muxdesk busca archivos MKV, MP4, M4V, MOV, WebM, AVI, TS y M2TS, también en las carpetas de dentro.",
        ),
        detail: s.library.folder.as_deref().unwrap_or_default(),
        action: Some(open_button(s, k)),
    }
    .build(k)
}

fn no_match(s: &State, k: &Kit) -> El {
    let title = match s.library.only {
        Some(status) if s.library.search.text.trim().is_empty() => match s.lang() {
            Lang::En => format!("No videos in “{}”", i18n::status(Lang::En, status)),
            Lang::Es => format!("No hay vídeos en «{}»", i18n::status(Lang::Es, status)),
        },
        _ => s.t("No video matches", "Ningún vídeo coincide").to_owned(),
    };
    Blank {
        title: &title,
        body: s.t(
            "Search looks at names, folders, codecs, languages and reasons.",
            "La búsqueda mira nombres, carpetas, códecs, idiomas y motivos.",
        ),
        detail: "",
        action: Some(
            Button::new(s.t("Show all videos", "Ver todos los vídeos"))
                .variant(ButtonVariant::Neutral)
                .on_press(clear_filters)
                .build(k)
                .key("clear-filters"),
        ),
    }
    .build(k)
    .grow(1.0)
}

/// Row `i` of the table.
fn row_at(s: &State, i: usize) -> Option<&Row> {
    s.library.rows.rows.get(i)
}
