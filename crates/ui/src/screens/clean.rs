//! Clean tracks: choose which languages stay, see what would change in every ticked video. The
//! left side is the rule, the right side the plan's list from Review changes, live. Nothing is
//! written here: "Review" opens Review changes, and Apply lives there.
//! `docs/dev/rune-ui.md`, "Clean tracks".

use std::collections::BTreeMap;

use rune::{El, FileDialogOptions, FileHandleResult, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, Collapsible, ControlSize, Field, Kit, Select,
    SelectAppearance, SelectOption, TextInput,
};

use crate::backend::{Error, ErrorKind, Reply, Result};
use crate::i18n;
use crate::model::*;
use crate::screens::{changes_list, plan};
use crate::shell::Room;
use crate::state::{Load, Page, State};
use crate::theme::{self, space};
use crate::widgets::{self, Blank, When};

#[derive(Default)]
pub(crate) struct Screen {
    /// The rule as it is now. Everything the form does not show travels with it.
    pub rule: Rule,
    /// The live plan: what the rule would change in the ticked videos.
    pub plan: Load<Plan>,
    /// The request the plan answers, so an old answer is dropped.
    pub request: Option<PlanRequest>,
    /// A newer rule is on its way to the backend; the list on screen may be old.
    pub replanning: bool,
    /// The keep lists have been filled in from the ticked videos at least once.
    pub started: bool,
    /// "More options" folded away.
    pub more_open: bool,
    /// The rule's free-text fields, as the person types them.
    pub rename_from: TextEdit,
    pub rename_to: TextEdit,
    pub audio_order: TextEdit,
    pub subtitle_order: TextEdit,
    pub ext_lang: TextEdit,
    /// The two default choices, open or not.
    pub default_audio_open: bool,
    pub default_subtitle_open: bool,
    /// The list shows every file, not only the first [`changes_list::LIMIT`].
    pub show_all: bool,
}

impl Screen {
    /// Replaces the whole rule, from a loaded file. The form takes its values.
    fn take_rule(&mut self, rule: Rule) {
        self.rule = rule;
        let rename = self.rule.rename_languages.first().cloned();
        self.rename_from = TextEdit::new(rename.as_ref().map_or("", |(from, _)| from));
        self.rename_to = TextEdit::new(rename.as_ref().map_or("", |(_, to)| to));
        self.audio_order = TextEdit::new(self.rule.audio_order.join(", "));
        self.subtitle_order = TextEdit::new(self.rule.subtitle_order.join(", "));
        self.ext_lang = TextEdit::new(
            self.rule
                .separate_subtitle_language
                .as_deref()
                .unwrap_or(""),
        );
        self.started = true;
        self.show_all = false;
    }
}

/// Runs each time the person comes here: the ticked videos may have changed.
pub(crate) fn entered(s: &mut State, tx: &mut Tx) {
    let (audio, subtitles) = found_languages(s);
    if !s.clean.started {
        // Nothing chosen yet: every language found stays, so the rule starts honest.
        s.clean.rule.keep_audio = audio.iter().map(|(code, _)| code.clone()).collect();
        s.clean.rule.keep_subtitles = subtitles.iter().map(|(code, _)| code.clone()).collect();
        s.clean.started = true;
    }
    s.clean.show_all = false;
    replan(s, tx);
}

// The rule ---------------------------------------------------------------------------------------

/// Languages of the ticked videos, most common first, with how many videos have each one.
type Counts = Vec<(String, usize)>;

/// Languages of the ticked videos, most common first, with how many videos have each one.
fn found_languages(s: &State) -> (Counts, Counts) {
    let files: Vec<&MediaFile> = s
        .library
        .files()
        .iter()
        .filter(|f| s.library.ticked.contains(&f.id))
        .collect();
    let mut audio: BTreeMap<String, usize> = BTreeMap::new();
    let mut subtitles: BTreeMap<String, usize> = BTreeMap::new();
    for file in &files {
        for code in once_each(file.audio.iter().map(|t| renamed(s, &t.language))) {
            *audio.entry(code).or_default() += 1;
        }
        for code in once_each(file.subtitles.iter().map(|t| renamed(s, &t.language))) {
            *subtitles.entry(code).or_default() += 1;
        }
    }
    let ordered = |counts: BTreeMap<String, usize>| {
        let mut list: Vec<(String, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list
    };
    (ordered(audio), ordered(subtitles))
}

/// Each language once, even when the video has two tracks in it.
fn once_each(codes: impl Iterator<Item = String>) -> impl Iterator<Item = String> {
    let mut seen: Vec<String> = Vec::new();
    codes.filter(move |code| {
        if seen.contains(code) {
            false
        } else {
            seen.push(code.clone());
            true
        }
    })
}

/// A language as the rule's renaming sees it.
fn renamed(s: &State, code: &str) -> String {
    s.clean
        .rule
        .rename_languages
        .iter()
        .find(|(from, _)| from == code)
        .map_or_else(|| code.to_owned(), |(_, to)| to.clone())
}

/// The languages the form offers: the ones found, plus the ones the rule names.
fn offered(found: &[(String, usize)], named: &[String]) -> Vec<(String, usize)> {
    let mut all = found.to_vec();
    for code in named {
        if !all.iter().any(|(known, _)| known == code) {
            all.push((code.clone(), 0));
        }
    }
    all
}

/// One language is kept or not. Languages not kept are removed from the files.
fn set_keep(s: &mut State, audio: bool, code: &str, keep: bool) {
    let list = if audio {
        &mut s.clean.rule.keep_audio
    } else {
        &mut s.clean.rule.keep_subtitles
    };
    let known = list.iter().position(|known| known == code);
    match (keep, known) {
        (true, None) => list.push(code.to_owned()),
        (false, Some(at)) => {
            list.remove(at);
        }
        _ => {}
    }
}

/// Keeps what the person typed: the renaming, the orders and the language for separate subtitles.
fn typed_rule(s: &mut State) {
    let from = s.clean.rename_from.text.trim().to_owned();
    let to = s.clean.rename_to.text.trim().to_owned();
    s.clean.rule.rename_languages = if !from.is_empty() && !to.is_empty() {
        vec![(from, to)]
    } else {
        Vec::new()
    };
    s.clean.rule.audio_order = csv(&s.clean.audio_order.text);
    s.clean.rule.subtitle_order = csv(&s.clean.subtitle_order.text);
    let ext = s.clean.ext_lang.text.trim().to_owned();
    s.clean.rule.separate_subtitle_language = (!ext.is_empty()).then_some(ext);
}

/// "eng, spa" as a list.
fn csv(source: &str) -> Vec<String> {
    source
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

// Asking the backend ------------------------------------------------------------------------------

/// Works the plan out again: after every change of the rule, and each time the person comes here.
pub(crate) fn replan(s: &mut State, tx: &mut Tx) {
    let files: Vec<FileId> = s
        .library
        .files()
        .iter()
        .filter(|f| s.library.ticked.contains(&f.id))
        .map(|f| f.id.clone())
        .collect();
    if files.is_empty() {
        s.clean.request = None;
        s.clean.plan = Load::Empty;
        return;
    }
    let request = PlanRequest::Clean {
        files,
        rule: Box::new(s.clean.rule.clone()),
        lang: s.lang(),
    };
    s.clean.request = Some(request.clone());
    s.clean.replanning = s.clean.plan.ready().is_some();
    let asked = request.clone();
    let reply = s.reply(move |s, answer: Result<Plan>, _| {
        if s.clean.request.as_ref() == Some(&asked) {
            s.clean.plan = answer.into();
            s.clean.replanning = false;
        }
    });
    s.backend.plan(request, reply);
    tx.instant();
}

// Loading and saving the rule --------------------------------------------------------------------

/// Load rule: pick a TOML or JSON file; the form takes its values.
pub(crate) fn load_rule(s: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: s.t("Load a rule", "Cargar una regla").to_owned(),
        ..FileDialogOptions::default()
    }
    .filter(s.t("Rule", "Regla"), &["toml", "json"]);
    tx.pick_file(
        options,
        |s: &mut State, answer: FileHandleResult, tx: &mut Tx| match answer {
            Ok(Some(handle)) => {
                let read = s.reply(move |s, bytes: Result<Vec<u8>>, tx| match bytes {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(text) => read_rule(s, text, tx),
                        Err(why) => s.fail(&Error::new(ErrorKind::Unreadable, why.to_string()), tx),
                    },
                    Err(error) => s.fail(&error, tx),
                });
                read_file(handle, read);
            }
            Ok(None) => {}
            Err(why) => s.fail(&Error::new(ErrorKind::Other, why.to_string()), tx),
        },
    );
}

/// Reads the bytes of a picked file on a worker, and answers with them.
fn read_file(handle: rune::FileHandle, reply: Reply<Vec<u8>>) {
    let _ = rune::task::spawn("clean-read-rule", move || {
        reply(
            handle
                .read_bytes()
                .map_err(|why| Error::new(ErrorKind::Unreadable, why.to_string())),
        )
    });
}

/// The text of a rule file becomes the rule of the form.
fn read_rule(s: &mut State, text: String, _tx: &mut Tx) {
    let reply = s.reply(move |s, answer: Result<Rule>, tx| match answer {
        Ok(rule) => {
            s.clean.take_rule(rule);
            replan(s, tx);
            s.say(s.t("Rule loaded", "Regla cargada").to_owned(), tx);
        }
        Err(error) => s.fail(&error, tx),
    });
    s.backend.read_rule(text, reply);
}

/// Save rule: the backend writes the TOML, the person says where it goes.
pub(crate) fn save_rule(s: &mut State, _tx: &mut Tx) {
    let rule = s.clean.rule.clone();
    let suggested = match rule.name.trim() {
        "" => "clean-rule.toml".to_owned(),
        name => format!(
            "{}.toml",
            name.to_lowercase().replace([' ', '/', '\\', ':'], "-")
        ),
    };
    let reply = s.reply(move |s, answer: Result<String>, tx| match answer {
        Ok(rule_text) => ask_where(s, rule_text, suggested, tx),
        Err(error) => s.fail(&error, tx),
    });
    s.backend.write_rule(rule, reply);
}

/// Where the rule goes: a Save dialog with the suggested name.
fn ask_where(s: &mut State, rule_text: String, suggested: String, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: s.t("Save the rule", "Guardar la regla").to_owned(),
        file_name: Some(suggested),
        ..FileDialogOptions::default()
    }
    .filter(s.t("Rule", "Regla"), &["toml"]);
    tx.pick_save_file(
        options,
        move |s: &mut State, answer: FileHandleResult, tx: &mut Tx| match answer {
            Ok(Some(handle)) => {
                let named = handle.clone();
                let write = s.reply(move |s, answer: Result<()>, tx| match answer {
                    Ok(()) => s.say(
                        format!(
                            "{} {}",
                            s.t("Rule saved as", "Regla guardada como"),
                            named.name()
                        ),
                        tx,
                    ),
                    Err(error) => s.fail(&error, tx),
                });
                write_file(handle, rule_text, write);
            }
            Ok(None) => {}
            Err(why) => s.fail(&Error::new(ErrorKind::Other, why.to_string()), tx),
        },
    );
}

/// Writes the rule's text into the picked file, on a worker.
fn write_file(handle: rune::FileHandle, rule_text: String, reply: Reply<()>) {
    let _ = rune::task::spawn("clean-write-rule", move || {
        reply(
            handle
                .write_bytes(rule_text.as_bytes())
                .map_err(|why| Error::new(ErrorKind::NotAllowed, why.to_string())),
        )
    });
}

// Drawing ----------------------------------------------------------------------------------------

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    if s.library.ticked.is_empty() {
        return Blank {
            title: s.t(
                "Tick videos in the library first",
                "Marca primero vídeos en la biblioteca",
            ),
            body: s.t(
                "The cleaning works on the videos you tick there.",
                "La limpieza actúa sobre los vídeos que marques allí.",
            ),
            detail: "",
            action: Some(
                Button::new(s.t("Back to the library", "Volver a la biblioteca"))
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut State| s.page = Page::Library)
                    .build(k)
                    .key("clean-library"),
            ),
        }
        .build(k);
    }
    let rule = rule_column(s, k, room, layer);
    let changes = changes_column(s, k, false);
    let review = review_bar(s, k);
    if room.narrow() {
        // The rule first, the changes under it, the button at the bottom of the window.
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .gap(space::L)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rule)
                    .child(changes),
            )
            .child(review)
    } else {
        row()
            .w_full()
            .h_full()
            .min_h(0.0)
            .gap(space::L)
            .items_start()
            .child(
                col()
                    .w(340.0)
                    .min_w(0.0)
                    .h_full()
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rule),
            )
            .child(changes_column(s, k, true).grow(1.0).min_w(0.0).h_full())
    }
}

/// The rule: what stays, and the more options folded under it.
fn rule_column(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let (audio, subtitles) = found_languages(s);
    let total = s.library.ticked.len();
    let load_save = row()
        .gap(space::S)
        .child(
            Button::new(s.t("Load rule", "Cargar regla"))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State, tx: &mut Tx| load_rule(s, tx))
                .build(k)
                .key("clean-load"),
        )
        .child(
            Button::new(s.t("Save rule", "Guardar regla"))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State, tx: &mut Tx| save_rule(s, tx))
                .build(k)
                .key("clean-save"),
        );
    let head = row()
        .w_full()
        .min_w(0.0)
        .gap(space::S)
        .items_start()
        .child(
            text(match s.lang() {
                Lang::En => format!("Clean tracks in {} ticked", s.lang().videos(total)),
                Lang::Es => format!("Limpiar pistas en {} marcados", s.lang().videos(total)),
            })
            .key("clean-title")
            .role("heading")
            .font(theme::headline(k, room.narrow()))
            .color(k.c.text_base)
            .wrap()
            .shrink()
            .min_w(0.0)
            .grow(1.0),
        )
        .child(load_save);
    col()
        .w_full()
        .min_w(0.0)
        .gap(space::L)
        .child(head)
        .child(keep_group(s, true, &audio, total, k, layer))
        .child(keep_group(s, false, &subtitles, total, k, layer))
        .child(more_options(s, k))
}

/// "▌Audio to keep": a language checkbox per language, and the default.
fn keep_group(
    s: &State,
    audio: bool,
    found: &[(String, usize)],
    total: usize,
    k: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let lang = s.lang();
    let layer_kind = if audio {
        Layer::Audio
    } else {
        Layer::Subtitles
    };
    let title = match (lang, audio) {
        (Lang::En, true) => "Audio to keep",
        (Lang::En, false) => "Subtitles to keep",
        (Lang::Es, true) => "Audio que se queda",
        (Lang::Es, false) => "Subtítulos que se quedan",
    };
    let kept = if audio {
        s.clean.rule.keep_audio.clone()
    } else {
        s.clean.rule.keep_subtitles.clone()
    };
    let items = offered(found, &kept);
    let mut group = col().w_full().min_w(0.0).gap(space::S).child(
        row()
            .gap(space::S)
            .items_center()
            .child(
                el().key("clean-group-bar")
                    .size(3.0, 14.0)
                    .radius(1.5)
                    .fill(theme::layer(k, layer_kind))
                    .a11y_hidden(),
            )
            .child(
                text(title)
                    .key(format!(
                        "clean-{}-title",
                        if audio { "audio" } else { "subs" }
                    ))
                    .font(k.ty.text_small_medium)
                    .color(k.c.text_base),
            ),
    );
    if items.is_empty() {
        group = group.child(
            text(match (lang, audio) {
                (Lang::En, true) => "No audio languages.",
                (Lang::En, false) => "No subtitle languages.",
                (Lang::Es, true) => "No hay idiomas de audio.",
                (Lang::Es, false) => "No hay idiomas de subtítulos.",
            })
            .font(k.ty.text_small)
            .color(k.c.text_faint),
        );
    }
    for (code, count) in &items {
        let keep = kept.iter().any(|known| known == code);
        let name = i18n::language(lang, code);
        let label = match lang {
            Lang::En => format!("{name}  {count} of {total}"),
            Lang::Es => format!("{name}  {count} de {total}"),
        };
        let value = code.clone();
        group = group.child(
            Checkbox::new(keep)
                .label(label)
                .on_toggle_tx(move |s: &mut State, tx: &mut Tx| {
                    set_keep(s, audio, &value, !keep);
                    replan(s, tx);
                })
                .build(k)
                .key(format!(
                    "clean-{}-lang-{code}",
                    if audio { "audio" } else { "sub" }
                )),
        );
    }
    group.child(default_select(s, audio, &items, k, layer))
}

/// "Default [Spanish v]": which language leads, or none.
fn default_select(
    s: &State,
    audio: bool,
    items: &[(String, usize)],
    k: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let lang = s.lang();
    let (key, label) = if audio {
        (
            "clean-default-audio",
            lang.t("Default audio", "Audio por defecto"),
        )
    } else {
        (
            "clean-default-sub",
            lang.t("Default subtitles", "Subtítulos por defecto"),
        )
    };
    let current = if audio {
        s.clean.rule.default_audio.clone()
    } else {
        s.clean.rule.default_subtitle.clone()
    }
    .unwrap_or_default();
    let mut options = vec![SelectOption::new(
        "",
        lang.t("No preference", "Sin preferencia"),
    )];
    for (code, _) in items {
        options.push(SelectOption::new(code.clone(), i18n::language(lang, code)));
    }
    Select::options(key, options)
        .label(label)
        .appearance(SelectAppearance::Field)
        .fill()
        .current(Some(current.as_str()))
        .open(if audio {
            s.clean.default_audio_open
        } else {
            s.clean.default_subtitle_open
        })
        .on_toggle(move |s: &mut State| {
            if audio {
                s.clean.default_audio_open = !s.clean.default_audio_open;
            } else {
                s.clean.default_subtitle_open = !s.clean.default_subtitle_open;
            }
        })
        .on_close(move |s: &mut State| {
            if audio {
                s.clean.default_audio_open = false;
            } else {
                s.clean.default_subtitle_open = false;
            }
        })
        .on_choose(move |s: &mut State, chosen: &str, tx: &mut Tx| {
            let chosen = (!chosen.is_empty()).then(|| chosen.to_owned());
            if audio {
                s.clean.default_audio_open = false;
                s.clean.rule.default_audio = chosen;
            } else {
                s.clean.default_subtitle_open = false;
                s.clean.rule.default_subtitle = chosen;
            }
            replan(s, tx);
        })
        .build(k, layer)
        .max_w_full()
}

/// Everything else a rule can say, folded away until asked for.
fn more_options(s: &State, k: &Kit) -> El {
    let lang = s.lang();
    let open = s.clean.more_open;
    let mut fold = Collapsible::new(
        match lang {
            Lang::En => "More options",
            Lang::Es => "Más opciones",
        },
        open,
    )
    .key("clean-more")
    .ghost()
    .arrow_start()
    .arrow_always()
    .on_toggle(|s: &mut State| s.clean.more_open = !s.clean.more_open);
    if open {
        let rule = &s.clean.rule;
        fold = fold
            .child(
                Checkbox::new(rule.drop_image_subtitles)
                    .label(lang.t(
                        "Remove image subtitles (PGS, VobSub)",
                        "Quitar subtítulos de imagen (PGS, VobSub)",
                    ))
                    .on_toggle_tx(|s: &mut State, tx: &mut Tx| {
                        s.clean.rule.drop_image_subtitles = !s.clean.rule.drop_image_subtitles;
                        replan(s, tx);
                    })
                    .build(k)
                    .key("clean-drop-image"),
            )
            .child(
                Checkbox::new(rule.single_default)
                    .label(lang.t(
                        "Keep a single default track",
                        "Dejar una sola pista por defecto",
                    ))
                    .on_toggle_tx(|s: &mut State, tx: &mut Tx| {
                        s.clean.rule.single_default = !s.clean.rule.single_default;
                        replan(s, tx);
                    })
                    .build(k)
                    .key("clean-single-default"),
            )
            .child(
                Checkbox::new(rule.embed_separate_subtitles)
                    .label(lang.t(
                        "Embed matching .srt and .ass files",
                        "Meter en el vídeo los .srt y .ass que coincidan",
                    ))
                    .on_toggle_tx(|s: &mut State, tx: &mut Tx| {
                        s.clean.rule.embed_separate_subtitles =
                            !s.clean.rule.embed_separate_subtitles;
                        replan(s, tx);
                    })
                    .build(k)
                    .key("clean-embed"),
            )
            .child(field(
                &s.clean.ext_lang,
                lang.t(
                    "Language for separate subtitles without a tag",
                    "Idioma de los subtítulos aparte sin idioma",
                ),
                "spa",
                |s| &mut s.clean.ext_lang,
                k,
                "clean-ext-lang",
            ))
            .child(rename_fields(s, k))
            .child(field(
                &s.clean.audio_order,
                lang.t("Order of audio languages", "Orden de los idiomas de audio"),
                "eng, spa",
                |s| &mut s.clean.audio_order,
                k,
                "clean-audio-order",
            ))
            .child(field(
                &s.clean.subtitle_order,
                lang.t(
                    "Order of subtitle languages",
                    "Orden de los idiomas de subtítulos",
                ),
                "spa, eng",
                |s| &mut s.clean.subtitle_order,
                k,
                "clean-sub-order",
            ));
    }
    fold.build(k)
}

/// A one-line field of the rule with its label, saved into the rule as it is typed.
fn field(
    edit: &TextEdit,
    label: &'static str,
    placeholder: &'static str,
    on_edit: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static,
    k: &Kit,
    key: &'static str,
) -> El {
    Field::new()
        .label(label)
        .control(
            TextInput::new(edit)
                .placeholder(placeholder)
                .on_edit(on_edit)
                .on_change(|s: &mut State, tx: &mut Tx| {
                    typed_rule(s);
                    replan(s, tx);
                })
                .build(k),
        )
        .build(k)
        .key(key)
}

/// "Rename a language": from one tag to another.
fn rename_fields(s: &State, k: &Kit) -> El {
    let lang = s.lang();
    col()
        .w_full()
        .min_w(0.0)
        .gap(space::XS)
        .child(
            text(lang.t("Rename a language", "Renombrar un idioma"))
                .font(k.ty.text_small)
                .color(k.c.text_muted),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(space::S)
                .child(
                    Field::new()
                        .label(lang.t("From", "De"))
                        .control(
                            TextInput::new(&s.clean.rename_from)
                                .placeholder("und")
                                .on_edit(|s: &mut State| &mut s.clean.rename_from)
                                .on_change(|s: &mut State, tx: &mut Tx| {
                                    typed_rule(s);
                                    replan(s, tx);
                                })
                                .build(k),
                        )
                        .build(k)
                        .key("clean-rename-from")
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    Field::new()
                        .label(lang.t("To", "A"))
                        .control(
                            TextInput::new(&s.clean.rename_to)
                                .placeholder("glg")
                                .on_edit(|s: &mut State| &mut s.clean.rename_to)
                                .on_change(|s: &mut State, tx: &mut Tx| {
                                    typed_rule(s);
                                    replan(s, tx);
                                })
                                .build(k),
                        )
                        .build(k)
                        .key("clean-rename-to")
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
}

/// "What will change in 9 videos": the plan of the rule, live. `pinned` puts the Review button in
/// place; otherwise the caller pins it itself.
fn changes_column(s: &State, k: &Kit, pinned: bool) -> El {
    let count = s.clean.plan.ready().map_or(0, |p| p.files.len());
    let head = text(match (s.lang(), count) {
        (Lang::En, 0) => "What will change".to_owned(),
        (Lang::Es, 0) => "Qué va a cambiar".to_owned(),
        (Lang::En, n) => format!("What will change in {}", s.lang().videos(n)),
        (Lang::Es, n) => format!("Qué va a cambiar en {}", s.lang().videos(n)),
    })
    .key("clean-changes-title")
    .role("heading")
    .font(k.ty.body_medium)
    .color(k.c.text_base)
    .wrap()
    .max_w_full();
    let mut column = col()
        .w_full()
        .min_w(0.0)
        .gap(space::S)
        .child(head)
        .child(body(s, k, pinned).grow(1.0).min_h(0.0));
    if pinned {
        column = column.child(review_bar(s, k));
    }
    column
}

/// The plan's list, or what to say instead: the ticks decide whether there is anything to clean,
/// so here it is only working out, nothing to change, an error, or the list itself. `pinned`
/// means the column has a height to keep, so the list scrolls inside it.
fn body(s: &State, k: &Kit, pinned: bool) -> El {
    let panel = widgets::panel(k).key("clean-plan").grow(1.0).min_h(0.0);
    let over = |content: El| {
        if pinned {
            content.h_full().scroll(ScrollSpec {
                stick_bottom: false,
            })
        } else {
            content
        }
    };
    let on = |content: El| {
        if pinned {
            content.grow(1.0).min_h(0.0)
        } else {
            content
        }
    };
    if s.clean.replanning {
        return panel
            .padding(space::M)
            .child(
                text(s.t("Working out the changes…", "Calculando los cambios…"))
                    .key("clean-working")
                    .font(k.ty.text_small)
                    .color(k.c.text_faint),
            )
            .child(over(col().w_full().min_w(0.0).pt(space::M).children(
                s.clean.plan.ready().map(|plan| {
                    changes_list::list(
                        s,
                        plan,
                        s.clean.show_all,
                        true,
                        |s| {
                            s.clean.show_all = true;
                        },
                        k,
                    )
                }),
            )))
            .when(pinned, on);
    }
    match &s.clean.plan {
        Load::Empty | Load::Waiting => panel.padding(space::M).child(
            col()
                .w_full()
                .center()
                .gap(space::S)
                .child(widgets::progress(
                    s.t("Working out the changes", "Calculando los cambios"),
                    None,
                    6.0,
                    k,
                ))
                .child(
                    text(s.t("Working out the changes", "Calculando los cambios"))
                        .key("clean-waiting")
                        .font(k.ty.text_small)
                        .color(k.c.text_muted),
                ),
        ),
        Load::Failed(error) => {
            let (sentence, detail) = crate::shell::error_text(s, error);
            panel.padding(space::M).child(
                Blank {
                    title: s.t("There is no plan to show", "No hay ningún plan que mostrar"),
                    body: &sentence,
                    detail: &detail,
                    action: Some(
                        Button::new(s.t("Try again", "Probar otra vez"))
                            .variant(ButtonVariant::Neutral)
                            .on_press(|s: &mut State, tx: &mut Tx| replan(s, tx))
                            .build(k)
                            .key("clean-retry"),
                    ),
                }
                .build(k),
            )
        }
        Load::Ready(plan) if plan.files.is_empty() => panel.padding(space::M).child(
            Blank {
                title: s.t("Nothing would change yet", "Todavía no cambiaría nada"),
                body: s.t(
                    "Untick a language or choose a default.",
                    "Desmarca un idioma o elige una pista por defecto.",
                ),
                detail: "",
                action: None,
            }
            .build(k)
            .grow(1.0),
        ),
        Load::Ready(plan) => panel
            .padding(space::M)
            .child(on(over(col().w_full().min_w(0.0)).child(
                changes_list::list(
                    s,
                    plan,
                    s.clean.show_all,
                    false,
                    |s| s.clean.show_all = true,
                    k,
                ),
            )))
            .child(
                text(changes_list::unchanged(s.lang(), plan.unchanged))
                    .key("clean-unchanged")
                    .font(k.ty.text_small)
                    .color(k.c.text_faint)
                    .pt(space::S)
                    .wrap()
                    .max_w_full(),
            ),
    }
}

/// "Review 9 files": the only way on to Review changes, where the Apply lives.
fn review_bar(s: &State, k: &Kit) -> El {
    let plan = s.clean.plan.ready();
    let count = plan.map_or(0, |p| p.files.len());
    let ready = plan.is_some() && count > 0 && !s.clean.replanning;
    let label = match (s.lang(), count) {
        (Lang::En, 0) => "Review changes".to_owned(),
        (Lang::Es, 0) => "Revisar los cambios".to_owned(),
        (Lang::En, 1) => "Review 1 file".to_owned(),
        (Lang::Es, 1) => "Revisar 1 archivo".to_owned(),
        (Lang::En, n) => format!("Review {n} files"),
        (Lang::Es, n) => format!("Revisar {n} archivos"),
    };
    let mut review = widgets::primary(label)
        .disabled(!ready)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if let Some(request) = s.clean.request.clone() {
                plan::open(s, request, tx);
            }
        })
        .build(k)
        .key("clean-review");
    if !ready {
        review = review.help(s.t(
            "Nothing to review until the rule changes something.",
            "Nada que revisar hasta que la regla cambie algo.",
        ));
    }
    row()
        .w_full()
        .min_w(0.0)
        .items_end()
        .child(el().grow(1.0))
        .child(review)
}
