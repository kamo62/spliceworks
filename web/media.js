const FPS = 30;
const MAX_CLIP_BYTES = 32 * 1024 * 1024;
const atFrame = (index) => Math.floor(index * 1_000_000 / FPS);

export async function createMediaEngine() {
  if (!globalThis.VideoDecoder || !globalThis.VideoEncoder) {
    throw new Error("Open SpliceWorks in a Chromium browser with WebCodecs on localhost.");
  }

  const module = await WebAssembly.instantiateStreaming(fetch("./spliceworks.wasm"));
  const wasm = module.instance.exports;
  const sources = [];
  const textDecoder = new TextDecoder();
  const read = (pointer, length) => new Uint8Array(wasm.memory.buffer, pointer, length);

  function check(result) {
    if (result < 0) {
      throw new Error(textDecoder.decode(read(wasm.error_ptr(), wasm.error_len())));
    }
    return result;
  }

  function sendBytes(bytes) {
    if (bytes.length > MAX_CLIP_BYTES || bytes.length === 0) {
      throw new Error("Choose a non-empty clip up to 32 MiB.");
    }
    const pointer = wasm.input_ptr(bytes.length);
    if (!pointer) throw new Error("The media buffer is too large.");
    read(pointer, bytes.length).set(bytes);
  }

  function plan(spans) {
    if (!spans.length || spans.length > 600) {
      throw new Error("Add between 1 and 600 segments to the timeline.");
    }
    const buffer = new DataView(new ArrayBuffer(spans.length * 12));
    for (const [index, span] of spans.entries()) {
      const fields = [span.sourceId, span.start, span.end];
      if (fields.some((value) => !Number.isSafeInteger(value) || value < 0 || value > 600)) {
        throw new Error("Use whole frames within the source when editing a segment.");
      }
      fields.forEach((value, field) => buffer.setUint32(index * 12 + field * 4, value, true));
    }
    sendBytes(new Uint8Array(buffer.buffer));
    const frameCount = check(wasm.build_plan());
    const { width, height } = sources[spans[0].sourceId];
    return {
      width, height, frameCount,
      segments: spans.map(({ sourceId, start, end }, index) => ({
        sourceId, start, end,
        outputStart: wasm.segment_info(index, 0),
        decodeStart: wasm.segment_info(index, 1),
      })),
    };
  }

  async function decodeRange(sourceId, start, end, onFrame) {
    const { width, height } = sources[sourceId];
    const config = { codec: "vp8", codedWidth: width, codedHeight: height };
    let error;
    const decoder = new VideoDecoder({
      output(frame) {
        try {
          if (!error) onFrame(frame);
        } catch (failure) {
          error = failure;
        } finally {
          frame.close();
        }
      },
      error(failure) { error = failure; },
    });

    try {
      if (!(await VideoDecoder.isConfigSupported(config)).supported) {
        throw new Error("This browser cannot decode the VP8 source.");
      }
      decoder.configure(config);
      for (let index = start; index < end; index++) {
        if (error) throw error;
        const pointer = wasm.packet_info(sourceId, index, 0);
        const length = wasm.packet_info(sourceId, index, 1);
        if (!pointer || length === 0) throw new Error("A source video packet is missing.");
        decoder.decode(new EncodedVideoChunk({
          type: wasm.packet_info(sourceId, index, 2) ? "key" : "delta",
          timestamp: atFrame(index),
          duration: atFrame(index + 1) - atFrame(index),
          data: read(pointer, length),
        }));
      }
      await decoder.flush();
      if (error) throw error;
    } finally {
      if (decoder.state !== "closed") decoder.close();
    }
  }

  return {
    async importClip(file) {
      if (file.size > MAX_CLIP_BYTES || sources.length >= 2) {
        throw new Error("Open at most two source clips up to 32 MiB each.");
      }
      sendBytes(new Uint8Array(await file.arrayBuffer()));
      const id = check(wasm.load_clip());
      const clip = {
        id, name: file.name,
        width: wasm.clip_info(id, 0),
        height: wasm.clip_info(id, 1),
        frameCount: wasm.clip_info(id, 2),
      };
      sources[id] = clip;
      return clip;
    },
    plan,
    async preview(timeline, outputIndex, canvas) {
      plan(timeline.segments);
      if (!Number.isSafeInteger(outputIndex) || outputIndex < 0) {
        throw new Error("Choose a whole frame on the timeline.");
      }
      const sourceId = check(wasm.seek_info(outputIndex, 0));
      const sourceFrame = check(wasm.seek_info(outputIndex, 1));
      const start = check(wasm.seek_info(outputIndex, 2));
      let drewFrame = false;
      await decodeRange(sourceId, start, sourceFrame + 1, (frame) => {
        if (frame.timestamp !== atFrame(sourceFrame)) return;
        if (canvas.width !== timeline.width || canvas.height !== timeline.height) {
          canvas.width = timeline.width;
          canvas.height = timeline.height;
        }
        canvas.getContext("2d").drawImage(frame, 0, 0);
        drewFrame = true;
      });
      if (!drewFrame) throw new Error("The decoder did not return the requested frame.");
      return { sourceId, sourceFrame };
    },
    async export(timeline, onProgress = () => {}) {
      const output = plan(timeline.segments);
      const config = {
        codec: "vp8", width: output.width, height: output.height, framerate: FPS,
        bitrate: 2_000_000, latencyMode: "realtime", hardwareAcceleration: "prefer-software",
      };
      if (!(await VideoEncoder.isConfigSupported(config)).supported) {
        throw new Error("This browser cannot encode the VP8 export.");
      }
      wasm.begin_export();
      let error;
      let encodedFrames = 0;
      const encoder = new VideoEncoder({
        output(chunk) {
          if (error) return;
          try {
            if (chunk.timestamp !== atFrame(encodedFrames)) {
              throw new Error("The encoder returned a video frame out of order.");
            }
            if (chunk.byteLength > MAX_CLIP_BYTES || chunk.byteLength === 0) {
              throw new Error("The encoder returned an invalid video packet.");
            }
            const pointer = wasm.input_ptr(chunk.byteLength);
            if (!pointer) throw new Error("The encoded video packet is too large.");
            chunk.copyTo(read(pointer, chunk.byteLength));
            check(wasm.append_encoded_frame(encodedFrames, chunk.type === "key"));
            encodedFrames++;
            onProgress(encodedFrames / output.frameCount);
          } catch (failure) {
            error = failure;
            encoder.close();
          }
        },
        error(failure) { error = failure; },
      });

      try {
        encoder.configure(config);
        for (const segment of output.segments) {
          let emitted = 0;
          await decodeRange(segment.sourceId, segment.decodeStart, segment.end, (decoded) => {
            const inputIndex = segment.start + emitted;
            if (decoded.timestamp < atFrame(segment.start)) return;
            if (error) throw error;
            if (decoded.timestamp !== atFrame(inputIndex)) {
              throw new Error("The decoder skipped or reordered a source frame.");
            }
            const outputIndex = segment.outputStart + emitted;
            const frame = new VideoFrame(decoded, {
              timestamp: atFrame(outputIndex),
              duration: atFrame(outputIndex + 1) - atFrame(outputIndex),
            });
            try {
              encoder.encode(frame, { keyFrame: outputIndex % FPS === 0 });
              emitted++;
            } finally {
              frame.close();
            }
          });
          if (emitted !== segment.end - segment.start) {
            throw new Error("The decoder did not return every selected frame.");
          }
          if (error) throw error;
          await encoder.flush();
          if (error) throw error;
        }
        const size = check(wasm.finish_export());
        return new Blob([read(wasm.output_ptr(), size)], { type: "video/x-matroska" });
      } catch (failure) {
        throw error ?? failure;
      } finally {
        if (encoder.state !== "closed") encoder.close();
      }
    },
    clear() {
      sources.length = 0;
      wasm.clear();
    },
  };
}
