use crate::model::{
    Attachment, AudioTrack, ChromaFormat, ContainerKind, MediaFile, ParserSource, SubtitleTrack,
    TrackFlags, VideoTrack, is_bitmap_subtitle_codec, normalize_language,
};
use crate::parser::reader::BufferedSeekReader;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

// EBML / Matroska Element IDs
const ID_EBML: u32 = 0x1A45DFA3;
const ID_DOC_TYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x18538067;
const ID_SEEK_HEAD: u32 = 0x114D9B74;
const ID_SEEK: u32 = 0x4DBB;
const ID_SEEK_ID: u32 = 0x53AB;
const ID_SEEK_POSITION: u32 = 0x53AC;
const ID_INFO: u32 = 0x1549A966;
const ID_TIMESTAMP_SCALE: u32 = 0x2AD7B1;
const ID_DURATION: u32 = 0x4489;
const ID_TITLE: u32 = 0x7BA9;
const ID_TRACKS: u32 = 0x1654AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_FLAG_ENABLED: u32 = 0xB9;
const ID_FLAG_DEFAULT: u32 = 0x88;
const ID_FLAG_FORCED: u32 = 0x55AA;
const ID_FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
const ID_FLAG_VISUAL_IMPAIRED: u32 = 0x55AC;
const ID_FLAG_ORIGINAL: u32 = 0x55AE;
const ID_FLAG_COMMENTARY: u32 = 0x55AF;
const ID_DEFAULT_DURATION: u32 = 0x23E383;
const ID_NAME: u32 = 0x536E;
const ID_LANGUAGE: u32 = 0x22B59C;
const ID_LANGUAGE_BCP47: u32 = 0x22B59D;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_COLOUR: u32 = 0x55B0;
const ID_BITS_PER_CHANNEL: u32 = 0x55B2;
const ID_CHROMA_SUBSAMPLING_HORZ: u32 = 0x55B3;
const ID_CHROMA_SUBSAMPLING_VERT: u32 = 0x55B4;
const ID_TRANSFER_CHARACTERISTICS: u32 = 0x55BA;
const ID_PRIMARIES: u32 = 0x55BB;
const ID_AUDIO: u32 = 0xE1;
const ID_SAMPLING_FREQUENCY: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_BIT_DEPTH: u32 = 0x6264;
const ID_ATTACHMENTS: u32 = 0x1941A469;
const ID_ATTACHED_FILE: u32 = 0x61A7;
const ID_FILE_NAME: u32 = 0x466E;
const ID_FILE_MIME_TYPE: u32 = 0x4660;
const ID_FILE_DATA: u32 = 0x465C;
const ID_CHAPTERS: u32 = 0x1043A770;
const ID_EDITION_ENTRY: u32 = 0x45B9;
const ID_CHAPTER_ATOM: u32 = 0xB6;
const ID_CLUSTER: u32 = 0x1F43B675;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const VP9_CLUSTER_SCAN_LIMIT: u64 = 256 * 1024;
const VP9_BLOCK_READ_LIMIT: u64 = 4096;

const MAX_SEEK_ENTRIES: u32 = 64;
const MAX_SEEK_CHILDREN: u32 = 16;
const MAX_SMALL_READ: usize = 16 * 1024;

#[derive(Default)]
struct SeekTargets {
    info_pos: Option<u64>,
    tracks_pos: Option<u64>,
    attachments_pos: Option<u64>,
    chapters_pos: Option<u64>,
}

#[derive(Default)]
struct ParsedInfo {
    timestamp_scale: Option<u64>,
    duration_ticks: Option<f64>,
    title: Option<String>,
}

/// Fast pure-Rust Matroska/WebM header parser.
/// Reads only EBML Header, SeekHead, Info, Tracks, and Attachments—skipping Clusters via Seek.
pub fn parse_ebml(path: &Path, size_bytes: u64, mtime_secs: i64) -> Result<MediaFile, String> {
    let file = File::open(path).map_err(|e| format!("open failed: {e}"))?;
    let mut reader = BufferedSeekReader::new(file);

    let (first_id, first_size) =
        read_element_header(&mut reader).map_err(|e| format!("not a valid EBML file: {e}"))?;
    if first_id != ID_EBML {
        return Err(format!("missing EBML header (got 0x{first_id:X})"));
    }

    let mut doc_type = String::new();
    if let Some(ebml_len) = first_size {
        let ebml_end = stream_pos(&mut reader)?
            .saturating_add(ebml_len)
            .min(size_bytes);
        while stream_pos(&mut reader)? < ebml_end {
            let Ok((id, Some(sz))) = read_element_header(&mut reader) else {
                break;
            };
            let payload_pos = stream_pos(&mut reader)?;
            let child_end = payload_pos.saturating_add(sz).min(ebml_end);
            let bounded_len = child_end.saturating_sub(payload_pos);
            if id == ID_DOC_TYPE {
                doc_type = read_string(&mut reader, bounded_len)?;
            }
            seek_to(&mut reader, child_end)?;
        }
        seek_to(&mut reader, ebml_end)?;
    }

    let container = if doc_type.eq_ignore_ascii_case("webm") {
        ContainerKind::WebM
    } else if doc_type.eq_ignore_ascii_case("matroska") {
        ContainerKind::Mkv
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(ContainerKind::from_extension)
            .unwrap_or(ContainerKind::Mkv)
    };

    // Find top-level Segment
    let (seg_id, seg_size) = read_element_header(&mut reader)
        .map_err(|e| format!("failed reading Segment header: {e}"))?;
    if seg_id != ID_SEGMENT {
        return Err(format!("expected Segment (0x18538067), got 0x{seg_id:X}"));
    }

    let seg_data_start = stream_pos(&mut reader)?;
    let seg_end = seg_size
        .map(|s| seg_data_start.saturating_add(s).min(size_bytes))
        .unwrap_or(size_bytes);

    let mut seek_targets = SeekTargets::default();
    let mut info: Option<ParsedInfo> = None;
    let mut video_tracks = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut subtitle_tracks = Vec::new();
    let mut attachments = Vec::new();
    let mut chapter_count = 0u32;
    let mut parsed_tracks = false;
    let mut parsed_attachments = false;
    let mut parsed_chapters = false;
    let mut first_cluster: Option<(u64, u64)> = None;

    // Sequential scan of top-level Segment elements until Cluster or all metadata read.
    let mut elements_scanned = 0u32;
    while stream_pos(&mut reader)? < seg_end && elements_scanned < 64 {
        elements_scanned += 1;
        let Ok((id, size_opt)) = read_element_header(&mut reader) else {
            break;
        };
        let payload_pos = stream_pos(&mut reader)?;
        let elem_end =
            size_opt.map(|sz| payload_pos.saturating_add(sz).min(seg_end).min(size_bytes));

        match id {
            ID_SEEK_HEAD => {
                if let Some(end) = elem_end {
                    parse_seek_head(&mut reader, end, &mut seek_targets)?;
                    seek_to(&mut reader, end)?;
                }
            }
            ID_INFO => {
                if let Some(end) = elem_end {
                    info = Some(parse_info(&mut reader, end)?);
                    seek_to(&mut reader, end)?;
                }
            }
            ID_TRACKS => {
                if let Some(end) = elem_end {
                    parse_tracks(
                        &mut reader,
                        end,
                        &mut video_tracks,
                        &mut audio_tracks,
                        &mut subtitle_tracks,
                    )?;
                    parsed_tracks = true;
                    seek_to(&mut reader, end)?;
                }
            }
            ID_ATTACHMENTS => {
                if let Some(end) = elem_end {
                    parse_attachments(&mut reader, end, &mut attachments)?;
                    parsed_attachments = true;
                    seek_to(&mut reader, end)?;
                }
            }
            ID_CHAPTERS => {
                if let Some(end) = elem_end {
                    chapter_count = parse_chapters(&mut reader, end)?;
                    parsed_chapters = true;
                    seek_to(&mut reader, end)?;
                }
            }
            ID_CLUSTER => {
                // Stop scanning sequentially as soon as media clusters begin!
                let end = elem_end.unwrap_or_else(|| seg_end.min(size_bytes));
                first_cluster = Some((payload_pos, end));
                break;
            }
            _ => {
                if let Some(end) = elem_end {
                    seek_to(&mut reader, end)?;
                } else {
                    break;
                }
            }
        }
    }

    // Jump directly to SeekHead targets if any section was placed after Clusters (common in mkvmerge).
    if info.is_none()
        && let Some(rel) = seek_targets.info_pos
    {
        let abs = seg_data_start.saturating_add(rel);
        if abs < seg_end
            && abs < size_bytes
            && reader.seek(SeekFrom::Start(abs)).is_ok()
            && let Ok((ID_INFO, Some(sz))) = read_element_header(&mut reader)
        {
            let payload_pos = stream_pos(&mut reader)?;
            let end = payload_pos.saturating_add(sz).min(seg_end).min(size_bytes);
            info = Some(parse_info(&mut reader, end)?);
        }
    }

    if !parsed_tracks && let Some(rel) = seek_targets.tracks_pos {
        let abs = seg_data_start.saturating_add(rel);
        if abs < seg_end
            && abs < size_bytes
            && reader.seek(SeekFrom::Start(abs)).is_ok()
            && let Ok((ID_TRACKS, Some(sz))) = read_element_header(&mut reader)
        {
            let payload_pos = stream_pos(&mut reader)?;
            let end = payload_pos.saturating_add(sz).min(seg_end).min(size_bytes);
            parse_tracks(
                &mut reader,
                end,
                &mut video_tracks,
                &mut audio_tracks,
                &mut subtitle_tracks,
            )?;
        }
    }

    if !parsed_attachments && let Some(rel) = seek_targets.attachments_pos {
        let abs = seg_data_start.saturating_add(rel);
        if abs < seg_end
            && abs < size_bytes
            && reader.seek(SeekFrom::Start(abs)).is_ok()
            && let Ok((ID_ATTACHMENTS, Some(sz))) = read_element_header(&mut reader)
        {
            let payload_pos = stream_pos(&mut reader)?;
            let end = payload_pos.saturating_add(sz).min(seg_end).min(size_bytes);
            parse_attachments(&mut reader, end, &mut attachments)?;
        }
    }

    if !parsed_chapters && let Some(rel) = seek_targets.chapters_pos {
        let abs = seg_data_start.saturating_add(rel);
        if abs < seg_end
            && abs < size_bytes
            && reader.seek(SeekFrom::Start(abs)).is_ok()
            && let Ok((ID_CHAPTERS, Some(sz))) = read_element_header(&mut reader)
        {
            let payload_pos = stream_pos(&mut reader)?;
            let end = payload_pos.saturating_add(sz).min(seg_end).min(size_bytes);
            chapter_count = parse_chapters(&mut reader, end)?;
        }
    }
    let _ = parsed_chapters;

    if let Some((cluster_start, cluster_end)) = first_cluster {
        for track in &mut video_tracks {
            if track.codec == "vp9"
                && (track.bit_depth.is_none() || track.chroma.is_none())
                && let Some(params) = read_vp9_from_cluster(
                    &mut reader,
                    cluster_start,
                    cluster_end,
                    track.track_number,
                )
            {
                if track.bit_depth.is_none() {
                    track.bit_depth = params.bit_depth;
                }
                if track.chroma.is_none() {
                    track.chroma = params.chroma;
                }
            }
        }
    }

    let (duration_ms, title) = if let Some(i) = info {
        let scale = i.timestamp_scale.unwrap_or(1_000_000) as f64;
        let dur = i
            .duration_ticks
            .map(|d| ((d * scale) / 1_000_000.0).round() as u64);
        (dur, i.title)
    } else {
        (None, None)
    };

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let attachment_count = attachments.len() as u32;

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
        attachments,
        external_subtitles: Vec::new(),
        chapter_count: Some(chapter_count),
        attachment_count: Some(attachment_count),
        parser_source: ParserSource::NativeEbml,
        parse_warning: None,
    })
}

fn parse_seek_head<R: Read + Seek>(
    reader: &mut R,
    end: u64,
    targets: &mut SeekTargets,
) -> Result<(), String> {
    let mut entries = 0u32;
    while stream_pos(reader)? < end && entries < MAX_SEEK_ENTRIES {
        entries += 1;
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload_pos = stream_pos(reader)?;
        let child_end = payload_pos.saturating_add(sz).min(end);
        if id == ID_SEEK {
            let mut seek_id: Option<u32> = None;
            let mut seek_pos: Option<u64> = None;
            let mut children = 0u32;
            while stream_pos(reader)? < child_end && children < MAX_SEEK_CHILDREN {
                children += 1;
                let Ok((sid, Some(ssz))) = read_element_header(reader) else {
                    break;
                };
                let field_payload = stream_pos(reader)?;
                let field_end = field_payload.saturating_add(ssz).min(child_end);
                let len = field_end.saturating_sub(field_payload);
                match sid {
                    ID_SEEK_ID => {
                        let bytes = read_bytes(reader, len.min(4))?;
                        let mut val = 0u32;
                        for b in bytes {
                            val = (val << 8) | u32::from(b);
                        }
                        seek_id = Some(val);
                    }
                    ID_SEEK_POSITION => {
                        seek_pos = Some(read_uint(reader, len)?);
                    }
                    _ => {}
                }
                seek_to(reader, field_end)?;
            }
            if let (Some(sid), Some(pos)) = (seek_id, seek_pos) {
                match sid {
                    ID_INFO => targets.info_pos = Some(pos),
                    ID_TRACKS => targets.tracks_pos = Some(pos),
                    ID_ATTACHMENTS => targets.attachments_pos = Some(pos),
                    ID_CHAPTERS => targets.chapters_pos = Some(pos),
                    _ => {}
                }
            }
        }
        seek_to(reader, child_end)?;
    }
    Ok(())
}

fn parse_info<R: Read + Seek>(reader: &mut R, end: u64) -> Result<ParsedInfo, String> {
    let mut info = ParsedInfo::default();
    while stream_pos(reader)? < end {
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload_pos = stream_pos(reader)?;
        let child_end = payload_pos.saturating_add(sz).min(end);
        let len = child_end.saturating_sub(payload_pos);
        match id {
            ID_TIMESTAMP_SCALE => info.timestamp_scale = Some(read_uint(reader, len)?),
            ID_DURATION => info.duration_ticks = Some(read_float(reader, len)?),
            ID_TITLE => {
                let s = read_string(reader, len)?;
                if !s.is_empty() {
                    info.title = Some(s);
                }
            }
            _ => {}
        }
        seek_to(reader, child_end)?;
    }
    Ok(info)
}

fn parse_tracks<R: Read + Seek>(
    reader: &mut R,
    end: u64,
    video_tracks: &mut Vec<VideoTrack>,
    audio_tracks: &mut Vec<AudioTrack>,
    subtitle_tracks: &mut Vec<SubtitleTrack>,
) -> Result<(), String> {
    let mut track_index = 0u32;
    while stream_pos(reader)? < end {
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload_pos = stream_pos(reader)?;
        let entry_end = payload_pos.saturating_add(sz).min(end);
        if id == ID_TRACK_ENTRY {
            parse_track_entry(
                reader,
                entry_end,
                track_index,
                video_tracks,
                audio_tracks,
                subtitle_tracks,
            )?;
            track_index += 1;
        }
        seek_to(reader, entry_end)?;
    }
    Ok(())
}

fn parse_track_entry<R: Read + Seek>(
    reader: &mut R,
    end: u64,
    track_index: u32,
    video_tracks: &mut Vec<VideoTrack>,
    audio_tracks: &mut Vec<AudioTrack>,
    subtitle_tracks: &mut Vec<SubtitleTrack>,
) -> Result<(), String> {
    let mut track_number = track_index + 1;
    let mut track_type = 0u64;
    let mut codec_raw = String::new();
    let mut codec_private: Vec<u8> = Vec::new();
    let mut name: Option<String> = None;
    // Per Matroska spec, Language defaults to "eng" when absent, and FlagDefault defaults to true.
    let mut language: Option<String> = None;
    let mut language_bcp47: Option<String> = None;
    let mut flags = TrackFlags {
        default: true,
        ..Default::default()
    };
    let mut default_duration: Option<u64> = None;

    // Video fields
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut bit_depth: Option<u8> = None;
    let mut chroma: Option<ChromaFormat> = None;
    let mut chroma_horz: Option<u8> = None;
    let mut chroma_vert: Option<u8> = None;
    let mut hdr = false;

    // Audio fields
    let mut sampling_freq: Option<f64> = None;
    let mut channels: Option<u8> = None;
    let mut audio_bit_depth: Option<u8> = None;

    while stream_pos(reader)? < end {
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload_pos = stream_pos(reader)?;
        let child_end = payload_pos.saturating_add(sz).min(end);
        let len = child_end.saturating_sub(payload_pos);
        match id {
            ID_TRACK_NUMBER => track_number = read_uint(reader, len)? as u32,
            ID_TRACK_TYPE => track_type = read_uint(reader, len)?,
            ID_FLAG_ENABLED => flags.enabled = read_uint(reader, len)? != 0,
            ID_FLAG_DEFAULT => flags.default = read_uint(reader, len)? != 0,
            ID_FLAG_FORCED => flags.forced = read_uint(reader, len)? != 0,
            ID_FLAG_HEARING_IMPAIRED => flags.hearing_impaired = read_uint(reader, len)? != 0,
            ID_FLAG_VISUAL_IMPAIRED => flags.visual_impaired = read_uint(reader, len)? != 0,
            ID_FLAG_ORIGINAL => flags.original = read_uint(reader, len)? != 0,
            ID_FLAG_COMMENTARY => flags.commentary = read_uint(reader, len)? != 0,
            ID_DEFAULT_DURATION => default_duration = Some(read_uint(reader, len)?),
            ID_NAME => {
                let s = read_string(reader, len)?;
                if !s.is_empty() {
                    name = Some(s);
                }
            }
            ID_LANGUAGE => {
                language = Some(read_string(reader, len)?);
            }
            ID_LANGUAGE_BCP47 => {
                language_bcp47 = Some(read_string(reader, len)?);
            }
            ID_CODEC_ID => {
                codec_raw = read_string(reader, len)?;
            }
            ID_CODEC_PRIVATE => {
                // Only keep up to 4 KB of CodecPrivate (more than enough for hvcC/avcC/av1C/vpcC).
                let keep = len.min(4096);
                read_bytes_into(reader, keep, &mut codec_private)?;
            }
            ID_VIDEO => {
                while stream_pos(reader)? < child_end {
                    let Ok((vid, Some(vsz))) = read_element_header(reader) else {
                        break;
                    };
                    let payload_pos = stream_pos(reader)?;
                    let v_end = payload_pos.saturating_add(vsz).min(child_end);
                    let vlen = v_end.saturating_sub(payload_pos);
                    match vid {
                        ID_PIXEL_WIDTH => width = Some(read_uint(reader, vlen)? as u32),
                        ID_PIXEL_HEIGHT => height = Some(read_uint(reader, vlen)? as u32),
                        ID_COLOUR => {
                            while stream_pos(reader)? < v_end {
                                let Ok((cid, Some(csz))) = read_element_header(reader) else {
                                    break;
                                };
                                let payload_pos = stream_pos(reader)?;
                                let cend = payload_pos.saturating_add(csz).min(v_end);
                                let clen = cend.saturating_sub(payload_pos);
                                match cid {
                                    ID_BITS_PER_CHANNEL => {
                                        let v = read_uint(reader, clen)? as u8;
                                        if v > 0 {
                                            bit_depth = Some(v);
                                        }
                                    }
                                    ID_CHROMA_SUBSAMPLING_HORZ => {
                                        let v = read_uint(reader, clen)? as u8;
                                        if v > 0 {
                                            chroma_horz = Some(v);
                                        }
                                    }
                                    ID_CHROMA_SUBSAMPLING_VERT => {
                                        let v = read_uint(reader, clen)? as u8;
                                        if v > 0 {
                                            chroma_vert = Some(v);
                                        }
                                    }
                                    ID_TRANSFER_CHARACTERISTICS => {
                                        let tc = read_uint(reader, clen)?;
                                        // SMPTE ST 2084 (PQ / HDR10) = 16, ARIB STD-B67 (HLG) = 18
                                        if tc == 16 || tc == 18 {
                                            hdr = true;
                                        }
                                    }
                                    ID_PRIMARIES => {
                                        let _ = read_uint(reader, clen)?;
                                    }
                                    _ => {}
                                }
                                seek_to(reader, cend)?;
                            }
                        }
                        _ => {}
                    }
                    seek_to(reader, v_end)?;
                }
            }
            ID_AUDIO => {
                while stream_pos(reader)? < child_end {
                    let Ok((aid, Some(asz))) = read_element_header(reader) else {
                        break;
                    };
                    let payload_pos = stream_pos(reader)?;
                    let a_end = payload_pos.saturating_add(asz).min(child_end);
                    let alen = a_end.saturating_sub(payload_pos);
                    match aid {
                        ID_SAMPLING_FREQUENCY => sampling_freq = Some(read_float(reader, alen)?),
                        ID_CHANNELS => channels = Some(read_uint(reader, alen)? as u8),
                        ID_BIT_DEPTH => audio_bit_depth = Some(read_uint(reader, alen)? as u8),
                        _ => {}
                    }
                    seek_to(reader, a_end)?;
                }
            }
            _ => {}
        }
        seek_to(reader, child_end)?;
    }

    let normalized_lang = resolve_track_language(language_bcp47.as_deref(), language.as_deref());
    let codec = normalize_matroska_codec(&codec_raw);

    if chroma.is_none()
        && let (Some(h), Some(v)) = (chroma_horz, chroma_vert)
    {
        chroma = match (h > 1, v > 1) {
            (true, true) => Some(ChromaFormat::Yuv420),
            (true, false) => Some(ChromaFormat::Yuv422),
            (false, false) => Some(ChromaFormat::Yuv444),
            (false, true) => None,
        };
    }

    match track_type {
        1 => {
            let codec_params = detect_video_params_from_codec_private(&codec, &codec_private);
            if bit_depth.is_none() {
                bit_depth = codec_params.bit_depth;
            }
            if chroma.is_none() {
                chroma = codec_params.chroma;
            }
            if matches!(codec.as_str(), "vp8" | "mpeg4") {
                bit_depth = Some(8);
                chroma = Some(ChromaFormat::Yuv420);
            }
            let fps = default_duration.and_then(|ns| {
                if ns > 0 {
                    Some((1_000_000_000.0 / ns as f64) as f32)
                } else {
                    None
                }
            });
            let stream_index = video_tracks.len() as u32;
            video_tracks.push(VideoTrack {
                track_index,
                stream_index,
                track_number,
                codec,
                codec_raw,
                width,
                height,
                bit_depth,
                chroma,
                hdr,
                fps,
                language: normalized_lang,
                title: name,
                flags,
            });
        }
        2 => {
            let stream_index = audio_tracks.len() as u32;
            audio_tracks.push(AudioTrack {
                track_index,
                stream_index,
                track_number,
                codec,
                codec_raw,
                channels: channels.or(Some(1)),
                sample_rate: sampling_freq.map(|f| f.round() as u32),
                bit_depth: audio_bit_depth,
                language: normalized_lang,
                title: name,
                flags,
            });
        }
        17 => {
            let is_bitmap = is_bitmap_subtitle_codec(&codec);
            let stream_index = subtitle_tracks.len() as u32;
            subtitle_tracks.push(SubtitleTrack {
                track_index,
                stream_index,
                track_number,
                codec,
                codec_raw,
                is_bitmap,
                language: normalized_lang,
                title: name,
                flags,
            });
        }
        _ => {}
    }

    Ok(())
}

fn parse_chapters<R: Read + Seek>(reader: &mut R, end: u64) -> Result<u32, String> {
    let start = stream_pos(reader)?;
    parse_chapter_container(reader, start, end, 0)
}

fn parse_chapter_container<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    depth: u32,
) -> Result<u32, String> {
    if depth > 8 {
        return Ok(0);
    }
    let mut count = 0u32;
    let mut pos = start;
    while pos.saturating_add(2) <= end && count < 100_000 {
        seek_to(reader, pos)?;
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload = stream_pos(reader)?;
        let child_end = payload.saturating_add(sz).min(end);
        match id {
            ID_CHAPTER_ATOM => {
                count = count.saturating_add(1);
                count = count.saturating_add(parse_chapter_container(
                    reader,
                    payload,
                    child_end,
                    depth + 1,
                )?);
            }
            ID_EDITION_ENTRY => {
                count = count.saturating_add(parse_chapter_container(
                    reader,
                    payload,
                    child_end,
                    depth + 1,
                )?);
            }
            _ => {}
        }
        if child_end <= pos {
            break;
        }
        pos = child_end;
    }
    Ok(count)
}

fn parse_attachments<R: Read + Seek>(
    reader: &mut R,
    end: u64,
    attachments: &mut Vec<Attachment>,
) -> Result<(), String> {
    while stream_pos(reader)? < end {
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload_pos = stream_pos(reader)?;
        let entry_end = payload_pos.saturating_add(sz).min(end);
        if id == ID_ATTACHED_FILE {
            let mut file_name = String::new();
            let mut mime_type = String::new();
            let mut file_size = None;
            while stream_pos(reader)? < entry_end {
                let Ok((fid, Some(fsz))) = read_element_header(reader) else {
                    break;
                };
                let payload_pos = stream_pos(reader)?;
                let field_end = payload_pos.saturating_add(fsz).min(entry_end);
                let len = field_end.saturating_sub(payload_pos);
                match fid {
                    ID_FILE_NAME => file_name = read_string(reader, len)?,
                    ID_FILE_MIME_TYPE => mime_type = read_string(reader, len)?,
                    ID_FILE_DATA => {
                        file_size = Some(fsz);
                    }
                    _ => {}
                }
                seek_to(reader, field_end)?;
            }
            if !file_name.is_empty() {
                attachments.push(Attachment {
                    name: file_name,
                    mime_type,
                    size_bytes: file_size,
                });
            }
        }
        seek_to(reader, entry_end)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoCodecParams {
    pub bit_depth: Option<u8>,
    pub chroma: Option<ChromaFormat>,
}

pub fn detect_bit_depth_from_codec_private(codec: &str, data: &[u8]) -> Option<u8> {
    detect_video_params_from_codec_private(codec, data).bit_depth
}

pub fn detect_video_params_from_codec_private(codec: &str, data: &[u8]) -> VideoCodecParams {
    match codec {
        "hevc" => parse_hvc_c(data),
        "h264" => parse_avc_c(data),
        "av1" => parse_av1_c(data),
        "vp9" => parse_vp9_codec_private(data),
        _ => VideoCodecParams::default(),
    }
}

fn chroma_from_idc(idc: u8) -> Option<ChromaFormat> {
    match idc {
        0 => Some(ChromaFormat::Monochrome),
        1 => Some(ChromaFormat::Yuv420),
        2 => Some(ChromaFormat::Yuv422),
        3 => Some(ChromaFormat::Yuv444),
        _ => None,
    }
}

fn parse_hvc_c(data: &[u8]) -> VideoCodecParams {
    // ISO/IEC 14496-15 HEVCDecoderConfigurationRecord (`hvcC`):
    // byte 15 = parallelismType (low 2 bits), byte 16 = chromaFormat (low 2 bits),
    // byte 17 = bitDepthLumaMinus8 (low 3 bits), byte 18 = bitDepthChromaMinus8.
    if data.len() < 19 || data[0] != 1 {
        return VideoCodecParams::default();
    }
    let bit_depth = (data[17] & 0x07) + 8;
    let chroma = chroma_from_idc(data[16] & 0x03);
    VideoCodecParams {
        bit_depth: (8..=16).contains(&bit_depth).then_some(bit_depth),
        chroma,
    }
}

fn parse_av1_c(data: &[u8]) -> VideoCodecParams {
    // AV1CodecConfigurationRecord (`av1C`)
    if data.len() < 4 || (data[0] & 0x80) == 0 || (data[0] & 0x7F) != 1 {
        return VideoCodecParams::default();
    }
    let high_bitdepth = (data[2] & 0x40) != 0;
    let twelve_bit = (data[2] & 0x20) != 0;
    let monochrome = (data[2] & 0x10) != 0;
    let subsampling_x = (data[2] & 0x08) != 0;
    let subsampling_y = (data[2] & 0x04) != 0;

    let bit_depth = if high_bitdepth {
        Some(if twelve_bit { 12 } else { 10 })
    } else if twelve_bit {
        None
    } else {
        Some(8)
    };
    let chroma = if monochrome {
        Some(ChromaFormat::Monochrome)
    } else {
        match (subsampling_x, subsampling_y) {
            (true, true) => Some(ChromaFormat::Yuv420),
            (true, false) => Some(ChromaFormat::Yuv422),
            (false, false) => Some(ChromaFormat::Yuv444),
            (false, true) => None,
        }
    };
    VideoCodecParams { bit_depth, chroma }
}

fn parse_avc_c(data: &[u8]) -> VideoCodecParams {
    // AVCDecoderConfigurationRecord (`avcC`)
    if data.len() < 7 || data[0] != 1 {
        return VideoCodecParams::default();
    }
    let profile_idc = data[1];
    let num_sps = usize::from(data[5] & 0x1F);
    let mut pos = 6usize;
    let mut first_sps: Option<&[u8]> = None;
    for i in 0..num_sps {
        if pos + 2 > data.len() {
            break;
        }
        let len = usize::from(u16::from_be_bytes([data[pos], data[pos + 1]]));
        pos += 2;
        if len == 0 || pos + len > data.len() {
            break;
        }
        if i == 0 {
            first_sps = Some(&data[pos..pos + len]);
        }
        pos += len;
    }

    if pos < data.len() {
        let num_pps = usize::from(data[pos]);
        pos += 1;
        for _ in 0..num_pps {
            if pos + 2 > data.len() {
                break;
            }
            let len = usize::from(u16::from_be_bytes([data[pos], data[pos + 1]]));
            pos += 2;
            if len == 0 || pos + len > data.len() {
                break;
            }
            pos += len;
        }
    }

    let high_profile = matches!(
        profile_idc,
        44 | 83 | 86 | 100 | 110 | 118 | 122 | 128 | 134 | 135 | 138 | 139 | 244
    );
    if high_profile && pos + 4 <= data.len() {
        // High-profile extension: reserved(6)|chroma_format(2), reserved(5)|bit_depth_luma_minus8(3),
        // reserved(5)|bit_depth_chroma_minus8(3), numOfSequenceParameterSetExt.
        let chroma_idc = data[pos] & 0x03;
        let luma_minus8 = data[pos + 1] & 0x07;
        let chroma_minus8 = data[pos + 2] & 0x07;
        let depth = luma_minus8 + 8;
        if luma_minus8 <= 6 && chroma_minus8 <= 6 && (8..=16).contains(&depth) {
            return VideoCodecParams {
                bit_depth: Some(depth),
                chroma: chroma_from_idc(chroma_idc),
            };
        }
    }

    first_sps.and_then(parse_h264_sps).unwrap_or_default()
}

fn parse_h264_sps(sps_nal: &[u8]) -> Option<VideoCodecParams> {
    if sps_nal.is_empty() {
        return None;
    }
    let rbsp_payload = if sps_nal[0] & 0x1F == 7 {
        &sps_nal[1..]
    } else {
        sps_nal
    };
    let rbsp = unescape_rbsp(rbsp_payload);
    let mut bits = BitReader::new(&rbsp);
    let profile_idc = bits.read_bits(8)? as u8;
    let _constraint_flags = bits.read_bits(8)?;
    let _level_idc = bits.read_bits(8)?;
    let _sps_id = bits.read_ue()?;

    let high_profile = matches!(
        profile_idc,
        44 | 83 | 86 | 100 | 110 | 118 | 122 | 128 | 134 | 135 | 138 | 139 | 244
    );
    if !high_profile {
        return Some(VideoCodecParams {
            bit_depth: Some(8),
            chroma: Some(ChromaFormat::Yuv420),
        });
    }
    let chroma_idc = u8::try_from(bits.read_ue()?).ok()?;
    if chroma_idc > 3 {
        return None;
    }
    if chroma_idc == 3 {
        let _separate_colour_plane = bits.read_bit()?;
    }
    let luma_minus8 = bits.read_ue()?;
    let chroma_minus8 = bits.read_ue()?;
    let depth = u8::try_from(luma_minus8.checked_add(8)?).ok()?;
    if luma_minus8 > 6 || chroma_minus8 > 6 || !(8..=16).contains(&depth) {
        return None;
    }
    Some(VideoCodecParams {
        bit_depth: Some(depth),
        chroma: chroma_from_idc(chroma_idc),
    })
}

fn unescape_rbsp(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0usize;
    for &b in data {
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(b);
        if b == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.bit_pos / 8)?;
        let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
        self.bit_pos += 1;
        Some(u32::from(bit))
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Some(val)
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0u32;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let mut val = 1u64;
        for _ in 0..zeros {
            val = (val << 1) | u64::from(self.read_bit()?);
        }
        u32::try_from(val - 1).ok()
    }
}

fn parse_vp9_codec_private(data: &[u8]) -> VideoCodecParams {
    // MP4 `vpcC` FullBox payload:
    // [version_flags(4)][profile][level][bit_depth(4)|chroma_subsampling(3)|full_range(1)]...
    if data.len() >= 7 && data[0] <= 1 && data[1] == 0 && data[2] == 0 && data[3] == 0 {
        let depth = data[6] >> 4;
        let subsampling = (data[6] >> 1) & 0x07;
        let chroma = match subsampling {
            1 | 2 => Some(ChromaFormat::Yuv420),
            3 => Some(ChromaFormat::Yuv422),
            4 => Some(ChromaFormat::Yuv444),
            _ => None,
        };
        return VideoCodecParams {
            bit_depth: (8..=12).contains(&depth).then_some(depth),
            chroma,
        };
    }
    // Matroska VP9 CodecPrivate: sequence of TLV features. Feature 3 = bit depth,
    // feature 4 = chroma subsampling (1=4:2:0, 2=4:2:2, 3=4:4:4).
    let mut params = VideoCodecParams::default();
    let mut pos = 0usize;
    while pos + 2 <= data.len() {
        let feature_id = data[pos];
        let feature_len = usize::from(data[pos + 1]);
        pos += 2;
        if feature_len == 0 || pos + feature_len > data.len() {
            break;
        }
        match feature_id {
            3 => {
                let depth = data[pos];
                if (8..=12).contains(&depth) {
                    params.bit_depth = Some(depth);
                }
            }
            4 => {
                params.chroma = match data[pos] {
                    1 => Some(ChromaFormat::Yuv420),
                    2 => Some(ChromaFormat::Yuv422),
                    3 => Some(ChromaFormat::Yuv444),
                    _ => None,
                };
            }
            _ => {}
        }
        pos += feature_len;
    }
    if data.len() == 2 && data[0] == 3 && (8..=12).contains(&data[1]) {
        params.bit_depth = Some(data[1]);
    }
    params
}

fn read_vp9_from_cluster<R: Read + Seek>(
    reader: &mut R,
    cluster_start: u64,
    cluster_end: u64,
    track_number: u32,
) -> Option<VideoCodecParams> {
    let scan_limit = cluster_end.min(cluster_start.saturating_add(VP9_CLUSTER_SCAN_LIMIT));
    let mut pos = cluster_start;
    for _ in 0..512 {
        if pos.saturating_add(2) > scan_limit {
            break;
        }
        seek_to(reader, pos).ok()?;
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload = stream_pos(reader).ok()?;
        let child_end = payload.saturating_add(sz).min(cluster_end);
        match id {
            ID_SIMPLE_BLOCK => {
                if let Some(params) = read_vp9_block(reader, payload, child_end, track_number) {
                    return Some(params);
                }
            }
            ID_BLOCK_GROUP => {
                if let Some(params) =
                    scan_block_group_for_vp9(reader, payload, child_end, track_number)
                {
                    return Some(params);
                }
            }
            _ => {}
        }
        if child_end <= pos {
            break;
        }
        pos = child_end;
    }
    None
}

fn scan_block_group_for_vp9<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    track_number: u32,
) -> Option<VideoCodecParams> {
    let mut pos = start;
    for _ in 0..64 {
        if pos.saturating_add(2) > end {
            break;
        }
        seek_to(reader, pos).ok()?;
        let Ok((id, Some(sz))) = read_element_header(reader) else {
            break;
        };
        let payload = stream_pos(reader).ok()?;
        let child_end = payload.saturating_add(sz).min(end);
        if id == ID_BLOCK
            && let Some(params) = read_vp9_block(reader, payload, child_end, track_number)
        {
            return Some(params);
        }
        if child_end <= pos {
            break;
        }
        pos = child_end;
    }
    None
}

fn read_vp9_block<R: Read + Seek>(
    reader: &mut R,
    payload: u64,
    end: u64,
    expected_track: u32,
) -> Option<VideoCodecParams> {
    let available = end.saturating_sub(payload);
    if available < 4 {
        return None;
    }
    let len = available.min(VP9_BLOCK_READ_LIMIT) as usize;
    seek_to(reader, payload).ok()?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;

    let mut pos = 0usize;
    let track = read_ebml_vint_value(&buf, &mut pos)?;
    if track != u64::from(expected_track) || pos + 3 > buf.len() {
        return None;
    }
    let flags = buf[pos + 2];
    pos += 3;
    if (flags & 0x06) != 0 {
        return None; // laced block; not needed for the first VP9 keyframe
    }
    parse_vp9_uncompressed_header(&buf[pos..])
}

fn read_ebml_vint_value(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let first = *buf.get(*pos)?;
    if first == 0 {
        return None;
    }
    let width = first.leading_zeros() as usize + 1;
    if width > 8 || *pos + width > buf.len() {
        return None;
    }
    let mut value = if width == 8 {
        0u64
    } else {
        u64::from(first) & ((1u64 << (8 - width)) - 1)
    };
    for i in 1..width {
        value = (value << 8) | u64::from(buf[*pos + i]);
    }
    *pos += width;
    Some(value)
}

fn parse_vp9_uncompressed_header(frame: &[u8]) -> Option<VideoCodecParams> {
    let mut bits = BitReader::new(frame);
    if bits.read_bits(2)? != 2 {
        return None;
    }
    let profile_low = bits.read_bit()?;
    let profile_high = bits.read_bit()?;
    let profile = (profile_high << 1) | profile_low;
    if profile == 3 {
        let _reserved = bits.read_bit()?;
    }
    let show_existing_frame = bits.read_bit()?;
    if show_existing_frame != 0 {
        return None;
    }
    let frame_type = bits.read_bit()?;
    let _show_frame = bits.read_bit()?;
    let _error_resilient = bits.read_bit()?;
    if frame_type != 0 {
        return None; // first frame of a stream should be a keyframe
    }
    if bits.read_bits(24)? != 0x49_83_42 {
        return None; // VP9 frame_sync_code
    }
    let bit_depth = if profile >= 2 {
        if bits.read_bit()? == 1 { 12 } else { 10 }
    } else {
        8
    };
    let color_space = bits.read_bits(3)?;
    let chroma = if color_space == 7 {
        Some(ChromaFormat::Yuv444)
    } else if profile == 1 || profile == 3 {
        let _reserved = bits.read_bit()?;
        let _color_range = bits.read_bit()?;
        let subsampling_x = bits.read_bit()? != 0;
        let subsampling_y = bits.read_bit()? != 0;
        if subsampling_x && subsampling_y {
            let _reserved = bits.read_bit()?;
        }
        match (subsampling_x, subsampling_y) {
            (true, true) => Some(ChromaFormat::Yuv420),
            (true, false) => Some(ChromaFormat::Yuv422),
            (false, false) => Some(ChromaFormat::Yuv444),
            (false, true) => None,
        }
    } else {
        let _color_range = bits.read_bit()?;
        Some(ChromaFormat::Yuv420)
    };
    Some(VideoCodecParams {
        bit_depth: Some(bit_depth),
        chroma,
    })
}

fn normalize_matroska_codec(raw: &str) -> String {
    let upper = raw.to_ascii_uppercase();
    match upper.as_str() {
        "V_MPEG4/ISO/AVC" => "h264".to_string(),
        "V_MPEGH/ISO/HEVC" => "hevc".to_string(),
        "V_AV1" => "av1".to_string(),
        "V_VP9" => "vp9".to_string(),
        "V_VP8" => "vp8".to_string(),
        "V_MPEG2" => "mpeg2".to_string(),
        "V_MPEG4/ISO/ASP" | "V_MPEG4/ISO/SP" | "V_MPEG4/MS/V3" => "mpeg4".to_string(),
        "A_AAC" | "A_AAC/MPEG4/LC" | "A_AAC/MPEG2/LC" | "A_AAC/MPEG4/SBR" => "aac".to_string(),
        "A_AC3" => "ac3".to_string(),
        "A_EAC3" => "eac3".to_string(),
        "A_OPUS" => "opus".to_string(),
        "A_FLAC" => "flac".to_string(),
        "A_TRUEHD" => "truehd".to_string(),
        "A_MPEG/L3" => "mp3".to_string(),
        "A_MPEG/L2" => "mp2".to_string(),
        "A_VORBIS" => "vorbis".to_string(),
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => "subrip".to_string(),
        "S_TEXT/ASS" => "ass".to_string(),
        "S_TEXT/SSA" => "ssa".to_string(),
        "S_TEXT/WEBVTT" => "webvtt".to_string(),
        "S_HDMV/PGS" => "pgs".to_string(),
        "S_VOBSUB" => "vobsub".to_string(),
        "S_DVBSUB" => "dvbsub".to_string(),
        _ if upper.starts_with("A_DTS") => "dts".to_string(),
        _ if upper.starts_with("A_PCM") => "pcm".to_string(),
        _ if upper.starts_with("A_AAC") => "aac".to_string(),
        _ => raw.to_ascii_lowercase(),
    }
}

fn stream_pos<R: Seek>(reader: &mut R) -> Result<u64, String> {
    reader.stream_position().map_err(|e| e.to_string())
}

fn seek_to<R: Seek>(reader: &mut R, target: u64) -> Result<(), String> {
    reader
        .seek(SeekFrom::Start(target))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn read_element_header<R: Read>(reader: &mut R) -> io::Result<(u32, Option<u64>)> {
    let id = read_vint_id(reader)?;
    let size = read_vint_size(reader)?;
    Ok((id, size))
}

fn read_vint_id<R: Read>(reader: &mut R) -> io::Result<u32> {
    let mut first = [0u8; 1];
    reader.read_exact(&mut first)?;
    let b0 = first[0];
    if b0 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid EBML ID 0x00",
        ));
    }
    let width = b0.leading_zeros() as usize + 1;
    if width > 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "EBML ID > 4 bytes",
        ));
    }
    let mut val = u32::from(b0);
    if width > 1 {
        let mut rest = [0u8; 3];
        reader.read_exact(&mut rest[..width - 1])?;
        for &b in &rest[..width - 1] {
            val = (val << 8) | u32::from(b);
        }
    }
    Ok(val)
}

fn read_vint_size<R: Read>(reader: &mut R) -> io::Result<Option<u64>> {
    let mut first = [0u8; 1];
    reader.read_exact(&mut first)?;
    let b0 = first[0];
    if b0 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid EBML size 0x00",
        ));
    }
    let width = b0.leading_zeros() as usize + 1;
    if width > 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "EBML size > 8 bytes",
        ));
    }
    let mask = if width == 8 {
        0u8
    } else {
        (1u8 << (8 - width)) - 1
    };
    let mut val = u64::from(b0 & mask);
    let mut all_ones = (b0 & mask) == mask;
    if width > 1 {
        let mut rest = [0u8; 7];
        reader.read_exact(&mut rest[..width - 1])?;
        for &b in &rest[..width - 1] {
            if b != 0xFF {
                all_ones = false;
            }
            val = (val << 8) | u64::from(b);
        }
    }
    if all_ones {
        Ok(None) // Unknown / unbounded size
    } else {
        Ok(Some(val))
    }
}

fn read_uint<R: Read>(reader: &mut R, len: u64) -> Result<u64, String> {
    if len == 0 {
        return Ok(0);
    }
    if len > 8 {
        return Err(format!("EBML uint too long: {len}"));
    }
    let mut buf = [0u8; 8];
    reader
        .read_exact(&mut buf[..len as usize])
        .map_err(|e| e.to_string())?;
    let mut val = 0u64;
    for &b in &buf[..len as usize] {
        val = (val << 8) | u64::from(b);
    }
    Ok(val)
}

fn read_float<R: Read>(reader: &mut R, len: u64) -> Result<f64, String> {
    match len {
        0 => Ok(0.0),
        4 => {
            let mut buf = [0u8; 4];
            reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
            Ok(f64::from(f32::from_be_bytes(buf)))
        }
        8 => {
            let mut buf = [0u8; 8];
            reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
            Ok(f64::from_be_bytes(buf))
        }
        _ => Err(format!("invalid EBML float size: {len}")),
    }
}

fn read_bytes_into<R: Read>(reader: &mut R, len: u64, buf: &mut Vec<u8>) -> Result<(), String> {
    let cap = usize::try_from(len).map_err(|_| "length overflow".to_string())?;
    if cap > MAX_SMALL_READ {
        return Err(format!("EBML field too large: {cap} bytes"));
    }
    buf.clear();
    buf.resize(cap, 0);
    if cap > 0 {
        reader.read_exact(buf).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_bytes<R: Read>(reader: &mut R, len: u64) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    read_bytes_into(reader, len, &mut buf)?;
    Ok(buf)
}

fn read_string<R: Read>(reader: &mut R, len: u64) -> Result<String, String> {
    let n = usize::try_from(len.min(8192)).map_err(|_| "length overflow".to_string())?;
    if n == 0 {
        return Ok(String::new());
    }
    let mut stack = [0u8; 512];
    if n <= stack.len() {
        reader
            .read_exact(&mut stack[..n])
            .map_err(|e| e.to_string())?;
        Ok(decode_trimmed_string(&stack[..n]))
    } else {
        let mut buf = vec![0u8; n];
        reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
        Ok(decode_trimmed_string(&buf))
    }
}

fn decode_trimmed_string(bytes: &[u8]) -> String {
    let trimmed = bytes
        .iter()
        .position(|&b| b == 0)
        .map(|idx| &bytes[..idx])
        .unwrap_or(bytes);
    String::from_utf8_lossy(trimmed).trim().to_string()
}

/// `LanguageBCP47` wins over `Language`, unless its code is not usable. The Matroska
/// specification says a track without any language element is English.
fn resolve_track_language(bcp47: Option<&str>, legacy: Option<&str>) -> String {
    if bcp47.is_none() && legacy.is_none() {
        return "eng".to_string();
    }
    [bcp47, legacy]
        .into_iter()
        .flatten()
        .map(normalize_language)
        .find(|lang| lang != "und")
        .unwrap_or_else(|| "und".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_language_follows_the_matroska_rules() {
        assert_eq!(resolve_track_language(None, None), "eng");
        assert_eq!(resolve_track_language(None, Some("und")), "und");
        assert_eq!(resolve_track_language(Some("hr"), Some("hrv")), "hrv");
        assert_eq!(resolve_track_language(Some("ms-MY"), Some("may")), "msa");
        assert_eq!(resolve_track_language(Some("sk"), Some("slo")), "slk");
        assert_eq!(resolve_track_language(Some("nb"), Some("nob")), "nor");
        assert_eq!(resolve_track_language(Some("und"), Some("jpn")), "jpn");
        // An unknown code keeps its value, so a rule for "und" never touches it.
        assert_eq!(resolve_track_language(Some("xx"), None), "xx");
    }

    #[test]
    fn parses_avcc_high_profile_extension_bit_depth_and_chroma() {
        // version=1, profile=High 4:4:4 Predictive (244), num_sps=0, num_pps=0,
        // chroma_format=3 (4:4:4), luma_depth_minus8=0, chroma_depth_minus8=0.
        let data = [1u8, 244, 0, 0, 0xff, 0, 0, 0xff, 0xf8, 0xf8, 0];
        let params = detect_video_params_from_codec_private("h264", &data);
        assert_eq!(params.bit_depth, Some(8));
        assert_eq!(params.chroma, Some(ChromaFormat::Yuv444));
    }

    #[test]
    fn parses_avcc_sps_when_high_profile_extension_is_missing() {
        let sps = [
            0x67u8, 0xf4, 0x00, 0x0a, 0x91, 0x96, 0x84, 0x26, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00,
            0x04, 0x00, 0x00, 0x03, 0x00, 0x50, 0x3c, 0x48, 0x9a, 0x80,
        ];
        let pps = [0x68u8, 0xce, 0x0f, 0x19, 0x20];
        let mut data = vec![1u8, 244, 0, 0, 0xff, 0xe1];
        data.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        data.extend_from_slice(&sps);
        data.push(1);
        data.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        data.extend_from_slice(&pps);
        let params = detect_video_params_from_codec_private("h264", &data);
        assert_eq!(params.bit_depth, Some(8));
        assert_eq!(params.chroma, Some(ChromaFormat::Yuv444));
    }

    #[test]
    fn parses_hvcc_luma_depth_and_chroma_format() {
        // Real hvcC payload produced by libx265 for yuv420p10le MKV/MP4.
        let data = [
            0x01u8, 0x02, 0x20, 0x00, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1e, 0xf0,
            0x00, 0xfc, 0xfd, 0xfa, 0xfa, 0x00, 0x00, 0x0f, 0x04,
        ];
        let params = detect_video_params_from_codec_private("hevc", &data);
        assert_eq!(params.bit_depth, Some(10));
        assert_eq!(params.chroma, Some(ChromaFormat::Yuv420));
    }

    #[test]
    fn parses_av1c_depth_and_chroma() {
        let ten_bit_444 = [0x81u8, 0x00, 0x40, 0x00];
        let params = detect_video_params_from_codec_private("av1", &ten_bit_444);
        assert_eq!(params.bit_depth, Some(10));
        assert_eq!(params.chroma, Some(ChromaFormat::Yuv444));

        let eight_bit_420 = [0x81u8, 0x00, 0x0c, 0x00]; // subx+suby
        let params = detect_video_params_from_codec_private("av1", &eight_bit_420);
        assert_eq!(params.bit_depth, Some(8));
        assert_eq!(params.chroma, Some(ChromaFormat::Yuv420));

        let mono = [0x81u8, 0x00, 0x10, 0x00];
        let params = detect_video_params_from_codec_private("av1", &mono);
        assert_eq!(params.chroma, Some(ChromaFormat::Monochrome));
    }
}
