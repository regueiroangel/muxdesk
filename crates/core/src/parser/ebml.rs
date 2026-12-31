use crate::model::{
    Attachment, AudioTrack, ContainerKind, MediaFile, ParserSource, SubtitleTrack, TrackFlags,
    VideoTrack, is_bitmap_subtitle_codec, normalize_language,
};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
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
const ID_CLUSTER: u32 = 0x1F43B675;

const MAX_SEEK_ENTRIES: u32 = 64;
const MAX_SEEK_CHILDREN: u32 = 16;
const MAX_SMALL_READ: usize = 16 * 1024;

#[derive(Default)]
struct SeekTargets {
    info_pos: Option<u64>,
    tracks_pos: Option<u64>,
    attachments_pos: Option<u64>,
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
    let mut reader = BufReader::with_capacity(32 * 1024, file);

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
    let mut parsed_tracks = false;
    let mut parsed_attachments = false;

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
            ID_CLUSTER => {
                // Stop scanning sequentially as soon as media clusters begin!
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
        forced: false,
        enabled: true,
        commentary: false,
        hearing_impaired: false,
    };
    let mut default_duration: Option<u64> = None;

    // Video fields
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut bit_depth: Option<u8> = None;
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
                                    ID_TRANSFER_CHARACTERISTICS => {
                                        let tc = read_uint(reader, clen)?;
                                        // SMPTE ST 2084 (PQ / HDR10) = 16, ARIB STD-B67 (HLG) = 18
                                        if tc == 16 || tc == 18 {
                                            hdr = true;
                                        }
                                    }
                                    ID_PRIMARIES => {
                                        let pr = read_uint(reader, clen)?;
                                        if pr == 9 {
                                            // BT.2020 often pairs with HDR/10-bit
                                            if bit_depth.is_none() {
                                                bit_depth = Some(10);
                                            }
                                        }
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

    let raw_lang = language_bcp47
        .as_deref()
        .or(language.as_deref())
        .unwrap_or("und");
    let normalized_lang = normalize_language(raw_lang);
    let codec = normalize_matroska_codec(&codec_raw);

    match track_type {
        1 => {
            if bit_depth.is_none() {
                bit_depth = detect_bit_depth_from_codec_private(&codec, &codec_private);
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

pub fn detect_bit_depth_from_codec_private(codec: &str, data: &[u8]) -> Option<u8> {
    match codec {
        "hevc" => {
            // ISO/IEC 14496-15 HEVCDecoderConfigurationRecord (`hvcC`)
            // Minimum length 23 bytes; byte 1 low 5 bits = general_profile_idc (2 = Main 10),
            // byte 17 low 3 bits = bitDepthLumaMinus8.
            if data.len() >= 18 && data[0] == 1 {
                let bit_depth_luma = (data[17] & 0x07) + 8;
                if (8..=16).contains(&bit_depth_luma) {
                    return Some(bit_depth_luma);
                }
                let profile_idc = data[1] & 0x1F;
                if profile_idc == 2 {
                    return Some(10);
                }
            }
            None
        }
        "h264" => {
            // AVCDecoderConfigurationRecord (`avcC`)
            if data.len() >= 4 && data[0] == 1 {
                return match data[1] {
                    110 => Some(10), // High 10
                    122 | 244 if data.len() >= 8 => Some(10),
                    66 | 77 | 88 | 100 => Some(8),
                    _ => None,
                };
            }
            None
        }
        "av1" => {
            // AV1CodecConfigurationRecord (`av1C`)
            if data.len() >= 4 && (data[0] & 0x80) != 0 {
                let high_bitdepth = (data[2] & 0x40) != 0;
                let twelve_bit = (data[2] & 0x20) != 0;
                return Some(if high_bitdepth && twelve_bit {
                    12
                } else if high_bitdepth {
                    10
                } else {
                    8
                });
            }
            None
        }
        "vp9" => {
            // MP4 `vpcC` FullBox payload: [version_flags(4)][profile][level]
            // [bit_depth << 4 | chroma_subsampling]...
            if data.len() >= 7 && data[0] <= 1 && data[1] == 0 && data[2] == 0 && data[3] == 0 {
                let depth = data[6] >> 4;
                if (8..=12).contains(&depth) {
                    return Some(depth);
                }
            }
            // Matroska VP9 CodecPrivate: sequence of TLV features
            // (feature_id: 1 byte, feature_len: 1 byte, data). Feature ID 3 = bit depth.
            let mut pos = 0usize;
            while pos + 2 <= data.len() {
                let feature_id = data[pos];
                let feature_len = usize::from(data[pos + 1]);
                pos += 2;
                if feature_len == 0 || pos + feature_len > data.len() {
                    break;
                }
                if feature_id == 3 {
                    let depth = data[pos];
                    if (8..=12).contains(&depth) {
                        return Some(depth);
                    }
                }
                pos += feature_len;
            }
            // Tolerate compact [id=3, depth] form occasionally seen in the wild.
            if data.len() == 2 && data[0] == 3 && (8..=12).contains(&data[1]) {
                return Some(data[1]);
            }
            None
        }
        _ => None,
    }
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
