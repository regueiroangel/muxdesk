//! What the whole app shares: where the person is, settings, running jobs and notices. Each screen
//! keeps its own state in its own module.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rune::{AppHandle, Tx};
use rune_kit::Kit;

use crate::backend::{Backend, Error, ErrorKind, Job, Reply, Result};
use crate::model::*;
use crate::screens::{
    backups, browse, clean, clip, jellyfin, library, plan, preview, settings, sync,
};
use crate::{i18n, theme};

/// The first four are tabs. The rest open from a video and lead back to the library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Library,
    Clean,
    Backups,
    Settings,
    Plan,
    Sync,
    Clip,
}

impl Page {
    pub const TABS: [Page; 4] = [Page::Library, Page::Clean, Page::Backups, Page::Settings];
}

/// Something the backend was asked for.
#[derive(Clone, Debug, Default)]
pub(crate) enum Load<T> {
    /// Never asked.
    #[default]
    Empty,
    Waiting,
    Ready(T),
    Failed(Error),
}

impl<T> Load<T> {
    pub(crate) fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn ready_mut(&mut self) -> Option<&mut T> {
        match self {
            Load::Ready(value) => Some(value),
            _ => None,
        }
    }
}

impl<T> From<Result<T>> for Load<T> {
    fn from(answer: Result<T>) -> Self {
        match answer {
            Ok(value) => Load::Ready(value),
            Err(error) => Load::Failed(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobKind {
    Scan,
    Apply,
    Waveform,
    Align,
    Clip,
}

/// A job the top bar shows, with its Cancel button.
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub id: JobId,
    pub kind: JobKind,
    pub progress: Progress,
}

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    pub id: u64,
    pub is_error: bool,
    pub title: String,
    /// Technical text, shown small.
    pub detail: String,
    /// On the app clock. Errors stay until closed.
    pub expires: Option<f64>,
}

const NOTICE_SECONDS: f64 = 5.0;

pub struct State {
    pub(crate) backend: Rc<dyn Backend>,
    handle: AppHandle<State>,
    kits: [Kit; 2],
    next_id: u64,

    pub(crate) page: Page,
    pub(crate) settings: Settings,
    pub(crate) menu_open: bool,
    pub(crate) jobs: Vec<Running>,
    pub(crate) notices: Vec<Notice>,
    pub(crate) tools: Tools,

    pub(crate) library: library::Screen,
    pub(crate) clean: clean::Screen,
    pub(crate) backups: backups::Screen,
    pub(crate) options: settings::Screen,
    pub(crate) jellyfin: jellyfin::Screen,
    pub(crate) plan: plan::Screen,
    pub(crate) sync: sync::Screen,
    pub(crate) clip: clip::Screen,
    pub(crate) preview: preview::Screen,
    pub(crate) browse: browse::Screen,
}

impl State {
    pub(crate) fn new(
        backend: Rc<dyn Backend>,
        handle: AppHandle<State>,
        settings: Settings,
    ) -> Self {
        Self {
            backend,
            handle,
            kits: [theme::kit(false), theme::kit(true)],
            next_id: 1,
            page: Page::default(),
            settings,
            menu_open: false,
            jobs: Vec::new(),
            notices: Vec::new(),
            // Assume they are there, so a warning never flashes while the backend looks.
            tools: Tools {
                ffmpeg: true,
                ffprobe: true,
                mkvmerge: true,
                alass: true,
            },
            library: library::Screen::default(),
            clean: clean::Screen::default(),
            backups: backups::Screen::default(),
            options: settings::Screen::default(),
            jellyfin: jellyfin::Screen::default(),
            plan: plan::Screen::default(),
            sync: sync::Screen::default(),
            clip: clip::Screen::default(),
            preview: preview::Screen::default(),
            browse: browse::Screen::default(),
        }
    }

    /// First calls to the backend, once the window is up.
    pub(crate) fn start(&mut self, open: Option<String>, tx: &mut Tx) {
        self.backend.tools(self.reply(|s, answer, _| {
            if let Ok(tools) = answer {
                s.tools = tools;
            }
        }));
        self.load_profiles();
        if let Some(path) = open {
            self.open_library(path, tx);
        }
    }

    pub(crate) fn lang(&self) -> Lang {
        self.settings.lang
    }

    /// The sentence in the person's language: `s.t("Open folder", "Abrir carpeta")`.
    pub(crate) fn t(&self, en: &'static str, es: &'static str) -> &'static str {
        self.settings.lang.t(en, es)
    }

    pub(crate) fn kit(&self, system_dark: bool) -> &Kit {
        let dark = match self.settings.theme {
            Theme::System => system_dark,
            Theme::Light => false,
            Theme::Dark => true,
        };
        &self.kits[usize::from(dark)]
    }

    pub(crate) fn ask(&self) -> Ask {
        Ask {
            profile: self.settings.profile.clone(),
            lang: self.settings.lang,
        }
    }

    /// Changes a setting and remembers it.
    pub(crate) fn set(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        if before == self.settings {
            return;
        }
        let failed = self.reply(|s, answer: Result<()>, tx| {
            if let Err(error) = answer {
                s.fail(&error, tx);
            }
        });
        self.backend.save_settings(self.settings.clone(), failed);
        if before.lang != self.settings.lang {
            self.load_profiles();
        }
        if before.lang != self.settings.lang || before.profile != self.settings.profile {
            self.evaluate();
        }
        if before.group_by != self.settings.group_by || before.lang != self.settings.lang {
            self.library.rebuild(&self.settings);
        }
    }

    // Asking the backend --------------------------------------------------------------------------

    /// Wraps `land` so the backend can answer from any thread and it runs here.
    pub(crate) fn reply<T: Send + 'static>(
        &self,
        land: impl FnOnce(&mut State, Result<T>, &mut Tx) + Send + 'static,
    ) -> Reply<T> {
        let handle = self.handle.clone();
        Box::new(move |answer| handle.update(move |s, tx| land(s, answer, tx)))
    }

    /// Like [`State::reply`], for a long job. The top bar shows it until it ends. `land` gets the
    /// job's id, to ignore the answer when something newer was asked for meanwhile.
    pub(crate) fn job<T: Send + 'static>(
        &mut self,
        kind: JobKind,
        land: impl FnOnce(&mut State, JobId, Result<T>, &mut Tx) + Send + 'static,
    ) -> Job<T> {
        let id = JobId(self.new_id());
        self.jobs.push(Running {
            id,
            kind,
            progress: Progress::default(),
        });
        let handle = self.handle.clone();
        Job {
            id,
            progress: Box::new(move |progress| {
                handle.update(move |s, _| {
                    if let Some(job) = s.jobs.iter_mut().find(|j| j.id == id) {
                        job.progress = progress;
                    }
                });
            }),
            done: self.reply(move |s, answer, tx| {
                s.jobs.retain(|j| j.id != id);
                land(s, id, answer, tx);
            }),
        }
    }

    /// Like [`State::job`], for a job whose progress a screen draws as well: `progress` runs on
    /// the app thread with every report, after the top bar has taken its copy.
    pub(crate) fn job_progress<T: Send + 'static>(
        &mut self,
        kind: JobKind,
        progress: impl Fn(&mut State, &Progress) + Send + Sync + 'static,
        land: impl FnOnce(&mut State, JobId, Result<T>, &mut Tx) + Send + 'static,
    ) -> Job<T> {
        let id = JobId(self.new_id());
        self.jobs.push(Running {
            id,
            kind,
            progress: Progress::default(),
        });
        let handle = self.handle.clone();
        type OnProgress = Arc<dyn Fn(&mut State, &Progress) + Send + Sync>;
        let on_progress: OnProgress = Arc::new(progress);
        Job {
            id,
            progress: Box::new(move |p| {
                let on_progress = on_progress.clone();
                handle.update(move |s, _| {
                    if let Some(job) = s.jobs.iter_mut().find(|j| j.id == id) {
                        job.progress = p.clone();
                    }
                    on_progress(s, &p);
                });
            }),
            done: self.reply(move |s, answer, tx| {
                s.jobs.retain(|j| j.id != id);
                land(s, id, answer, tx);
            }),
        }
    }

    pub(crate) fn cancel(&mut self, id: JobId) {
        self.backend.cancel(id);
    }

    pub(crate) fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    // Notices ------------------------------------------------------------------------------------

    /// Says that something went well. It leaves by itself.
    pub(crate) fn say(&mut self, title: String, tx: &mut Tx) {
        self.notice(title, String::new(), false, tx);
    }

    /// Says that something failed. Cancelling is not a failure.
    pub(crate) fn fail(&mut self, error: &Error, tx: &mut Tx) {
        if error.kind != ErrorKind::Cancelled {
            let title = i18n::error(self.settings.lang, error);
            self.notice(title, error.detail.clone(), true, tx);
        }
    }

    fn notice(&mut self, title: String, detail: String, is_error: bool, tx: &mut Tx) {
        let id = self.new_id();
        let expires = (!is_error).then(|| {
            tx.wake_after(Duration::from_secs_f64(NOTICE_SECONDS));
            tx.clock() + NOTICE_SECONDS
        });
        self.notices.push(Notice {
            id,
            is_error,
            title,
            detail,
            expires,
        });
    }

    /// Runs before each frame. True when something changed.
    pub(crate) fn expire_notices(&mut self, tx: &mut Tx) -> bool {
        let (now, before) = (tx.clock(), self.notices.len());
        self.notices
            .retain(|n| n.expires.is_none_or(|due| due > now));
        self.notices.len() != before
    }
}
