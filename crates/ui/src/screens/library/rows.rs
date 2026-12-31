//! From the files of a library to the rows of the table: search, one status, order and groups.
//! Pure functions over data, so they are tested without drawing anything.

use std::collections::{BTreeMap, HashMap, HashSet};

use rune_kit::{SortDir, natural_cmp};

use crate::model::*;
use crate::why;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Group(Group),
    /// Position in `Library::files`.
    File(usize),
}

/// A series or a folder, with what a person needs to decide without opening it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    /// Key of its row. File rows use their `FileId`, so it starts with a mark no path has.
    pub key: String,
    /// Empty for what belongs to no series or sits in the library's root.
    pub name: String,
    pub open: bool,
    /// Videos by status, in the order of `Status::ALL`.
    pub counts: [usize; 4],
    pub files: Vec<usize>,
}

pub(crate) struct Query<'a> {
    pub search: &'a str,
    pub only: Option<Status>,
    pub sort: Option<(&'a str, SortDir)>,
    pub group_by: GroupBy,
    pub closed: &'a HashSet<String>,
    pub lang: Lang,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rows {
    pub rows: Vec<Row>,
    /// Videos that match the search, by status, whatever `only` says: the status control needs the
    /// numbers of what it is hiding.
    pub counts: [usize; 4],
    /// Files on show, open group or not.
    pub shown: Vec<usize>,
}

pub(crate) fn build(files: &[MediaFile], q: &Query) -> Rows {
    let words: Vec<String> = q
        .search
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut counts = [0; 4];
    let mut shown = Vec::new();
    for (i, file) in files.iter().enumerate() {
        if !words.is_empty() {
            let text = searchable(file, q.lang);
            if !words.iter().all(|w| text.contains(w)) {
                continue;
            }
        }
        counts[file.verdict.status as usize] += 1;
        if q.only.is_none_or(|s| s == file.verdict.status) {
            shown.push(i);
        }
    }
    sort(files, &mut shown, q);
    let rows = if q.group_by == GroupBy::Nothing {
        shown.iter().map(|&i| Row::File(i)).collect()
    } else {
        grouped(files, &shown, q)
    };
    Rows {
        rows,
        counts,
        shown,
    }
}

/// Everything a person may type to find a video.
fn searchable(f: &MediaFile, lang: Lang) -> String {
    let mut text = format!("{} {} {}", f.name, f.folder, f.container);
    if let Some(v) = &f.video {
        text.push(' ');
        text.push_str(&crate::format::video(v));
    }
    let tracks = f.audio.iter().map(|a| (&a.codec, &a.language));
    for (codec, language) in tracks.chain(f.subtitles.iter().map(|t| (&t.codec, &t.language))) {
        text.push_str(&format!(
            " {codec} {language} {}",
            crate::i18n::language(lang, language)
        ));
    }
    if let Some((_, reason)) = why::main_reason(lang, &f.verdict) {
        text.push(' ');
        text.push_str(&reason);
    }
    text.to_lowercase()
}

fn sort(files: &[MediaFile], shown: &mut [usize], q: &Query) {
    let by_name = |a: &MediaFile, b: &MediaFile| {
        natural_cmp(&a.folder, &b.folder).then_with(|| natural_cmp(&a.name, &b.name))
    };
    let Some((column, dir)) = q.sort else {
        shown.sort_by(|&a, &b| by_name(&files[a], &files[b]));
        return;
    };
    let codec = |f: &MediaFile| {
        f.video
            .as_ref()
            .map(crate::format::video)
            .unwrap_or_default()
    };
    let reason = |f: &MediaFile| {
        why::main_reason(q.lang, &f.verdict)
            .map(|(_, text)| text)
            .unwrap_or_default()
    };
    shown.sort_by(|&a, &b| {
        let (a, b) = (&files[a], &files[b]);
        dir.apply(match column {
            "status" => a.verdict.status.cmp(&b.verdict.status),
            "why" => reason(a).cmp(&reason(b)),
            "video" => codec(a).cmp(&codec(b)),
            "length" => a.duration_ms.cmp(&b.duration_ms),
            "size" => a.size_bytes.cmp(&b.size_bytes),
            _ => natural_cmp(&a.name, &b.name),
        })
        .then_with(|| by_name(a, b))
    });
}

/// Groups go by name, with "the rest" last. The chosen order applies inside each one.
fn grouped(files: &[MediaFile], shown: &[usize], q: &Query) -> Vec<Row> {
    let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
    for &i in shown {
        let file = &files[i];
        let name = match q.group_by {
            GroupBy::Series => file.episode.as_ref().map_or("", |e| e.series.as_str()),
            _ => file.folder.as_str(),
        };
        members.entry(name).or_default().push(i);
    }
    let mut names: Vec<&str> = members.keys().copied().collect();
    names.sort_by(|a, b| {
        a.is_empty()
            .cmp(&b.is_empty())
            .then_with(|| natural_cmp(a, b))
    });
    let mut rows = Vec::with_capacity(shown.len() + names.len());
    for name in names {
        let files_here = members.remove(name).unwrap_or_default();
        let mut counts = [0; 4];
        for &i in &files_here {
            counts[files[i].verdict.status as usize] += 1;
        }
        let key = format!("\u{1}{name}");
        let open = !q.closed.contains(&key);
        rows.push(Row::Group(Group {
            key,
            name: name.to_owned(),
            open,
            counts,
            files: files_here.clone(),
        }));
        if open {
            rows.extend(files_here.into_iter().map(Row::File));
        }
    }
    rows
}

/// Reasons over a set of files, most common first: "12 × DTS 5.1 not supported".
pub(crate) fn common_reasons(files: &[&MediaFile], lang: Lang) -> Vec<(String, Layer, usize)> {
    let mut seen: BTreeMap<String, (Layer, usize)> = BTreeMap::new();
    for file in files {
        if let Some(reason) = file.verdict.reasons.first() {
            seen.entry(why::short(lang, reason))
                .or_insert((reason.layer, 0))
                .1 += 1;
        }
    }
    let mut list: Vec<_> = seen.into_iter().map(|(t, (l, n))| (t, l, n)).collect();
    list.sort_by_key(|(_, _, n)| std::cmp::Reverse(*n));
    list
}

#[cfg(all(test, feature = "fixture"))]
mod tests {
    use super::*;
    use crate::fixture;

    fn query<'a>(search: &'a str, closed: &'a HashSet<String>) -> Query<'a> {
        Query {
            search,
            only: None,
            sort: None,
            group_by: GroupBy::Series,
            closed,
            lang: Lang::En,
        }
    }

    #[test]
    fn counts_ignore_the_chosen_status_but_follow_the_search() {
        let files = fixture::library(Lang::En).files;
        let closed = HashSet::new();
        let all = build(&files, &query("", &closed));
        assert_eq!(all.counts.iter().sum::<usize>(), files.len());
        let only = Query {
            only: Some(Status::Transcode),
            ..query("", &closed)
        };
        let filtered = build(&files, &only);
        assert_eq!(filtered.counts, all.counts);
        assert_eq!(filtered.shown.len(), all.counts[Status::Transcode as usize]);
        let found = build(&files, &query("dts", &closed));
        assert!(found.counts.iter().sum::<usize>() < files.len());
    }

    #[test]
    fn a_closed_group_keeps_its_row_and_hides_its_files() {
        let files = fixture::library(Lang::En).files;
        let none = HashSet::new();
        let open = build(&files, &query("", &none));
        let Some(Row::Group(first)) = open.rows.first() else {
            panic!("the first row is a group");
        };
        let closed = HashSet::from([first.key.clone()]);
        let shut = build(&files, &query("", &closed));
        assert_eq!(shut.rows.len(), open.rows.len() - first.files.len());
        assert_eq!(shut.shown, open.shown);
    }

    #[test]
    fn files_without_a_series_come_last() {
        let files = fixture::library(Lang::En).files;
        let closed = HashSet::new();
        let rows = build(&files, &query("", &closed)).rows;
        let last = rows.iter().rev().find_map(|r| match r {
            Row::Group(g) => Some(g.name.as_str()),
            Row::File(_) => None,
        });
        assert_eq!(last, Some(""));
    }
}
