//! The frame around every screen: tabs, running job, menu, notices and shortcuts.
//! `docs/dev/rune-ui.md`, "Shell".

use rune::{Cx, El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem,
    Placement, SegmentedControl, Toast, ToastRegion, root,
};

use crate::i18n;
use crate::model::{Lang, Theme};
use crate::screens::{
    backups, browse, clean, clip, jellyfin, library, plan, preview, settings, sync, sync::Then,
};
use crate::state::{JobKind, Notice, Page, Running, State};
use crate::theme::{self, space};
use crate::widgets::{self, When};

/// How much room there is. Screens lay out from this, never from pixels of their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Room {
    pub width: f32,
}

impl Room {
    /// A phone, or a window at the side of another one.
    pub(crate) fn narrow(self) -> bool {
        self.width < 720.0
    }

    /// Enough for a panel at the side of the main content.
    pub(crate) fn wide(self) -> bool {
        self.width >= 1080.0
    }

    pub(crate) fn margin(self) -> f32 {
        if self.narrow() { space::S } else { space::L }
    }
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = s.kit(cx.system_dark());
    let room = Room {
        width: cx.window_size().0,
    };
    // Dialogs, menus and lists float over the page: anything that needs it pushes here.
    let mut layer = Vec::new();
    let page = match s.page {
        Page::Library => library::view(s, k, room, &mut layer),
        Page::Clean => clean::view(s, k, room, &mut layer),
        Page::Backups => backups::view(s, k, room, &mut layer),
        Page::Settings => settings::view(s, k, room, &mut layer),
        Page::Plan => plan::view(s, k, room, &mut layer),
        Page::Sync => sync::view(s, k, room, &mut layer),
        Page::Clip => clip::view(s, k, room, &mut layer),
    };
    let body = col()
        .key("app")
        .w_full()
        .h_full()
        .fill(k.c.page)
        .on_drop_files(|s: &mut State, paths, tx| {
            if s.backend.capabilities().local_files
                && !dialog_open(s)
                && let Some(path) = paths.first()
            {
                let path = path.to_string_lossy().into_owned();
                sync::leave(s, Then::Open(path), tx);
            }
        })
        .child(top_bar(s, k, room, &mut layer))
        .child(
            page.key("page")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(room.margin()),
        );
    preview::overlay(s, k, room, &mut layer);
    jellyfin::overlay(s, k, room, &mut layer);
    browse::overlay(s, k, room, &mut layer);
    plan::overlay(s, k, room, &mut layer);
    if !s.notices.is_empty() {
        let toasts = s.notices.iter().map(|n| toast(n, k));
        let mut region = ToastRegion::new();
        for t in toasts {
            region = region.toast(t);
        }
        layer.push(region.build(k));
    }
    root(body, layer)
}

fn top_bar(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let labels = [
        s.t("Library", "Biblioteca"),
        s.t("Clean tracks", "Limpiar pistas"),
        s.t("Backups", "Copias"),
        s.t("Settings", "Ajustes"),
    ];
    // A page opened from a video belongs to the library.
    let current = Page::TABS.iter().position(|p| *p == s.page).unwrap_or(0);
    let mut tabs = SegmentedControl::new(&labels, Some(current))
        .key("tabs")
        .label(s.t("Sections", "Secciones"))
        .look(theme::tabs(k))
        .on_pick(|s: &mut State, i, tx| sync::leave(s, Then::Go(Page::TABS[i]), tx));
    for (i, key) in ["tab-library", "tab-clean", "tab-backups", "tab-settings"]
        .into_iter()
        .enumerate()
    {
        tabs = tabs.segment_key(i, key);
    }
    let tabs = if room.narrow() {
        // What the menu button leaves.
        tabs.width(Some(room.width - 2.0 * room.margin() - 44.0))
    } else {
        tabs.fit()
    };
    let bar = row()
        .key("top-bar")
        .w_full()
        .h(48.0)
        .px(room.margin())
        .gap(space::M)
        .items_center()
        .fill(k.c.bg_deep)
        .when(!room.narrow(), |bar| bar.child(mark(k)))
        .child(tabs.build(k))
        .child(el().grow(1.0));
    // The first read of a folder fills the page and has its own Cancel there.
    let job = s
        .jobs
        .iter()
        .rfind(|j| Some(j.id) != s.library.scan || s.library.library.ready().is_some());
    let bar = match job {
        Some(job) if !room.narrow() => bar.child(running(s, job, k, false)),
        _ => bar,
    };
    let bar = bar.child(menu(s, k, layer));
    match job {
        Some(job) if room.narrow() => col()
            .w_full()
            .fill(k.c.bg_deep)
            .child(bar)
            .child(row().w_full().px(space::S).child(running(s, job, k, true))),
        _ => bar,
    }
}

/// The app icon in small: a file is a picture, a sound and a text on top of each other.
fn mark(k: &Kit) -> El {
    use crate::model::Layer::{Audio, Subtitles, Video};
    col()
        .key("mark")
        .gap(2.0)
        .role("img")
        .label("muxdesk")
        .children(
            [(Video, 20.0), (Audio, 20.0), (Subtitles, 13.0)]
                .map(|(l, width)| el().size(width, 4.0).radius(1.5).fill(theme::layer(k, l))),
        )
}

/// The newest job, wherever the person is.
fn running(s: &State, job: &Running, k: &Kit, full: bool) -> El {
    let what = match job.kind {
        JobKind::Scan => s.t("Reading videos", "Leyendo vídeos"),
        JobKind::Apply => s.t("Writing files", "Escribiendo archivos"),
        JobKind::Waveform => s.t("Reading audio", "Leyendo el audio"),
        JobKind::Align => s.t("Aligning", "Alineando"),
        JobKind::Clip => s.t("Exporting clip", "Exportando clip"),
    };
    let p = &job.progress;
    let count = match p.total {
        Some(total) if total > 1 => format!("{} / {total}", p.done),
        _ => String::new(),
    };
    let id = job.id;
    row()
        .key("job")
        .gap(space::S)
        .items_center()
        .when(full, |r| r.w_full().py(space::XS))
        .child(text(what).font(k.ty.text_small).color(k.c.text_base))
        .child(
            text(count)
                .key("job-count")
                .font(k.ty.text_small)
                .color(k.c.text_muted),
        )
        .child(
            if full { col().grow(1.0) } else { col().w(96.0) }.child(widgets::progress(
                what,
                fraction(job),
                4.0,
                k,
            )),
        )
        .child(
            Button::new(s.t("Cancel", "Cancelar"))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State| s.cancel(id))
                .build(k)
                .key("job-cancel"),
        )
}

/// 0 to 1 over the whole job, or nothing while it is still counting.
pub(crate) fn fraction(job: &Running) -> Option<f32> {
    let p = &job.progress;
    let total = p.total.filter(|t| *t > 0)? as f32;
    Some(((p.done as f32 + p.fraction.unwrap_or(0.0)) / total).clamp(0.0, 1.0))
}

fn menu(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let theme = |label: &str, key: &str, theme: Theme| {
        MenuItem::new(label)
            .key(key)
            .radio(s.settings.theme == theme)
            .on_select(move |s: &mut State| s.set(|x| x.theme = theme))
    };
    let lang = |label: &str, key: &str, lang: Lang| {
        MenuItem::new(label)
            .key(key)
            .radio(s.settings.lang == lang)
            .on_select(move |s: &mut State| s.set(|x| x.lang = lang))
    };
    let label = s.t("Menu", "Menú");
    Menu::new("app-menu")
        .label(label)
        .placement(Placement::BottomEnd)
        .open(s.menu_open)
        .on_toggle(|s: &mut State| s.menu_open = !s.menu_open)
        .on_close(|s: &mut State| s.menu_open = false)
        .item(
            MenuItem::new(s.t("Read the folder again", "Volver a leer la carpeta"))
                .key("menu-refresh")
                .shortcut("F5")
                .disabled(s.library.folder.is_none())
                .on_select_tx(|s: &mut State, tx| sync::leave(s, Then::ReadAgain, tx)),
        )
        .separator()
        .group_label(s.t("Theme", "Tema"))
        .item(theme(
            s.t("Same as the system", "Como el sistema"),
            "theme-system",
            Theme::System,
        ))
        .item(theme(s.t("Light", "Claro"), "theme-light", Theme::Light))
        .item(theme(s.t("Dark", "Oscuro"), "theme-dark", Theme::Dark))
        .separator()
        .group_label(s.t("Language", "Idioma"))
        .item(lang("English", "lang-en", Lang::En))
        .item(lang("Español", "lang-es", Lang::Es))
        .trigger(
            IconButton::new(&theme::MORE)
                .variant(IconButtonVariant::Ghost)
                .label(label)
                .build(k)
                .key("app-menu-button"),
        )
        .build(k, layer)
}

fn toast(n: &Notice, k: &Kit) -> El {
    let id = n.id;
    let icon = if n.is_error {
        &rune_kit::glyphs::WARNING
    } else {
        &rune_kit::glyphs::CIRCLE_CHECK
    };
    let mut toast = Toast::new(format!("notice-{id}"), n.title.as_str())
        .icon(k, icon)
        .wrap_title(true)
        .closable()
        .on_close(move |s: &mut State| s.notices.retain(|n| n.id != id));
    if !n.detail.is_empty() {
        toast = toast.description(n.detail.as_str());
    }
    toast.build(k)
}

/// Leaves for another section.
pub(crate) fn go(s: &mut State, page: Page, tx: &mut Tx) {
    s.page = page;
    match page {
        Page::Backups => backups::entered(s, tx),
        Page::Settings => settings::entered(s, tx),
        Page::Clean => clean::entered(s, tx),
        _ => {}
    }
}

/// An open dialog owns the keyboard and what is dropped on the window.
fn dialog_open(s: &State) -> bool {
    preview::is_open(s)
        || sync::is_asking(s)
        || jellyfin::is_open(s)
        || browse::is_open(s)
        || plan::confirm_open(s)
        || backups::has_question(s)
}

/// Window-wide shortcuts. A focused control takes its keys first. True: the key was used.
pub(crate) fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if dialog_open(s) {
        return false;
    }
    match &ev.key {
        Key::Command('o') => sync::leave(s, Then::ChooseFolder, tx),
        Key::Command('r') | Key::Function(5) => sync::leave(s, Then::ReadAgain, tx),
        Key::Command('s') if ev.mods.shift && matches!(s.page, Page::Library | Page::Sync) => {
            sync::toggle(s, tx);
        }
        Key::Command(digit @ '1'..='4') => {
            let page = Page::TABS[*digit as usize - '1' as usize];
            sync::leave(s, Then::Go(page), tx);
        }
        _ => {
            return match s.page {
                Page::Library => library::on_key(s, ev, tx),
                Page::Sync => sync::on_key(s, ev, tx),
                _ => false,
            };
        }
    }
    true
}

/// A sentence for each error, with the technical part under it.
pub(crate) fn error_text(s: &State, error: &crate::Error) -> (String, String) {
    (i18n::error(s.lang(), error), error.detail.clone())
}
