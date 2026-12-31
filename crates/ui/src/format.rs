//! Numbers as people read them.

use crate::model::{Lang, VideoTrack};

/// `1:58:04` or `24:10`.
pub(crate) fn duration(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "–".to_owned();
    };
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `7.4 GB`, with the decimal comma in Spanish.
pub(crate) fn size(lang: Lang, bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let text = if unit < 3 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    };
    match lang {
        Lang::En => text,
        Lang::Es => text.replace('.', ","),
    }
}

/// `23.98 fps`, without zeros that say nothing.
pub(crate) fn fps(lang: Lang, value: f32) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match lang {
        Lang::En => format!("{text} fps"),
        Lang::Es => format!("{} fps", text.replace('.', ",")),
    }
}

/// `HEVC 1080p`.
pub(crate) fn video(track: &VideoTrack) -> String {
    match (track.width, track.height) {
        (Some(w), Some(h)) => format!("{} {}", track.codec, resolution(w, h)),
        _ => track.codec.clone(),
    }
}

fn resolution(w: u32, h: u32) -> String {
    match (w, h) {
        (3200.., _) => "4K".to_owned(),
        (2300.., _) => "1440p".to_owned(),
        (1700.., _) => "1080p".to_owned(),
        (1200.., _) => "720p".to_owned(),
        _ => format!("{h}p"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_like_a_person_writes_them() {
        assert_eq!(size(Lang::En, 7_945_689_498), "7.4 GB");
        assert_eq!(size(Lang::Es, 7_945_689_498), "7,4 GB");
        assert_eq!(size(Lang::En, 734_003_200), "700 MB");
        assert_eq!(duration(Some(7_084_000)), "1:58:04");
        assert_eq!(duration(Some(1_450_000)), "24:10");
        assert_eq!(duration(None), "–");
    }
}
