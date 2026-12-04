# Roadmap

## MVP1 · one editable cut and a verified export

Use two source clips on one timeline. Load, scrub, trim or split, reorder and export in the browser. The demo cuts into a VP8 interval that depends on an earlier keyframe. The exported file must contain A30–A119 followed by B0–B29. An independent decoder checks the 120 frames, their position and all 192,000 audio samples.

## Next · saved projects and playback

Persist an edit list with source file identities. Reopen a project and show when a clip has changed or is missing. Add undo and redo, buffered playback and audio preview. Use the same planned frame and sample ranges for playback and export.

## Expand · a reusable media toolkit

Move long-running decoding and encoding to a worker and bound both the frame queue and memory use. Add a native CLI for metadata inspection, cut planning and export using the Rust core. Introduce a second format only after checking the container timeline, codec-delay handling and cross-browser import/export for that format. Add support for variable frame rates and mixed audio sources using rational source timestamps.

For compatible video, classify segments by whether their packets can be copied intact. Re-encode cut boundaries and composed frames, then verify the resulting file with an independent decoder. Compare speed, peak memory and headless binary size against a pinned FFmpeg build on equivalent cuts at a matched quality target.

## Grow · multitrack browser editor

Add stacked video and separate audio tracks, transitions, title overlays, captions and a mixer. Test hour-long edits with mixed frame rates, arbitrary seeks and audio recorded separately. The final exported frame and sample must land at the planned position. Compare repeated preview and export traces from the same saved project.
