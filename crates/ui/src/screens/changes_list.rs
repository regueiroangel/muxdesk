//! The list of what a plan does to each file: one block per video, one line per change, the
//! verdict before and after. Review changes shows it before and while applying, and Clean tracks
//! shows it live. Only the drawing lives here; every screen keeps its own state.

use rune::{Align, Color, El, Icon, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, glyphs};

use crate::i18n;
use crate::model::{Change, ChangeKind, FileId, FilePlan, Lang, Plan, Status};
use crate::state::State;
use crate::theme::{self, space};
use crate::widgets::{self};

/// How many files a list shows on its own; a button brings up the rest.
pub(crate) const LIMIT: usize = 60;

/// A tilde, for "~ Change".
static TILDE: Icon = Icon {
    name: "changes-tilde",
    view: 12.0,
    body: r#"<path d="M2.5 8.4C3.8 5 5 5 6 6.9s2.4 2.6 3.5.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};

/// Two arrows, up and down, for "↕ Reorder".
static REORDER: Icon = Icon {
    name: "changes-reorder",
    view: 12.0,
    body: r#"<path d="M4.2 9.4V3.2M4.2 3.2L2.6 4.8M4.2 3.2l1.6 1.6M7.8 2.6v6.2M7.8 8.8l-1.6-1.6M7.8 8.8l1.6-1.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Word of a change, after its sign: "+ Add", "– Remove", "~ Change", "↕ Reorder".
fn kind_word(lang: Lang, kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Keep => lang.t("Keep", "Se queda"),
        ChangeKind::Add => lang.t("Add", "Añadir"),
        ChangeKind::Remove => lang.t("Remove", "Quitar"),
        ChangeKind::Modify => lang.t("Change", "Cambiar"),
        ChangeKind::Reorder => lang.t("Reorder", "Reordenar"),
    }
}

/// Sign of a change. Colours come from the layer, never from the kind.
fn kind_icon(kind: ChangeKind) -> &'static Icon {
    match kind {
        ChangeKind::Add => &glyphs::PLUS,
        ChangeKind::Remove => &glyphs::MINUS,
        ChangeKind::Modify => &TILDE,
        ChangeKind::Keep | ChangeKind::Reorder => &REORDER,
    }
}

/// The verdict a file goes from and to, as shapes: "■ Transcode → ● Direct". `None` when the plan
/// says nothing about it (a clean keeps the verdict).
fn verdict_change(s: &State, file: &FileId, after: Option<Status>, k: &Kit) -> Option<El> {
    let after = after?;
    let before = s.library.file(file)?.verdict.status;
    if before == after {
        return None;
    }
    let lang = s.lang();
    let said = format!(
        "{} → {}",
        i18n::status(lang, before),
        i18n::status(lang, after)
    );
    Some(
        row()
            .gap(6.0)
            .items_center()
            .role("img")
            .label(said.clone())
            .child(widgets::shape(before, k))
            .child(icon(&glyphs::CHEVRON_RIGHT, 9.0).color(k.c.text_faint))
            .child(widgets::shape(after, k))
            .help(said),
    )
}

/// One file of the plan: its name, its verdict change, one line per change, its
/// limits and warnings, and
/// whatever the screen wants to add under it (its progress, say). `muted` is for a list that is
/// being worked out again and may not be true in a moment.
pub(crate) fn file(s: &State, fp: &FilePlan, tail: Option<El>, muted: bool, k: &Kit) -> El {
    let (name_color, line_color, note_color) = if muted {
        (k.c.text_muted, k.c.text_faint, k.c.text_faint)
    } else {
        (k.c.text_base, k.c.text_muted, k.c.text_faint)
    };
    let name = text(fp.name.as_str())
        .font(k.ty.text_small_medium)
        .color(name_color)
        .truncate_middle()
        .help_when_truncated(fp.name.as_str())
        .max_w_full();
    let said = verdict_change(s, &fp.file, fp.after, k);
    let head = if let Some(said) = said {
        col().w_full().min_w(0.0).gap(2.0).child(name).child(said)
    } else {
        name
    };
    let mut block = col()
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(space::XS)
        .child(head);
    if let Some(tail) = tail {
        // What is happening to this file goes right under its name, so it reads as its own.
        block = block.child(tail);
    }
    block = block
        .children(
            fp.changes
                .iter()
                .filter(|change| change.kind != ChangeKind::Keep)
                .map(|change| change_line(s, change, name_color, line_color, k)),
        )
        .children(new_name(s, fp).map(|said| {
            text(said)
                .font(k.ty.text_small)
                .color(line_color)
                .wrap()
                .max_w_full()
        }))
        .children(fp.limits.iter().chain(&fp.warnings).map(|note| {
            row()
                .w_full()
                .min_w(0.0)
                .gap(space::S)
                .items_start()
                .pt(2.0)
                .child(icon(&glyphs::WARNING, 12.0).color(k.c.warning.icon))
                .child(
                    text(note.as_str())
                        .font(k.ty.text_small)
                        .color(note_color)
                        .wrap()
                        .shrink()
                        .min_w(0.0)
                        .grow(1.0),
                )
        }));
    block
}

/// "New file: Low Tide.mp4", unless a change already names it.
fn new_name(s: &State, fp: &FilePlan) -> Option<String> {
    let name = fp.output_name.as_deref()?;
    if fp.changes.iter().any(|change| change.text.contains(name)) {
        return None;
    }
    Some(match s.lang() {
        Lang::En => format!("New file: {name}"),
        Lang::Es => format!("Archivo nuevo: {name}"),
    })
}

/// "▌+ Add      AAC 5.1 from the DTS 5.1 track": the layer it is about, the kind and one sentence.
fn change_line(s: &State, change: &Change, head: Color, body: Color, k: &Kit) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .gap(space::S)
        .items_start()
        .child(
            el().size(3.0, 14.0)
                .radius(1.5)
                .fill(theme::layer(k, change.layer))
                .a11y_hidden(),
        )
        .child(icon(kind_icon(change.kind), 11.0).color(head))
        .child(
            text(kind_word(s.lang(), change.kind))
                .font(k.ty.text_small)
                .color(head),
        )
        .child(
            text(change.text.as_str())
                .font(k.ty.text_small)
                .color(body)
                .wrap()
                .align(Align::Start)
                .shrink()
                .min_w(0.0)
                .grow(1.0),
        )
}

/// The plan's files, the first [`LIMIT`] of them unless `show_all`, and the button for the rest.
/// `on_show_all` turns `show_all` on in the screen that owns the choice.
pub(crate) fn list(
    s: &State,
    plan: &Plan,
    show_all: bool,
    muted: bool,
    on_show_all: impl Fn(&mut State) + 'static,
    k: &Kit,
) -> El {
    let shown = if show_all || plan.files.len() <= LIMIT {
        plan.files.len()
    } else {
        LIMIT
    };
    let mut content = col().w_full().min_w(0.0).gap(space::L).children(
        plan.files[..shown]
            .iter()
            .map(|fp| file(s, fp, None, muted, k)),
    );
    if shown < plan.files.len() {
        let hidden = plan.files.len() - shown;
        content = content.child(
            Button::new(match s.lang() {
                Lang::En => format!("Show {hidden} more files"),
                Lang::Es => format!("Ver {hidden} archivos más"),
            })
            .variant(ButtonVariant::Ghost)
            .on_press(on_show_all)
            .build(k)
            .key("changes-more"),
        );
    }
    content
}

/// "2 more videos stay as they are.", under a list that does not name them all.
pub(crate) fn unchanged(lang: Lang, n: usize) -> String {
    match n {
        0 => String::new(),
        1 => lang
            .t(
                "1 more video stays as it is.",
                "1 vídeo más se queda como está.",
            )
            .to_owned(),
        _ => match lang {
            Lang::En => format!("{n} more videos stay as they are."),
            Lang::Es => format!("{n} vídeos más se quedan como están."),
        },
    }
}
