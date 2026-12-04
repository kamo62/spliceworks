#!/usr/bin/env python3
"""Generate SpliceWorks' original synthetic VP8 + PCM demo clips."""

from math import isqrt
from pathlib import Path
import struct
import subprocess
import tempfile

WIDTH = 320
HEIGHT = 180
FPS = 30
SAMPLE_RATE = 48_000
SAMPLES_PER_FRAME = SAMPLE_RATE // FPS
FIXTURES = Path(__file__).resolve().parents[1] / "fixtures"

# Sky, distant hills, foreground, and sun colours for the three shots.
RED = ((174, 48, 54), (139, 35, 59), (103, 25, 44), (255, 173, 112))
GREEN = ((35, 126, 91), (28, 106, 75), (20, 77, 56), (232, 244, 155))
BLUE = ((49, 101, 185), (38, 81, 163), (26, 59, 126), (172, 230, 250))


def draw_frame(clip, index):
    if clip == "b":
        sky, hills, ground, sun = BLUE
    elif index < 30:
        sky, hills, ground, sun = RED
    else:
        sky, hills, ground, sun = GREEN
    pixels = bytearray(bytes(sky) * (WIDTH * HEIGHT))

    def paint_row(x, y, width, colour):
        start = (y * WIDTH + x) * 3
        pixels[start : start + width * 3] = bytes(colour) * width

    def rectangle(x, y, width, height, colour):
        for row in range(y, y + height):
            paint_row(x, row, width, colour)

    sun_x = 52 + index * 2 % 216
    sun_y = 42 + index // 8
    for dy in range(-18, 19):
        radius = isqrt(18 * 18 - dy * dy)
        paint_row(sun_x - radius, sun_y + dy, 2 * radius + 1, sun)

    for x in range(0, WIDTH, 8):
        distant_y = 83 + abs((x + index) % 128 - 64) // 3
        near_y = 115 + abs((x - index) % 160 - 80) // 5
        rectangle(x, distant_y, 8, HEIGHT - distant_y, hills)
        rectangle(x, near_y, 8, HEIGHT - near_y, ground)

    rectangle(43, 142, 228, 24, (29, 33, 41))
    bits = [1, int(clip == "b"), *(index >> shift & 1 for shift in range(6, -1, -1)), 0]
    for cell, bit in enumerate(bits):
        level = 248 if bit else 8
        rectangle(50 + cell * 22, 146, 16, 16, (level, level, level))
    return pixels


def make_audio_frame(clip, index):
    # Integer triangle waves with distinct periods and frame-specific gain.
    if clip == "b":
        period = 73
    elif index < 30:
        period = 157
    else:
        period = 109
    amplitude = 3500 + index * 16
    start = index * SAMPLES_PER_FRAME
    samples = []
    for position in range(start, start + SAMPLES_PER_FRAME):
        phase = position % period
        triangle = period - 2 * abs(2 * phase - period)
        samples.append(amplitude * triangle // period)
    return struct.pack(f"<{SAMPLES_PER_FRAME}h", *samples)


def make_clip(clip, frame_count, temporary):
    video_path = temporary / "video.rgb"
    audio_path = temporary / "audio.pcm"
    with video_path.open("wb") as video, audio_path.open("wb") as audio:
        for index in range(frame_count):
            video.write(draw_frame(clip, index))
            audio.write(make_audio_frame(clip, index))

    output_path = FIXTURES / f"clip-{clip}.mkv"
    subprocess.run(
        [
            "ffmpeg", "-v", "error", "-nostdin", "-y",
            "-f", "rawvideo", "-pixel_format", "rgb24",
            "-video_size", f"{WIDTH}x{HEIGHT}", "-framerate", str(FPS), "-i", video_path,
            "-f", "s16le", "-ar", str(SAMPLE_RATE), "-ac", "1", "-i", audio_path,
            "-c:v", "libvpx", "-pix_fmt", "yuv420p", "-threads:v", "1",
            "-crf", "16", "-b:v", "0", "-g", "60", "-keyint_min", "60",
            "-auto-alt-ref", "0", "-lag-in-frames", "0",
            "-c:a", "pcm_s16le", "-bitexact", output_path,
        ],
        check=True,
    )
    print(output_path.relative_to(FIXTURES.parent))


def main():
    FIXTURES.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as directory:
        temporary = Path(directory)
        make_clip("a", 120, temporary)
        make_clip("b", 60, temporary)


if __name__ == "__main__":
    main()
