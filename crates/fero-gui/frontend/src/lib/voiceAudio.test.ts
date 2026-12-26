import { describe, expect, it } from "vitest";
import {
  encodeWav16kMono,
  isStopOnlyCommand,
  PreRollRingBuffer,
} from "./voiceAudio";

describe("PreRollRingBuffer", () => {
  it("retains exactly the latest maxSamples and drains in order", () => {
    const ring = new PreRollRingBuffer(5);
    ring.push(new Float32Array([1, 2, 3]));
    ring.push(new Float32Array([4, 5, 6, 7]));

    expect(ring.length).toBe(5);
    const drained = ring.drain();
    expect(Array.from(drained)).toEqual([3, 4, 5, 6, 7]);
    expect(ring.length).toBe(0);
    expect(Array.from(ring.drain())).toEqual([]);
  });

  it("handles chunks larger than maxSamples and clear()", () => {
    const ring = new PreRollRingBuffer(4);
    ring.push(new Float32Array([10, 20, 30, 40, 50, 60]));
    expect(ring.length).toBe(4);
    expect(Array.from(ring.drain())).toEqual([30, 40, 50, 60]);

    ring.push(new Float32Array([1, 2]));
    ring.clear();
    expect(ring.length).toBe(0);
  });
});

describe("encodeWav16kMono", () => {
  it("produces a valid 44-byte RIFF/WAVE header with 16 kHz mono 16-bit PCM and accurate downsampled length", () => {
    // 100 ms of 48 kHz audio = 4800 samples -> 1600 samples at 16 kHz
    const inputRate = 48000;
    const inputSamples = new Float32Array(4800);
    for (let i = 0; i < inputSamples.length; i += 1) {
      inputSamples[i] = Math.sin((2 * Math.PI * 440 * i) / inputRate) * 0.5;
    }

    const wav = encodeWav16kMono(inputSamples, inputRate);
    const view = new DataView(wav.buffer, wav.byteOffset, wav.byteLength);

    const ascii = (start: number, len: number) =>
      String.fromCharCode(...wav.subarray(start, start + len));

    expect(ascii(0, 4)).toBe("RIFF");
    expect(ascii(8, 4)).toBe("WAVE");
    expect(ascii(12, 4)).toBe("fmt ");
    expect(view.getUint32(16, true)).toBe(16); // PCM chunk size
    expect(view.getUint16(20, true)).toBe(1); // PCM format
    expect(view.getUint16(22, true)).toBe(1); // mono
    expect(view.getUint32(24, true)).toBe(16000); // 16 kHz
    expect(view.getUint32(28, true)).toBe(32000); // byteRate
    expect(view.getUint16(32, true)).toBe(2); // blockAlign
    expect(view.getUint16(34, true)).toBe(16); // 16-bit
    expect(ascii(36, 4)).toBe("data");

    const expectedOutSamples = 1600;
    const expectedDataBytes = expectedOutSamples * 2;
    expect(view.getUint32(40, true)).toBe(expectedDataBytes);
    expect(view.getUint32(4, true)).toBe(36 + expectedDataBytes);
    expect(wav.byteLength).toBe(44 + expectedDataBytes);
  });
});

describe("isStopOnlyCommand", () => {
  const stopWords = [
    "dur",
    "dur bi",
    "sus",
    "kes",
    "tamam dur",
    "bekle",
    "iptal",
    "stop",
  ];

  it("returns true for exact stop-only utterances regardless of case/punctuation", () => {
    expect(isStopOnlyCommand("dur", stopWords)).toBe(true);
    expect(isStopOnlyCommand("Tamam dur!", stopWords)).toBe(true);
    expect(isStopOnlyCommand("bekle", stopWords)).toBe(true);
    expect(isStopOnlyCommand("stop", stopWords)).toBe(true);
  });

  it("returns false when stop word is followed by a real command", () => {
    expect(isStopOnlyCommand("dur bunu SQLite ile yap", stopWords)).toBe(false);
    expect(isStopOnlyCommand("dur bunu şöyle yap", stopWords)).toBe(false);
    expect(isStopOnlyCommand("", stopWords)).toBe(false);
  });
});
