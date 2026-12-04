# SpliceWorks

SpliceWorks is a local browser video editor with a reusable Rust media engine. Open two clips, trim them to specific frames, move them on a single timeline and download a new video. The engine uses the same frame and sample ranges for preview and export, including when a cut lands between keyframes.

The longer goal is a small alternative to FFmpeg for common editing operations. The browser is the first editor for that engine. [Roadmap](docs/roadmap.md)

## Run MVP1

Install Rust with Cargo and Python 3, then add the WebAssembly target. The project has no Cargo or npm dependencies.

```sh
rustup target add wasm32-unknown-unknown
sh scripts/start.sh
```

Open [localhost:4173](http://127.0.0.1:4173/) in Chromium with WebCodecs support. Load the demo and scrub across the join at 3 seconds. Use the timeline to split, trim or reorder clips. Export downloads an MKV. The first preview frame comes from the middle of clip A's first keyframe interval.

Your footage is read and processed on your device. The Python server serves the editor, the WebAssembly build and the included demo files on loopback.

## Supported media

- Matroska with one constant-rate 30 fps VP8 video track and one mono 48 kHz signed 16-bit PCM track.
- Up to two source files, 32 MiB and 300 frames per file, with dimensions up to 640 × 360. Clips on the same timeline need matching dimensions.
- Up to 600 frames in one export. Video is re-encoded with WebCodecs. PCM sample ranges are copied into the new container.
- The editor previews individual frames as you move the playhead. Use a player that supports VP8 and PCM Matroska to watch the exported clip with audio.

For other footage, this optional FFmpeg command prepares the first four seconds of a clip that has audio. Use it on a source at least four seconds long.

```sh
ffmpeg -i input.mp4 -map 0:v:0 -map 0:a:0 -t 4 \
  -vf 'fps=30,scale=640:360:force_original_aspect_ratio=decrease:force_divisible_by=2,pad=640:360:(ow-iw)/2:(oh-ih)/2,setsar=1' \
  -af 'aresample=48000:async=1:first_pts=0,apad' \
  -c:v libvpx -auto-alt-ref 0 -g 60 -pix_fmt yuv420p -ac 1 -c:a pcm_s16le clip.mkv
```

## Documentation

- [Architecture and supported profile](docs/architecture.md) explains file handling, frame arithmetic, decoding and export.
- [Verification](docs/verification.md) shows how to regenerate the synthetic fixtures and check every exported frame and audio sample with an independent decoder.
- [Roadmap](docs/roadmap.md) covers the work after the two-clip MVP.

Run the Rust tests with `cargo test --locked --offline`. The export verifier uses Python 3, FFmpeg and ffprobe. FFmpeg is a separate verification tool.

SpliceWorks and its generated demo fixtures are released under the [MIT Licence](LICENSE).
