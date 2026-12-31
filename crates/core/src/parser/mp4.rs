use crate::model::{
    AudioTrack, ChromaFormat, ContainerKind, MediaFile, ParserSource, SubtitleTrack, TrackFlags,
    VideoTrack, is_bitmap_subtitle_codec, normalize_language,
};
use crate::parser::ebml::detect_video_params_from_codec_private;
use crate::parser::reader::BufferedSeekReader;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Fast pure-Rust ISO BMFF (MP4 / M4V / MOV) metadata parser.
/// Jumps straight past `mdat` boxes and reads only `moov` -> `mvhd` & `trak` atoms.
pub fn parse_mp4(path: &Path, size_bytes: u64, mtime_secs: i64) -> Result<MediaFile, String> {
    let file = File::open(path).map_err(|e| format!("open failed: {e}"))?;
    let mut reader = BufferedSeekReader::new(file);

    let container = path
        .extension()
        .and_then(|e| e.to_str())
        .map(ContainerKind::from_extension)
        .unwrap_or(ContainerKind::Mp4);

    let mut duration_ms: Option<u64> = None;
    let mut title: Option<String> = None;
    let mut video_tracks = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut subtitle_tracks = Vec::new();
    let mut chapter_count: Option<u32> = None;
    let mut found_moov = false;

    let mut pos = 0u64;
    while pos.saturating_add(8) <= size_bytes {
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(&mut reader, pos, size_bytes)?
        else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(size_bytes);
        let payload_start = pos.saturating_add(header_len);
        if &box_type == b"moov" {
            found_moov = true;
            parse_moov(
                &mut reader,
                payload_start,
                box_end,
                &mut duration_ms,
                &mut title,
                &mut video_tracks,
                &mut audio_tracks,
                &mut subtitle_tracks,
                &mut chapter_count,
            )?;
            break;
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }

    if !found_moov {
        return Err("MP4/MOV missing moov atom".to_string());
    }

    // Mark first track of each type as default if none explicitly marked
    if !video_tracks.iter().any(|v| v.flags.default)
        && let Some(v) = video_tracks.first_mut()
    {
        v.flags.default = true;
    }
    if !audio_tracks.iter().any(|a| a.flags.default)
        && let Some(a) = audio_tracks.first_mut()
    {
        a.flags.default = true;
    }

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(MediaFile {
        path: path.to_path_buf(),
        file_name,
        size_bytes,
        mtime_secs,
        container,
        duration_ms,
        title,
        video_tracks,
        audio_tracks,
        subtitle_tracks,
        attachments: Vec::new(),
        external_subtitles: Vec::new(),
        chapter_count,
        attachment_count: None,
        parser_source: ParserSource::NativeMp4,
        parse_warning: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn parse_moov<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    duration_ms: &mut Option<u64>,
    title: &mut Option<String>,
    video_tracks: &mut Vec<VideoTrack>,
    audio_tracks: &mut Vec<AudioTrack>,
    subtitle_tracks: &mut Vec<SubtitleTrack>,
    chapter_count: &mut Option<u32>,
) -> Result<(), String> {
    let mut pos = start;
    let mut track_index = 0u32;
    let mut tracks = Vec::new();
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 4096 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);

        match &box_type {
            b"mvhd" => {
                *duration_ms = parse_mvhd(reader, payload_start, box_end)?;
            }
            b"trak" => {
                tracks.push(parse_trak(reader, payload_start, box_end, track_index)?);
                track_index += 1;
            }
            b"udta" => parse_udta(reader, payload_start, box_end, title, chapter_count)?,
            b"meta" => parse_meta(reader, payload_start, box_end, title)?,
            b"chpl" => {
                if let Some(count) = parse_chpl(reader, payload_start, box_end)? {
                    *chapter_count = Some(count);
                }
            }
            _ => {}
        }

        if box_end <= pos {
            break;
        }
        pos = box_end;
    }

    // A text track referenced by another track's `tref/chap` is the chapter track,
    // not a subtitle, whatever its sample codec says. Collect the chapter track IDs
    // first because the reference may appear in any track.
    let mut chapter_ids = Vec::new();
    for track in &tracks {
        for id in &track.chapter_refs {
            if *id != track.track_id && !chapter_ids.contains(id) {
                chapter_ids.push(*id);
            }
        }
    }
    let mut alternate_groups = Vec::with_capacity(tracks.len());
    let mut chapter_track_samples = None;
    for (index, info) in tracks.into_iter().enumerate() {
        alternate_groups.push(info.alternate_group);
        if chapter_ids.contains(&info.track_id) {
            if chapter_track_samples.is_none() {
                chapter_track_samples = info.sample_count;
            }
            continue;
        }
        add_track(
            info,
            index as u32,
            video_tracks,
            audio_tracks,
            subtitle_tracks,
        );
    }
    if chapter_count.is_none() {
        *chapter_count = chapter_track_samples;
    }
    let audio = audio_tracks.iter_mut();
    mark_defaults(
        audio.map(|t| (t.track_index, &mut t.flags)),
        &alternate_groups,
    );
    let subtitles = subtitle_tracks.iter_mut();
    mark_defaults(
        subtitles.map(|t| (t.track_index, &mut t.flags)),
        &alternate_groups,
    );
    Ok(())
}

/// MP4 has no default mark, only enabled tracks. When some tracks of a kind are disabled,
/// the enabled ones were chosen on purpose and stay as default. When all are enabled, which
/// is what most muxers write, only the first of each alternate group is: a player takes one
/// track per group, and ffmpeg gives each default track its own group when there are several.
fn mark_defaults<'a>(
    tracks: impl Iterator<Item = (u32, &'a mut TrackFlags)>,
    alternate_groups: &[u16],
) {
    let tracks: Vec<_> = tracks.collect();
    if tracks.iter().any(|(_, flags)| !flags.enabled) {
        return;
    }
    let mut seen = Vec::new();
    for (track_index, flags) in tracks {
        let group = alternate_groups.get(track_index as usize).copied();
        flags.default = !seen.contains(&group);
        seen.push(group);
    }
}

fn parse_udta<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    title: &mut Option<String>,
    chapter_count: &mut Option<u32>,
) -> Result<(), String> {
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 256 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        match &box_type {
            b"meta" => parse_meta(reader, payload_start, box_end, title)?,
            b"ilst" => parse_ilst(reader, payload_start, box_end, title)?,
            b"chpl" => {
                if let Some(count) = parse_chpl(reader, payload_start, box_end)? {
                    *chapter_count = Some(count);
                }
            }
            _ => {}
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_meta<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    title: &mut Option<String>,
) -> Result<(), String> {
    let mut content_start = start;
    // ISO `meta` is a FullBox: detect 4-byte version/flags; QuickTime variants may omit it.
    if end.saturating_sub(start) >= 4 {
        reader
            .seek(SeekFrom::Start(start))
            .map_err(|e| e.to_string())?;
        let mut vf = [0u8; 4];
        reader.read_exact(&mut vf).map_err(|e| e.to_string())?;
        if vf == [0, 0, 0, 0] {
            content_start = start + 4;
        }
    }
    let mut pos = content_start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 256 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        if &box_type == b"ilst" {
            parse_ilst(reader, payload_start, box_end, title)?;
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_ilst<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    title: &mut Option<String>,
) -> Result<(), String> {
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 256 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        if title.is_none() && (&box_type == b"\xa9nam" || &box_type == b"name") {
            let mut cpos = payload_start;
            let mut children = 0u32;
            while cpos.saturating_add(8) <= box_end && children < 32 {
                children += 1;
                reader
                    .seek(SeekFrom::Start(cpos))
                    .map_err(|e| e.to_string())?;
                let Some((ctype, chdr, csize)) = read_box_header(reader, cpos, box_end)? else {
                    break;
                };
                let cend = cpos.saturating_add(csize).min(box_end);
                let cpayload = cpos.saturating_add(chdr);
                if &ctype == b"data" {
                    let data_len = cend.saturating_sub(cpayload);
                    if data_len > 8 {
                        // `data`: 4-byte type indicator + 4-byte locale, then UTF-8 text.
                        reader
                            .seek(SeekFrom::Start(cpayload + 8))
                            .map_err(|e| e.to_string())?;
                        let len = (data_len - 8).min(512) as usize;
                        let mut buf = vec![0u8; len];
                        if reader.read_exact(&mut buf).is_ok() {
                            let trimmed = buf
                                .iter()
                                .position(|&b| b == 0)
                                .map(|idx| &buf[..idx])
                                .unwrap_or(&buf);
                            let s = String::from_utf8_lossy(trimmed).trim().to_string();
                            if !s.is_empty() {
                                *title = Some(s);
                            }
                        }
                    }
                }
                if cend <= cpos {
                    break;
                }
                cpos = cend;
            }
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_mvhd<R: Read + Seek>(reader: &mut R, start: u64, end: u64) -> Result<Option<u64>, String> {
    if end.saturating_sub(start) < 24 {
        return Ok(None);
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut version_flags = [0u8; 4];
    reader
        .read_exact(&mut version_flags)
        .map_err(|e| e.to_string())?;
    let version = version_flags[0];
    let (timescale, duration) = if version == 1 {
        let mut buf = [0u8; 28];
        if end.saturating_sub(start) < 32 {
            return Ok(None);
        }
        reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
        let ts = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]) as u64;
        let dur = u64::from_be_bytes([
            buf[20], buf[21], buf[22], buf[23], buf[24], buf[25], buf[26], buf[27],
        ]);
        (ts, dur)
    } else {
        let mut buf = [0u8; 16];
        reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
        let ts = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as u64;
        let dur = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]) as u64;
        (ts, dur)
    };
    if timescale == 0 {
        return Ok(None);
    }
    Ok(Some((duration.saturating_mul(1000)) / timescale))
}

#[derive(Default)]
struct TrakInfo {
    track_id: u32,
    enabled: bool,
    alternate_group: u16,
    forced: bool,
    commentary: bool,
    hearing_impaired: bool,
    visual_impaired: bool,
    dub: bool,
    handler: [u8; 4],
    handler_name: Option<String>,
    language: Option<String>,
    codec_raw: String,
    codec: String,
    width: Option<u32>,
    height: Option<u32>,
    bit_depth: Option<u8>,
    chroma: Option<ChromaFormat>,
    hdr: bool,
    channels: Option<u8>,
    sample_rate: Option<u32>,
    chapter_refs: Vec<u32>,
    sample_count: Option<u32>,
}

fn parse_trak<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    track_index: u32,
) -> Result<TrakInfo, String> {
    let mut info = TrakInfo {
        track_id: track_index + 1,
        enabled: true,
        ..Default::default()
    };

    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 256 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);

        match &box_type {
            b"tkhd" => parse_tkhd(reader, payload_start, box_end, &mut info)?,
            b"tref" => parse_chap_tref(reader, payload_start, box_end, &mut info)?,
            b"udta" => parse_trak_udta(reader, payload_start, box_end, &mut info)?,
            b"mdia" => parse_mdia(reader, payload_start, box_end, &mut info)?,
            _ => {}
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(info)
}

/// Adds the track to the list of its kind.
fn add_track(
    info: TrakInfo,
    track_index: u32,
    video_tracks: &mut Vec<VideoTrack>,
    audio_tracks: &mut Vec<AudioTrack>,
    subtitle_tracks: &mut Vec<SubtitleTrack>,
) {
    let language = normalize_language(info.language.as_deref().unwrap_or("und"));
    let title = info.handler_name.filter(|s| {
        let lower = s.to_ascii_lowercase();
        !lower.is_empty()
            && lower != "videohandler"
            && lower != "soundhandler"
            && lower != "subtitlehandler"
    });
    let flags = TrackFlags {
        enabled: info.enabled,
        // `mark_defaults` refines it once all the tracks are known.
        default: info.enabled,
        forced: info.forced,
        commentary: info.commentary,
        hearing_impaired: info.hearing_impaired,
        visual_impaired: info.visual_impaired,
        dub: info.dub,
        ..Default::default()
    };

    match &info.handler {
        b"vide" => {
            let stream_index = video_tracks.len() as u32;
            video_tracks.push(VideoTrack {
                track_index,
                stream_index,
                track_number: info.track_id,
                codec: info.codec,
                codec_raw: info.codec_raw,
                width: info.width,
                height: info.height,
                bit_depth: info.bit_depth,
                chroma: info.chroma,
                hdr: info.hdr,
                fps: None,
                language,
                title,
                flags,
            });
        }
        b"soun" => {
            let stream_index = audio_tracks.len() as u32;
            audio_tracks.push(AudioTrack {
                track_index,
                stream_index,
                track_number: info.track_id,
                codec: info.codec,
                codec_raw: info.codec_raw,
                channels: info.channels,
                sample_rate: info.sample_rate,
                bit_depth: None,
                language,
                title,
                flags,
            });
        }
        b"sbtl" | b"subt" | b"text" => {
            let is_bitmap = is_bitmap_subtitle_codec(&info.codec);
            let stream_index = subtitle_tracks.len() as u32;
            subtitle_tracks.push(SubtitleTrack {
                track_index,
                stream_index,
                track_number: info.track_id,
                codec: info.codec,
                codec_raw: info.codec_raw,
                is_bitmap,
                language,
                title,
                flags,
            });
        }
        _ => {}
    }
}

/// `tref/chap` lists the track IDs that hold the chapters of this movie.
fn parse_chap_tref<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 64 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        if &box_type == b"chap" {
            let limit = box_end.min(payload_start.saturating_add(4096));
            let mut p = payload_start;
            while p.saturating_add(4) <= limit && info.chapter_refs.len() < 1024 {
                reader.seek(SeekFrom::Start(p)).map_err(|e| e.to_string())?;
                let mut id = [0u8; 4];
                if reader.read_exact(&mut id).is_err() {
                    break;
                }
                info.chapter_refs.push(u32::from_be_bytes(id));
                p += 4;
            }
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

/// Track-level `udta` carries `kind` boxes with DASH accessibility roles.
fn parse_trak_udta<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 128 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        if &box_type == b"kind" {
            parse_kind(reader, payload_start, box_end, info)?;
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_kind<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    let len = end.saturating_sub(start).min(512) as usize;
    if len < 4 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut buf = [0u8; 512];
    let payload = &mut buf[..len];
    reader.read_exact(payload).map_err(|e| e.to_string())?;
    // Version and flags, then two NUL-terminated strings: scheme and value.
    let mut parts = payload[4..].split(|b| *b == 0);
    let scheme = parts.next().unwrap_or(&[]);
    let value = parts.next().unwrap_or(&[]);
    if scheme != b"urn:mpeg:dash:role:2011" {
        return Ok(());
    }
    match value {
        b"forced-subtitle" | b"forced_subtitle" => info.forced = true,
        b"commentary" => info.commentary = true,
        b"caption" | b"captions" => info.hearing_impaired = true,
        b"description" | b"descriptions" => info.visual_impaired = true,
        b"dub" => info.dub = true,
        _ => {}
    }
    Ok(())
}

/// The `chpl` box repeats the chapter list; trust it only when its size agrees.
fn parse_chpl<R: Read + Seek>(reader: &mut R, start: u64, end: u64) -> Result<Option<u32>, String> {
    if end.saturating_sub(start) < 9 {
        return Ok(None);
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut head = [0u8; 9];
    reader.read_exact(&mut head).map_err(|e| e.to_string())?;
    if head[0] > 1 {
        return Ok(None);
    }
    let count = u32::from(head[8]);
    let needed = 9u64.saturating_add(u64::from(count).saturating_mul(9));
    if needed > end.saturating_sub(start) {
        return Ok(None);
    }
    Ok(Some(count))
}

fn parse_tkhd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    if end.saturating_sub(start) < 24 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut vf = [0u8; 4];
    reader.read_exact(&mut vf).map_err(|e| e.to_string())?;
    let version = vf[0];
    info.enabled = (vf[3] & 0x01) != 0;

    let id_offset = if version == 1 { 20 } else { 12 };
    if end.saturating_sub(start) >= id_offset + 4 {
        reader
            .seek(SeekFrom::Start(start.saturating_add(id_offset)))
            .map_err(|e| e.to_string())?;
        let mut id_buf = [0u8; 4];
        reader.read_exact(&mut id_buf).map_err(|e| e.to_string())?;
        info.track_id = u32::from_be_bytes(id_buf);
    }

    // After the duration, 8 reserved bytes and the layer.
    let group_offset = if version == 1 { 46 } else { 34 };
    if end.saturating_sub(start) >= group_offset + 2 {
        reader
            .seek(SeekFrom::Start(start.saturating_add(group_offset)))
            .map_err(|e| e.to_string())?;
        let mut group = [0u8; 2];
        reader.read_exact(&mut group).map_err(|e| e.to_string())?;
        info.alternate_group = u16::from_be_bytes(group);
    }
    Ok(())
}

fn parse_mdia<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 512 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);

        match &box_type {
            b"mdhd" => parse_mdhd(reader, payload_start, box_end, info)?,
            b"elng" => {
                let payload_len = box_end.saturating_sub(payload_start);
                if payload_len > 4 {
                    reader
                        .seek(SeekFrom::Start(payload_start + 4))
                        .map_err(|e| e.to_string())?;
                    let len = payload_len.saturating_sub(4).min(64) as usize;
                    let mut buf = [0u8; 64];
                    let buf = &mut buf[..len];
                    reader.read_exact(buf).map_err(|e| e.to_string())?;
                    let s = String::from_utf8_lossy(buf)
                        .trim_matches('\0')
                        .trim()
                        .to_string();
                    if !s.is_empty() {
                        info.language = Some(s);
                    }
                }
            }
            b"hdlr" => parse_hdlr(reader, payload_start, box_end, info)?,
            b"minf" => parse_container(reader, payload_start, box_end, info, 0)?,
            _ => {}
        }

        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_container<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
    depth: u32,
) -> Result<(), String> {
    // Bound recursive stbl nesting so a crafted file cannot blow the stack.
    if depth > 16 {
        return Ok(());
    }
    let mut pos = start;
    let mut boxes = 0u32;
    while pos.saturating_add(8) <= end && boxes < 512 {
        boxes += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| e.to_string())?;
        let Some((box_type, header_len, box_size)) = read_box_header(reader, pos, end)? else {
            break;
        };
        let box_end = pos.saturating_add(box_size).min(end);
        let payload_start = pos.saturating_add(header_len);
        match &box_type {
            b"stbl" => parse_container(reader, payload_start, box_end, info, depth + 1)?,
            b"stsd" => parse_stsd(reader, payload_start, box_end, info)?,
            b"stsz" => parse_stsz(reader, payload_start, box_end, info)?,
            _ => {}
        }
        if box_end <= pos {
            break;
        }
        pos = box_end;
    }
    Ok(())
}

fn parse_mdhd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    if end.saturating_sub(start) < 24 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut vf = [0u8; 4];
    reader.read_exact(&mut vf).map_err(|e| e.to_string())?;
    let version = vf[0];
    let lang_offset = if version == 1 { 32 } else { 20 };
    if end.saturating_sub(start) < lang_offset + 2 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start.saturating_add(lang_offset)))
        .map_err(|e| e.to_string())?;
    let mut lang_bytes = [0u8; 2];
    reader
        .read_exact(&mut lang_bytes)
        .map_err(|e| e.to_string())?;
    let packed = u16::from_be_bytes(lang_bytes);
    let c1 = (((packed >> 10) & 0x1F) as u8).wrapping_add(0x60) as char;
    let c2 = (((packed >> 5) & 0x1F) as u8).wrapping_add(0x60) as char;
    let c3 = ((packed & 0x1F) as u8).wrapping_add(0x60) as char;
    if c1.is_ascii_lowercase() && c2.is_ascii_lowercase() && c3.is_ascii_lowercase() {
        let lang: String = [c1, c2, c3].into_iter().collect();
        if info.language.is_none() {
            info.language = Some(lang);
        }
    }
    Ok(())
}

fn parse_hdlr<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    if end.saturating_sub(start) < 24 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start + 8))
        .map_err(|e| e.to_string())?;
    reader
        .read_exact(&mut info.handler)
        .map_err(|e| e.to_string())?;
    // Track name starts at offset 24
    if end > start.saturating_add(24) {
        reader
            .seek(SeekFrom::Start(start + 24))
            .map_err(|e| e.to_string())?;
        let name_len = end.saturating_sub(start + 24).min(256) as usize;
        let mut buf = [0u8; 256];
        let buf = &mut buf[..name_len];
        reader.read_exact(buf).map_err(|e| e.to_string())?;
        // Handle both C-string (MP4) and Pascal-string (MOV)
        let slice = if !buf.is_empty() && usize::from(buf[0]) + 1 == buf.len() {
            &buf[1..]
        } else {
            buf.iter()
                .position(|&b| b == 0)
                .map(|idx| &buf[..idx])
                .unwrap_or(buf)
        };
        let s = String::from_utf8_lossy(slice).trim().to_string();
        if !s.is_empty() {
            info.handler_name = Some(s);
        }
    }
    Ok(())
}

fn parse_stsd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    if end.saturating_sub(start) < 16 {
        return Ok(());
    }
    // Skip 4B version/flags + 4B entry_count
    let entry_pos = start + 8;
    reader
        .seek(SeekFrom::Start(entry_pos))
        .map_err(|e| e.to_string())?;
    let Some((fourcc, header_len, entry_size)) = read_box_header(reader, entry_pos, end)? else {
        return Ok(());
    };
    let entry_end = entry_pos.saturating_add(entry_size).min(end);
    let payload_start = entry_pos.saturating_add(header_len);

    let raw = String::from_utf8_lossy(&fourcc).trim().to_string();
    info.codec = normalize_mp4_fourcc(&fourcc);
    info.codec_raw = raw;

    match &info.handler {
        b"vide" => {
            // VisualSampleEntry: 6B reserved + 2B data_ref_idx + 16B predef/res + 2B width + 2B height ... total 78B before child boxes
            if entry_end.saturating_sub(payload_start) >= 78 {
                reader
                    .seek(SeekFrom::Start(payload_start + 24))
                    .map_err(|e| e.to_string())?;
                let mut wh = [0u8; 4];
                reader.read_exact(&mut wh).map_err(|e| e.to_string())?;
                info.width = Some(u32::from(u16::from_be_bytes([wh[0], wh[1]])));
                info.height = Some(u32::from(u16::from_be_bytes([wh[2], wh[3]])));

                // Parse child boxes inside VisualSampleEntry (`avcC`, `hvcC`, `av1C`, `vpcC`, `colr`)
                let mut cpos = payload_start + 78;
                let mut children = 0u32;
                while cpos.saturating_add(8) <= entry_end && children < 128 {
                    children += 1;
                    reader
                        .seek(SeekFrom::Start(cpos))
                        .map_err(|e| e.to_string())?;
                    let Some((ctype, chdr, csize)) = read_box_header(reader, cpos, entry_end)?
                    else {
                        break;
                    };
                    let cend = cpos.saturating_add(csize).min(entry_end);
                    let cpayload = cpos.saturating_add(chdr);
                    match &ctype {
                        b"hvcC" | b"avcC" | b"av1C" | b"vpcC" => {
                            let available = cend.saturating_sub(cpayload);
                            let len = available.min(256) as usize;
                            let mut data = [0u8; 256];
                            let data = &mut data[..len];
                            if reader.read_exact(data).is_ok() {
                                let params =
                                    detect_video_params_from_codec_private(&info.codec, data);
                                if info.bit_depth.is_none() {
                                    info.bit_depth = params.bit_depth;
                                }
                                if info.chroma.is_none() {
                                    info.chroma = params.chroma;
                                }
                                if &ctype == b"vpcC" && data.len() >= 9 {
                                    let transfer = data[8];
                                    if transfer == 16 || transfer == 18 {
                                        info.hdr = true;
                                    }
                                }
                            }
                        }
                        b"colr" if cend.saturating_sub(cpayload) >= 10 => {
                            // nclx: 4B subtype + 2B primaries + 2B transfer + 2B matrix
                            let mut buf = [0u8; 10];
                            if reader.read_exact(&mut buf).is_ok() && &buf[0..4] == b"nclx" {
                                let transfer = u16::from_be_bytes([buf[6], buf[7]]);
                                if transfer == 16 || transfer == 18 {
                                    info.hdr = true;
                                }
                            }
                        }
                        _ => {}
                    }
                    if cend <= cpos {
                        break;
                    }
                    cpos = cend;
                }
            }
        }
        b"soun" if entry_end.saturating_sub(payload_start) >= 28 => {
            // AudioSampleEntry: 6B reserved + 2B data_ref_idx + 8B reserved + 2B channels + 2B sampleSize + 4B predef + 4B sampleRate (16.16 fixed)
            reader
                .seek(SeekFrom::Start(payload_start))
                .map_err(|e| e.to_string())?;
            let mut buf = [0u8; 28];
            reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
            let version = u16::from_be_bytes([buf[8], buf[9]]);
            let ch = u16::from_be_bytes([buf[16], buf[17]]);
            let sr = u16::from_be_bytes([buf[24], buf[25]]);
            if ch > 0 && ch <= 32 {
                info.channels = Some(ch as u8);
            }
            if sr > 0 {
                info.sample_rate = Some(u32::from(sr));
            }

            // `mp4a` is AAC only when its `esds` says so; it also carries MP3 and DTS.
            let child_offset = match version {
                0 => Some(28u64),
                1 => Some(44u64),
                _ => None,
            };
            if &fourcc == b"mp4a"
                && let Some(offset) = child_offset
                && entry_end.saturating_sub(payload_start) >= offset
            {
                let mut cpos = payload_start + offset;
                let mut children = 0u32;
                while cpos.saturating_add(8) <= entry_end && children < 128 {
                    children += 1;
                    reader
                        .seek(SeekFrom::Start(cpos))
                        .map_err(|e| e.to_string())?;
                    let Some((ctype, chdr, csize)) = read_box_header(reader, cpos, entry_end)?
                    else {
                        break;
                    };
                    let cend = cpos.saturating_add(csize).min(entry_end);
                    let cpayload = cpos.saturating_add(chdr);
                    if &ctype == b"esds" {
                        let len = cend.saturating_sub(cpayload).min(4096) as usize;
                        let mut data = vec![0u8; len];
                        if reader.read_exact(&mut data).is_ok()
                            && let Some(object_type) = parse_esds_audio_object_type(&data)
                            && let Some(codec) = mp4a_codec_for_object_type(object_type)
                        {
                            info.codec = codec.to_string();
                        }
                        break;
                    }
                    if cend <= cpos {
                        break;
                    }
                    cpos = cend;
                }
            }
        }
        _ => {}
    }

    if &info.handler == b"vide" && matches!(info.codec.as_str(), "vp8" | "mpeg4") {
        info.bit_depth = Some(8);
        info.chroma = Some(ChromaFormat::Yuv420);
    }

    Ok(())
}

/// Sample count of a track; the chapter track holds one sample per chapter.
fn parse_stsz<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    info: &mut TrakInfo,
) -> Result<(), String> {
    if end.saturating_sub(start) < 12 {
        return Ok(());
    }
    reader
        .seek(SeekFrom::Start(start + 8))
        .map_err(|e| e.to_string())?;
    let mut count = [0u8; 4];
    reader.read_exact(&mut count).map_err(|e| e.to_string())?;
    info.sample_count = Some(u32::from_be_bytes(count));
    Ok(())
}

/// Reads the objectTypeIndication from the DecoderConfigDescriptor inside `esds`.
fn parse_esds_audio_object_type(data: &[u8]) -> Option<u8> {
    if data.len() <= 4 {
        return None;
    }
    let payload = &data[4..];
    let (tag, body_start, body_end) = read_descriptor(payload, 0)?;
    match tag {
        0x03 => {
            let body = &payload[body_start..body_end];
            if body.len() < 3 {
                return None;
            }
            let flags = body[2];
            let mut pos = 3usize;
            if flags & 0x80 != 0 {
                pos = pos.checked_add(2)?;
            }
            if flags & 0x40 != 0 {
                let len = usize::from(*body.get(pos)?);
                pos = pos.checked_add(1)?.checked_add(len)?;
            }
            if flags & 0x20 != 0 {
                pos = pos.checked_add(2)?;
            }
            if pos > body.len() {
                return None;
            }
            while pos < body.len() {
                let (inner_tag, inner_start, inner_end) = read_descriptor(body, pos)?;
                if inner_tag == 0x04 {
                    return if inner_start < inner_end {
                        Some(body[inner_start])
                    } else {
                        None
                    };
                }
                if inner_end <= pos {
                    return None;
                }
                pos = inner_end;
            }
            None
        }
        0x04 => {
            if body_start < body_end {
                Some(payload[body_start])
            } else {
                None
            }
        }
        _ => None,
    }
}

fn read_descriptor(data: &[u8], pos: usize) -> Option<(u8, usize, usize)> {
    let tag = *data.get(pos)?;
    let mut p = pos + 1;
    let mut len = 0usize;
    for _ in 0..4 {
        let byte = *data.get(p)?;
        p += 1;
        len = len
            .checked_mul(128)?
            .checked_add(usize::from(byte & 0x7f))?;
        if byte & 0x80 == 0 {
            let end = p.checked_add(len)?;
            return (end <= data.len()).then_some((tag, p, end));
        }
    }
    None
}

fn mp4a_codec_for_object_type(object_type: u8) -> Option<&'static str> {
    match object_type {
        0x40 | 0x66 | 0x67 | 0x68 => Some("aac"),
        0x69 | 0x6b => Some("mp3"),
        0xa5 => Some("ac3"),
        0xa6 => Some("eac3"),
        0xa9 => Some("dts"),
        _ => None,
    }
}

fn normalize_mp4_fourcc(fourcc: &[u8; 4]) -> String {
    match fourcc {
        b"avc1" | b"avc3" => "h264".to_string(),
        b"hvc1" | b"hev1" => "hevc".to_string(),
        b"av01" => "av1".to_string(),
        b"vp09" => "vp9".to_string(),
        b"vp08" => "vp8".to_string(),
        b"mp4v" => "mpeg4".to_string(),
        b"mp4a" => "aac".to_string(),
        b"ac-3" => "ac3".to_string(),
        b"ec-3" => "eac3".to_string(),
        b"Opus" | b"opus" => "opus".to_string(),
        b"fLaC" => "flac".to_string(),
        b"mlpa" => "truehd".to_string(),
        b"dtsc" | b"dtsh" | b"dtsl" | b"dtse" => "dts".to_string(),
        b"tx3g" | b"text" => "mov_text".to_string(),
        b"wvtt" => "webvtt".to_string(),
        b"mp4s" => "vobsub".to_string(),
        _ => String::from_utf8_lossy(fourcc).trim().to_ascii_lowercase(),
    }
}

fn read_box_header<R: Read>(
    reader: &mut R,
    pos: u64,
    limit: u64,
) -> Result<Option<([u8; 4], u64, u64)>, String> {
    if pos.saturating_add(8) > limit {
        return Ok(None);
    }
    let mut hdr = [0u8; 8];
    reader.read_exact(&mut hdr).map_err(|e| e.to_string())?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];
    if size32 == 1 {
        if pos.saturating_add(16) > limit {
            return Ok(None);
        }
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).map_err(|e| e.to_string())?;
        let size64 = u64::from_be_bytes(ext);
        if size64 < 16 {
            return Ok(None);
        }
        Ok(Some((box_type, 16, size64)))
    } else if size32 == 0 {
        Ok(Some((box_type, 8, limit.saturating_sub(pos))))
    } else if size32 < 8 {
        Ok(None)
    } else {
        Ok(Some((box_type, 8, size32)))
    }
}
