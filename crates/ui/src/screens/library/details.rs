//! One video in full: every reason, what Jellyfin says about it, its tracks and what to do next.
//! `docs/dev/rune-ui.md`, "Details".

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::fix_files;
use crate::model::*;
use crate::screens::{clip, preview, sync};
use crate::state::State;
use crate::theme::{self, space};
use crate::widgets::{self, When};
use crate::{format, i18n, why};

const WIDTH: f32 = 340.0;

/// Beside the table.
pub(super) fn side(s: &State, k: &Kit) -> El {
    widgets::panel(k)
        .key("details")
        .role("complementary")
        .label(s.t("Details", "Detalles"))
        .w(WIDTH)
        .h_full()
        .child(content(s, k))
}

/// Instead of the table, on a small window.
pub(super) fn full(s: &State, k: &Kit) -> El {
    col()
        .gap(space::S)
        .child(
            row().w_full().child(
                Button::new(s.t("Back to the list", "Volver a la lista"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.library.details_open = false;
                        tx.focus_when_shown("show-details", false);
                    })
                    .build(k)
                    .key("details-back"),
            ),
        )
        .child(
            widgets::panel(k)
                .key("details")
                .grow(1.0)
                .min_h(0.0)
                .child(content(s, k)),
        )
}

fn content(s: &State, k: &Kit) -> El {
    let Some(file) = s.library.selected() else {
        return col().w_full().h_full().center().padding(space::XL).child(
            text(s.t(
                "Select a video to see its tracks and what stops it from playing directly.",
                "Elige un vídeo para ver sus pistas y qué impide que se vea directamente.",
            ))
            .font(k.ty.text_small)
            .color(k.c.text_muted)
            .wrap()
            .align(rune::Align::Center)
            .max_w_full(),
        );
    };
    col()
        .key("details-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .padding(space::L)
                .gap(space::L)
                .child(title(s, file, k))
                .child(verdict(s, file, k))
                .children(live(s, file, k))
                .child(actions(s, file, k))
                .when(file.video.is_some() || !file.audio.is_empty(), |c| {
                    c.child(tracks(s, file, k))
                }),
        )
}

fn title(s: &State, file: &MediaFile, k: &Kit) -> El {
    let mut facts = vec![file.container.clone()];
    if let Some(v) = &file.video {
        facts.push(format::video(v));
    }
    if file.duration_ms.is_some() {
        facts.push(format::duration(file.duration_ms));
    }
    facts.push(format::size(s.lang(), file.size_bytes));
    col()
        .w_full()
        .gap(space::XS)
        .child(
            text(file.name.as_str())
                .key("details-name")
                .role("heading")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap_anywhere()
                .max_w_full(),
        )
        .child(
            row().w_full().gap(space::M).flex_wrap().children(
                facts
                    .into_iter()
                    .map(|fact| text(fact).font(k.ty.text_small).color(k.c.text_muted)),
            ),
        )
}

/// The verdict, every reason for it and the way out.
fn verdict(s: &State, file: &MediaFile, k: &Kit) -> El {
    let lang = s.lang();
    let v = &file.verdict;
    let mut card = col()
        .key("verdict")
        .w_full()
        .padding(space::M)
        .gap(space::M)
        .radius(k.radius.md)
        .fill(k.c.bg_deep)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(
                    row()
                        .gap(space::S)
                        .items_center()
                        .child(widgets::shape(v.status, k))
                        .child(
                            text(i18n::status(lang, v.status))
                                .font(k.ty.body_medium)
                                .color(theme::status(k, v.status).fg),
                        ),
                )
                .child(small(i18n::status_meaning(lang, v.status), k)),
        );
    for (i, reason) in v.reasons.iter().enumerate() {
        card = card.child(
            row()
                .key(format!("reason-{i}"))
                .w_full()
                .gap(space::S)
                .items_start()
                .child(widgets::stack(reason.layer, k))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text(why::short(lang, reason))
                                .font(k.ty.text_small_medium)
                                .color(k.c.text_base)
                                .wrap()
                                .max_w_full(),
                        )
                        .child(small(&reason.detail, k)),
                ),
        );
    }
    match v.fix {
        Fix::NotNeeded => card,
        Fix::Possible => {
            let id = file.id.clone();
            card.child(
                widgets::primary(s.t("See how to fix it", "Ver cómo arreglarlo"))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        fix_files(s, vec![id.clone()], tx);
                    })
                    .build(k)
                    .key("details-fix")
                    .w_full(),
            )
        }
        Fix::Impossible(reason) => card.child(
            col()
                .key("no-fix")
                .w_full()
                .gap(2.0)
                .child(
                    text(s.t("muxdesk cannot fix this", "muxdesk no puede arreglar esto"))
                        .font(k.ty.text_small_medium)
                        .color(k.c.text_base),
                )
                .child(small(why::no_fix(lang, reason), k)),
        ),
    }
}

fn small(content: &str, k: &Kit) -> El {
    text(content)
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .max_w_full()
}

/// What Jellyfin is really doing with this video right now, under our verdict so both can be
/// compared.
fn live(s: &State, file: &MediaFile, k: &Kit) -> Vec<El> {
    let lang = s.lang();
    s.library
        .live
        .iter()
        .filter(|l| l.file.as_ref() == Some(&file.id))
        .enumerate()
        .map(|(i, session)| {
            let status = match session.method {
                PlayMethod::Direct => Status::Direct,
                PlayMethod::Light => Status::Light,
                PlayMethod::Transcode => Status::Transcode,
            };
            let title = match lang {
                Lang::En => format!("Playing now on {}", session.device),
                Lang::Es => format!("Viéndose ahora en {}", session.device),
            };
            let agree = status == file.verdict.status;
            col()
                .key(format!("live-{i}"))
                .w_full()
                .gap(space::XS)
                .child(
                    text(title)
                        .font(k.ty.text_small_medium)
                        .color(k.c.text_base)
                        .wrap()
                        .max_w_full(),
                )
                .child(
                    row()
                        .gap(space::S)
                        .items_center()
                        .child(small(s.t("Jellyfin says:", "Jellyfin dice:"), k))
                        .child(widgets::verdict(lang, status, k)),
                )
                .children(session.reasons.iter().map(|r| small(r, k)))
                .when(!agree, |c| {
                    c.child(small(
                        s.t(
                            "It is not what muxdesk expected. The device chosen above may not be the one playing.",
                            "No es lo que muxdesk esperaba. Puede que el dispositivo elegido arriba no sea el que reproduce.",
                        ),
                        k,
                    ))
                })
        })
        .collect()
}

fn actions(s: &State, file: &MediaFile, k: &Kit) -> El {
    let action = |label: &str, key: &str, help: &str, run: fn(&mut State, FileId, &mut Tx)| {
        let id = file.id.clone();
        Button::new(label)
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut State, tx: &mut Tx| run(s, id.clone(), tx))
            .build(k)
            .key(key.to_owned())
            .when(!help.is_empty(), |b| b.help(help))
    };
    row()
        .key("actions")
        .w_full()
        .gap(space::S)
        .flex_wrap()
        .child(action(
            s.t("Preview", "Vista previa"),
            "open-preview",
            s.t(
                "Space or a double click in the list",
                "Espacio o doble clic en la lista",
            ),
            preview::open,
        ))
        .when(!file.subtitles.is_empty(), |r| {
            r.child(action(
                s.t("Sync subtitles", "Sincronizar subtítulos"),
                "open-sync",
                s.t("Ctrl+Shift+S", "Ctrl+Mayús+S"),
                sync::open,
            ))
        })
        .child(action(
            s.t("Cut a clip", "Cortar un clip"),
            "open-clip",
            "",
            clip::open,
        ))
}

/// The file as what it is: layers on top of each other, in the colours of the app icon.
fn tracks(s: &State, file: &MediaFile, k: &Kit) -> El {
    let lang = s.lang();
    let mut groups = col().key("tracks").w_full().gap(space::M);
    if let Some(v) = &file.video {
        let mut facts = Vec::new();
        if let (Some(w), Some(h)) = (v.width, v.height) {
            facts.push(format!("{w} × {h}"));
        }
        if let Some(depth) = v.bit_depth {
            facts.push(format!("{depth} bit"));
        }
        if v.hdr {
            facts.push("HDR".to_owned());
        }
        if let Some(fps) = v.fps {
            facts.push(format::fps(lang, fps));
        }
        groups = groups.child(track_group(
            s,
            Layer::Video,
            vec![(v.codec.clone(), facts.join(", "))],
            k,
        ));
    }
    groups = groups
        .child(track_group(s, Layer::Audio, audio(lang, file), k))
        .child(track_group(s, Layer::Subtitles, subtitles(lang, file), k));
    if !file.attachments.is_empty() {
        groups = groups.child(
            small(
                &lang.n(
                    file.attachments.len(),
                    [
                        "attached file (fonts, covers)",
                        "attached files (fonts, covers)",
                    ],
                    [
                        "archivo adjunto (fuentes, carátulas)",
                        "archivos adjuntos (fuentes, carátulas)",
                    ],
                ),
                k,
            )
            .help(file.attachments.join(", ")),
        );
    }
    groups
}

/// Language and facts of each audio track.
pub(super) fn audio(lang: Lang, file: &MediaFile) -> Vec<(String, String)> {
    let line = |a: &AudioTrack| {
        let mut facts = vec![format!("{} {}", a.codec, a.channels).trim().to_owned()];
        facts.extend(a.title.clone());
        if a.is_default {
            facts.push(lang.t("default", "predeterminada").to_owned());
        }
        (i18n::language(lang, &a.language), facts.join(", "))
    };
    file.audio.iter().map(line).collect()
}

/// Language and facts of each subtitle, inside the video or next to it.
pub(super) fn subtitles(lang: Lang, file: &MediaFile) -> Vec<(String, String)> {
    let line = |t: &SubtitleTrack| {
        let mut facts = vec![t.codec.clone()];
        facts.extend(t.title.clone());
        if t.image_based {
            facts.push(lang.t("image", "imagen").to_owned());
        }
        if t.forced {
            facts.push(lang.t("forced", "forzados").to_owned());
        }
        if t.is_default {
            facts.push(lang.t("default", "predeterminados").to_owned());
        }
        if let Some(name) = &t.separate_file {
            let what = lang.t("separate file", "archivo aparte");
            facts.push(format!("{what}: {name}"));
        }
        (i18n::language(lang, &t.language), facts.join(", "))
    };
    file.subtitles.iter().map(line).collect()
}

fn track_group(s: &State, layer: Layer, tracks: Vec<(String, String)>, k: &Kit) -> El {
    let mut list = col().grow(1.0).min_w(0.0).gap(space::XS).child(
        text(i18n::layer(s.lang(), layer))
            .font(k.ty.text_small)
            .color(k.c.text_muted),
    );
    if tracks.is_empty() {
        list = list.child(small(s.t("No tracks", "Sin pistas"), k));
    }
    for (name, facts) in tracks {
        list = list.child(
            row()
                .w_full()
                .gap(space::S)
                .items_start()
                .child(
                    text(name)
                        .font(k.ty.text_small)
                        .color(k.c.text_base)
                        .w(92.0)
                        .wrap(),
                )
                .child(small(&facts, k).grow(1.0).min_w(0.0)),
        );
    }
    row()
        .w_full()
        .gap(space::M)
        .items_stretch()
        .child(el().w(4.0).radius(2.0).fill(theme::layer(k, layer)))
        .child(list)
}
