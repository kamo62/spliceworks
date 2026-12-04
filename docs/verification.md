# Verify the MVP 1 demo export

Run the app using the README, then load it in a browser. Python 3, FFmpeg and ffprobe are needed for the checks below. Fixture generation also needs an FFmpeg build with the `libvpx` encoder. The checked-in clips and verification scripts can be used without an internet connection.

1. Click **Load demo**. The demo should show the green section of clip A, followed by the blue section of clip B.
2. Click **Export** and save the downloaded Matroska file.
3. Run the checker from the repository root, using the path to the downloaded file.

```sh
python3 scripts/verify-export.py /path/to/export.mkv
```

The export starts on green, switches to blue at 3 seconds and ends at 4 seconds. The red first second of clip A is excluded. Source frame A30 is an interframe, so the editor must decode earlier frames to get to it.

| Output range | Original video frames, zero-indexed | Output PCM samples, zero-indexed |
| --- | --- | --- |
| 0 to 3 seconds | A30 through A119 | 0 through 143999 |
| 3 to 4 seconds | B0 through B29 | 144000 through 191999 |

The checker reads a black-and-white marker from every decoded VP8 frame and verifies all 120 frame IDs in order. It checks the video timestamps against a 30 fps timeline and the audio timestamps against the cumulative PCM sample count, both with a 1 ms tolerance for Matroska timestamp rounding. It compares all 192,000 mono 48 kHz samples byte for byte with the ranges decoded from the original clips. This check covers the defined demo cut.

## Regenerate the demo clips

```sh
python3 scripts/make-fixtures.py
```

The generator draws 320 × 180 frames and synthesises audio using integer arithmetic. Clip A contains 120 frames, with a red shot through frame 29 and a green shot from frame 30. Clip B contains 60 blue frames. Both clips use 30 fps VP8 video, mono signed 16-bit little-endian PCM at 48 kHz and Matroska. The generator sets keyframes 60 frames apart and disables alternate reference frames. Encoded bytes may vary between FFmpeg or libvpx versions.

Confirm that clip A has keyframes at frame 0 and frame 60.

```sh
ffprobe -v error -select_streams v:0 -show_entries frame=key_frame \
  -of csv=p=0 fixtures/clip-a.mkv | awk '$1 == 1 { print NR - 1 }'
```

## Check the verifier independently

Create a known-good cut with FFmpeg and verify it. Use a temporary directory for the reference and the deliberately wrong export.

```sh
proof_dir=$(mktemp -d)
ffmpeg -v error -i fixtures/clip-a.mkv -i fixtures/clip-b.mkv \
  -filter_complex '
    [0:v]trim=start_frame=30:end_frame=120,setpts=N/30/TB[av];
    [0:a]atrim=start_sample=48000:end_sample=192000,asetpts=N/SR/TB[aa];
    [1:v]trim=start_frame=0:end_frame=30,setpts=N/30/TB[bv];
    [1:a]atrim=start_sample=0:end_sample=48000,asetpts=N/SR/TB[ba];
    [av][aa][bv][ba]concat=n=2:v=1:a=1[v][a]
  ' \
  -map '[v]' -map '[a]' -fps_mode passthrough \
  -c:v libvpx -threads:v 1 -crf 30 -b:v 0 -auto-alt-ref 0 -c:a pcm_s16le "$proof_dir/reference.mkv"
python3 scripts/verify-export.py "$proof_dir/reference.mkv"
```

The [reference frame MD5s](../fixtures/libvpx-reference.framemd5) cover all 120 decoded YUV420P video frames from this cut. They were generated with FFmpeg 9.0.2 and libvpx 1.17.0. Regenerate the manifest from the same reference build and compare it with the committed file.

```sh
ffmpeg -v error -c:v libvpx -threads:v 1 -i "$proof_dir/reference.mkv" \
  -map 0:v:0 -fps_mode passthrough -pix_fmt yuv420p -fflags +bitexact \
  -f framemd5 "$proof_dir/libvpx-reference.framemd5"
cmp fixtures/libvpx-reference.framemd5 "$proof_dir/libvpx-reference.framemd5"
```

Use the frame-ID and PCM checker for browser exports. WebCodecs can produce different decoded pixels from the libvpx reference while preserving the same edit.

Remuxing all of clip A gives a four-second file with the right frame and sample counts but the wrong content. The checker should exit with status 1 and report `video frame 0 is A0, expected A30`.

```sh
ffmpeg -v error -i fixtures/clip-a.mkv -c copy "$proof_dir/wrong.mkv"
python3 scripts/verify-export.py "$proof_dir/wrong.mkv"
```
