mod matroska;

use matroska::{Media, Packet};
use std::{cell::RefCell, ops::Range};

const SAMPLES_PER_FRAME: usize = 1_600;
const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_OUTPUT_FRAMES: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    source: usize,
    start: usize,
    end: usize,
    output_start: usize,
    decode_start: usize,
}

#[derive(Default)]
struct Plan {
    width: u32,
    height: u32,
    frame_count: usize,
    segments: Vec<Segment>,
}

impl Plan {
    fn from_ranges(clips: &[Media], bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty()
            || !bytes.len().is_multiple_of(12)
            || bytes.len() / 12 > MAX_OUTPUT_FRAMES
        {
            return Err("Add at least one valid range to the timeline.".into());
        }
        let mut plan = Self::default();
        for range in bytes.chunks_exact(12) {
            let source = read_u32(&range[0..4]);
            let start = read_u32(&range[4..8]);
            let end = read_u32(&range[8..12]);
            let clip = clips.get(source).ok_or("Choose an imported source.")?;
            if start >= end || end > clip.video.len() {
                return Err("The in frame must be before the exclusive out frame.".into());
            }
            if plan.segments.is_empty() {
                (plan.width, plan.height) = (clip.width, clip.height);
            }
            if (plan.width, plan.height) != (clip.width, clip.height) {
                return Err("All clips on the timeline must have the same dimensions.".into());
            }
            plan.segments.push(Segment {
                source,
                start,
                end,
                output_start: plan.frame_count,
                decode_start: keyframe_at_or_before(clip, start),
            });
            plan.frame_count += end - start;
            if plan.frame_count > MAX_OUTPUT_FRAMES {
                return Err("Shorten the timeline to 600 frames or fewer.".into());
            }
        }
        Ok(plan)
    }

    fn source_frame(&self, index: usize) -> Option<(usize, usize)> {
        if index >= self.frame_count {
            return None;
        }
        let segment = self
            .segments
            .iter()
            .rev()
            .find(|entry| entry.output_start <= index)?;
        Some((segment.source, segment.start + index - segment.output_start))
    }

    fn audio(&self, clips: &[Media]) -> Vec<i16> {
        let mut audio = Vec::with_capacity(self.frame_count * SAMPLES_PER_FRAME);
        for segment in &self.segments {
            let samples: Range<usize> =
                segment.start * SAMPLES_PER_FRAME..segment.end * SAMPLES_PER_FRAME;
            audio.extend_from_slice(&clips[segment.source].audio[samples]);
        }
        audio
    }
}

fn keyframe_at_or_before(clip: &Media, frame: usize) -> usize {
    clip.video[..=frame]
        .iter()
        .rposition(|packet| packet.keyframe)
        .unwrap_or(0)
}

fn read_u32(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes.try_into().unwrap()) as usize
}

#[derive(Default)]
struct Engine {
    buffer: Vec<u8>,
    clips: Vec<Media>,
    plan: Plan,
    encoded: Vec<Packet>,
    output: Vec<u8>,
    error: String,
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
}

fn engine<T>(run: impl FnOnce(&mut Engine) -> T) -> T {
    ENGINE.with(|state| run(&mut state.borrow_mut()))
}

fn checked(run: impl FnOnce(&mut Engine) -> Result<i32, String>) -> i32 {
    engine(|state| match run(state) {
        Ok(value) => value,
        Err(error) => {
            state.error = error;
            -1
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn clear() {
    engine(|state| *state = Engine::default());
}

#[unsafe(no_mangle)]
pub extern "C" fn input_ptr(size: usize) -> *mut u8 {
    if size > MAX_INPUT_BYTES {
        return std::ptr::null_mut();
    }
    engine(|state| {
        state.buffer.resize(size, 0);
        state.buffer.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_clip() -> i32 {
    checked(|state| {
        if state.clips.len() == 2 {
            return Err("Only two source files can be open at a time.".into());
        }
        let media = matroska::read(&state.buffer)?;
        let source_id = state.clips.len();
        state.clips.push(media);
        Ok(source_id as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn clip_info(source: usize, field: usize) -> usize {
    engine(|state| {
        let Some(clip) = state.clips.get(source) else {
            return 0;
        };
        match field {
            0 => clip.width as usize,
            1 => clip.height as usize,
            2 => clip.video.len(),
            _ => 0,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn build_plan() -> i32 {
    checked(|state| {
        state.plan = Plan::default();
        state.plan = Plan::from_ranges(&state.clips, &state.buffer)?;
        Ok(state.plan.frame_count as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn segment_info(index: usize, field: usize) -> usize {
    engine(|state| {
        let Some(segment) = state.plan.segments.get(index) else {
            return 0;
        };
        match field {
            0 => segment.output_start,
            1 => segment.decode_start,
            _ => 0,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn seek_info(output_frame: usize, field: usize) -> i32 {
    checked(|state| {
        let (source, frame) = state
            .plan
            .source_frame(output_frame)
            .ok_or("The playhead is outside the timeline.")?;
        Ok(match field {
            0 => source,
            1 => frame,
            2 => keyframe_at_or_before(&state.clips[source], frame),
            _ => return Err("Unsupported seek field.".into()),
        } as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn packet_info(source: usize, index: usize, field: usize) -> usize {
    engine(|state| {
        let Some(packet) = state
            .clips
            .get(source)
            .and_then(|clip| clip.video.get(index))
        else {
            return 0;
        };
        match field {
            0 => packet.bytes.as_ptr() as usize,
            1 => packet.bytes.len(),
            2 => packet.keyframe as usize,
            _ => 0,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn begin_export() {
    engine(|state| {
        state.encoded.clear();
        state.output.clear();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn append_encoded_frame(frame: usize, keyframe: bool) -> i32 {
    checked(|state| {
        if frame != state.encoded.len() || frame >= state.plan.frame_count {
            return Err("The encoder returned a frame out of sequence.".into());
        }
        if state.buffer.is_empty() || (frame == 0 && !keyframe) {
            return Err("The encoder returned an invalid VP8 packet.".into());
        }
        state.encoded.push(Packet {
            bytes: state.buffer.clone(),
            keyframe,
        });
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn finish_export() -> i32 {
    checked(|state| {
        if state.plan.frame_count == 0 || state.encoded.len() != state.plan.frame_count {
            return Err("The encoder did not return every frame on the timeline.".into());
        }
        let result = Media {
            width: state.plan.width,
            height: state.plan.height,
            video: std::mem::take(&mut state.encoded),
            audio: state.plan.audio(&state.clips),
        };
        state.output = matroska::write(&result)?;
        Ok(state.output.len() as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    engine(|state| state.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_ptr() -> *const u8 {
    engine(|state| state.error.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_len() -> usize {
    engine(|state| state.error.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(marker: i16) -> Media {
        Media {
            width: 320,
            height: 180,
            video: (0..4)
                .map(|frame| Packet {
                    bytes: Vec::new(),
                    keyframe: frame % 2 == 0,
                })
                .collect(),
            audio: (0..4)
                .flat_map(|frame| vec![marker + frame; SAMPLES_PER_FRAME])
                .collect(),
        }
    }

    fn ranges(values: &[[u32; 3]]) -> Vec<u8> {
        values
            .iter()
            .flatten()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn preview_and_audio_follow_trimmed_and_reordered_spans() {
        let clips = [clip(10), clip(20)];
        let plan = Plan::from_ranges(&clips, &ranges(&[[1, 1, 3], [0, 3, 4]])).unwrap();
        assert_eq!(plan.frame_count, 3);
        assert_eq!(plan.source_frame(0), Some((1, 1)));
        assert_eq!(plan.source_frame(1), Some((1, 2)));
        assert_eq!(plan.source_frame(2), Some((0, 3)));
        assert_eq!(plan.source_frame(3), None);
        assert_eq!(plan.segments[0].decode_start, 0);
        assert_eq!(plan.segments[1].decode_start, 2);
        let audio = plan.audio(&clips);
        assert_eq!(audio.len(), 3 * SAMPLES_PER_FRAME);
        assert_eq!(audio[SAMPLES_PER_FRAME - 1], 21);
        assert_eq!(audio[SAMPLES_PER_FRAME], 22);
        assert_eq!(audio[2 * SAMPLES_PER_FRAME], 13);
    }

    #[test]
    fn rejects_an_out_of_bounds_or_empty_range() {
        let clips = [clip(10)];
        for range in [[0, 1, 5], [0, 2, 2], [1, 1, 2]] {
            assert!(Plan::from_ranges(&clips, &ranges(&[range])).is_err());
        }
    }
}
