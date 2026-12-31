//! How many videos there are of each verdict, how they compare and which ones to show: one control
//! for the three. Each segment is as wide as its share and pressing it shows only its videos.

use rune::{El, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::i18n;
use crate::model::Status;
use crate::shell::Room;
use crate::state::State;
use crate::theme::{self, space};
use crate::widgets;

pub(super) fn view(s: &State, k: &Kit, room: Room) -> El {
    let counts = s.library.rows.counts;
    let mut bar = row()
        .key("status-filter")
        .role("group")
        .label(s.t("Show by verdict", "Ver por resultado"))
        .w_full()
        .gap(2.0)
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg);
    for status in Status::ALL {
        let count = counts[status as usize];
        // A verdict no video has takes no room. One the search leaves at zero stays, so the bar
        // does not jump while typing.
        if s.library.files().iter().any(|f| f.verdict.status == status) {
            bar = bar.child(segment(s, status, count, k, room));
        }
    }
    bar
}

fn segment(s: &State, status: Status, count: usize, k: &Kit, room: Room) -> El {
    let chosen = s.library.only == Some(status);
    let hushed = s.library.only.is_some() && !chosen;
    let name = i18n::status(s.lang(), status);
    let colors = theme::status(k, status);
    let number = text(count.to_string())
        .font(k.ty.body_medium)
        .color(if hushed {
            k.c.text_muted
        } else {
            k.c.text_base
        });
    let word = text(name).font(k.ty.text_small).color(k.c.text_muted);
    let count_line = row()
        .gap(6.0)
        .items_center()
        .child(widgets::shape(status, k))
        .child(number);
    let content = if room.narrow() {
        col().child(count_line).child(word)
    } else {
        count_line.child(word)
    };
    let label = match (chosen, s.lang()) {
        (false, _) => format!("{count} {name}"),
        (true, crate::model::Lang::En) => format!("{count} {name}, showing only these"),
        (true, crate::model::Lang::Es) => format!("{count} {name}, solo se ven estos"),
    };
    col()
        .key(format!("status-{}", status as usize))
        .role("button")
        .label(label)
        .checked(chosen)
        .help(i18n::status_meaning(s.lang(), status))
        .focusable(true)
        .focus_ring(2.0, -2.0, k.c.border_focus)
        .on_press(move |s: &mut State, _: &mut Tx| {
            s.library.only = (s.library.only != Some(status)).then_some(status);
            s.library.rebuild(&s.settings);
        })
        .grow(count.max(1) as f32)
        .fill(if chosen { colors.bg } else { k.c.bg_base })
        .hover(if chosen { colors.bg } else { k.c.layer_02 })
        .child(
            content
                .px(if room.narrow() { space::S } else { space::M })
                .py(if room.narrow() { 6.0 } else { space::S }),
        )
        .child(
            el().w_full()
                .h(4.0)
                .fill(if hushed { k.c.layer_04 } else { colors.icon }),
        )
}
