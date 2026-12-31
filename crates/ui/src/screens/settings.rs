//! Settings: devices, language and theme, Jellyfin and the programs muxdesk uses.
//! `docs/dev/rune-ui.md`, "Settings". One column, at most 640 wide, five groups with a heading
//! each, and every change is saved at once through [`State::set`].

use rune::{El, FileDialogOptions, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl};

use crate::model::*;
use crate::screens::jellyfin;
use crate::shell::Room;
use crate::state::{Load, State};
use crate::theme::space;

#[derive(Default)]
pub(crate) struct Screen {
    /// What Jellyfin has saved. The key itself never reaches the screen: only whether there is one.
    pub(crate) jellyfin: Load<JellyfinSettings>,
}

/// Runs each time the person comes here. The connection may have changed somewhere else.
pub(crate) fn entered(s: &mut State, _tx: &mut Tx) {
    if !matches!(s.options.jellyfin, Load::Waiting) {
        s.load_jellyfin();
    }
}

pub(crate) fn view(s: &State, k: &Kit, _room: Room, _layer: &mut Vec<El>) -> El {
    col()
        .key("settings")
        .w_full()
        .max_w(640.0)
        .gap(space::XL)
        .child(devices(s, k))
        .child(look(s, k))
        .child(jellyfin_group(s, k))
        .child(programs(s, k))
        .child(about(s, k))
}

/// A group heading, as the design has one: its own word, and the rows under it.
fn heading(label: &str, key: &str, k: &Kit) -> El {
    text(label)
        .key(key.to_owned())
        .role("heading")
        .font(k.ty.body_medium)
        .color(k.c.text_base)
}

fn small(content: &str, k: &Kit) -> El {
    text(content)
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .max_w_full()
}

// Devices ------------------------------------------------------------------------------------------

fn devices(s: &State, k: &Kit) -> El {
    let mut list = col()
        .gap(space::S)
        .child(heading(s.t("Devices", "Dispositivos"), "devices", k));
    let profiles = &s.library.profiles;
    if profiles.is_empty() {
        list = list.child(small(
            s.t("Looking for devices", "Buscando dispositivos"),
            k,
        ));
    }
    for profile in profiles {
        let chosen = s.settings.profile.as_deref() == Some(profile.id.as_str());
        let source = if profile.custom {
            s.t("from a file", "de un archivo")
        } else {
            s.t("built in", "integrado")
        };
        let mut line = row()
            .key(format!("device-{}", profile.id))
            .w_full()
            .gap(space::S)
            .items_center()
            .child(
                Button::new(profile.name.clone())
                    .variant(if chosen {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_press({
                        let id = profile.id.clone();
                        move |s: &mut State| s.set(|x| x.profile = Some(id.clone()))
                    })
                    .build(k)
                    .key(format!("choose-{}", profile.id))
                    .help(if chosen {
                        s.t(
                            "This is the device every verdict is for.",
                            "Este es el dispositivo de cada veredicto.",
                        )
                        .to_owned()
                    } else {
                        s.t(
                            "Judge the videos for this device.",
                            "Valorar los vídeos para este dispositivo.",
                        )
                        .to_owned()
                    }),
            )
            .child(small(source, k));
        if chosen {
            line = line.child(
                text(s.t("in use", "en uso"))
                    .font(k.ty.text_small_medium)
                    .color(k.c.text_base),
            );
        }
        line = line.child(el().grow(1.0));
        if profile.custom {
            let id = profile.id.clone();
            line = line.child(
                Button::new(s.t("Remove", "Quitar"))
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.remove_profile(id.clone(), tx))
                    .build(k)
                    .key(format!("device-remove-{}", profile.id)),
            );
        }
        list = list.child(line);
    }
    list.child(
        row().w_full().child(
            Button::new(s.t("Add from a file", "Añadir de un archivo"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State, tx: &mut Tx| add_from_file(s, tx))
                .build(k)
                .key("device-add")
                .help(s.t(
                    "Reads a device profile from a TOML or JSON file.",
                    "Lee un perfil de dispositivo de un archivo TOML o JSON.",
                )),
        ),
    )
}

/// The system file dialog hands the file over; the backend reads its text.
fn add_from_file(s: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: s
            .t(
                "Load a device profile (TOML or JSON)",
                "Cargar un perfil de dispositivo (TOML o JSON)",
            )
            .to_owned(),
        filters: vec![(
            s.t("Profiles", "Perfiles").to_owned(),
            ["toml", "json"].map(str::to_owned).to_vec(),
        )],
        ..FileDialogOptions::default()
    };
    tx.pick_file(options, |s: &mut State, answer, tx| match answer {
        Ok(Some(file)) => match file.read_bytes() {
            Ok(bytes) => s.add_profile(String::from_utf8_lossy(&bytes).into_owned(), tx),
            Err(error) => s.fail(
                &crate::Error::new(crate::ErrorKind::Unreadable, error.to_string()),
                tx,
            ),
        },
        Ok(None) => {}
        // No dialog could show; there is nothing to explain here.
        Err(_) => {}
    });
}

// Look ---------------------------------------------------------------------------------------------

fn look(s: &State, k: &Kit) -> El {
    let theme_options = [Theme::System, Theme::Light, Theme::Dark];
    let theme_labels = match s.lang() {
        Lang::En => ["System", "Light", "Dark"],
        Lang::Es => ["Sistema", "Claro", "Oscuro"],
    };
    let theme = SegmentedControl::new(
        &theme_labels,
        theme_options.iter().position(|o| *o == s.settings.theme),
    )
    .key("theme")
    .segment_key(0, "theme-system")
    .segment_key(1, "theme-light")
    .segment_key(2, "theme-dark")
    .label(s.t("Theme", "Tema"))
    .fit()
    .on_pick(move |s: &mut State, i, _| s.set(|x| x.theme = theme_options[i]))
    .build(k);
    let lang_options = [Lang::En, Lang::Es];
    let lang = SegmentedControl::new(
        &["English", "Español"],
        lang_options.iter().position(|o| *o == s.settings.lang),
    )
    .key("language")
    .segment_key(0, "lang-en")
    .segment_key(1, "lang-es")
    .label(s.t("Language", "Idioma"))
    .fit()
    .on_pick(move |s: &mut State, i, _| s.set(|x| x.lang = lang_options[i]))
    .build(k);
    col()
        .gap(space::S)
        .child(heading(s.t("Look", "Apariencia"), "look", k))
        .child(
            row()
                .key("look-controls")
                .w_full()
                .gap(space::M)
                .flex_wrap()
                .child(row().gap(space::S).items_center().child(theme))
                .child(row().gap(space::S).items_center().child(lang)),
        )
}

// Jellyfin ------------------------------------------------------------------------------------------

fn jellyfin_group(s: &State, k: &Kit) -> El {
    let mut group =
        col()
            .key("jellyfin-group")
            .gap(space::S)
            .child(heading("Jellyfin", "jellyfin-heading", k));
    let connected = match &s.options.jellyfin {
        Load::Ready(settings) if !settings.url.trim().is_empty() => {
            let mut line = settings.url.trim().to_owned();
            if settings.api_key.is_empty() {
                line.push_str(" · ");
                line.push_str(s.t("no API key", "sin clave de API"));
            }
            line
        }
        Load::Ready(_) | Load::Empty | Load::Failed(_) => {
            s.t("Not connected", "Sin conexión").to_owned()
        }
        Load::Waiting => s.t("Reading", "Leyendo").to_owned(),
    };
    let can_refresh = match &s.options.jellyfin {
        Load::Ready(settings) => !settings.url.trim().is_empty(),
        _ => false,
    };
    group = group.child(
        row()
            .key("jellyfin-summary")
            .w_full()
            .gap(space::M)
            .items_center()
            .flex_wrap()
            .child(
                text(connected)
                    .key("jellyfin-state")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .truncate_middle()
                    .shrink()
                    .min_w(0.0),
            )
            .child(el().grow(1.0))
            .child(
                Button::new(s.t("Refresh now", "Actualizar ahora"))
                    .variant(ButtonVariant::Neutral)
                    .disabled(!can_refresh)
                    .help(if can_refresh {
                        s.t(
                            "Tells Jellyfin to look at its library again.",
                            "Le dice a Jellyfin que vuelva a mirar su biblioteca.",
                        )
                        .to_owned()
                    } else {
                        s.t(
                            "Connect to a server first.",
                            "Conéctate antes a un servidor.",
                        )
                        .to_owned()
                    })
                    .on_press(|s: &mut State, tx: &mut Tx| s.refresh_jellyfin(tx))
                    .build(k)
                    .key("jellyfin-refresh"),
            )
            .child(
                Button::new(s.t("Change", "Cambiar"))
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut State, tx: &mut Tx| jellyfin::open(s, tx))
                    .build(k)
                    .key("jellyfin-change"),
            ),
    );
    group
}

// Programs -------------------------------------------------------------------------------------------

fn programs(s: &State, k: &Kit) -> El {
    let tools = s.tools;
    let line = |tool: Tool, name: &str, key: &str, missing: &str| {
        let found = match tool {
            Tool::Ffmpeg => tools.ffmpeg,
            Tool::Ffprobe => tools.ffprobe,
            Tool::Mkvmerge => tools.mkvmerge,
            Tool::Alass => tools.alass,
        };
        row()
            .key(key.to_owned())
            .w_full()
            .gap(space::S)
            .child(
                text(name.to_owned())
                    .font(k.ty.text_small)
                    .color(k.c.text_base),
            )
            .child(
                text(if found {
                    s.t("found", "encontrado").to_owned()
                } else {
                    format!("{}: {missing}", s.t("not found", "no encontrado"))
                })
                .font(k.ty.text_small)
                .color(if found {
                    k.c.success.fg
                } else {
                    k.c.warning.fg
                })
                .wrap()
                .max_w_full(),
            )
    };
    col()
        .gap(space::S)
        .child(heading(s.t("Programs", "Programas"), "programs", k))
        .child(line(
            Tool::Ffmpeg,
            "ffmpeg",
            "tool-ffmpeg",
            s.t(
                "no preview, no fixes, no clips",
                "sin vista previa, sin arreglos, sin clips",
            ),
        ))
        .child(line(
            Tool::Ffprobe,
            "ffprobe",
            "tool-ffprobe",
            s.t("videos cannot be read", "no se pueden leer los vídeos"),
        ))
        .child(line(
            Tool::Mkvmerge,
            "mkvmerge",
            "tool-mkvmerge",
            s.t("changes go through ffmpeg", "los cambios van por ffmpeg"),
        ))
        .child(line(
            Tool::Alass,
            "alass",
            "tool-alass",
            s.t("alignment is rougher", "la alineación es más tosca"),
        ))
}

// About ----------------------------------------------------------------------------------------------

fn about(s: &State, k: &Kit) -> El {
    col()
        .gap(space::S)
        .child(heading(s.t("About", "Acerca de"), "about", k))
        .child(small(
            &format!(
                "{} {} · MIT",
                s.t("Version", "Versión"),
                env!("CARGO_PKG_VERSION")
            ),
            k,
        ))
        .child(small(
            s.t(
                "Settings are kept in the muxdesk folder of your user settings, and the Jellyfin key in jellyfin.toml next to them.",
                "Los ajustes se guardan en la carpeta muxdesk de tu configuración de usuario, y la clave de Jellyfin en jellyfin.toml, junto a ellos.",
            ),
            k,
        ))
}

// Asking the backend ---------------------------------------------------------------------------------

impl State {
    pub(crate) fn load_jellyfin(&mut self) {
        self.options.jellyfin = Load::Waiting;
        let reply = self.reply(|s, answer: crate::Result<JellyfinSettings>, _| {
            s.options.jellyfin = answer.into();
        });
        self.backend.jellyfin(reply);
    }

    /// A device profile out of the file the person chose. The one loaded becomes the device in use.
    pub(crate) fn add_profile(&mut self, file_text: String, _tx: &mut Tx) {
        let reply = self.reply(|s, answer: crate::Result<Profile>, tx| match answer {
            Ok(profile) => {
                let name = profile.name.clone();
                s.say(
                    match s.lang() {
                        Lang::En => format!("Profile “{name}” loaded."),
                        Lang::Es => format!("Perfil «{name}» cargado."),
                    },
                    tx,
                );
                s.set(|x| x.profile = Some(profile.id));
                s.load_profiles();
            }
            Err(error) => s.fail(&error, tx),
        });
        self.backend.add_profile(file_text, reply);
    }

    pub(crate) fn remove_profile(&mut self, id: String, _tx: &mut Tx) {
        let reply = self.reply(|s, answer: crate::Result<()>, tx| match answer {
            Ok(()) => {
                s.say(
                    s.t("Device removed.", "Dispositivo quitado.").to_owned(),
                    tx,
                );
                s.load_profiles();
            }
            Err(error) => s.fail(&error, tx),
        });
        self.backend.remove_profile(id, reply);
    }

    /// Refresh on the saved connection, from the button next to Change.
    pub(crate) fn refresh_jellyfin(&mut self, _tx: &mut Tx) {
        let reply = self.reply(|s, answer: crate::Result<()>, tx| match answer {
            Ok(()) => s.say(
                s.t(
                    "Library refresh sent to Jellyfin.",
                    "Actualización de biblioteca enviada a Jellyfin.",
                )
                .to_owned(),
                tx,
            ),
            Err(error) => s.fail(&error, tx),
        });
        self.backend.refresh_jellyfin(reply);
    }
}
