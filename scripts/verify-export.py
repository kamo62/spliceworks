#!/usr/bin/env python3
"""Verify a SpliceWorks demo export against the frame and PCM cut plan."""

import argparse
from fractions import Fraction
import json
from pathlib import Path
import subprocess
import sys

FIXTURES = Path(__file__).resolve().parents[1] / "fixtures"
WIDTH = 320
HEIGHT = 180
FPS = 30
SAMPLE_RATE = 48_000
TOLERANCE = Fraction(1, 1000)
SAMPLE_BYTES = 2
CUTS = (("A", 30, 120), ("B", 0, 30))


def require(condition, message):
    if not condition:
        raise ValueError(message)


def probe(path, *options):
    return json.loads(subprocess.check_output(
        ["ffprobe", "-v", "error", "-of", "json", *options, path]
    ))


def decode(path, stream, *options):
    return subprocess.check_output(
        ["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-map", stream, *options, "pipe:1"]
    )


def verify_timestamp(frame, expected, label):
    timestamp = frame.get("best_effort_timestamp_time")
    require(timestamp is not None, f"{label} has no timestamp")
    actual = Fraction(timestamp)
    require(
        abs(actual - expected) <= TOLERANCE,
        f"{label} timestamp {float(actual):.6f}s, expected {float(expected):.6f}s (±1ms)",
    )


def read_frame_id(pixels, number):
    bits = []
    for cell in range(10):
        x = 56 + cell * 22
        level = sum(pixels[y * WIDTH + x + dx] for y in range(152, 156) for dx in range(4)) / 16
        require(level <= 60 or level >= 195, f"frame {number} has an unreadable marker")
        bits.append("1" if level >= 195 else "0")
    require(bits[0] == "1" and bits[-1] == "0", f"frame {number} has an invalid marker border")
    clip = "B" if bits[1] == "1" else "A"
    return clip, int("".join(bits[2:9]), 2)


def verify_video(path):
    expected = [(clip, index) for clip, start, end in CUTS for index in range(start, end)]
    frames = probe(
        path, "-select_streams", "v:0", "-show_frames",
        "-show_entries", "frame=best_effort_timestamp_time",
    ).get("frames", [])
    require(len(frames) == len(expected), f"expected {len(expected)} video frames, got {len(frames)}")

    pixels = memoryview(decode(path, "0:v:0", "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo"))
    frame_size = WIDTH * HEIGHT
    require(len(pixels) == len(expected) * frame_size, "decoded video size differs from frame metadata")
    for number, (clip, index) in enumerate(expected):
        verify_timestamp(frames[number], Fraction(number, FPS), f"video frame {number}")
        start = number * frame_size
        found_clip, found_index = read_frame_id(pixels[start : start + frame_size], number)
        require(
            (found_clip, found_index) == (clip, index),
            f"video frame {number} is {found_clip}{found_index}, expected {clip}{index}",
        )


def decode_pcm(path):
    return decode(path, "0:a:0", "-c:a", "pcm_s16le", "-f", "s16le")


def verify_audio(path):
    sample_count = 0
    frames = probe(
        path, "-select_streams", "a:0", "-show_frames",
        "-show_entries", "frame=best_effort_timestamp_time,nb_samples",
    ).get("frames", [])
    for number, frame in enumerate(frames):
        verify_timestamp(frame, Fraction(sample_count, SAMPLE_RATE), f"audio frame {number}")
        sample_count += frame["nb_samples"]
    require(sample_count == 192_000, f"expected 192000 mono PCM samples, got {sample_count}")

    expected = bytearray()
    frame_size = SAMPLE_RATE // FPS * SAMPLE_BYTES
    for clip, start, end in CUTS:
        source = decode_pcm(FIXTURES / f"clip-{clip.lower()}.mkv")
        expected.extend(source[start * frame_size : end * frame_size])
    require(len(expected) == sample_count * SAMPLE_BYTES, "fixture PCM does not cover the expected cut")
    actual = decode_pcm(path)
    require(len(actual) == len(expected), "decoded PCM size differs from frame metadata")
    if actual != expected:
        offset = next(i for i, (found, wanted) in enumerate(zip(actual, expected)) if found != wanted)
        raise ValueError(f"PCM first differs from the fixture cut at sample {offset // SAMPLE_BYTES}")


def verify_export(path):
    metadata = probe(path, "-show_streams", "-show_format")
    require("matroska" in metadata["format"]["format_name"].split(","), "expected a Matroska export")
    streams = metadata["streams"]
    video = [stream for stream in streams if stream["codec_type"] == "video"]
    audio = [stream for stream in streams if stream["codec_type"] == "audio"]
    require(len(video) == 1 and len(audio) == 1, "expected one video and one audio track")
    require(video[0]["codec_name"] == "vp8", "expected VP8 video")
    require((video[0]["width"], video[0]["height"]) == (WIDTH, HEIGHT), "expected 320×180 video")
    require(audio[0]["codec_name"] == "pcm_s16le", "expected little-endian signed 16-bit PCM audio")
    require(audio[0]["sample_rate"] == str(SAMPLE_RATE) and audio[0]["channels"] == 1, "expected mono 48 kHz audio")
    verify_video(path)
    verify_audio(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", type=Path, help="path to the exported Matroska file")
    args = parser.parse_args()
    try:
        verify_export(args.export.resolve())
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print("PASS: 120 frames (A30–A119, B0–B29), 30 fps, 192000 exact mono PCM samples, 4 seconds")
    return 0


if __name__ == "__main__":
    sys.exit(main())
