//! The table. Only the rows on screen exist, so ten thousand videos cost the same as twenty.

use std::borrow::Cow;

use rune::{Align, El, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Cell, Checkbox, ControlSize, Kit, Table, TableColumn, TableRowNesting,
    TableStyle,
};

use super::rows::{Group, Row};
use super::{details, fix_files, row_at, tick};
use crate::model::*;
use crate::screens::preview;
use crate::shell::Room;
use crate::state::State;
use crate::theme::{self, space};
use crate::widgets::{self, When};
use crate::{format, i18n, why};

/// Columns by how much room there is. "File" also says the verdict and why when they have no
/// column of their own.
fn columns(s: &State, room: Room) -> Vec<TableColumn> {
    let file = TableColumn::new("file", s.t("File", "Archivo"))
        .flex(2.2)
        .min(150.0)
        .sortable()
        .row_header(true);
    let fix = TableColumn::new("fix", s.t("Fix", "Arreglo"))
        .width(88.0)
        .resizable(false);
    if room.narrow() {
        return vec![file, fix];
    }
    let mut columns = vec![
        file,
        TableColumn::new("status", s.t("Verdict", "Resultado"))
            .width(140.0)
            .min(110.0)
            .sortable(),
        TableColumn::new("why", s.t("Why", "Por qué"))
            .flex(1.6)
            .min(180.0)
            .sortable(),
        fix,
    ];
    let side = |id: &str, title: &str, width: f32| {
        TableColumn::new(id, title)
            .width(width)
            .min(56.0)
            .sortable()
    };
    if room.width >= 1440.0 {
        columns.push(side("video", s.t("Video", "Vídeo"), 120.0));
    }
    if room.width >= 1700.0 {
        columns.push(side("audio", "Audio", 120.0));
        columns.push(side("subtitles", s.t("Subtitles", "Subtítulos"), 120.0));
    }
    columns.push(side("length", s.t("Length", "Duración"), 82.0).align(Align::End));
    columns.push(side("size", s.t("Size", "Tamaño"), 82.0).align(Align::End));
    columns
}

pub(super) fn view(s: &State, k: &Kit, room: Room) -> El {
    let (kit, lang, narrow) = (k.clone(), s.lang(), room.narrow());
    let mut style = TableStyle::from_kit(k);
    // Lengths, sizes and episode numbers line up from row to row.
    style.font = theme::digits(style.font);
    style.row_height = if narrow { 54.0 } else { 34.0 };
    let grouped = s.settings.group_by != GroupBy::Nothing;
    let mut table = Table::new(
        |s: &State| &s.library.table,
        |s: &mut State| &mut s.library.table,
        |s: &State| s.library.rows.rows.len(),
        |s: &State, i| {
            Cow::Borrowed(match row_at(s, i) {
                Some(Row::Group(g)) => g.key.as_str(),
                Some(Row::File(f)) => s.library.files().get(*f).map_or("", |f| f.id.0.as_str()),
                None => "",
            })
        },
    )
    .name(s.t("Videos", "Vídeos"))
    .style(style)
    .version(s.library.version)
    .row_version(move |s: &State, i| (s.library.version, i, lang, narrow))
    .cell(move |s: &State, i, column| match row_at(s, i) {
        Some(Row::Group(g)) if column == "file" => Cell::el(group(s, g, &kit, narrow)),
        Some(Row::File(f)) => match s.library.files().get(*f) {
            Some(file) => cell(s, file, column, &kit, narrow),
            None => Cell::text(""),
        },
        _ => Cell::text(""),
    })
    .on_sort(|s: &mut State, _, _, _| s.library.rebuild(&s.settings))
    .on_select(|s: &mut State, id, _| {
        if let Some(file) = s.library.files().iter().find(|f| f.id.0 == id) {
            s.library.selected = Some(file.id.clone());
        }
    })
    .on_open(|s: &mut State, id, tx| {
        if s.library.files().iter().any(|f| f.id.0 == id) {
            preview::open(s, FileId(id.to_owned()), tx);
        } else {
            toggle(s, id);
        }
    });
    for column in columns(s, room) {
        table = table.column(column);
    }
    if grouped {
        table = table
            .tree_column("file")
            .tree_indent(12.0)
            .row_nesting(|s: &State, i| match row_at(s, i) {
                Some(Row::Group(g)) => TableRowNesting::branch(0, g.open).span_columns(true),
                _ => TableRowNesting::leaf(1),
            })
            .on_toggle(|s: &mut State, id, _, _| toggle(s, id));
    }
    table.build(s, k).grow(1.0).min_h(0.0)
}

/// Opens or closes a group.
fn toggle(s: &mut State, key: &str) {
    if !s.library.closed.remove(key) {
        s.library.closed.insert(key.to_owned());
    }
    s.library.rebuild(&s.settings);
}

fn cell(s: &State, file: &MediaFile, column: &str, k: &Kit, narrow: bool) -> Cell {
    let lang = s.lang();
    match column {
        "file" => Cell::el(name(s, file, k, narrow)).label(file.name.as_str()),
        "status" => Cell::el(widgets::verdict(lang, file.verdict.status, k))
            .label(i18n::status(lang, file.verdict.status)),
        "why" => match why::main_reason(lang, &file.verdict) {
            Some((reason, short)) => {
                let label = short.clone();
                Cell::el(reason_line(reason, short, k).help(all_reasons(&file.verdict)))
                    .label(label)
            }
            None => Cell::text(""),
        },
        "fix" => fix(s, file, k),
        "video" => Cell::text(file.video.as_ref().map(format::video).unwrap_or_default()).muted(),
        "audio" => languages(
            file.audio.iter().map(|a| a.language.as_str()),
            details::audio(lang, file),
            k,
        ),
        "subtitles" => languages(
            file.subtitles.iter().map(|t| t.language.as_str()),
            details::subtitles(lang, file),
            k,
        ),
        "length" => Cell::text(format::duration(file.duration_ms)).muted(),
        "size" => Cell::text(format::size(lang, file.size_bytes)).muted(),
        _ => Cell::text(""),
    }
}

/// The languages of some tracks, with everything about each track in the tooltip.
fn languages<'a>(
    tracks: impl Iterator<Item = &'a str>,
    lines: Vec<(String, String)>,
    k: &Kit,
) -> Cell {
    let codes = codes(tracks);
    let lines: Vec<String> = lines
        .iter()
        .map(|(l, facts)| format!("{l}: {facts}"))
        .collect();
    Cell::el(
        text(codes.as_str())
            .font(k.ty.text_small)
            .color(k.c.text_muted)
            .truncate()
            .help(lines.join("\n")),
    )
    .label(codes)
}

/// "ENG JPN SPA", each once.
fn codes<'a>(languages: impl Iterator<Item = &'a str>) -> String {
    let mut seen: Vec<String> = Vec::new();
    for code in languages.filter(|c| !matches!(*c, "" | "und")) {
        let code = code.to_uppercase();
        if !seen.contains(&code) {
            seen.push(code);
        }
    }
    seen.join(" ")
}

fn reason_line(reason: &Reason, short: String, k: &Kit) -> El {
    row()
        .gap(space::S)
        .items_center()
        .min_w(0.0)
        .child(widgets::stack(reason.layer, k))
        .child(
            text(short)
                .font(k.ty.text_small)
                .color(k.c.text_base)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
}

fn all_reasons(verdict: &Verdict) -> String {
    let all: Vec<&str> = verdict.reasons.iter().map(|r| r.detail.as_str()).collect();
    all.join("\n")
}

fn name(s: &State, file: &MediaFile, k: &Kit, narrow: bool) -> El {
    let lang = s.lang();
    // Under its series, a video is its episode: the name would say the series again and again.
    let short = file
        .episode
        .as_ref()
        .filter(|_| s.settings.group_by == GroupBy::Series)
        .map(|e| {
            let text = format!("S{:02}E{:02}  {}", e.season, e.number, e.title);
            text.trim_end().to_owned()
        });
    // Elsewhere the end of the name tells episodes apart, so the middle is what goes.
    let title = text(short.as_deref().unwrap_or(&file.name))
        .font(theme::digits(k.ty.text_small))
        .color(k.c.text_base)
        .truncate_middle()
        .help_when_truncated(file.name.as_str())
        .shrink()
        .min_w(0.0);
    let content = if narrow {
        let why = match why::main_reason(lang, &file.verdict) {
            Some((_, short)) => short,
            None => i18n::status(lang, file.verdict.status).to_owned(),
        };
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(1.0)
            .child(title.max_w_full())
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .min_w(0.0)
                    .child(
                        widgets::shape(file.verdict.status, k)
                            .role("img")
                            .label(i18n::status(lang, file.verdict.status)),
                    )
                    .child(
                        text(why)
                            .font(k.ty.text_xsmall)
                            .color(k.c.text_muted)
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    ),
            )
    } else {
        title
    };
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(space::S)
        .items_center()
        .child(ticks(s, std::slice::from_ref(&file.id), &file.name, k))
        .child(content)
}

/// A checkbox over one video or a whole group.
fn ticks(s: &State, ids: &[FileId], what: &str, k: &Kit) -> El {
    let on = ids
        .iter()
        .filter(|id| s.library.ticked.contains(*id))
        .count();
    let all = on == ids.len();
    let label = match s.lang() {
        Lang::En => format!("Select {what}"),
        Lang::Es => format!("Seleccionar {what}"),
    };
    let ids = ids.to_vec();
    Checkbox::new(all)
        .indeterminate(on > 0 && !all)
        .label(label)
        .hide_label()
        .on_toggle(move |s: &mut State| tick(s, ids.clone(), !all))
        .build(k)
        .key("tick")
}

fn fix(s: &State, file: &MediaFile, k: &Kit) -> Cell {
    match file.verdict.fix {
        Fix::NotNeeded => Cell::text(""),
        Fix::Possible => {
            let id = file.id.clone();
            Cell::el(
                Button::new(s.t("Fix", "Arreglar"))
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        fix_files(s, vec![id.clone()], tx);
                    })
                    .build(k)
                    .key("fix"),
            )
        }
        Fix::Impossible(why) => Cell::el(
            text(s.t("No fix", "Sin arreglo"))
                .font(k.ty.text_small)
                .color(k.c.text_faint)
                .help(why::no_fix(s.lang(), why)),
        ),
    }
}

/// A group in one line: what it is, how it is doing and one button for all of it.
fn group(s: &State, g: &Group, k: &Kit, narrow: bool) -> El {
    let name = match (g.name.as_str(), s.settings.group_by) {
        ("", GroupBy::Series) => s.t("Films and other videos", "Películas y otros vídeos"),
        ("", _) => s.t("In this folder", "En esta carpeta"),
        (name, _) => name,
    };
    let files: Vec<&MediaFile> = g
        .files
        .iter()
        .filter_map(|&i| s.library.files().get(i))
        .collect();
    let ids: Vec<FileId> = files.iter().map(|f| f.id.clone()).collect();
    let fixable: Vec<FileId> = files
        .iter()
        .filter(|f| f.verdict.fix == Fix::Possible)
        .map(|f| f.id.clone())
        .collect();
    let mut summary = row().gap(space::M).items_center();
    for status in Status::ALL {
        let count = g.counts[status as usize];
        if count > 0 {
            summary = summary.child(
                row()
                    .gap(space::XS)
                    .items_center()
                    .role("img")
                    .label(format!("{count} {}", i18n::status(s.lang(), status)))
                    .child(widgets::shape(status, k))
                    .child(
                        text(count.to_string())
                            .font(k.ty.text_small)
                            .color(k.c.text_muted),
                    ),
            );
        }
    }
    // What most of the group suffers from, when they agree on it.
    let common = super::common_reasons(&files, s.lang());
    let shared = match common.first() {
        Some((reason, layer, count)) if !narrow && *count > 1 && *count * 2 >= files.len() => {
            Some((reason.clone(), *layer))
        }
        _ => None,
    };
    let count = fixable.len();
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(space::S)
        .items_center()
        .child(ticks(s, &ids, name, k))
        .child(
            text(name)
                .font(k.ty.text_small_medium)
                .color(k.c.text_base)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(summary.px(space::XS))
        .children(shared.into_iter().flat_map(|(reason, layer)| {
            [
                widgets::stack(layer, k),
                text(reason)
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            ]
        }))
        .child(el().grow(1.0))
        .when(count > 0, |r| {
            let label = match s.lang() {
                Lang::En => format!("Fix {count}"),
                Lang::Es => format!("Arreglar {count}"),
            };
            r.child(
                Button::new(label)
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        fix_files(s, fixable.clone(), tx);
                    })
                    .build(k)
                    .key("fix-group"),
            )
        })
}
