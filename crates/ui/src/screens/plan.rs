//! Review changes: what a plan will do to each file, before anything is written. Every Fix button,
//! "Clean tracks" and "Save offset" end here. The only door to writing: `Backend::apply` takes the
//! id of the plan on screen and nothing else. `docs/dev/rune-ui.md`, "Review changes".

use std::collections::HashSet;

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, Checkbox, ControlSize, Dialog, Kit, Select, SelectAppearance,
};

use crate::backend::{ErrorKind, Result};
use crate::model::*;
use crate::screens::changes_list;
use crate::shell::{self, Room};
use crate::state::{JobKind, Load, Page, State};
use crate::theme::space;
use crate::widgets::{self, Blank, When};
use crate::{format, i18n};

use Writing::{Cancelled, Done, Waiting};

/// How far one file of the plan has got while it is being written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Writing {
    Waiting,
    Running(Option<f32>),
    Done,
    Cancelled,
}

/// The apply that is running: its job and where each file of the plan stands.
pub(crate) struct Run {
    pub job: JobId,
    /// In the order of the plan's files.
    pub states: Vec<Writing>,
}

/// How the last apply ended.
pub(crate) enum Ended {
    Applied(ApplyReport),
    /// Cancelled safely: the file being written kept its original.
    Cancelled(Vec<Writing>),
}

pub(crate) struct Screen {
    /// What was asked for, to ask again when the plan is out of date.
    pub request: Option<PlanRequest>,
    pub plan: Load<Plan>,
    /// The apply that is running, if any.
    pub run: Option<Run>,
    /// How the last apply ended.
    pub ended: Option<Ended>,
    /// Applying without backups asks once more, in a dialog.
    pub confirm_open: bool,
    /// The files changed while the plan was on screen. A new plan is on its way.
    pub outdated: bool,
    /// The backend refused to write because something else was writing.
    pub busy: bool,
    /// Keep the originals as .bak, so the run can be undone. On at start.
    pub keep_backup: bool,
    /// Files written at once, 1 to 4.
    pub parallel: usize,
    /// The "Files at once" choice open.
    pub parallel_open: bool,
    /// Places in the plan's file list whose tool log is open.
    pub logs_open: HashSet<usize>,
    /// The list shows every file, not only the first [`changes_list::LIMIT`].
    pub show_all: bool,
    /// The files changed: the plan is made again once the library has been read.
    pub after_library: bool,
}

impl Default for Screen {
    fn default() -> Self {
        // The backups are on at start, so a run can be undone.
        Self {
            request: None,
            plan: Load::Empty,
            run: None,
            ended: None,
            confirm_open: false,
            outdated: false,
            busy: false,
            keep_backup: true,
            parallel: 1,
            parallel_open: false,
            logs_open: HashSet::new(),
            show_all: false,
            after_library: false,
        }
    }
}

pub(crate) fn open(s: &mut State, request: PlanRequest, tx: &mut Tx) {
    s.page = Page::Plan;
    s.plan.request = Some(request.clone());
    reset(s);
    ask(s, request, tx);
    tx.instant();
}

/// Forgets everything that belonged to a plan that is no longer on screen.
fn reset(s: &mut State) {
    s.plan.plan = Load::Waiting;
    s.plan.run = None;
    s.plan.ended = None;
    s.plan.busy = false;
    s.plan.outdated = false;
    s.plan.confirm_open = false;
    s.plan.logs_open.clear();
    s.plan.show_all = false;
    s.plan.after_library = false;
}

/// Asks for `request`, and only lets the answer in when it is still the one on screen.
fn ask(s: &mut State, request: PlanRequest, _tx: &mut Tx) {
    let asked = request.clone();
    let reply = s.reply(move |s, answer: Result<Plan>, _| {
        if s.plan.request.as_ref() == Some(&asked) {
            s.plan.plan = answer.into();
            // The question about the backups belongs to the plan it was asked about.
            s.plan.confirm_open = false;
        }
    });
    s.backend.plan(request, reply);
}

/// Makes the plan again after the files changed. The library is read first: a plan made from what
/// the videos were like before would be wrong.
fn replan_changed(s: &mut State, tx: &mut Tx) {
    if s.plan.request.is_none() {
        return;
    }
    reset(s);
    s.plan.after_library = true;
    if !s.reread(tx) {
        library_read(s, tx);
    }
}

/// The library has just been read, or could not be: a plan that waited for it goes on.
pub(crate) fn library_read(s: &mut State, tx: &mut Tx) {
    if s.plan.after_library {
        // The page still says why there is a new plan.
        let outdated = s.plan.outdated;
        replan(s, tx);
        s.plan.outdated = outdated;
    }
}

/// Asks again for the request the screen already has.
fn replan(s: &mut State, tx: &mut Tx) {
    let Some(request) = s.plan.request.clone() else {
        return;
    };
    reset(s);
    ask(s, request, tx);
    tx.instant();
}

// Applying ---------------------------------------------------------------------------------------

/// Apply, from the button. Without backups it asks once more before anything moves.
fn start_apply(s: &mut State, tx: &mut Tx) {
    let Some(plan) = s.plan.plan.ready().cloned() else {
        return;
    };
    if !s.plan.keep_backup {
        s.plan.confirm_open = true;
        tx.instant();
        return;
    }
    begin(s, plan.id, tx);
}

/// The answer of the dialog about applying without backups.
fn confirm_apply(s: &mut State, tx: &mut Tx) {
    s.plan.confirm_open = false;
    if let Some(plan) = s.plan.plan.ready().cloned() {
        begin(s, plan.id, tx);
    }
}

/// Writes the files of `plan_id`: the plan the person has seen, and nothing else.
fn begin(s: &mut State, plan_id: PlanId, tx: &mut Tx) {
    let count = s.plan.plan.ready().map_or(0, |p| p.files.len());
    s.plan.run = None;
    s.plan.ended = None;
    s.plan.busy = false;
    s.plan.outdated = false;
    s.plan.confirm_open = false;
    s.plan.logs_open.clear();
    let options = ApplyOptions {
        keep_backup: s.plan.keep_backup,
        parallel: s.plan.parallel.clamp(1, 4),
    };
    let job = s.job_progress(
        JobKind::Apply,
        run_progress,
        |s: &mut State, id, answer: Result<ApplyReport>, tx| landed(s, id, answer, tx),
    );
    s.plan.run = Some(Run {
        job: job.id,
        states: vec![Waiting; count],
    });
    s.backend.apply(plan_id, options, job);
    tx.instant();
}

/// Maps what the backend says onto the files of the plan: those before the one being written are
/// done, that one runs, the rest wait. The order is the plan's, as the backend keeps it.
fn run_progress(s: &mut State, p: &Progress) {
    let Some(run) = s.plan.run.as_mut() else {
        return;
    };
    let Some(plan) = s.plan.plan.ready() else {
        return;
    };
    let current = plan.files.iter().position(|f| f.name == p.item);
    let reached = current.unwrap_or(p.done.min(run.states.len()));
    for (i, state) in run.states.iter_mut().enumerate() {
        *state = if i < reached {
            Done
        } else if i == reached {
            Writing::Running(p.fraction)
        } else {
            Waiting
        };
    }
}

/// The apply ended: written, failed, cancelled, refused, or the files moved under it.
fn landed(s: &mut State, id: JobId, answer: Result<ApplyReport>, tx: &mut Tx) {
    if s.plan.run.as_ref().is_none_or(|r| r.job != id) {
        return;
    }
    let run = Run {
        job: id,
        states: s
            .plan
            .run
            .as_ref()
            .map_or_else(Vec::new, |r| r.states.clone()),
    };
    s.plan.run = None;
    match answer {
        Ok(report) => {
            let written = report
                .files
                .iter()
                .filter(|f| f.outcome == Outcome::Done)
                .count();
            s.plan.ended = Some(Ended::Applied(report));
            s.plan.logs_open.clear();
            s.plan.show_all = false;
            // What the page already says needs no notice on top of it.
            if s.page != Page::Plan {
                let title = s
                    .plan
                    .ended
                    .as_ref()
                    .map(|ended| run_notice(s, ended))
                    .unwrap_or_default();
                s.say(title, tx);
            }
            refresh_jellyfin(s, written > 0);
            if written > 0 {
                s.reread(tx);
            }
        }
        Err(error) if error.kind == ErrorKind::Cancelled => {
            // What was done stays done; the rest was never touched.
            let states = run
                .states
                .into_iter()
                .map(|state| if state == Done { Done } else { Cancelled })
                .collect();
            s.plan.ended = Some(cancelled_end(states));
            // Some files may have been written before it stopped.
            s.reread(tx);
            if s.page != Page::Plan {
                s.say(
                    s.t("Applying cancelled", "Aplicación cancelada").to_owned(),
                    tx,
                );
            }
        }
        Err(error) if error.kind == ErrorKind::PlanOutdated => {
            // Say so, and make the plan again; the person can look at it while it says so.
            replan_changed(s, tx);
            s.plan.outdated = true;
        }
        Err(error) if error.kind == ErrorKind::Busy => s.plan.busy = true,
        Err(error) => s.fail(&error, tx),
    }
}

/// `Ended::Cancelled`, without the variant name clashing with [`Writing::Cancelled`].
fn cancelled_end(states: Vec<Writing>) -> Ended {
    Ended::Cancelled(states)
}

/// After a run with changes, Jellyfin's library learns about the new files, when that is on.
fn refresh_jellyfin(s: &mut State, changes: bool) {
    if !changes {
        return;
    }
    s.backend
        .jellyfin(s.reply(|s, answer: Result<JellyfinSettings>, _| {
            if let Ok(settings) = answer
                && settings.refresh_after_changes
            {
                s.backend.refresh_jellyfin(s.reply(|s, answer, tx| {
                    if let Err(error) = answer {
                        s.fail(&error, tx);
                    }
                }));
            }
        }));
}

/// Puts back what the run changed, from its backups. The plan is made again after it: the files
/// are as they were when it was asked for.
fn undo(s: &mut State, _tx: &mut Tx) {
    let Some(Ended::Applied(report)) = s.plan.ended.as_ref() else {
        return;
    };
    let run = report.run;
    let reply = s.reply(move |s, answer: Result<BackupReport>, tx| match answer {
        Ok(what) => {
            let title = match what.failed.is_empty() {
                true => s.lang().n(
                    what.done,
                    ["file restored", "files restored"],
                    ["archivo recuperado", "archivos recuperados"],
                ),
                false => match s.lang() {
                    Lang::En => format!(
                        "Restored {} of {} files",
                        what.done,
                        what.done + what.failed.len()
                    ),
                    Lang::Es => format!(
                        "Recuperados {} de {} archivos",
                        what.done,
                        what.done + what.failed.len()
                    ),
                },
            };
            s.say(title, tx);
            replan_changed(s, tx);
        }
        Err(error) => s.fail(&error, tx),
    });
    s.backend.undo(run, reply);
}

// Drawing ----------------------------------------------------------------------------------------

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let page = col()
        .w_full()
        .h_full()
        .items_start()
        .gap(space::M)
        .child(
            Button::new(s.t("Back to the library", "Volver a la biblioteca"))
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.page = Page::Library)
                .build(k)
                .key("plan-back"),
        )
        .children(headline(s, k))
        .children(notice(s, k));
    if let Some(ended) = s.plan.ended.as_ref() {
        return page
            .child(results(s, ended, k).grow(1.0).min_h(0.0))
            .child(ended_footer(s, ended, k));
    }
    if s.plan.run.is_some() {
        return page
            .child(applying(s, k).grow(1.0).min_h(0.0))
            .child(applying_footer(s, k));
    }
    match &s.plan.plan {
        Load::Empty | Load::Waiting => page.child(
            widgets::waiting(
                s.t("Working out the changes", "Calculando los cambios"),
                "",
                None,
                None,
                k,
            )
            .grow(1.0)
            .min_h(0.0),
        ),
        Load::Failed(error) => {
            let (body, detail) = shell::error_text(s, error);
            page.child(
                Blank {
                    title: s.t("There is no plan to show", "No hay ningún plan que mostrar"),
                    body: &body,
                    detail: &detail,
                    action: None,
                }
                .build(k)
                .grow(1.0)
                .min_h(0.0),
            )
        }
        Load::Ready(plan) if plan.files.is_empty() => page.child(
            Blank {
                title: s.t("Nothing to change", "No hay nada que cambiar"),
                body: s.t(
                    "These videos already are as they should be.",
                    "Estos vídeos ya están como deben.",
                ),
                detail: "",
                action: None,
            }
            .build(k)
            .grow(1.0)
            .min_h(0.0),
        ),
        Load::Ready(plan) => page
            .children(plan_warnings(s, plan, k))
            .child(
                widgets::panel(k)
                    .key("plan-list")
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(space::M)
                    .child(
                        col()
                            .w_full()
                            .min_w(0.0)
                            .h_full()
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(changes_list::list(
                                s,
                                plan,
                                s.plan.show_all,
                                false,
                                |s| s.plan.show_all = true,
                                k,
                            ))
                            .child(
                                text(changes_list::unchanged(s.lang(), plan.unchanged))
                                    .key("plan-unchanged")
                                    .font(k.ty.text_small)
                                    .color(k.c.text_faint)
                                    .wrap()
                                    .max_w_full(),
                            ),
                    ),
            )
            .child(apply_footer(s, plan, room, k, layer)),
    }
}

/// "Fix 6 videos for Living room TV" and what the plan costs, under it.
fn headline(s: &State, k: &Kit) -> Vec<El> {
    let Some(request) = s.plan.request.as_ref() else {
        return Vec::new();
    };
    let title = match request {
        PlanRequest::Fix { files, .. } => {
            let device = s
                .library
                .profiles
                .iter()
                .find(|p| Some(&p.id) == s.settings.profile.as_ref())
                .map(|p| p.name.as_str())
                .unwrap_or("");
            match (s.lang(), device.is_empty()) {
                (Lang::En, true) => format!("Fix {}", s.lang().videos(files.len())),
                (Lang::En, false) => format!("Fix {} for {device}", s.lang().videos(files.len())),
                (Lang::Es, true) => format!("Arreglar {}", s.lang().videos(files.len())),
                (Lang::Es, false) => {
                    format!("Arreglar {} para {device}", s.lang().videos(files.len()))
                }
            }
        }
        PlanRequest::Clean { files, .. } => match s.lang() {
            Lang::En => format!("Clean tracks in {}", s.lang().videos(files.len())),
            Lang::Es => format!("Limpiar pistas en {}", s.lang().videos(files.len())),
        },
        PlanRequest::Offset {
            file, offset_ms, ..
        } => {
            let name = s.library.file(file).map_or("", |f| f.name.as_str());
            let ms = offset_words(*offset_ms, s.lang());
            match s.lang() {
                Lang::En => format!("Save a {ms} offset for {name}"),
                Lang::Es => format!("Guardar un desfase de {ms} para {name}"),
            }
        }
    };
    let sentence = s
        .plan
        .plan
        .ready()
        .map(|plan| costs(s, plan))
        .unwrap_or_default();
    vec![
        text(title)
            .key("plan-title")
            .role("heading")
            .font(crate::theme::headline(k, false))
            .color(k.c.text_base)
            .wrap()
            .max_w_full(),
        text(sentence)
            .key("plan-subtitle")
            .font(k.ty.text_small)
            .color(k.c.text_muted)
            .wrap()
            .max_w_full(),
    ]
}

/// "+740 ms" or "−740 ms", with the decimal comma in Spanish.
fn offset_words(ms: i64, lang: Lang) -> String {
    let sign = if ms < 0 { "−" } else { "+" };
    let value = ms.unsigned_abs();
    let text = if value.is_multiple_of(1000) {
        format!("{} s", value / 1000)
    } else {
        format!("{value} ms")
    };
    let text = match lang {
        Lang::En => text,
        Lang::Es => text.replace('.', ","),
    };
    format!("{sign}{text}")
}

/// "Nothing is re-encoded except audio. Needs 2.1 GB free while it works."
fn costs(s: &State, plan: &Plan) -> String {
    let re_encode = match s.plan.request {
        Some(PlanRequest::Fix { .. }) => s
            .t(
                "Nothing is re-encoded except audio.",
                "No se recodifica nada salvo el audio.",
            )
            .to_owned(),
        _ => s
            .t("Nothing is re-encoded.", "No se recodifica nada.")
            .to_owned(),
    };
    let space = format::size(s.lang(), plan.space_needed);
    format!(
        "{re_encode} {}",
        match s.lang() {
            Lang::En => format!("Needs {space} free while it works."),
            Lang::Es => format!("Necesita {space} libres mientras trabaja."),
        }
    )
}

/// What sits between the headline and the body: the plan's notes, the busy word, and that the
/// files changed.
fn notice(s: &State, k: &Kit) -> Option<El> {
    if s.plan.outdated {
        return Some(
            Callout::warning()
                .title(s.t("The files changed", "Los archivos han cambiado"))
                .description(s.t(
                    "This plan was made before. Here is the new one, with nothing applied.",
                    "Este plan se hizo antes. Este es el nuevo, sin aplicar nada.",
                ))
                .build(k)
                .key("plan-outdated"),
        );
    }
    if s.plan.busy {
        return Some(
            Callout::warning()
                .title(s.t(
                    "Other files are being written",
                    "Se están escribiendo otros archivos",
                ))
                .description(s.t(
                    "Wait until that ends, then apply this plan.",
                    "Espera a que termine y aplica este plan.",
                ))
                .build(k)
                .key("plan-busy"),
        );
    }
    if let Some(plan) = s.plan.plan.ready()
        && let Some(tool) = plan.missing_tool
    {
        let name = tool_name(tool);
        return Some(
            Callout::warning()
                .title(match s.lang() {
                    Lang::En => format!("{name} is missing"),
                    Lang::Es => format!("Falta {name}"),
                })
                .description(match s.lang() {
                    Lang::En => format!(
                        "{name} writes the new files without re-encoding. Install it to apply this plan."
                    ),
                    Lang::Es => format!(
                        "{name} escribe los archivos nuevos sin recodificar. Instálalo para aplicar este plan."
                    ),
                })
                .build(k)
                .key("plan-missing-tool"),
        );
    }
    None
}

/// Name of a program, as a person writes it.
fn tool_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Ffmpeg => "ffmpeg",
        Tool::Ffprobe => "ffprobe",
        Tool::Mkvmerge => "mkvmerge",
        Tool::Alass => "alass",
    }
}

/// What the plan itself warns about, above the list.
fn plan_warnings(s: &State, plan: &Plan, k: &Kit) -> Option<El> {
    let notes: Vec<&String> = plan.files.iter().flat_map(|f| f.warnings.iter()).collect();
    if notes.is_empty() {
        return None;
    }
    let mut body = String::new();
    for note in &notes {
        if !body.is_empty() {
            body.push(' ');
        }
        body.push_str(note);
    }
    Some(
        Callout::warning()
            .title(s.t("Notes about this plan", "Notas sobre este plan"))
            .description(body)
            .build(k)
            .key("plan-warnings"),
    )
}

/// Why Apply is off, when it is: a missing program, or another write running.
fn apply_gate(s: &State, plan: &Plan) -> (bool, String) {
    if plan.missing_tool.is_some() {
        return (false, String::new());
    }
    if s.plan.busy {
        return (false, i18n::error(s.lang(), &ErrorKind::Busy.into()));
    }
    if !s.tools.ffmpeg && !s.tools.mkvmerge {
        return (
            false,
            s.t(
                "Install ffmpeg or mkvmerge to apply changes.",
                "Instala ffmpeg o mkvmerge para aplicar cambios.",
            )
            .to_owned(),
        );
    }
    (true, String::new())
}

/// The note next to the button: what writing means here.
fn apply_note(s: &State, plan: &Plan) -> String {
    if plan.missing_tool.is_none() && !s.tools.mkvmerge && s.tools.ffmpeg {
        return s
            .t(
                "Using ffmpeg because mkvmerge is not installed.",
                "Se usará ffmpeg, porque mkvmerge no está instalado.",
            )
            .to_owned();
    }
    match (s.lang(), s.plan.keep_backup) {
        (Lang::En, true) => "No re-encoding. Keeps a .bak copy of every original.".to_owned(),
        (Lang::Es, true) => "No recodifica. Guarda una copia .bak de cada original.".to_owned(),
        (Lang::En, false) => "No re-encoding. No backup: this cannot be undone.".to_owned(),
        (Lang::Es, false) => "No recodifica. Sin copia: no se podrá deshacer.".to_owned(),
    }
}

/// Backups, files at once, and Apply: the only way to write.
fn apply_footer(s: &State, plan: &Plan, room: Room, k: &Kit, layer: &mut Vec<El>) -> El {
    let (can, why) = apply_gate(s, plan);
    let count = plan.files.len();
    let apply_label = match s.lang() {
        Lang::En => format!(
            "Apply to {}",
            match count {
                1 => "1 file".to_owned(),
                n => format!("{n} files"),
            }
        ),
        Lang::Es => format!(
            "Aplicar a {}",
            match count {
                1 => "1 archivo".to_owned(),
                n => format!("{n} archivos"),
            }
        ),
    };
    let mut apply = widgets::primary(apply_label)
        .disabled(!can)
        .on_press(|s: &mut State, tx: &mut Tx| start_apply(s, tx))
        .build(k)
        .key("plan-apply");
    if !why.is_empty() {
        apply = apply.help(why);
    }
    if room.narrow() {
        apply = apply.w_full();
    }
    let backup = Checkbox::new(s.plan.keep_backup)
        .label(s.t(
            "Keep the originals as .bak",
            "Guardar los originales como .bak",
        ))
        .on_toggle(|s: &mut State| s.plan.keep_backup = !s.plan.keep_backup)
        .build(k)
        .key("plan-backup");
    let files_at_once = parallel_select(s, k, layer);
    let note = text(apply_note(s, plan))
        .key("plan-note")
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .shrink()
        .min_w(0.0)
        .grow(1.0);
    if room.narrow() {
        col()
            .w_full()
            .gap(space::S)
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .gap(space::M)
                    .child(backup)
                    .child(files_at_once),
            )
            .child(note)
            .child(apply)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .gap(space::M)
            .items_center()
            .child(backup)
            .child(files_at_once)
            .child(note)
            .child(apply)
    }
}

/// "Files at once [1 v]": as many videos as are written at the same time.
fn parallel_select(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let options: Vec<String> = (1..=4).map(|n| n.to_string()).collect();
    let current = s.plan.parallel.clamp(1, 4).to_string();
    Select::new("plan-parallel", &options)
        .label(s.t("Files at once", "Archivos a la vez"))
        .appearance(SelectAppearance::Inline)
        .width(150.0)
        .current(Some(current.as_str()))
        .open(s.plan.parallel_open)
        .on_toggle(|s: &mut State| s.plan.parallel_open = !s.plan.parallel_open)
        .on_close(|s: &mut State| s.plan.parallel_open = false)
        .on_choose(|s: &mut State, chosen: &str, _: &mut Tx| {
            s.plan.parallel_open = false;
            s.plan.parallel = chosen.parse().unwrap_or(1);
        })
        .build(k, layer)
        .help(s.t(
            "More than 1 only helps on fast disks.",
            "Más de 1 solo ayuda en discos rápidos.",
        ))
}

/// The same list, each video with its waiting, bar, done or failed.
fn applying(s: &State, k: &Kit) -> El {
    let Some(plan) = s.plan.plan.ready() else {
        return widgets::waiting(
            s.t("Writing the files", "Escribiendo los archivos"),
            "",
            None,
            None,
            k,
        );
    };
    let Some(run) = s.plan.run.as_ref() else {
        return col();
    };
    widgets::panel(k)
        .key("plan-applying")
        .grow(1.0)
        .min_h(0.0)
        .padding(space::M)
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .h_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(plan.files.iter().zip(&run.states).enumerate().map(
                    |(i, (fp, state))| {
                        changes_list::file(s, fp, writing_tail(s, i, state, k), false, k)
                    },
                )),
        )
}

/// What one file is doing: waiting, its bar, done, or cancelled.
fn writing_tail(s: &State, i: usize, state: &Writing, k: &Kit) -> Option<El> {
    let (word, color) = match state {
        Waiting => (s.t("Waiting", "En espera"), k.c.text_faint),
        Writing::Running(_) => (s.t("Writing…", "Escribiendo…"), k.c.text_muted),
        Done => (s.t("Done", "Hecho"), k.c.success.fg),
        Cancelled => (s.t("Cancelled", "Cancelado"), k.c.text_faint),
    };
    let mut line = row()
        .w_full()
        .min_w(0.0)
        .gap(space::S)
        .items_start()
        .pt(2.0)
        .child(
            text(word)
                .key(format!("file-{i}-state"))
                .font(k.ty.text_small)
                .color(color),
        );
    if let Writing::Running(fraction) = state {
        line = line.child(
            widgets::progress(word, *fraction, 6.0, k)
                .key(format!("file-{i}-bar"))
                .grow(1.0)
                .min_w(0.0)
                .mt(4.0),
        );
    }
    Some(line)
}

/// The bar for the whole run and its Cancel, under the list.
fn applying_footer(s: &State, k: &Kit) -> El {
    let Some(run) = s.plan.run.as_ref() else {
        return col();
    };
    let done = run
        .states
        .iter()
        .filter(|state| matches!(state, Done))
        .count();
    let total = run.states.len();
    let fraction = (total > 0).then(|| (done as f32 / total as f32).clamp(0.0, 1.0));
    let count = match s.lang() {
        Lang::En => format!("{} of {total}", (done + 1).min(total)),
        Lang::Es => format!("{} de {total}", (done + 1).min(total)),
    };
    col()
        .w_full()
        .gap(space::S)
        .child(widgets::progress(
            s.t("Writing the files", "Escribiendo los archivos"),
            fraction,
            6.0,
            k,
        ))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(space::S)
                .items_center()
                .child(
                    text(match s.lang() {
                        Lang::En => format!("File {count}"),
                        Lang::Es => format!("Archivo {count}"),
                    })
                    .key("plan-progress")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .shrink()
                    .min_w(0.0)
                    .grow(1.0),
                )
                .child(
                    Button::new(s.t("Cancel", "Cancelar"))
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State| {
                            if let Some(run) = s.plan.run.as_ref() {
                                s.cancel(run.job);
                            }
                        })
                        .build(k)
                        .key("plan-cancel"),
                ),
        )
}

/// "Fixed 5 of 6 files", the failed ones first with their reason and their log.
fn results(s: &State, ended: &Ended, k: &Kit) -> El {
    widgets::panel(k)
        .key("plan-results")
        .grow(1.0)
        .min_h(0.0)
        .padding(space::M)
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .h_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text(ended_summary(s, ended))
                        .key("plan-result")
                        .role("heading")
                        .font(k.ty.body_medium)
                        .color(k.c.text_base)
                        .wrap()
                        .max_w_full(),
                )
                .when(!matches!(ended, Ended::Applied(_)), |body| {
                    body.child(
                        text(s.t(
                            "The file being written kept its original.",
                            "El archivo que se estaba escribiendo conservó su original.",
                        ))
                        .font(k.ty.text_small)
                        .color(k.c.text_muted)
                        .wrap()
                        .max_w_full(),
                    )
                })
                .children(rows(s, ended, k)),
        )
}

/// Every file of the finished run, the ones that did not make it first.
fn rows(s: &State, ended: &Ended, k: &Kit) -> Vec<El> {
    match ended {
        Ended::Applied(report) => {
            let (trouble, fine): (Vec<_>, Vec<_>) = report
                .files
                .iter()
                .enumerate()
                .partition(|(_, f)| f.outcome != Outcome::Done);
            trouble
                .into_iter()
                .chain(fine)
                .map(|(i, f)| outcome(s, i, f, k))
                .collect()
        }
        Ended::Cancelled(states) => s
            .plan
            .plan
            .ready()
            .map(|plan| {
                plan.files
                    .iter()
                    .zip(states)
                    .enumerate()
                    .map(|(i, (fp, state))| {
                        changes_list::file(s, fp, writing_tail(s, i, state, k), true, k)
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// One line of the results: what happened to the file, why when it did not, and its log.
fn outcome(s: &State, i: usize, f: &FileOutcome, k: &Kit) -> El {
    let (word, color) = match f.outcome {
        Outcome::Done => (s.t("Done", "Hecho"), k.c.success.fg),
        Outcome::Skipped => (s.t("Skipped", "Se saltó"), k.c.text_muted),
        Outcome::Cancelled => (s.t("Cancelled", "Cancelado"), k.c.text_faint),
        Outcome::Failed => (s.t("Failed", "Falló"), k.c.danger.fg),
    };
    let open = s.plan.logs_open.contains(&i);
    let mut block = col()
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(space::XS)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(space::S)
                .items_center()
                .child(
                    text(f.name.as_str())
                        .font(k.ty.text_small_medium)
                        .color(k.c.text_base)
                        .truncate_middle()
                        .help_when_truncated(f.name.as_str())
                        .shrink()
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(
                    text(word)
                        .key(format!("result-{i}"))
                        .font(k.ty.text_small)
                        .color(color),
                ),
        )
        .children(
            f.message
                .iter()
                .filter(|_| f.outcome == Outcome::Failed || f.outcome == Outcome::Skipped)
                .map(|message| {
                    text(message.as_str())
                        .key(format!("result-{i}-why"))
                        .font(k.ty.text_small)
                        .color(color)
                        .wrap()
                        .max_w_full()
                }),
        );
    if !f.log.is_empty() {
        let toggle = Button::new(if open {
            s.t("Hide log", "Ocultar el registro")
        } else {
            s.t("View log", "Ver el registro")
        })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut State| {
            if open {
                s.plan.logs_open.remove(&i);
            } else {
                s.plan.logs_open.insert(i);
            }
        })
        .build(k)
        .key(format!("result-log-{i}"));
        block = block.child(toggle);
        if open {
            block = block.child(
                text(f.log.as_str())
                    .key(format!("result-{i}-log"))
                    .font(k.ty.text_xsmall)
                    .color(k.c.text_muted)
                    .wrap()
                    .max_w_full(),
            );
        }
    }
    block
}

/// "Fixed 5 of 6 files." — or what a cancelled run left behind.
fn ended_summary(s: &State, ended: &Ended) -> String {
    match ended {
        Ended::Applied(report) => {
            let done = report
                .files
                .iter()
                .filter(|f| f.outcome == Outcome::Done)
                .count();
            let failed = report
                .files
                .iter()
                .filter(|f| f.outcome == Outcome::Failed)
                .count();
            let _ = failed;
            match s.lang() {
                Lang::En => format!("Fixed {} of {} files", done, report.files.len()),
                Lang::Es => format!("Arreglados {} de {} archivos", done, report.files.len()),
            }
        }
        Ended::Cancelled(states) => {
            let done = states.iter().filter(|state| **state == Done).count();
            let left = states.len() - done;
            match s.lang() {
                Lang::En => format!("Cancelled: {done} done, {left} untouched."),
                Lang::Es => format!("Cancelado: {done} hechos, {left} sin tocar."),
            }
        }
    }
}

/// What to do about a finished run: Undo when there are backups, and the way back.
fn ended_footer(s: &State, ended: &Ended, k: &Kit) -> El {
    let mut bar = row()
        .w_full()
        .min_w(0.0)
        .gap(space::S)
        .items_center()
        .child(
            Button::new(s.t("Back to the library", "Volver a la biblioteca"))
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.page = Page::Library)
                .build(k)
                .key("plan-back"),
        )
        .child(el().grow(1.0));
    if let Ended::Applied(report) = ended
        && report.can_undo
    {
        bar = bar.child(
            Button::new(s.t("Undo", "Deshacer"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State, tx: &mut Tx| undo(s, tx))
                .build(k)
                .key("plan-undo")
                .help(s.t(
                    "Put the originals back, from the backups.",
                    "Volver a poner los originales, desde las copias.",
                )),
        );
    }
    bar
}

/// The notice the top bar gets when a run ends while the person is elsewhere.
fn run_notice(s: &State, ended: &Ended) -> String {
    match ended {
        Ended::Applied(report) => {
            let done = report
                .files
                .iter()
                .filter(|f| f.outcome == Outcome::Done)
                .count();
            let failed = report
                .files
                .iter()
                .filter(|f| f.outcome == Outcome::Failed)
                .count();
            match s.lang() {
                Lang::En if failed > 0 => format!("Files written: {done} done, {failed} failed"),
                Lang::Es if failed > 0 => {
                    format!("Archivos escritos: {done} bien, {failed} con fallo")
                }
                Lang::En => format!("{done} files written"),
                Lang::Es => format!("{done} archivos escritos"),
            }
        }
        Ended::Cancelled(_) => s.t("Applying cancelled", "Aplicación cancelada").to_owned(),
    }
}

/// The second question when the originals would be deleted: the only Apply without backups.
pub(crate) fn overlay(s: &State, k: &Kit, _room: Room, layer: &mut Vec<El>) {
    if !s.plan.confirm_open {
        return;
    }
    let Some(plan) = s.plan.plan.ready() else {
        return;
    };
    let count = plan.files.len();
    let space = format::size(s.lang(), plan.space_needed);
    let folder = s.library.library.ready().map_or("", |l| l.folder.as_str());
    let body = match s.lang() {
        Lang::En => format!(
            "{} in {folder}, about {space}. The originals will be deleted permanently. This cannot be undone.",
            s.lang().videos(count)
        ),
        Lang::Es => format!(
            "{} en {folder}, unos {space}. Los originales se eliminarán para siempre. Esto no se puede deshacer.",
            s.lang().videos(count)
        ),
    };
    Dialog::alert(
        "plan-confirm",
        s.t(
            "Apply without a backup?",
            "¿Aplicar sin copia de seguridad?",
        ),
    )
    .open(true)
    .width(440.0)
    .fit()
    .body_padded(true)
    .description(body)
    .close_button(false)
    .on_close(|s: &mut State| s.plan.confirm_open = false)
    .footer(
        row()
            .w_full()
            .gap(space::S)
            .items_center()
            .child(el().grow(1.0))
            .child(
                Button::new(s.t("Cancel", "Cancelar"))
                    .on_press(|s: &mut State| s.plan.confirm_open = false)
                    .build(k)
                    .key("plan-confirm-cancel")
                    .autofocus(),
            )
            .child(
                Button::new(s.t(
                    "Apply and delete originals",
                    "Aplicar y borrar los originales",
                ))
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut State, tx: &mut Tx| confirm_apply(s, tx))
                .build(k)
                .key("plan-confirm-apply"),
            ),
    )
    .build(k, layer);
}

/// The plan screen keeps the dialog open; the shell must not react behind it.
pub(crate) fn confirm_open(s: &State) -> bool {
    s.plan.confirm_open
}
