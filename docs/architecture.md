# Editor and media engine

The engine implements the bounded Matroska profile SpliceWorks uses. It reads EBML elements, resolves the two media tracks, indexes the compressed VP8 packets and reads PCM samples. It checks that video packets follow the constant frame grid and that the audio starts at the same origin and stays contiguous. The supported profile only includes visible VP8 frames and unencrypted, unlaced media. [Matroska elements](https://www.matroska.org/technical/elements.html) · [Codec mappings](https://www.matroska.org/technical/codec_specs.html)

`src/lib.rs` keeps source metadata, ordered edit ranges and the export in Rust. The frontend calls it through a small WebAssembly interface in `web/media.js`. JavaScript handles file input, WebCodecs, the canvas and the downloaded file. The engine builds and tests natively as well as compiling to WebAssembly. [WebCodecs](https://www.w3.org/TR/webcodecs/) · [VP8 registration](https://www.w3.org/TR/webcodecs-vp8-codec-registration/)

## Frame and sample rules

A timeline segment uses zero-based source frames with an inclusive in point and exclusive out point. The output position of a segment is the sum of all preceding segment lengths. A frame inside that segment maps to exactly one source frame. Adjacent segments can repeat or omit source frames when the edit calls for it.

Frame timestamps are derived from the frame index divided by 30. The WebCodecs wrapper converts that fraction to integer microseconds for each frame. The Matroska writer uses the file's millisecond timestamp grid. Each video frame corresponds to exactly 1,600 mono audio samples. Rust takes sample boundaries directly from the source frame indexes, so a cut can fall in the middle of a PCM packet without shifting audio.

## From import to export

1. The browser sends the local file bytes to Rust. Rust accepts two clips at most and validates ranges and matching dimensions when it compiles the timeline.
2. When you scrub, Rust resolves the source and the closest keyframe at or before the requested frame. WebCodecs decodes from that keyframe. The canvas shows the selected frame.
3. For export, the browser decodes each selected range with the same dependency rule and forwards only the chosen frames to the encoder. The Rust plan gives each encoded frame its output position and selects the corresponding PCM samples.
4. Rust writes a standalone Matroska file with newly encoded video and the selected audio samples. The browser offers it as a download. Verification decodes the result independently.

## Known limits

MVP1 keeps short inputs and the export in memory. It has one video track, source audio and frame-by-frame preview. Projects live in the open tab. The built-in server, fixture generator and verification scripts run with Python 3. The fixtures are original generated pictures and tones with no external media assets.
