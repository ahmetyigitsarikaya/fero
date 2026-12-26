//! Web Audio capture, 450 ms Pre-Roll ring buffer, Adaptive Noise Floor VAD,
//! 16 kHz Mono WAV encoding, Echo-Guarded Smart Barge-In, Web Speech API fallback,
//! and sequential streaming audio player with smooth fade-out.

export interface RecordedAudioClip {
  audioBase64: string;
  mimeType: string;
  filename: string;
  durationMs: number;
}

export interface AudioFrameBands {
  rms: number;
  bass: number;
  mid: number;
  high: number;
  speechRatio: number;
}

export interface VoiceAudioChunkItem {
  turnId: string;
  sentenceIndex: number;
  mimeType: string;
  audioBase64: string;
}

interface SpeechRecognitionAlternativeLike {
  transcript: string;
  confidence: number;
}

interface SpeechRecognitionResultLike {
  isFinal: boolean;
  length: number;
  [index: number]: SpeechRecognitionAlternativeLike;
}

interface SpeechRecognitionResultListLike {
  length: number;
  [index: number]: SpeechRecognitionResultLike;
}

interface SpeechRecognitionEventLike extends Event {
  resultIndex: number;
  results: SpeechRecognitionResultListLike;
}

interface SpeechRecognitionErrorEventLike extends Event {
  error: string;
  message?: string;
}

interface SpeechRecognitionLike extends EventTarget {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  maxAlternatives: number;
  onresult: ((event: SpeechRecognitionEventLike) => void) | null;
  onerror: ((event: SpeechRecognitionErrorEventLike) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
  abort: () => void;
}

type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

function getSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  if (typeof window === "undefined") return null;
  const win = window as unknown as {
    SpeechRecognition?: SpeechRecognitionCtor;
    webkitSpeechRecognition?: SpeechRecognitionCtor;
  };
  return win.SpeechRecognition ?? win.webkitSpeechRecognition ?? null;
}

export function isBrowserSpeechRecognitionSupported(): boolean {
  return getSpeechRecognitionCtor() !== null;
}

export function isBrowserSpeechSynthesisSupported(): boolean {
  return typeof window !== "undefined" && "speechSynthesis" in window;
}

/** Enumerate available audio input devices without requesting mic stream. */
export async function listAudioInputDevices(): Promise<
  Array<{ deviceId: string; label: string }>
> {
  if (
    typeof navigator === "undefined" ||
    !navigator.mediaDevices ||
    typeof navigator.mediaDevices.enumerateDevices !== "function"
  ) {
    return [];
  }
  try {
    const devices = await navigator.mediaDevices.enumerateDevices();
    let micIdx = 1;
    return devices
      .filter((d) => d.kind === "audioinput")
      .map((d) => ({
        deviceId: d.deviceId,
        label: d.label.trim() || `Mikrofon ${micIdx++}`,
      }));
  } catch {
    return [];
  }
}

/** Fixed-capacity ring buffer storing the most recent `maxSamples` PCM float samples. */
export class PreRollRingBuffer {
  private readonly maxSamples: number;
  private readonly buf: Float32Array;
  private writePos = 0;
  private count = 0;

  constructor(maxSamples: number) {
    this.maxSamples = Math.max(0, Math.floor(maxSamples));
    this.buf = new Float32Array(this.maxSamples);
  }

  get length(): number {
    return this.count;
  }

  push(samples: Float32Array): void {
    if (this.maxSamples === 0 || samples.length === 0) return;

    if (samples.length >= this.maxSamples) {
      const tail = samples.subarray(samples.length - this.maxSamples);
      this.buf.set(tail, 0);
      this.writePos = 0;
      this.count = this.maxSamples;
      return;
    }

    const firstPart = Math.min(samples.length, this.maxSamples - this.writePos);
    this.buf.set(samples.subarray(0, firstPart), this.writePos);
    const remaining = samples.length - firstPart;
    if (remaining > 0) {
      this.buf.set(samples.subarray(firstPart), 0);
    }

    this.writePos = (this.writePos + samples.length) % this.maxSamples;
    this.count = Math.min(this.maxSamples, this.count + samples.length);
  }

  drain(): Float32Array {
    if (this.count === 0) return new Float32Array(0);
    const out = new Float32Array(this.count);
    const start = (this.writePos - this.count + this.maxSamples) % this.maxSamples;
    const firstPart = Math.min(this.count, this.maxSamples - start);
    out.set(this.buf.subarray(start, start + firstPart), 0);
    if (firstPart < this.count) {
      out.set(this.buf.subarray(0, this.count - firstPart), firstPart);
    }
    this.clear();
    return out;
  }

  clear(): void {
    this.writePos = 0;
    this.count = 0;
  }
}

/** Downsample mono Float32 PCM to 16 kHz 16-bit signed PCM with a 44-byte RIFF/WAVE header. */
export function encodeWav16kMono(
  samples: Float32Array,
  inputSampleRate: number,
): Uint8Array {
  const targetRate = 16000;
  const srcRate = inputSampleRate > 0 ? inputSampleRate : targetRate;

  let outLen = 0;
  let resampled: Float32Array;
  if (samples.length === 0) {
    resampled = new Float32Array(0);
  } else if (srcRate === targetRate) {
    resampled = samples;
    outLen = samples.length;
  } else {
    const ratio = srcRate / targetRate;
    outLen = Math.max(1, Math.round(samples.length / ratio));
    resampled = new Float32Array(outLen);
    for (let i = 0; i < outLen; i += 1) {
      const srcPos = i * ratio;
      const idx0 = Math.floor(srcPos);
      const idx1 = Math.min(idx0 + 1, samples.length - 1);
      const frac = srcPos - idx0;
      resampled[i] = samples[idx0] * (1 - frac) + samples[idx1] * frac;
    }
  }

  const dataBytes = outLen * 2;
  const wav = new Uint8Array(44 + dataBytes);
  const view = new DataView(wav.buffer);

  const writeAscii = (offset: number, text: string) => {
    for (let i = 0; i < text.length; i += 1) {
      wav[offset + i] = text.charCodeAt(i);
    }
  };

  writeAscii(0, "RIFF");
  view.setUint32(4, 36 + dataBytes, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true); // PCM fmt chunk size
  view.setUint16(20, 1, true); // AudioFormat = PCM
  view.setUint16(22, 1, true); // NumChannels = 1 (mono)
  view.setUint32(24, targetRate, true);
  view.setUint32(28, targetRate * 2, true); // ByteRate = SampleRate * NumChannels * BitsPerSample/8
  view.setUint16(32, 2, true); // BlockAlign
  view.setUint16(34, 16, true); // BitsPerSample
  writeAscii(36, "data");
  view.setUint32(40, dataBytes, true);

  for (let i = 0; i < outLen; i += 1) {
    const clamped = Math.max(-1, Math.min(1, resampled[i]));
    const int16 =
      clamped < 0 ? Math.round(clamped * 32768) : Math.round(clamped * 32767);
    view.setInt16(44 + i * 2, Math.max(-32768, Math.min(32767, int16)), true);
  }

  return wav;
}

function normalizeStopPhrase(input: string): string {
  return input
    .toLocaleLowerCase("tr-TR")
    .replace(/[.,!?;:'"()[\]{}…\-_\\/]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * Returns true ONLY when the entire utterance is a stop-only command
 * (e.g. "dur", "Tamam dur!", "bekle", "stop"), and false for follow-up
 * commands like "dur bunu SQLite ile yap".
 */
export function isStopOnlyCommand(text: string, stopWords: string[]): boolean {
  const normalizedText = normalizeStopPhrase(text);
  if (!normalizedText || stopWords.length === 0) return false;
  for (const word of stopWords) {
    const normalizedWord = normalizeStopPhrase(word);
    if (normalizedWord && normalizedText === normalizedWord) {
      return true;
    }
  }
  return false;
}

export function bytesToBase64(bytes: Uint8Array): string {
  const chunkSize = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const sub = bytes.subarray(i, Math.min(i + chunkSize, bytes.length));
    binary += String.fromCharCode(...sub);
  }
  return btoa(binary);
}

export function base64ToBytes(base64: string): Uint8Array {
  const cleaned = base64.replace(/\s+/g, "");
  const binary = atob(cleaned);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function base64ToBlob(base64: string, mimeType: string): Blob {
  const bytes = base64ToBytes(base64);
  const buf = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(buf).set(bytes);
  return new Blob([buf], { type: mimeType || "audio/mpeg" });
}

function concatFloat32Arrays(chunks: Float32Array[]): Float32Array {
  let total = 0;
  for (const c of chunks) total += c.length;
  const out = new Float32Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.length;
  }
  return out;
}

/** Strip markdown code blocks and formatting noise before browser speechSynthesis. */
export function prepareTextForSpeech(text: string, readCodeBlocks: boolean): string {
  let cleaned = text.replace(/<think>[\s\S]*?<\/think>/g, " ").trim();
  if (!readCodeBlocks) {
    cleaned = cleaned.replace(/```[\s\S]*?```/g, " kod bloğu atlandı. ");
  } else {
    cleaned = cleaned.replace(/```[a-zA-Z0-9_-]*\n?/g, " ").replace(/```/g, " ");
  }
  cleaned = cleaned
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/[#*_~>-]{2,}/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned;
}

export function stopStreamTracks(stream: MediaStream | null | undefined): void {
  if (!stream) return;
  for (const track of stream.getTracks()) {
    try {
      track.stop();
    } catch {
      // Ignore already-stopped tracks
    }
  }
}

/**
 * Manages microphone capture via Web Audio PCM (`ScriptProcessorNode`),
 * 450 ms `PreRollRingBuffer`, Adaptive Noise Floor VAD, 16 kHz Mono WAV encoding,
 * and Echo-Guarded Smart Barge-In.
 */
export class VoiceMicController {
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private processorNode: ScriptProcessorNode | null = null;
  private silentGainNode: GainNode | null = null;
  private rafId: number | null = null;
  private mode: "idle" | "mic_test" | "ptt" | "hands_free" = "idle";
  private pttFrames: Float32Array[] = [];
  private pttPreRoll: PreRollRingBuffer | null = null;
  private pttStartMs = 0;

  get isActive(): boolean {
    return this.mode !== "idle";
  }

  private async openAudioGraph(deviceId?: string | null): Promise<AudioContext> {
    if (typeof navigator === "undefined" || !navigator.mediaDevices?.getUserMedia) {
      throw new Error("Bu ortamda mikrofon erişimi desteklenmiyor.");
    }

    const baseConstraints: MediaTrackConstraints = {
      echoCancellation: true,
      noiseSuppression: true,
      autoGainControl: true,
      channelCount: 1,
    };

    try {
      this.stream = await navigator.mediaDevices.getUserMedia({
        audio: deviceId
          ? { ...baseConstraints, deviceId: { exact: deviceId } }
          : baseConstraints,
      });
    } catch (err) {
      const name = err instanceof Error ? err.name : "";
      if (deviceId && (name === "OverconstrainedError" || name === "NotFoundError")) {
        this.stream = await navigator.mediaDevices.getUserMedia({
          audio: baseConstraints,
        });
      } else {
        throw err;
      }
    }

    const AudioCtxCtor =
      window.AudioContext ??
      (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
    this.audioCtx = new AudioCtxCtor();
    if (this.audioCtx.state === "suspended") {
      await this.audioCtx.resume();
    }

    this.analyser = this.audioCtx.createAnalyser();
    this.analyser.fftSize = 1024;
    this.analyser.smoothingTimeConstant = 0.35;

    this.sourceNode = this.audioCtx.createMediaStreamSource(this.stream);
    this.sourceNode.connect(this.analyser);
    return this.audioCtx;
  }

  private computeBands(samples?: Float32Array): AudioFrameBands {
    let rms = 0;
    if (samples && samples.length > 0) {
      let sum = 0;
      for (let i = 0; i < samples.length; i += 1) {
        const s = samples[i];
        sum += s * s;
      }
      rms = Math.sqrt(sum / samples.length);
    } else if (this.analyser) {
      const buf = new Float32Array(this.analyser.fftSize);
      this.analyser.getFloatTimeDomainData(buf);
      let sum = 0;
      for (let i = 0; i < buf.length; i += 1) {
        const s = buf[i];
        sum += s * s;
      }
      rms = Math.sqrt(sum / buf.length);
    }

    if (!this.analyser || !this.audioCtx) {
      return { rms, bass: 0, mid: 0, high: 0, speechRatio: 0 };
    }

    const freqData = new Uint8Array(this.analyser.frequencyBinCount);
    this.analyser.getByteFrequencyData(freqData);
    const binHz = this.audioCtx.sampleRate / this.analyser.fftSize;

    let bassSum = 0;
    let bassCount = 0;
    let midSum = 0;
    let midCount = 0;
    let highSum = 0;
    let highCount = 0;
    let speechSum = 0;
    let totalSum = 0;

    for (let i = 0; i < freqData.length; i += 1) {
      const hz = i * binHz;
      const val = freqData[i] / 255;
      totalSum += val;
      if (hz >= 300 && hz <= 3400) {
        speechSum += val;
      }
      if (hz >= 20 && hz < 250) {
        bassSum += val;
        bassCount += 1;
      } else if (hz >= 250 && hz < 2000) {
        midSum += val;
        midCount += 1;
      } else if (hz >= 2000 && hz <= 8000) {
        highSum += val;
        highCount += 1;
      }
    }

    return {
      rms,
      bass: bassCount > 0 ? bassSum / bassCount : 0,
      mid: midCount > 0 ? midSum / midCount : 0,
      high: highCount > 0 ? highSum / highCount : 0,
      speechRatio: totalSum > 0.001 ? speechSum / totalSum : 0,
    };
  }

  private attachPcmProcessor(
    ctx: AudioContext,
    onPcm: (chunk: Float32Array) => void,
  ): void {
    const proc = ctx.createScriptProcessor(4096, 1, 1);
    const silentGain = ctx.createGain();
    silentGain.gain.value = 0;

    proc.onaudioprocess = (ev: AudioProcessingEvent) => {
      const input = ev.inputBuffer.getChannelData(0);
      if (input.length > 0) {
        onPcm(new Float32Array(input));
      }
    };

    this.sourceNode?.connect(proc);
    proc.connect(silentGain);
    silentGain.connect(ctx.destination);
    this.processorNode = proc;
    this.silentGainNode = silentGain;
  }

  async startMicTest(
    onLevel: (rms: number) => void,
    opts?: {
      deviceId?: string | null;
      onAudioFrame?: (bands: AudioFrameBands) => void;
    },
  ): Promise<void> {
    this.stopAll();
    this.mode = "mic_test";
    try {
      await this.openAudioGraph(opts?.deviceId);
      const tick = () => {
        if (this.mode !== "mic_test") return;
        const bands = this.computeBands();
        onLevel(bands.rms);
        opts?.onAudioFrame?.(bands);
        this.rafId = requestAnimationFrame(tick);
      };
      this.rafId = requestAnimationFrame(tick);
    } catch (err) {
      this.stopAll();
      throw err;
    }
  }

  async startPushToTalk(opts?: {
    deviceId?: string | null;
    preRollMs?: number;
    onLevel?: (rms: number) => void;
    onAudioFrame?: (bands: AudioFrameBands) => void;
  }): Promise<void> {
    this.stopAll();
    this.mode = "ptt";
    try {
      const ctx = await this.openAudioGraph(opts?.deviceId);
      const preRollMs = opts?.preRollMs ?? 450;
      const preRollSamples = Math.round((preRollMs / 1000) * ctx.sampleRate);
      this.pttPreRoll = new PreRollRingBuffer(preRollSamples);
      this.pttFrames = [];
      this.pttStartMs = performance.now();

      this.attachPcmProcessor(ctx, (chunk) => {
        if (this.mode !== "ptt") return;
        this.pttFrames.push(chunk);
        const bands = this.computeBands(chunk);
        opts?.onLevel?.(bands.rms);
        opts?.onAudioFrame?.(bands);
      });
    } catch (err) {
      this.stopAll();
      throw err;
    }
  }

  async stopPushToTalk(): Promise<RecordedAudioClip | null> {
    if (this.mode !== "ptt") return null;
    const sampleRate = this.audioCtx?.sampleRate ?? 48000;
    const durationMs = Math.max(0, Math.round(performance.now() - this.pttStartMs));
    const frames = this.pttFrames;
    const preRoll = this.pttPreRoll?.drain() ?? new Float32Array(0);
    this.stopAll();

    if (frames.length === 0 || durationMs < 150) {
      return null;
    }

    const combined =
      preRoll.length > 0
        ? concatFloat32Arrays([preRoll, ...frames])
        : concatFloat32Arrays(frames);
    const wavBytes = encodeWav16kMono(combined, sampleRate);
    if (wavBytes.byteLength <= 44) {
      return null;
    }

    return {
      audioBase64: bytesToBase64(wavBytes),
      mimeType: "audio/wav",
      filename: "speech.wav",
      durationMs,
    };
  }

  async startHandsFreeVad(opts: {
    threshold: number;
    silenceMs?: number;
    minSpeechMs?: number;
    preRollMs?: number;
    deviceId?: string | null;
    bargeIn?: boolean;
    bargeInMinSpeechMs?: number;
    isTtsPlaying?: () => boolean;
    getTtsLevel?: () => number;
    onLevel: (rms: number) => void;
    onAudioFrame?: (bands: AudioFrameBands) => void;
    onSpeechStart: () => void;
    onBargeIn?: () => void;
    onUtteranceReady: (clip: RecordedAudioClip) => void;
    onError: (message: string) => void;
  }): Promise<void> {
    this.stopAll();
    this.mode = "hands_free";
    try {
      const ctx = await this.openAudioGraph(opts.deviceId);
      const sampleRate = ctx.sampleRate;
      const preRollMs = opts.preRollMs ?? 450;
      const preRoll = new PreRollRingBuffer(Math.round((preRollMs / 1000) * sampleRate));
      const hangoverMs = opts.silenceMs ?? 1000;
      const minSpeechMs = opts.minSpeechMs ?? 350;
      const bargeInMinSpeechMs = opts.bargeInMinSpeechMs ?? 260;

      const startAt = performance.now();
      let noiseFloor = Math.min(opts.threshold * 0.5, 0.012);
      let noiseSamplesCount = 0;
      let noiseSum = 0;

      let speaking = false;
      let speechFrames: Float32Array[] = [];
      let speechStartMs = 0;
      let lastVoiceAt = 0;

      let bargeInActive = false;
      let bargeInStartMs = 0;
      let bargeInFrames: Float32Array[] = [];

      const finalizeUtterance = () => {
        const frames = speechFrames;
        speechFrames = [];
        const speechDur = Math.max(0, Math.round(lastVoiceAt - speechStartMs));
        if (frames.length === 0 || speechDur < minSpeechMs) {
          return;
        }
        try {
          const pcm = concatFloat32Arrays(frames);
          const wavBytes = encodeWav16kMono(pcm, sampleRate);
          if (wavBytes.byteLength <= 44) return;
          opts.onUtteranceReady({
            audioBase64: bytesToBase64(wavBytes),
            mimeType: "audio/wav",
            filename: "speech.wav",
            durationMs: Math.round((pcm.length / sampleRate) * 1000),
          });
        } catch (err) {
          opts.onError(
            err instanceof Error ? err.message : "Ses kaydı işlenemedi.",
          );
        }
      };

      this.attachPcmProcessor(ctx, (chunk) => {
        if (this.mode !== "hands_free") return;
        const now = performance.now();
        const bands = this.computeBands(chunk);
        opts.onLevel(bands.rms);
        opts.onAudioFrame?.(bands);

        // 800 ms adaptive noise floor calibration + gentle idle tracking
        if (!speaking && !bargeInActive) {
          if (now - startAt <= 800) {
            noiseSum += bands.rms;
            noiseSamplesCount += 1;
            noiseFloor = noiseSum / noiseSamplesCount;
          } else if (bands.rms < Math.max(opts.threshold, noiseFloor * 2.4)) {
            noiseFloor = noiseFloor * 0.94 + bands.rms * 0.06;
          }
        }

        const effectiveThreshold = Math.max(opts.threshold, noiseFloor * 2.4);
        const ttsPlaying = opts.isTtsPlaying?.() ?? false;

        if (ttsPlaying && !speaking) {
          if (!opts.bargeIn) {
            preRoll.push(chunk);
            return;
          }
          const ttsLevel = opts.getTtsLevel?.() ?? 0;
          const bargeInThreshold = Math.max(
            effectiveThreshold,
            0.025 + ttsLevel * 0.28,
          );
          const isHumanSpeech =
            bands.rms >= bargeInThreshold && bands.speechRatio >= 0.35;

          if (isHumanSpeech) {
            if (!bargeInActive) {
              bargeInActive = true;
              bargeInStartMs = now;
              bargeInFrames = [];
            }
            bargeInFrames.push(chunk);
            if (now - bargeInStartMs >= bargeInMinSpeechMs) {
              bargeInActive = false;
              const capturedPreRoll = preRoll.drain();
              speaking = true;
              speechStartMs = bargeInStartMs;
              lastVoiceAt = now;
              speechFrames =
                capturedPreRoll.length > 0
                  ? [capturedPreRoll, ...bargeInFrames]
                  : [...bargeInFrames];
              bargeInFrames = [];
              opts.onBargeIn?.();
              opts.onSpeechStart();
            }
          } else {
            bargeInActive = false;
            bargeInFrames = [];
            preRoll.push(chunk);
          }
          return;
        }

        bargeInActive = false;
        bargeInFrames = [];

        if (bands.rms >= effectiveThreshold) {
          lastVoiceAt = now;
          if (!speaking) {
            speaking = true;
            speechStartMs = now;
            const capturedPreRoll = preRoll.drain();
            speechFrames =
              capturedPreRoll.length > 0 ? [capturedPreRoll, chunk] : [chunk];
            opts.onSpeechStart();
          } else {
            speechFrames.push(chunk);
          }
        } else if (speaking) {
          speechFrames.push(chunk);
          if (now - lastVoiceAt >= hangoverMs) {
            speaking = false;
            finalizeUtterance();
          }
        } else {
          preRoll.push(chunk);
        }
      });
    } catch (err) {
      this.stopAll();
      throw err;
    }
  }

  stopAll(): void {
    this.mode = "idle";
    if (this.rafId !== null) {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    this.pttFrames = [];
    this.pttPreRoll?.clear();
    this.pttPreRoll = null;

    if (this.processorNode) {
      this.processorNode.onaudioprocess = null;
      try {
        this.processorNode.disconnect();
      } catch {
        // Ignore
      }
      this.processorNode = null;
    }
    if (this.silentGainNode) {
      try {
        this.silentGainNode.disconnect();
      } catch {
        // Ignore
      }
      this.silentGainNode = null;
    }
    try {
      this.sourceNode?.disconnect();
    } catch {
      // Ignore
    }
    this.sourceNode = null;
    try {
      this.analyser?.disconnect();
    } catch {
      // Ignore
    }
    this.analyser = null;
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    stopStreamTracks(this.stream);
    this.stream = null;
  }
}

/** Web Speech API `SpeechRecognition` wrapper for browser-native STT. */
export class BrowserSpeechRecognizer {
  private recognition: SpeechRecognitionLike | null = null;
  private active = false;

  get isActive(): boolean {
    return this.active;
  }

  start(opts: {
    language: string;
    continuous: boolean;
    onInterim?: (text: string) => void;
    onFinal: (text: string) => void;
    onError: (message: string) => void;
    onEnd?: () => void;
  }): void {
    this.stop();
    const Ctor = getSpeechRecognitionCtor();
    if (!Ctor) {
      opts.onError("Bu tarayıcıda Web Speech API konuşma tanıma desteklenmiyor.");
      return;
    }
    const rec = new Ctor();
    rec.lang = opts.language || "tr-TR";
    rec.continuous = opts.continuous;
    rec.interimResults = true;
    rec.maxAlternatives = 1;

    rec.onresult = (event: SpeechRecognitionEventLike) => {
      let interim = "";
      let finalChunk = "";
      for (let i = event.resultIndex; i < event.results.length; i += 1) {
        const result = event.results[i];
        const transcript = result[0]?.transcript ?? "";
        if (result.isFinal) {
          finalChunk += transcript;
        } else {
          interim += transcript;
        }
      }
      if (interim.trim() && opts.onInterim) {
        opts.onInterim(interim.trim());
      }
      if (finalChunk.trim()) {
        opts.onFinal(finalChunk.trim());
      }
    };

    rec.onerror = (event: SpeechRecognitionErrorEventLike) => {
      if (event.error === "aborted" || event.error === "no-speech") return;
      opts.onError(`Tarayıcı konuşma tanıma hatası: ${event.error}`);
    };

    rec.onend = () => {
      this.active = false;
      opts.onEnd?.();
    };

    this.recognition = rec;
    this.active = true;
    rec.start();
  }

  stop(): void {
    if (this.recognition) {
      try {
        this.recognition.stop();
      } catch {
        // Ignore
      }
      this.recognition = null;
    }
    this.active = false;
  }

  abort(): void {
    if (this.recognition) {
      try {
        this.recognition.abort();
      } catch {
        // Ignore
      }
      this.recognition = null;
    }
    this.active = false;
  }
}

/** Web Speech API `speechSynthesis` wrapper for browser-native TTS. */
export class BrowserSpeechSynthesizer {
  speak(
    text: string,
    opts?: {
      language?: string;
      speed?: number;
      voiceName?: string;
      readCodeBlocks?: boolean;
      onStart?: () => void;
      onEnd?: () => void;
      onError?: (message: string) => void;
    },
  ): boolean {
    if (!isBrowserSpeechSynthesisSupported()) {
      opts?.onError?.("Bu tarayıcıda sesli okuma (speechSynthesis) desteklenmiyor.");
      return false;
    }
    const prepared = prepareTextForSpeech(text, opts?.readCodeBlocks ?? false);
    if (!prepared) {
      opts?.onEnd?.();
      return false;
    }
    window.speechSynthesis.cancel();
    const utterance = new SpeechSynthesisUtterance(prepared);
    utterance.lang = opts?.language || "tr-TR";
    utterance.rate = Math.min(2.0, Math.max(0.5, opts?.speed ?? 1.0));
    if (opts?.voiceName) {
      const voices = window.speechSynthesis.getVoices();
      const match = voices.find((v) => v.name === opts.voiceName);
      if (match) utterance.voice = match;
    }
    utterance.onstart = () => opts?.onStart?.();
    utterance.onend = () => opts?.onEnd?.();
    utterance.onerror = (ev) => {
      if (ev.error === "canceled" || ev.error === "interrupted") {
        opts?.onEnd?.();
        return;
      }
      opts?.onError?.(`Sesli okuma hatası: ${ev.error}`);
    };
    window.speechSynthesis.speak(utterance);
    return true;
  }

  stop(): void {
    if (isBrowserSpeechSynthesisSupported()) {
      window.speechSynthesis.cancel();
    }
  }
}

/**
 * Sequential audio chunk player for streaming TTS (`voice_audio_chunk`)
 * with AnalyserNode output level metering and smooth 35 ms fade-out on barge-in.
 */
export class VoiceAudioQueuePlayer {
  private queue: VoiceAudioChunkItem[] = [];
  private currentAudio: HTMLAudioElement | null = null;
  private currentUrl: string | null = null;
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private currentGain: GainNode | null = null;
  private currentSource: AudioBufferSourceNode | null = null;
  private fadeTimer: ReturnType<typeof setTimeout> | null = null;
  private playing = false;
  private onIdle?: () => void;
  private onError?: (message: string) => void;

  constructor(callbacks?: {
    onIdle?: () => void;
    onError?: (message: string) => void;
  }) {
    this.onIdle = callbacks?.onIdle;
    this.onError = callbacks?.onError;
  }

  get isPlaying(): boolean {
    return this.playing;
  }

  /** Live TTS playback amplitude (0..1) for the Fero Orb and echo guard. */
  getOutputLevel(): number {
    if (!this.playing || !this.analyser) return 0;
    const buf = new Float32Array(this.analyser.fftSize);
    this.analyser.getFloatTimeDomainData(buf);
    let sum = 0;
    for (let i = 0; i < buf.length; i += 1) {
      const s = buf[i];
      sum += s * s;
    }
    const rms = Math.sqrt(sum / buf.length);
    return Math.min(1, rms * 3.5);
  }

  enqueue(chunk: VoiceAudioChunkItem): void {
    this.queue.push(chunk);
    this.queue.sort((a, b) => a.sentenceIndex - b.sentenceIndex);
    if (!this.playing) {
      void this.playNext();
    }
  }

  private async playNext(): Promise<void> {
    if (this.queue.length === 0) {
      this.playing = false;
      this.onIdle?.();
      return;
    }
    this.playing = true;
    const item = this.queue.shift()!;
    try {
      await this.playBase64(item.audioBase64, item.mimeType);
    } catch (err) {
      this.onError?.(
        err instanceof Error ? err.message : "Ses parçası oynatılamadı.",
      );
    }
    if (this.playing) {
      await this.playNext();
    }
  }

  async playBase64(audioBase64: string, mimeType: string): Promise<void> {
    this.cleanupCurrentAudio(false);
    const cleaned = audioBase64.replace(/\s+/g, "");
    if (!cleaned) {
      throw new Error("Boş ses verisi alındı.");
    }

    const AudioCtxCtor =
      typeof window !== "undefined"
        ? window.AudioContext ??
          (window as unknown as { webkitAudioContext?: typeof AudioContext })
            .webkitAudioContext
        : undefined;

    if (AudioCtxCtor) {
      try {
        if (!this.audioCtx || this.audioCtx.state === "closed") {
          this.audioCtx = new AudioCtxCtor();
        }
        if (this.audioCtx.state === "suspended") {
          await this.audioCtx.resume();
        }
        if (!this.analyser) {
          this.analyser = this.audioCtx.createAnalyser();
          this.analyser.fftSize = 512;
          this.analyser.smoothingTimeConstant = 0.25;
          this.analyser.connect(this.audioCtx.destination);
        }

        const bytes = base64ToBytes(cleaned);
        const ab = bytes.buffer.slice(
          bytes.byteOffset,
          bytes.byteOffset + bytes.byteLength,
        ) as ArrayBuffer;
        const decoded = await this.audioCtx.decodeAudioData(ab);
        await new Promise<void>((resolve) => {
          if (!this.audioCtx || !this.analyser) {
            resolve();
            return;
          }
          const src = this.audioCtx.createBufferSource();
          const gain = this.audioCtx.createGain();
          gain.gain.setValueAtTime(1, this.audioCtx.currentTime);
          src.buffer = decoded;
          src.connect(gain);
          gain.connect(this.analyser);
          this.currentSource = src;
          this.currentGain = gain;
          src.onended = () => {
            if (this.currentSource === src) {
              this.currentSource = null;
            }
            if (this.currentGain === gain) {
              try {
                gain.disconnect();
              } catch {
                // Ignore
              }
              this.currentGain = null;
            }
            resolve();
          };
          src.start(0);
        });
        return;
      } catch {
        // Fall through to data-URI HTMLAudioElement fallback
      }
    }

    const safeMime = mimeType || "audio/wav";
    const dataUrl = `data:${safeMime};base64,${cleaned}`;
    const audio = new Audio(dataUrl);
    this.currentAudio = audio;

    return new Promise<void>((resolve, reject) => {
      audio.onended = () => {
        this.cleanupCurrentAudio(false);
        resolve();
      };
      audio.onerror = () => {
        this.cleanupCurrentAudio(false);
        reject(new Error(`Ses dosyası oynatılamadı (${safeMime}).`));
      };
      const playPromise = audio.play();
      if (playPromise && typeof playPromise.catch === "function") {
        playPromise.catch((err) => {
          this.cleanupCurrentAudio(false);
          reject(err instanceof Error ? err : new Error(String(err)));
        });
      }
    });
  }

  private cleanupCurrentAudio(fadeOut: boolean): void {
    if (this.fadeTimer) {
      clearTimeout(this.fadeTimer);
      this.fadeTimer = null;
    }

    if (this.currentSource) {
      const src = this.currentSource;
      const gain = this.currentGain;
      this.currentSource = null;
      this.currentGain = null;
      src.onended = null;

      if (fadeOut && gain && this.audioCtx && this.audioCtx.state === "running") {
        const now = this.audioCtx.currentTime;
        try {
          gain.gain.cancelScheduledValues(now);
          gain.gain.setValueAtTime(Math.max(0.0001, gain.gain.value), now);
          gain.gain.linearRampToValueAtTime(0.0001, now + 0.035);
          src.stop(now + 0.038);
          this.fadeTimer = setTimeout(() => {
            try {
              src.disconnect();
              gain.disconnect();
            } catch {
              // Ignore
            }
          }, 45);
        } catch {
          try {
            src.stop();
            src.disconnect();
            gain.disconnect();
          } catch {
            // Ignore
          }
        }
      } else {
        try {
          src.stop();
          src.disconnect();
          gain?.disconnect();
        } catch {
          // Ignore
        }
      }
    }

    if (this.currentAudio) {
      this.currentAudio.onended = null;
      this.currentAudio.onerror = null;
      try {
        this.currentAudio.pause();
        this.currentAudio.src = "";
      } catch {
        // Ignore
      }
      this.currentAudio = null;
    }
    if (this.currentUrl) {
      URL.revokeObjectURL(this.currentUrl);
      this.currentUrl = null;
    }
  }

  stopAll(): void {
    this.playing = false;
    this.queue = [];
    this.cleanupCurrentAudio(true);
    this.onIdle?.();
  }
}
