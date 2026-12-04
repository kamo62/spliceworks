// SPDX-License-Identifier: MIT
//
// A deliberately small Matroska reader and writer for SpliceWorks MVP1.
// This module handles only visible, non-laced VP8 video and mono 48 kHz
// signed 16-bit little-endian PCM audio at 30 frames per second.

/// One compressed VP8 frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub bytes: Vec<u8>,
    pub keyframe: bool,
}

/// Decoded Matroska track metadata with compressed video and interleaved PCM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub width: u32,
    pub height: u32,
    pub video: Vec<Packet>,
    pub audio: Vec<i16>,
}

const MAX_FILE_SIZE: usize = 32 * 1024 * 1024;
const MAX_INPUT_FRAMES: usize = 300;
const MAX_OUTPUT_FRAMES: usize = 600;
const MAX_WIDTH: u32 = 640;
const MAX_HEIGHT: u32 = 360;
const FRAME_RATE: u128 = 30;
const SAMPLE_RATE: u128 = 48_000;
use crate::SAMPLES_PER_FRAME;
const DEFAULT_TIMECODE_SCALE: u64 = 1_000_000;

const EBML: u64 = 0x1A45_DFA3;
const SEGMENT: u64 = 0x1853_8067;
const INFO: u64 = 0x1549_A966;
const TRACKS: u64 = 0x1654_AE6B;
const TRACK_ENTRY: u64 = 0xAE;
const VIDEO: u64 = 0xE0;
const AUDIO: u64 = 0xE1;
const CLUSTER: u64 = 0x1F43_B675;
const SIMPLE_BLOCK: u64 = 0xA3;
const BLOCK_GROUP: u64 = 0xA0;
const BLOCK: u64 = 0xA1;
const REFERENCE_BLOCK: u64 = 0xFB;
const TIMECODE: u64 = 0xE7;

const TIMECODE_SCALE: u64 = 0x2AD7B1;
const TRACK_NUMBER: u64 = 0xD7;
const TRACK_TYPE: u64 = 0x83;
const FLAG_LACING: u64 = 0x9C;
const CODEC_ID: u64 = 0x86;
const CODEC_PRIVATE: u64 = 0x63A2;
const CONTENT_ENCODINGS: u64 = 0x6D80;
const PIXEL_WIDTH: u64 = 0xB0;
const PIXEL_HEIGHT: u64 = 0xBA;
const SAMPLING_FREQUENCY: u64 = 0xB5;
const CHANNELS: u64 = 0x9F;
const BIT_DEPTH: u64 = 0x6264;

#[derive(Clone, Copy)]
struct Element<'a> {
    id: u64,
    data: &'a [u8],
}

#[derive(Clone, Copy)]
struct Track {
    number: u64,
    kind: TrackKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Copy)]
struct VideoTrack {
    number: u64,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
struct AudioTrack {
    number: u64,
}

struct BlockRecord<'a> {
    track_number: u64,
    timestamp_ns: u128,
    payload: &'a [u8],
    container_keyframe: Option<bool>,
    invisible: bool,
}

/// Read a bounded Matroska file in the SpliceWorks MVP1 media profile.
pub fn read(input: &[u8]) -> Result<Media, String> {
    if input.len() > MAX_FILE_SIZE {
        return Err(format!(
            "Matroska file exceeds the {MAX_FILE_SIZE}-byte limit"
        ));
    }
    if input.is_empty() {
        return Err("Matroska input is empty".to_string());
    }

    let mut cursor = 0;
    let header = next_element(input, &mut cursor, input.len())?;
    if header.id != EBML {
        return Err("missing EBML header".to_string());
    }
    validate_header(header.data)?;

    let mut segment = None;
    while cursor < input.len() {
        let (id, data) = next_element_or_unknown(input, &mut cursor, input.len())?;
        if id == SEGMENT {
            if segment.replace(data).is_some() {
                return Err("multiple Matroska Segment elements are unsupported".to_string());
            }
            // A Segment consumes the rest of the file when it uses an unknown
            // size. For a finite Segment, the parser advances to its end.
        } else if id != 0xEC && id != 0xBF {
            return Err(format!("unexpected top-level EBML element 0x{id:X}"));
        }
        if segment.is_some() && cursor < input.len() {
            // A finite Segment may be followed only by padding or a CRC; the
            // next loop iteration validates those top-level elements.
        }
    }
    let segment = segment.ok_or_else(|| "missing Matroska Segment".to_string())?;

    let mut timecode_scale = DEFAULT_TIMECODE_SCALE;
    let mut saw_info = false;
    let mut saw_tracks = false;
    let mut raw_track_entries = Vec::new();
    let mut cluster_data = Vec::new();
    let mut segment_cursor = 0;
    while segment_cursor < segment.len() {
        let element = next_element(segment, &mut segment_cursor, segment.len())?;
        match element.id {
            INFO => {
                if saw_info {
                    return Err("duplicate Segment Info element".to_string());
                }
                saw_info = true;
                timecode_scale = parse_info(element.data)?;
            }
            TRACKS => {
                if saw_tracks {
                    return Err("duplicate Tracks element".to_string());
                }
                saw_tracks = true;
                raw_track_entries = parse_tracks(element.data)?;
            }
            CLUSTER => cluster_data.push(element.data),
            _ => {} // SeekHead, Cues, Tags, Void, and other bounded elements.
        }
    }

    if !saw_info {
        return Err("missing Segment Info element".to_string());
    }
    if !saw_tracks {
        return Err("missing Tracks element".to_string());
    }
    if timecode_scale == 0 || timecode_scale > DEFAULT_TIMECODE_SCALE {
        return Err("TimecodeScale must be positive and no coarser than 1 ms".to_string());
    }

    let mut video_track = None;
    let mut audio_track = None;
    let mut tracks = Vec::with_capacity(raw_track_entries.len());
    for raw in raw_track_entries {
        let track = parse_track(raw)?;
        if tracks
            .iter()
            .any(|existing: &Track| existing.number == track.number)
        {
            return Err("duplicate TrackNumber".to_string());
        }
        match track.kind {
            TrackKind::Video => {
                let parsed = parse_video_track(raw, track.number)?;
                if video_track.replace(parsed).is_some() {
                    return Err("exactly one VP8 video track is supported".to_string());
                }
            }
            TrackKind::Audio => {
                let parsed = parse_audio_track(raw, track.number)?;
                if audio_track.replace(parsed).is_some() {
                    return Err("exactly one PCM audio track is supported".to_string());
                }
            }
        }
        tracks.push(track);
    }
    let video_track = video_track.ok_or_else(|| "missing VP8 video track".to_string())?;
    let audio_track = audio_track.ok_or_else(|| "missing PCM audio track".to_string())?;
    if tracks.len() != 2 {
        return Err("only one video track and one audio track are supported".to_string());
    }

    let mut collected = CollectedPackets::default();
    for cluster in cluster_data {
        parse_cluster(cluster, timecode_scale, |record| {
            process_record(
                record,
                video_track,
                audio_track,
                timecode_scale,
                &mut collected,
            )
        })?;
    }
    let CollectedPackets { video, audio, .. } = collected;
    let audio_sample_count = audio.len();
    if video.is_empty() {
        return Err("Matroska file has no video frames".to_string());
    }
    let expected_samples = video
        .len()
        .checked_mul(SAMPLES_PER_FRAME)
        .ok_or_else(|| "expected audio sample count overflow".to_string())?;
    if audio_sample_count != expected_samples {
        return Err(format!(
            "audio has {audio_sample_count} samples; {} video frames require {expected_samples}",
            video.len()
        ));
    }

    Ok(Media {
        width: video_track.width,
        height: video_track.height,
        video,
        audio,
    })
}

/// Write an independently decodable, standalone Matroska clip.
pub fn write(media: &Media) -> Result<Vec<u8>, String> {
    validate_media_for_write(media)?;

    let mut ebml_header = Vec::new();
    append_uint_element(&mut ebml_header, 0x4286, 1)?; // EBMLVersion
    append_uint_element(&mut ebml_header, 0x42F7, 1)?; // EBMLReadVersion
    append_uint_element(&mut ebml_header, 0x42F2, 4)?; // EBMLMaxIDLength
    append_uint_element(&mut ebml_header, 0x42F3, 8)?; // EBMLMaxSizeLength
    append_string_element(&mut ebml_header, 0x4282, "matroska")?;
    append_uint_element(&mut ebml_header, 0x4287, 4)?; // DocTypeVersion
    append_uint_element(&mut ebml_header, 0x4285, 2)?; // DocTypeReadVersion
    let mut output = make_element(EBML, &ebml_header)?;

    let mut info = Vec::new();
    append_uint_element(&mut info, TIMECODE_SCALE, DEFAULT_TIMECODE_SCALE)?;
    let duration_ms = media.video.len() as f64 * 1000.0 / FRAME_RATE as f64;
    append_float_element(&mut info, 0x4489, duration_ms)?; // Duration in timestamp ticks
    append_string_element(&mut info, 0x4D80, "SpliceWorks")?; // MuxingApp
    append_string_element(&mut info, 0x5741, "SpliceWorks MVP1")?; // WritingApp

    let mut tracks = Vec::new();
    let mut video_entry = Vec::new();
    append_uint_element(&mut video_entry, TRACK_NUMBER, 1)?;
    append_uint_element(&mut video_entry, 0x73C5, 1)?; // TrackUID
    append_uint_element(&mut video_entry, TRACK_TYPE, 1)?; // video
    append_uint_element(&mut video_entry, FLAG_LACING, 0)?;
    append_uint_element(&mut video_entry, 0x23E383, 33_333_333)?; // DefaultDuration in ns
    append_string_element(&mut video_entry, CODEC_ID, "V_VP8")?;
    let mut video_settings = Vec::new();
    append_uint_element(&mut video_settings, PIXEL_WIDTH, media.width as u64)?;
    append_uint_element(&mut video_settings, PIXEL_HEIGHT, media.height as u64)?;
    append_element(&mut video_entry, VIDEO, &video_settings)?;
    append_element(&mut tracks, TRACK_ENTRY, &video_entry)?;

    let mut audio_entry = Vec::new();
    append_uint_element(&mut audio_entry, TRACK_NUMBER, 2)?;
    append_uint_element(&mut audio_entry, 0x73C5, 2)?; // TrackUID
    append_uint_element(&mut audio_entry, TRACK_TYPE, 2)?; // audio
    append_uint_element(&mut audio_entry, FLAG_LACING, 0)?;
    append_string_element(&mut audio_entry, CODEC_ID, "A_PCM/INT/LIT")?;
    let mut audio_settings = Vec::new();
    append_float_element(&mut audio_settings, SAMPLING_FREQUENCY, 48_000.0)?;
    append_uint_element(&mut audio_settings, CHANNELS, 1)?;
    append_uint_element(&mut audio_settings, BIT_DEPTH, 16)?;
    append_element(&mut audio_entry, AUDIO, &audio_settings)?;
    append_element(&mut tracks, TRACK_ENTRY, &audio_entry)?;

    let mut segment_body = make_element(INFO, &info)?;
    segment_body.extend_from_slice(&make_element(TRACKS, &tracks)?);

    let mut cluster = Vec::new();
    append_uint_element(&mut cluster, TIMECODE, 0)?;
    for (index, packet) in media.video.iter().enumerate() {
        let timestamp_tick = frame_timestamp_tick(index, DEFAULT_TIMECODE_SCALE);
        let relative = i16::try_from(timestamp_tick)
            .map_err(|_| "clip timestamps exceed a single Matroska Cluster".to_string())?;
        append_simple_block(
            &mut cluster,
            1,
            relative,
            if packet.keyframe { 0x80 } else { 0 },
            &packet.bytes,
        )?;

        let sample_start = index * SAMPLES_PER_FRAME;
        let sample_end = sample_start + SAMPLES_PER_FRAME;
        let mut pcm = Vec::with_capacity(SAMPLES_PER_FRAME * 2);
        for sample in &media.audio[sample_start..sample_end] {
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        append_simple_block(&mut cluster, 2, relative, 0x80, &pcm)?;
    }
    segment_body.extend_from_slice(&make_element(CLUSTER, &cluster)?);

    let segment = make_element(SEGMENT, &segment_body)?;
    if output
        .len()
        .checked_add(segment.len())
        .is_none_or(|len| len > MAX_FILE_SIZE)
    {
        return Err(format!(
            "written Matroska file would exceed {MAX_FILE_SIZE} bytes"
        ));
    }
    output.extend_from_slice(&segment);
    Ok(output)
}

fn validate_media_for_write(media: &Media) -> Result<(), String> {
    if media.width == 0 || media.width > MAX_WIDTH || media.height == 0 || media.height > MAX_HEIGHT
    {
        return Err(format!(
            "video dimensions must be within 1..={MAX_WIDTH} by 1..={MAX_HEIGHT}"
        ));
    }
    if media.video.is_empty() || media.video.len() > MAX_OUTPUT_FRAMES {
        return Err(format!(
            "output must contain 1..={MAX_OUTPUT_FRAMES} video frames"
        ));
    }
    let expected_samples = media
        .video
        .len()
        .checked_mul(SAMPLES_PER_FRAME)
        .ok_or_else(|| "expected audio sample count overflow".to_string())?;
    if media.audio.len() != expected_samples {
        return Err(format!(
            "audio has {} samples; {} video frames require {expected_samples}",
            media.audio.len(),
            media.video.len()
        ));
    }
    if !media.video[0].keyframe {
        return Err("the first VP8 frame must be a keyframe".to_string());
    }
    let mut media_bytes = 0usize;
    for (index, packet) in media.video.iter().enumerate() {
        let Vp8Header {
            keyframe,
            show_frame,
            dimensions,
        } = parse_vp8_frame(&packet.bytes)?;
        if !show_frame {
            return Err("invisible VP8 alt-ref frames are unsupported".to_string());
        }
        if keyframe != packet.keyframe {
            return Err(format!("VP8 keyframe flag is incorrect for frame {index}"));
        }
        if let Some((width, height)) = dimensions
            && (width != media.width || height != media.height)
        {
            return Err(format!("VP8 frame {index} dimensions disagree with Media"));
        }
        media_bytes = media_bytes
            .checked_add(packet.bytes.len())
            .ok_or_else(|| "media byte count overflow".to_string())?;
        if media_bytes > MAX_FILE_SIZE {
            return Err(format!(
                "media payload exceeds the {MAX_FILE_SIZE}-byte limit"
            ));
        }
    }
    media_bytes = media_bytes
        .checked_add(media.audio.len().saturating_mul(2))
        .ok_or_else(|| "media byte count overflow".to_string())?;
    if media_bytes > MAX_FILE_SIZE {
        return Err(format!(
            "media payload exceeds the {MAX_FILE_SIZE}-byte limit"
        ));
    }
    Ok(())
}

fn validate_header(data: &[u8]) -> Result<(), String> {
    let mut cursor = 0;
    let mut doc_type = None;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == 0x4282 {
            let value = std::str::from_utf8(element.data)
                .map_err(|_| "EBML DocType is not valid UTF-8".to_string())?;
            doc_type = Some(value);
        }
    }
    if doc_type != Some("matroska") {
        return Err("EBML DocType must be matroska".to_string());
    }
    Ok(())
}

fn parse_info(data: &[u8]) -> Result<u64, String> {
    let mut cursor = 0;
    let mut scale = None;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == TIMECODE_SCALE
            && scale
                .replace(read_uint(element.data, "TimecodeScale")?)
                .is_some()
        {
            return Err("duplicate TimecodeScale".to_string());
        }
    }
    Ok(scale.unwrap_or(DEFAULT_TIMECODE_SCALE))
}

fn parse_tracks(data: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut cursor = 0;
    let mut entries = Vec::new();
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == TRACK_ENTRY {
            entries.push(element.data);
            if entries.len() > 2 {
                return Err("only one video track and one audio track are supported".to_string());
            }
        }
    }
    Ok(entries)
}

fn parse_track(data: &[u8]) -> Result<Track, String> {
    let mut cursor = 0;
    let mut number = None;
    let mut kind = None;
    let mut codec = None;
    let mut saw_content_encodings = false;
    let mut saw_video = false;
    let mut saw_audio = false;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        match element.id {
            TRACK_NUMBER => set_once(
                &mut number,
                read_uint(element.data, "TrackNumber")?,
                "TrackNumber",
            )?,
            TRACK_TYPE => set_once(
                &mut kind,
                read_uint(element.data, "TrackType")?,
                "TrackType",
            )?,
            CODEC_ID => {
                let value = std::str::from_utf8(element.data)
                    .map_err(|_| "CodecID is not valid UTF-8".to_string())?;
                set_once(&mut codec, value, "CodecID")?;
            }
            CONTENT_ENCODINGS => saw_content_encodings = true,
            VIDEO => saw_video = true,
            AUDIO => saw_audio = true,
            CODEC_PRIVATE if !element.data.is_empty() => {
                return Err("CodecPrivate is unsupported for this profile".to_string());
            }
            _ => {}
        }
    }
    if saw_content_encodings {
        return Err("encrypted or compressed track encodings are unsupported".to_string());
    }
    let number = number.ok_or_else(|| "TrackEntry is missing TrackNumber".to_string())?;
    if number == 0 {
        return Err("TrackNumber must be positive".to_string());
    }
    match (kind, codec, saw_video, saw_audio) {
        (Some(1), Some("V_VP8"), true, false) => Ok(Track {
            number,
            kind: TrackKind::Video,
        }),
        (Some(2), Some("A_PCM/INT/LIT"), false, true) => Ok(Track {
            number,
            kind: TrackKind::Audio,
        }),
        (Some(1), _, _, _) => Err("only V_VP8 video tracks are supported".to_string()),
        (Some(2), _, _, _) => Err("only A_PCM/INT/LIT audio tracks are supported".to_string()),
        (Some(_), _, _, _) => {
            Err("subtitle, data, and other track types are unsupported".to_string())
        }
        (None, _, _, _) => Err("TrackEntry is missing TrackType".to_string()),
    }
}

fn parse_video_track(data: &[u8], number: u64) -> Result<VideoTrack, String> {
    let mut cursor = 0;
    let mut dimensions = None;
    let mut saw_video = false;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == VIDEO {
            if saw_video {
                return Err("duplicate Video settings".to_string());
            }
            saw_video = true;
            let mut video_cursor = 0;
            let mut width = None;
            let mut height = None;
            while video_cursor < element.data.len() {
                let child = next_element(element.data, &mut video_cursor, element.data.len())?;
                match child.id {
                    PIXEL_WIDTH => set_once(
                        &mut width,
                        read_uint(child.data, "PixelWidth")?,
                        "PixelWidth",
                    )?,
                    PIXEL_HEIGHT => set_once(
                        &mut height,
                        read_uint(child.data, "PixelHeight")?,
                        "PixelHeight",
                    )?,
                    _ => {}
                }
            }
            let width = width.ok_or_else(|| "Video settings are missing PixelWidth".to_string())?;
            let height =
                height.ok_or_else(|| "Video settings are missing PixelHeight".to_string())?;
            dimensions = Some((width, height));
        }
    }
    let (width, height) =
        dimensions.ok_or_else(|| "video track is missing Video settings".to_string())?;
    if width == 0 || width > MAX_WIDTH as u64 || height == 0 || height > MAX_HEIGHT as u64 {
        return Err(format!(
            "track {number} dimensions are outside the supported 1..={MAX_WIDTH} by 1..={MAX_HEIGHT} range"
        ));
    }
    Ok(VideoTrack {
        number,
        width: width as u32,
        height: height as u32,
    })
}

fn parse_audio_track(data: &[u8], number: u64) -> Result<AudioTrack, String> {
    let mut cursor = 0;
    let mut saw_audio = false;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == AUDIO {
            if saw_audio {
                return Err("duplicate Audio settings".to_string());
            }
            saw_audio = true;
            let mut audio_cursor = 0;
            let mut frequency = None;
            let mut channels = None;
            let mut depth = None;
            while audio_cursor < element.data.len() {
                let child = next_element(element.data, &mut audio_cursor, element.data.len())?;
                match child.id {
                    SAMPLING_FREQUENCY => set_once(
                        &mut frequency,
                        read_float(child.data, "SamplingFrequency")?,
                        "SamplingFrequency",
                    )?,
                    CHANNELS => set_once(
                        &mut channels,
                        read_uint(child.data, "Channels")?,
                        "Channels",
                    )?,
                    BIT_DEPTH => {
                        set_once(&mut depth, read_uint(child.data, "BitDepth")?, "BitDepth")?
                    }
                    _ => {}
                }
            }
            let frequency = frequency.unwrap_or(8_000.0);
            let channels = channels.unwrap_or(1);
            let depth = depth.ok_or_else(|| "Audio settings are missing BitDepth".to_string())?;
            if (frequency - 48_000.0).abs() > 0.01 || channels != 1 || depth != 16 {
                return Err("audio must be mono signed 16-bit PCM at 48 kHz".to_string());
            }
        }
    }
    if !saw_audio {
        return Err(format!("audio track {number} is missing Audio settings"));
    }
    Ok(AudioTrack { number })
}

#[derive(Default)]
struct CollectedPackets {
    video: Vec<Packet>,
    audio: Vec<i16>,
    last_video_timestamp: Option<u128>,
    last_audio_timestamp: Option<u128>,
}

fn process_record(
    record: BlockRecord<'_>,
    video_track: VideoTrack,
    audio_track: AudioTrack,
    timecode_scale: u64,
    collected: &mut CollectedPackets,
) -> Result<(), String> {
    let CollectedPackets {
        video,
        audio,
        last_video_timestamp,
        last_audio_timestamp,
    } = collected;
    if record.track_number == video_track.number {
        if video.len() >= MAX_INPUT_FRAMES {
            return Err(format!("input exceeds the {MAX_INPUT_FRAMES}-frame limit"));
        }
        if record.invisible {
            return Err("invisible blocks are outside the visible VP8 profile".to_string());
        }
        if let Some(previous) = *last_video_timestamp
            && record.timestamp_ns <= previous
        {
            return Err("video timestamps must be strictly increasing".to_string());
        }
        validate_raster_timestamp(record.timestamp_ns, video.len(), timecode_scale)?;
        let Vp8Header {
            keyframe,
            show_frame,
            dimensions,
        } = parse_vp8_frame(record.payload)?;
        if !show_frame {
            return Err("invisible VP8 alt-ref frames are unsupported".to_string());
        }
        if let Some(container_keyframe) = record.container_keyframe
            && container_keyframe != keyframe
        {
            return Err("VP8 keyframe flag disagrees with the Matroska block".to_string());
        }
        if let Some((width, height)) = dimensions
            && (width != video_track.width || height != video_track.height)
        {
            return Err("VP8 keyframe dimensions disagree with TrackEntry".to_string());
        }
        if video.is_empty() && !keyframe {
            return Err("the first VP8 frame must be a keyframe".to_string());
        }
        video.push(Packet {
            bytes: record.payload.to_vec(),
            keyframe,
        });
        *last_video_timestamp = Some(record.timestamp_ns);
    } else if record.track_number == audio_track.number {
        if record.invisible {
            return Err("invisible audio blocks are unsupported".to_string());
        }
        if let Some(previous) = *last_audio_timestamp
            && record.timestamp_ns < previous
        {
            return Err("audio packet timestamps cannot go backwards".to_string());
        }
        if record.payload.is_empty() || !record.payload.len().is_multiple_of(2) {
            return Err(
                "PCM audio blocks must contain a non-empty whole number of samples".to_string(),
            );
        }
        validate_audio_timestamp(record.timestamp_ns, audio.len(), timecode_scale)?;
        let block_samples = record.payload.len() / 2;
        if audio.len() + block_samples > MAX_INPUT_FRAMES * SAMPLES_PER_FRAME {
            return Err(format!(
                "input audio exceeds the {MAX_INPUT_FRAMES}-frame limit"
            ));
        }
        for pair in record.payload.chunks_exact(2) {
            audio.push(i16::from_le_bytes([pair[0], pair[1]]));
        }
        *last_audio_timestamp = Some(record.timestamp_ns);
    } else {
        return Err(format!(
            "block references unsupported track {}",
            record.track_number
        ));
    }
    Ok(())
}

fn parse_cluster<'a, F>(data: &'a [u8], scale: u64, mut process: F) -> Result<(), String>
where
    F: FnMut(BlockRecord<'a>) -> Result<(), String>,
{
    let mut cursor = 0;
    let mut cluster_timecode = None;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        if element.id == TIMECODE {
            set_once(
                &mut cluster_timecode,
                read_uint(element.data, "Cluster Timecode")?,
                "Cluster Timecode",
            )?;
        }
    }
    let cluster_timecode =
        cluster_timecode.ok_or_else(|| "Cluster is missing Timecode".to_string())?;
    cursor = 0;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        let block = match element.id {
            SIMPLE_BLOCK => parse_block(element.data, true)?,
            BLOCK_GROUP => parse_block_group(element.data)?,
            _ => continue,
        };
        let ticks = (cluster_timecode as i128)
            .checked_add(block.relative_timestamp as i128)
            .ok_or_else(|| "block timestamp overflow".to_string())?;
        if ticks < 0 {
            return Err("block timestamp precedes time zero".to_string());
        }
        let timestamp_ns = (ticks as u128)
            .checked_mul(scale as u128)
            .ok_or_else(|| "block timestamp overflow".to_string())?;
        process(BlockRecord {
            track_number: block.track_number,
            timestamp_ns,
            payload: block.payload,
            container_keyframe: block.keyframe,
            invisible: block.invisible,
        })?;
    }
    Ok(())
}

struct ParsedBlock<'a> {
    track_number: u64,
    relative_timestamp: i16,
    payload: &'a [u8],
    keyframe: Option<bool>,
    invisible: bool,
}

fn parse_block_group(data: &[u8]) -> Result<ParsedBlock<'_>, String> {
    let mut cursor = 0;
    let mut block = None;
    let mut has_reference = false;
    while cursor < data.len() {
        let element = next_element(data, &mut cursor, data.len())?;
        match element.id {
            BLOCK => {
                if block.is_some() {
                    return Err("BlockGroup must contain exactly one Block".to_string());
                }
                block = Some(parse_block(element.data, false)?);
            }
            REFERENCE_BLOCK => has_reference = true,
            _ => {}
        }
    }
    let mut block = block.ok_or_else(|| "BlockGroup is missing Block".to_string())?;
    block.keyframe = Some(!has_reference);
    Ok(block)
}

fn parse_block(data: &[u8], simple: bool) -> Result<ParsedBlock<'_>, String> {
    let (track_number, track_len) = read_vint_value(data, 0, 8)?;
    if track_number == 0 {
        return Err("Block TrackNumber must be positive".to_string());
    }
    let header_end = track_len
        .checked_add(3)
        .ok_or_else(|| "Block header length overflow".to_string())?;
    if data.len() < header_end {
        return Err("truncated Block header".to_string());
    }
    let relative_timestamp = i16::from_be_bytes([data[track_len], data[track_len + 1]]);
    let flags = data[track_len + 2];
    if flags & 0x06 != 0 {
        return Err("laced blocks are unsupported".to_string());
    }
    if simple && flags & 0x70 != 0 {
        return Err("SimpleBlock reserved flag bits must be zero".to_string());
    }
    if !simple && flags & 0xF1 != 0 {
        return Err("Block reserved flag bits must be zero".to_string());
    }
    let payload = &data[header_end..];
    if payload.is_empty() {
        return Err("Block payload is empty".to_string());
    }
    Ok(ParsedBlock {
        track_number,
        relative_timestamp,
        payload,
        keyframe: if simple {
            Some(flags & 0x80 != 0)
        } else {
            None
        },
        invisible: flags & 0x08 != 0,
    })
}

struct Vp8Header {
    keyframe: bool,
    show_frame: bool,
    dimensions: Option<(u32, u32)>,
}

fn parse_vp8_frame(data: &[u8]) -> Result<Vp8Header, String> {
    if data.len() < 3 {
        return Err("VP8 frame is shorter than its frame tag".to_string());
    }
    let tag = u32::from(data[0]) | (u32::from(data[1]) << 8) | (u32::from(data[2]) << 16);
    let keyframe = tag & 1 == 0;
    let show_frame = tag & (1 << 4) != 0;
    let version = (tag >> 1) & 0x07;
    let first_partition_size = ((tag >> 5) & 0x7FFFF) as usize;
    if version > 3 {
        return Err("VP8 frame uses a reserved bitstream version".to_string());
    }
    if !keyframe {
        if first_partition_size == 0 || first_partition_size > data.len() - 3 {
            return Err("VP8 interframe first partition is truncated".to_string());
        }
        return Ok(Vp8Header {
            keyframe,
            show_frame,
            dimensions: None,
        });
    }
    if data.len() < 10 {
        return Err("VP8 keyframe is shorter than its uncompressed header".to_string());
    }
    if data[3..6] != [0x9D, 0x01, 0x2A] {
        return Err("VP8 keyframe start code is invalid".to_string());
    }
    if first_partition_size == 0 || first_partition_size > data.len() - 10 {
        return Err("VP8 keyframe first partition is truncated".to_string());
    }
    let width_word = u16::from_le_bytes([data[6], data[7]]);
    let height_word = u16::from_le_bytes([data[8], data[9]]);
    let width_scale = width_word >> 14;
    let height_scale = height_word >> 14;
    if width_scale != 0 || height_scale != 0 {
        return Err("scaled VP8 keyframes are unsupported".to_string());
    }
    Ok(Vp8Header {
        keyframe,
        show_frame,
        dimensions: Some((
            u32::from(width_word & 0x3FFF),
            u32::from(height_word & 0x3FFF),
        )),
    })
}

fn validate_raster_timestamp(timestamp_ns: u128, index: usize, scale: u64) -> Result<(), String> {
    let actual = timestamp_ns
        .checked_mul(FRAME_RATE)
        .ok_or_else(|| "video timestamp overflow".to_string())?;
    let expected = (index as u128)
        .checked_mul(1_000_000_000)
        .ok_or_else(|| "video timestamp overflow".to_string())?;
    let tolerance = (scale as u128)
        .checked_mul(FRAME_RATE)
        .ok_or_else(|| "timestamp tolerance overflow".to_string())?;
    if actual.abs_diff(expected) > tolerance {
        return Err(format!(
            "video frame {index} timestamp is not on the 30 fps raster"
        ));
    }
    Ok(())
}

fn validate_audio_timestamp(
    timestamp_ns: u128,
    samples_before: usize,
    scale: u64,
) -> Result<(), String> {
    let actual = timestamp_ns
        .checked_mul(SAMPLE_RATE)
        .ok_or_else(|| "audio timestamp overflow".to_string())?;
    let expected = (samples_before as u128)
        .checked_mul(1_000_000_000)
        .ok_or_else(|| "audio timestamp overflow".to_string())?;
    let tolerance = (scale as u128)
        .checked_mul(SAMPLE_RATE)
        .ok_or_else(|| "timestamp tolerance overflow".to_string())?;
    if actual.abs_diff(expected) > tolerance {
        return Err(format!(
            "audio packet at sample {samples_before} has an invalid timestamp"
        ));
    }
    Ok(())
}

fn frame_timestamp_tick(index: usize, scale: u64) -> u64 {
    let numerator = (index as u128) * 1_000_000_000;
    let denominator = FRAME_RATE * (scale as u128);
    ((numerator + denominator / 2) / denominator) as u64
}

fn read_uint(data: &[u8], name: &str) -> Result<u64, String> {
    if data.is_empty() || data.len() > 8 {
        return Err(format!("{name} must be an unsigned integer of 1..=8 bytes"));
    }
    let mut value = 0u64;
    for byte in data {
        value = value
            .checked_shl(8)
            .ok_or_else(|| format!("{name} integer overflow"))?
            | u64::from(*byte);
    }
    Ok(value)
}

fn read_float(data: &[u8], name: &str) -> Result<f64, String> {
    let value = match data.len() {
        4 => f32::from_bits(u32::from_be_bytes(data.try_into().unwrap())) as f64,
        8 => f64::from_bits(u64::from_be_bytes(data.try_into().unwrap())),
        _ => return Err(format!("{name} must be a 4-byte or 8-byte float")),
    };
    if !value.is_finite() {
        return Err(format!("{name} must be finite"));
    }
    Ok(value)
}

fn set_once<T>(slot: &mut Option<T>, value: T, name: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("duplicate {name}"));
    }
    Ok(())
}

fn next_element<'a>(
    input: &'a [u8],
    cursor: &mut usize,
    limit: usize,
) -> Result<Element<'a>, String> {
    let (id, id_len) = read_vint_id(input, *cursor, limit)?;
    let size_offset = cursor
        .checked_add(id_len)
        .ok_or_else(|| "EBML offset overflow".to_string())?;
    let (size, size_len, unknown) = read_vint_size(input, size_offset, limit)?;
    if unknown {
        return Err(format!(
            "unknown-sized EBML element 0x{id:X} is unsupported here"
        ));
    }
    let data_start = size_offset
        .checked_add(size_len)
        .ok_or_else(|| "EBML offset overflow".to_string())?;
    let data_end = data_start
        .checked_add(size)
        .ok_or_else(|| "EBML element size overflow".to_string())?;
    if data_end > limit || data_end > input.len() {
        return Err(format!("EBML element 0x{id:X} extends beyond its parent"));
    }
    *cursor = data_end;
    Ok(Element {
        id,
        data: &input[data_start..data_end],
    })
}

fn next_element_or_unknown<'a>(
    input: &'a [u8],
    cursor: &mut usize,
    limit: usize,
) -> Result<(u64, &'a [u8]), String> {
    let (id, id_len) = read_vint_id(input, *cursor, limit)?;
    let size_offset = cursor
        .checked_add(id_len)
        .ok_or_else(|| "EBML offset overflow".to_string())?;
    let (size, size_len, unknown) = read_vint_size(input, size_offset, limit)?;
    let data_start = size_offset
        .checked_add(size_len)
        .ok_or_else(|| "EBML offset overflow".to_string())?;
    let data_end = if unknown {
        if id != SEGMENT {
            return Err(format!(
                "unknown-sized EBML element 0x{id:X} is unsupported"
            ));
        }
        limit
    } else {
        data_start
            .checked_add(size)
            .ok_or_else(|| "EBML element size overflow".to_string())?
    };
    if data_end > limit || data_end > input.len() {
        return Err(format!("EBML element 0x{id:X} extends beyond its parent"));
    }
    *cursor = data_end;
    Ok((id, &input[data_start..data_end]))
}

fn read_vint_id(input: &[u8], offset: usize, limit: usize) -> Result<(u64, usize), String> {
    let first = *input
        .get(offset)
        .filter(|_| offset < limit)
        .ok_or_else(|| "truncated EBML ID".to_string())?;
    if first == 0 {
        return Err("EBML ID cannot start with zero".to_string());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4
        || offset
            .checked_add(len)
            .is_none_or(|end| end > limit || end > input.len())
    {
        return Err("invalid or truncated EBML ID".to_string());
    }
    let mut value = 0u64;
    for byte in &input[offset..offset + len] {
        value = (value << 8) | u64::from(*byte);
    }
    Ok((value, len))
}

fn read_vint_size(
    input: &[u8],
    offset: usize,
    limit: usize,
) -> Result<(usize, usize, bool), String> {
    let first = *input
        .get(offset)
        .filter(|_| offset < limit)
        .ok_or_else(|| "truncated EBML size".to_string())?;
    if first == 0 {
        return Err("EBML size VINT cannot start with zero".to_string());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8
        || offset
            .checked_add(len)
            .is_none_or(|end| end > limit || end > input.len())
    {
        return Err("invalid or truncated EBML size".to_string());
    }
    let marker = 1u8 << (8 - len);
    let mut value = u64::from(first & (marker - 1));
    for byte in &input[offset + 1..offset + len] {
        value = (value << 8) | u64::from(*byte);
    }
    let unknown = value == (1u64 << (7 * len)) - 1;
    let value =
        usize::try_from(value).map_err(|_| "EBML element size does not fit memory".to_string())?;
    Ok((value, len, unknown))
}

fn read_vint_value(input: &[u8], offset: usize, max_len: usize) -> Result<(u64, usize), String> {
    let first = *input
        .get(offset)
        .ok_or_else(|| "truncated Block TrackNumber".to_string())?;
    if first == 0 {
        return Err("Block TrackNumber VINT cannot start with zero".to_string());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > max_len || offset.checked_add(len).is_none_or(|end| end > input.len()) {
        return Err("invalid or truncated Block TrackNumber".to_string());
    }
    let marker = 1u8 << (8 - len);
    let mut value = u64::from(first & (marker - 1));
    for byte in &input[offset + 1..offset + len] {
        value = (value << 8) | u64::from(*byte);
    }
    Ok((value, len))
}

fn append_uint_element(output: &mut Vec<u8>, id: u64, value: u64) -> Result<(), String> {
    let mut bytes = value.to_be_bytes().to_vec();
    while bytes.len() > 1 && bytes[0] == 0 {
        bytes.remove(0);
    }
    append_element(output, id, &bytes)
}

fn append_string_element(output: &mut Vec<u8>, id: u64, value: &str) -> Result<(), String> {
    append_element(output, id, value.as_bytes())
}

fn append_float_element(output: &mut Vec<u8>, id: u64, value: f64) -> Result<(), String> {
    append_element(output, id, &value.to_be_bytes())
}

fn append_element(output: &mut Vec<u8>, id: u64, payload: &[u8]) -> Result<(), String> {
    output.extend_from_slice(&id_bytes(id)?);
    output.extend_from_slice(&encode_size(payload.len())?);
    output.extend_from_slice(payload);
    Ok(())
}

fn make_element(id: u64, payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::with_capacity(payload.len().saturating_add(12));
    append_element(&mut output, id, payload)?;
    Ok(output)
}

fn id_bytes(id: u64) -> Result<Vec<u8>, String> {
    let width = if id <= 0xFF {
        1
    } else if id <= 0xFFFF {
        2
    } else if id <= 0xFF_FFFF {
        3
    } else if id <= 0xFFFF_FFFF {
        4
    } else {
        return Err("EBML IDs may be at most 4 bytes".to_string());
    };
    let bytes = id.to_be_bytes();
    Ok(bytes[8 - width..].to_vec())
}

fn encode_size(size: usize) -> Result<Vec<u8>, String> {
    let size = u64::try_from(size).map_err(|_| "EBML payload is too large".to_string())?;
    let mut width = 1usize;
    while width <= 8 && size >= (1u64 << (7 * width)) - 1 {
        width += 1;
    }
    if width > 8 {
        return Err("EBML payload is too large".to_string());
    }
    encode_vint(size, width)
}

fn encode_vint(value: u64, width: usize) -> Result<Vec<u8>, String> {
    if width == 0 || width > 8 || value >= (1u64 << (7 * width)) - 1 {
        return Err("VINT value does not fit its encoding".to_string());
    }
    let raw = (1u64 << (7 * width)) | value;
    let bytes = raw.to_be_bytes();
    Ok(bytes[8 - width..].to_vec())
}

fn append_simple_block(
    cluster: &mut Vec<u8>,
    track: u64,
    relative: i16,
    flags: u8,
    payload: &[u8],
) -> Result<(), String> {
    let mut block = encode_vint(track, vint_width(track)?)?;
    block.extend_from_slice(&relative.to_be_bytes());
    block.push(flags);
    block.extend_from_slice(payload);
    append_element(cluster, SIMPLE_BLOCK, &block)
}

fn vint_width(value: u64) -> Result<usize, String> {
    if value == 0 {
        return Err("track number must be positive".to_string());
    }
    for width in 1..=8 {
        if value < (1u64 << (7 * width)) - 1 {
            return Ok(width);
        }
    }
    Err("track number is too large for a Block".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp8_keyframe(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0x30, 0, 0, 0x9D, 0x01, 0x2A];
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.push(0);
        bytes
    }

    fn vp8_interframe() -> Vec<u8> {
        vec![0x31, 0, 0, 0]
    }

    fn media(frames: usize) -> Media {
        let mut video = vec![Packet {
            bytes: vp8_keyframe(320, 240),
            keyframe: true,
        }];
        video.extend((1..frames).map(|_| Packet {
            bytes: vp8_interframe(),
            keyframe: false,
        }));
        Media {
            width: 320,
            height: 240,
            video,
            audio: (0..frames * SAMPLES_PER_FRAME).map(|n| n as i16).collect(),
        }
    }

    #[test]
    fn round_trip_preserves_packets_and_pcm() {
        let original = media(3);
        let bytes = write(&original).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn rejects_truncated_and_non_matroska_input() {
        assert!(read(&[0x1A, 0x45]).unwrap_err().contains("truncated"));
        let mut bytes = write(&media(1)).unwrap();
        let doc_type = bytes
            .windows(8)
            .position(|window| window == b"matroska")
            .unwrap();
        bytes[doc_type..doc_type + 8].copy_from_slice(b"webm    ");
        assert!(read(&bytes).unwrap_err().contains("DocType"));
    }

    #[test]
    fn accepts_contiguous_pcm_packets_rounded_to_the_same_tick() {
        let original = media(1);
        let bytes = write(&original).unwrap();
        let mut cursor = 0;
        next_element(&bytes, &mut cursor, bytes.len()).unwrap();
        let mut file = bytes[..cursor].to_vec();
        let body = next_element(&bytes, &mut cursor, bytes.len()).unwrap().data;
        let mut cursor = 0;
        next_element(body, &mut cursor, body.len()).unwrap(); // Info
        next_element(body, &mut cursor, body.len()).unwrap(); // Tracks
        let mut segment = body[..cursor].to_vec();
        let mut cluster = Vec::new();
        append_uint_element(&mut cluster, TIMECODE, 0).unwrap();
        append_simple_block(&mut cluster, 1, 0, 0x80, &original.video[0].bytes).unwrap();
        let audio = original
            .audio
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        append_simple_block(&mut cluster, 2, 0, 0x80, &audio[..2]).unwrap();
        append_simple_block(&mut cluster, 2, 0, 0x80, &audio[2..]).unwrap();
        append_element(&mut segment, CLUSTER, &cluster).unwrap();
        append_element(&mut file, SEGMENT, &segment).unwrap();
        assert_eq!(read(&file).unwrap(), original);
    }

    #[test]
    fn rejects_wrong_audio_duration() {
        let mut invalid = media(2);
        invalid.audio.pop();
        assert!(write(&invalid).unwrap_err().contains("require 3200"));
    }

    #[test]
    fn rejects_invisible_alt_ref_frame() {
        let mut invalid = media(1);
        invalid.video[0].bytes[0] &= !0x10;
        assert!(write(&invalid).unwrap_err().contains("alt-ref"));
    }

    #[test]
    fn rejects_laced_block() {
        let mut bytes = write(&media(1)).unwrap();
        // The audio SimpleBlock follows the video SimpleBlock. Find the two
        // track-2 blocks in this small fixture and set its Xiph-lacing bits.
        let block_header = bytes
            .windows(4)
            .position(|window| window == [0x82, 0, 0, 0x80])
            .unwrap();
        bytes[block_header + 3] |= 0x02;
        assert!(read(&bytes).unwrap_err().contains("laced"));
    }
}
