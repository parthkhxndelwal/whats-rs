/**
 * The desktop side of a call: FFmpeg captures the microphone and camera and plays
 * the other side's audio; the other side's video is decoded to JPEG frames for
 * the app. baileys-voip carries all of it inside the call (PCM, yuv420p, H.264).
 *
 * FFmpeg and FFplay are separate programs. The app ships them and passes their
 * places in FFMPEG_PATH and FFPLAY_PATH; without those they are taken from PATH.
 * FFplay uses the default output, and FFmpeg can target a named PulseAudio sink.
 */
import { execFile, spawn, ChildProcess as NodeChildProcess } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { PassThrough, Readable } from 'node:stream';
import {
  StreamType, VideoStreamType,
  createAudioPlayer, createAudioResource, createVideoPlayer, createVideoResource,
  type AudioPlayer, type AudioResource, type Call as VoipCall, type ReceivedVideoFrame, type VideoPlayer, type VideoResource,
} from 'baileys-voip';
import { log } from './log.ts';
import type { CallDevice, CallDeviceChoices, CallDeviceKind, CallDeviceList, CallDeviceState } from './protocol.ts';

// Stopping a program that never started, such as a missing FFmpeg, reaches
// process 0 on macOS and Linux: this app's whole process group. Calls stop
// theirs at once, from here and inside baileys-voip, so refuse it for all.
const killChild = NodeChildProcess.prototype.kill;
NodeChildProcess.prototype.kill = function (this: ChildProcess, signal) {
  return this.pid === undefined ? false : killChild.call(this, signal);
};

export const CALL_RATE = 16_000;
export const VIDEO_W = 640;
export const VIDEO_H = 360;
export const VIDEO_FPS = 15;
const VIDEO_BITRATE = 600_000;
/** Longest side of a remote preview frame. The other side keeps its own aspect ratio. */
const REMOTE_MAX = 480;
const REMOTE_FPS_GAP_MS = 70;
const MAX_REMOTE_DECODERS = 8;
const REMOTE_IDLE_MS = 6_000;
const PREVIEW_W = 320;
const PREVIEW_H = 180;
const PREVIEW_EVERY = 3;
const PREVIEW_GAP_MS = 110;
const FRAME_BYTES = VIDEO_W * VIDEO_H * 3 / 2;
const DEVICE_TTL_MS = 30_000;
const CAPTURE_START_MS = 5_000;

export interface InputSpec {
  /** FFmpeg input format: dshow, avfoundation, pulse, alsa or v4l2. */
  format: 'dshow' | 'avfoundation' | 'pulse' | 'alsa' | 'v4l2';
  /** The part after `-i`. */
  input: string;
}

export interface MediaPlan {
  ffmpeg: string;
  ffplay: string;
  audio: InputSpec;
  /** Present when the call may send video. */
  video?: InputSpec;
  /** Named PulseAudio output. Absent uses the system output through FFplay. */
  speaker?: InputSpec;
  devices?: CallDeviceState;
}

interface ToolPaths { ffmpeg: string; ffplay: string }
let toolsCache: Promise<ToolPaths> | undefined;
const DEVICE_KINDS = ['microphone', 'speaker', 'camera'] as const;
interface DeviceEntry extends CallDevice { route: InputSpec }
interface DeviceCatalog {
  choices: Record<CallDeviceKind, DeviceEntry[]>;
  defaults: Partial<Record<CallDeviceKind, InputSpec>>;
  echoPairs?: { source: string; sink: string }[];
}
let deviceCache: { ffmpeg: string; at: number; catalog: Promise<DeviceCatalog> } | undefined;

/** For tests: forget probes and enumerated devices. */
export function resetMediaCache() {
  toolsCache = undefined;
  deviceCache = undefined;
}

export function parseDshowDevices(text: string): { audio: string[]; video: string[] } {
  const out = { audio: [] as string[], video: [] as string[] };
  for (const line of text.split(/\r?\n/)) {
    const m = /"([^"]+)"\s+\((audio|video)\)\s*$/.exec(line);
    if (m) out[m[2] as 'audio' | 'video'].push(m[1]!);
  }
  return out;
}

export function parseAvfoundationDevices(text: string): { audio: string[]; video: string[] } {
  const devices = avfoundationEntries(text);
  return { audio: devices.audio.map(device => device.index), video: devices.video.map(device => device.index) };
}

function avfoundationEntries(text: string) {
  const out = { audio: [] as { index: string; label: string }[], video: [] as { index: string; label: string }[] };
  let section: 'audio' | 'video' | undefined;
  for (const line of text.split(/\r?\n/)) {
    if (/AVFoundation video devices/i.test(line)) { section = 'video'; continue; }
    if (/AVFoundation audio devices/i.test(line)) { section = 'audio'; continue; }
    if (!section) continue;
    const m = /\[(\d{1,4})\]\s+([^\x00-\x1f\x7f]+)$/.exec(line);
    if (m) out[section].push({ index: m[1]!, label: m[2]! });
  }
  return out;
}

/** Splits a concatenated MJPEG stream into whole JPEG pictures. */
export class JpegSplitter {
  #buffer: Buffer = Buffer.alloc(0);
  #max: number;
  constructor(max = 4 * 1024 * 1024) { this.#max = max; }

  push(chunk: Buffer): Buffer[] {
    this.#buffer = this.#buffer.length ? Buffer.concat([this.#buffer, chunk]) : chunk;
    const out: Buffer[] = [];
    for (;;) {
      const start = this.#buffer.indexOf(JPEG_START);
      if (start < 0) {
        if (this.#buffer.length > 1) this.#buffer = this.#buffer.subarray(this.#buffer.length - 1);
        break;
      }
      if (start > 0) this.#buffer = this.#buffer.subarray(start);
      const end = this.#buffer.indexOf(JPEG_END, 2);
      if (end < 0) {
        if (this.#buffer.length > this.#max) this.#buffer = Buffer.alloc(0);
        break;
      }
      out.push(this.#buffer.subarray(0, end + JPEG_END.length));
      this.#buffer = this.#buffer.subarray(end + JPEG_END.length);
    }
    return out;
  }
}
const JPEG_START = Buffer.from([0xff, 0xd8]);
const JPEG_END = Buffer.from([0xff, 0xd9]);

interface RunResult { code: number | null; stdout: string; stderr: string }

function run(cmd: string, args: string[], timeoutMs = 5_000): Promise<RunResult> {
  return new Promise((resolve, reject) => {
    const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
    let stdout = '';
    let stderr = '';
    let settled = false;
    const finish = (result: RunResult) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(result);
    };
    const timer = setTimeout(() => { try { child.kill(); } catch {} finish({ code: child.exitCode, stdout, stderr }); }, timeoutMs);
    child.stdout!.on('data', d => { stdout = (stdout + String(d)).slice(-64_000); });
    child.stderr!.on('data', d => { stderr = (stderr + String(d)).slice(-64_000); });
    child.once('error', error => { if (settled) return; settled = true; clearTimeout(timer); reject(error); });
    child.once('close', (code, signal) => finish({ code: code ?? (signal ? -1 : 0), stdout, stderr }));
  });
}

function commandEnv(name: string): string | undefined {
  const value = process.env[name]?.trim();
  return value || undefined;
}

/** Resolves the external media tools, checking they start. */
export function resolveTools(): Promise<ToolPaths> {
  toolsCache ??= (async () => {
    const ffmpeg = commandEnv('FFMPEG_PATH') ?? 'ffmpeg';
    let ffplay = commandEnv('FFPLAY_PATH');
    if (!ffplay) {
      const override = commandEnv('FFMPEG_PATH');
      if (override) {
        const guess = join(dirname(override), basename(override).replace(/ffmpeg/i, 'ffplay'));
        ffplay = guess !== override && existsSync(guess) ? guess : 'ffplay';
      } else {
        ffplay = 'ffplay';
      }
    }
    try {
      await run(ffmpeg, ['-hide_banner', '-version']);
    } catch {
      throw new Error('Calls need FFmpeg, which could not be started. Reinstall whats-rs, or set FFMPEG_PATH.');
    }
    try {
      await run(ffplay, ['-hide_banner', '-version']);
    } catch {
      throw new Error('Calls need FFplay, which could not be started. Reinstall whats-rs, or set FFPLAY_PATH.');
    }
    return { ffmpeg, ffplay };
  })();
  toolsCache.catch(() => { toolsCache = undefined; });
  return toolsCache;
}

/** Runs FFmpeg on a local file and returns what it wrote to stdout. */
function convert(args: string[], timeout: number): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    execFile(commandEnv('FFMPEG_PATH') ?? 'ffmpeg', ['-nostdin', '-v', 'error', '-protocol_whitelist', 'file,pipe', ...args],
      { timeout, windowsHide: true, encoding: 'buffer', maxBuffer: 32 * 1024 * 1024 }, (error, stdout) => error ? reject(error) : resolve(stdout));
  });
}

/** H.264 encoders, best first. The FFmpeg we ship has the last two. */
const ENCODERS = [['libx264'], ['h264_mf', '-b:v', '1500k'], ['libopenh264', '-b:v', '1500k']];

/** WhatsApp sends GIFs as silent videos of at most 30 seconds. */
export async function gifToMp4(path: string, output: string) {
  for (const encoder of ENCODERS) {
    try {
      await convert(['-y', '-f', 'gif', '-ignore_loop', '1', '-i', path, '-t', '30',
        '-vf', 'fps=20,scale=640:640:force_original_aspect_ratio=decrease:force_divisible_by=2',
        '-an', '-c:v', ...encoder, '-pix_fmt', 'yuv420p', '-movflags', '+faststart', output], 60_000);
      return;
    } catch (e) { log('warn', `gif: ${encoder[0]} failed`, e) }
  }
  throw new Error('Could not convert this GIF');
}

/** The loudness of a recording in 64 steps from 0 to 100, as WhatsApp draws it. */
export async function waveform(path: string): Promise<Uint8Array> {
  const pcm = await convert(['-i', path, '-vn', '-ac', '1', '-ar', '8000', '-f', 's16le', 'pipe:1'], 30_000);
  const samples = Math.floor(pcm.length / 2);
  if (samples < 64) throw new Error('recording too short');
  const steps = Array.from({ length: 64 }, (_, i) => {
    const [from, to] = [Math.floor(i * samples / 64), Math.floor((i + 1) * samples / 64)];
    let sum = 0;
    for (let n = from; n < to; n++) sum += Math.abs(pcm.readInt16LE(n * 2));
    return sum / Math.max(1, to - from);
  });
  const top = Math.max(...steps, 1);
  return Uint8Array.from(steps, s => Math.round(s / top * 100));
}

function entry(kind: CallDeviceKind, label: string, route: InputSpec, key = route.input): DeviceEntry {
  const id = createHash('sha256').update(JSON.stringify([kind, route.format, key])).digest('hex');
  return { id, label, route };
}

function probeText(ffmpeg: string, args: string[], timeout?: number) {
  return run(ffmpeg, args, timeout).then(
    result => `${result.stdout}\n${result.stderr}`,
    () => '',
  );
}

export function parsePulseDevices(text: string) {
  return text.split(/\r?\n/).flatMap(line => {
    const device = /^\s*(?:\*\s+)?([a-zA-Z0-9_.-]{1,250})\s+\[([^\x00-\x1f\x7f]+)\]\s*$/.exec(line);
    return device && !device[1]!.startsWith('-') ? [{ name: device[1]!, label: device[2]! }] : [];
  });
}

/** Existing modules only; never load a module or change the system defaults.
 * Only explicitly paired endpoints that FFmpeg also lists can become routes. */
export function parsePulseEchoPairs(text: string) {
  return text.split(/\r?\n/).flatMap(line => {
    const [, module, args] = line.split('\t');
    if (module !== 'module-echo-cancel' || !args) return [];
    const source = /(?:^|\s)source_name=([a-zA-Z0-9_.-]+)(?=\s|$)/.exec(args)?.[1];
    const sink = /(?:^|\s)sink_name=([a-zA-Z0-9_.-]+)(?=\s|$)/.exec(args)?.[1];
    return source && sink ? [{ source, sink }] : [];
  });
}

async function probeDevices(ffmpeg: string): Promise<DeviceCatalog> {
  const choices: DeviceCatalog['choices'] = { microphone: [], camera: [], speaker: [] };
  const defaults: DeviceCatalog['defaults'] = {};
  let echoPairs: DeviceCatalog['echoPairs'];
  if (process.platform === 'win32') {
    const devices = parseDshowDevices(await probeText(ffmpeg, ['-hide_banner', '-list_devices', 'true', '-f', 'dshow', '-i', 'dummy'], 8_000));
    for (const kind of ['microphone', 'camera'] as const) {
      const input = kind === 'microphone' ? 'audio' : 'video';
      // ':' is DirectShow's separator between device specifiers.
      choices[kind] = [...new Set(devices[input])].filter(name => /^[^:\x00-\x1f\x7f]{1,512}$/.test(name))
        .map(name => entry(kind, name, { format: 'dshow', input: `${input}=${name}` }));
      defaults[kind] = choices[kind][0]?.route;
    }
  } else if (process.platform === 'darwin') {
    const devices = avfoundationEntries(await probeText(ffmpeg, ['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', ''], 8_000));
    for (const kind of ['microphone', 'camera'] as const) {
      const audio = kind === 'microphone';
      // AVFoundation also advertises displays; never open those as cameras.
      const listed = audio ? devices.audio : devices.video.filter(device => !/^Capture screen /i.test(device.label));
      choices[kind] = listed.map(({ index, label }) => entry(kind, label, {
        format: 'avfoundation',
        input: audio ? `none:${index}` : `${index}:none`,
      }, listed.filter(found => found.label === label).length === 1 ? label : `${label}\0${index}`));
      if (listed.length) defaults[kind] = { format: 'avfoundation', input: audio ? 'none:default' : 'default:none' };
    }
  } else {
    const formats = await probeText(ffmpeg, ['-hide_banner', '-devices']);
    if (/\bpulse\b/.test(formats)) {
      const [sources, sinks, modules] = await Promise.all([
        probeText(ffmpeg, ['-hide_banner', '-sources', 'pulse']),
        probeText(ffmpeg, ['-hide_banner', '-sinks', 'pulse']),
        probeText('pactl', ['list', 'short', 'modules'], 2_000),
      ]);
      choices.microphone = parsePulseDevices(sources).filter(device => !device.name.endsWith('.monitor'))
        .map(({ name, label }) => entry('microphone', label, { format: 'pulse', input: name }));
      choices.speaker = parsePulseDevices(sinks)
        .map(({ name, label }) => entry('speaker', label, { format: 'pulse', input: name }));
      echoPairs = parsePulseEchoPairs(modules);
      defaults.microphone = { format: 'pulse', input: 'default' };
    } else if (/\balsa\b/.test(formats)) {
      defaults.microphone = { format: 'alsa', input: 'default' };
    }
    if (/\b(?:video4linux2|v4l2)\b/.test(formats)) {
      let files: string[] = [];
      try { files = readdirSync('/dev'); } catch {}
      choices.camera = files.filter(file => /^video\d{1,4}$/.test(file))
        .sort((a, b) => Number(a.slice(5)) - Number(b.slice(5)))
        .map(file => entry('camera', file, { format: 'v4l2', input: `/dev/${file}` }));
      defaults.camera = choices.camera[0]?.route;
    }
  }
  return { choices, defaults, echoPairs };
}

function findDevices(ffmpeg: string, refresh = false): Promise<DeviceCatalog> {
  const now = Date.now();
  if (!deviceCache || deviceCache.ffmpeg !== ffmpeg || refresh || now - deviceCache.at >= DEVICE_TTL_MS) {
    deviceCache = { ffmpeg, at: now, catalog: probeDevices(ffmpeg) };
  }
  return deviceCache.catalog;
}

export async function listCallDevices(): Promise<CallDeviceList> {
  const ffmpeg = commandEnv('FFMPEG_PATH') ?? 'ffmpeg';
  const { choices } = await findDevices(ffmpeg, true);
  const expose = ({ id, label }: DeviceEntry) => ({ id, label });
  return {
    microphones: choices.microphone.map(expose),
    speakers: choices.speaker.map(expose),
    cameras: choices.camera.map(expose),
  };
}

function deviceEntry(catalog: DeviceCatalog, kind: CallDeviceKind, id: unknown): DeviceEntry | undefined {
  if (typeof id !== 'string' || !/^[0-9a-f]{64}$/.test(id)) return;
  return catalog.choices[kind].find(device => device.id === id);
}

/** Only a currently enumerated opaque id can resolve to a named FFmpeg route. */
export async function resolveCallDevice(kind: CallDeviceKind, id: string | null): Promise<InputSpec | undefined> {
  if (!DEVICE_KINDS.includes(kind)) throw new Error('Unknown call device kind.');
  if (id !== null && (typeof id !== 'string' || !/^[0-9a-f]{64}$/.test(id))) {
    throw new Error(`The selected ${kind} is no longer available for calls.`);
  }
  const ffmpeg = commandEnv('FFMPEG_PATH') ?? 'ffmpeg';
  const catalog = await findDevices(ffmpeg);
  if (id === null) {
    const route = catalog.defaults[kind];
    if (!route && kind !== 'speaker') throw new Error(`No ${kind} was found for calls.`);
    return route;
  }
  const device = deviceEntry(catalog, kind, id) ?? deviceEntry(await findDevices(ffmpeg, true), kind, id);
  if (!device) throw new Error(`The selected ${kind} is no longer available for calls.`);
  return device.route;
}

/** Checks tools and picks the default input devices before a call is placed or answered. */
export async function planMedia(wantsVideo: boolean, preferred?: CallDeviceChoices): Promise<MediaPlan> {
  const { ffmpeg, ffplay } = await resolveTools();
  return planWithCatalog({ ffmpeg, ffplay }, await findDevices(ffmpeg), wantsVideo, preferred);
}

export function planWithCatalog(tools: ToolPaths, catalog: DeviceCatalog, wantsVideo: boolean, preferred?: CallDeviceChoices): MediaPlan {
  const devices: CallDeviceState = { selected: { microphone: null, speaker: null, camera: null }, unavailable: [] };
  const choose = (kind: CallDeviceKind) => {
    const wanted = preferred?.[kind];
    const found = deviceEntry(catalog, kind, wanted);
    if (wanted != null && !found && (kind !== 'camera' || wantsVideo)) devices.unavailable.push(kind);
    devices.selected[kind] = found?.id ?? null;
    return found?.route ?? catalog.defaults[kind];
  };
  let audio = choose('microphone');
  let speaker = choose('speaker');
  // The echo filter needs the matching playback reference. A selected
  // echo-cancel source or sink can bring along its other half, but never
  // override a user's explicitly chosen endpoint.
  if (preferred?.speaker == null && audio?.format === 'pulse') {
    const pair = catalog.echoPairs?.find(pair => pair.source === audio?.input);
    const paired = pair && catalog.choices.speaker.find(device => device.route.input === pair.sink);
    if (paired) {
      speaker = paired.route;
      devices.selected.speaker = paired.id;
    }
  } else if (preferred?.microphone == null && speaker?.format === 'pulse') {
    const pair = catalog.echoPairs?.find(pair => pair.sink === speaker?.input);
    const paired = pair && catalog.choices.microphone.find(device => device.route.input === pair.source);
    if (paired) {
      audio = paired.route;
      devices.selected.microphone = paired.id;
    }
  }
  const video = choose('camera');
  if (!audio) throw new Error('No microphone was found for calls.');
  if (wantsVideo && !video) throw new Error('No camera was found for video calls.');
  // Keep the camera in a voice call's plan too: the call can be upgraded to video later.
  return { ...tools, audio, video, speaker, devices };
}

export function audioCaptureArgs(plan: MediaPlan): string[] {
  return [
    '-hide_banner', '-loglevel', 'error',
    '-f', plan.audio.format, '-i', plan.audio.input,
    '-vn', '-ac', '1', '-ar', String(CALL_RATE), '-f', 's16le', '-acodec', 'pcm_s16le', 'pipe:1',
  ];
}

export function videoCaptureArgs(plan: MediaPlan): string[] {
  if (!plan.video) throw new Error('No camera was found for video calls.');
  const filter = `scale=${VIDEO_W}:${VIDEO_H}:force_original_aspect_ratio=decrease,pad=${VIDEO_W}:${VIDEO_H}:(ow-iw)/2:(oh-ih)/2,fps=${VIDEO_FPS},format=yuv420p`;
  return [
    '-hide_banner', '-loglevel', 'error',
    '-f', plan.video.format, '-i', plan.video.input,
    '-an', '-vf', filter, '-pix_fmt', 'yuv420p', '-f', 'rawvideo', 'pipe:1',
  ];
}

export function playbackArgs(): string[] {
  // FFplay 8 no longer takes -ac; -ch_layout works there and in FFmpeg 6+ builds.
  return ['-hide_banner', '-loglevel', 'error', '-nodisp', '-autoexit', '-fflags', 'nobuffer', '-f', 's16le', '-ar', String(CALL_RATE), '-ch_layout', 'mono', '-i', 'pipe:0'];
}

function pulsePlaybackArgs(route: InputSpec): string[] {
  return ['-hide_banner', '-loglevel', 'error', '-f', 's16le', '-ar', String(CALL_RATE),
    '-ch_layout', 'mono', '-i', 'pipe:0', '-f', 'pulse', '-device', route.input, 'whats-rs call'];
}

function waitForCapture(child: ChildProcess, kind: CallDeviceKind): Promise<void> {
  return new Promise((resolve, reject) => {
    const output = child.stdout!;
    const settle = (error?: Error) => {
      clearTimeout(timer);
      output.off('data', ready);
      child.off('error', failed);
      child.off('close', failed);
      if (error) reject(error);
      else resolve();
    };
    const ready = () => settle();
    const failed = () => settle(new Error(`Could not open the selected ${kind} for this call.`));
    const timer = setTimeout(failed, CAPTURE_START_MS);
    output.once('data', ready);
    child.once('error', failed);
    child.once('close', failed);
  });
}

function waitForExit(child: ChildProcess): Promise<void> {
  return new Promise(resolve => {
    const done = () => {
      clearTimeout(timer);
      child.off('close', done);
      resolve();
    };
    const timer = setTimeout(done, CAPTURE_START_MS);
    child.once('close', done);
  });
}

/** Stops a VOIP player and clears its frame clock even when stopping the resource throws. */
function stopPlayer(player: { stop(): unknown } | undefined) {
  if (!player) return;
  try { player.stop(); } catch {}
  try { (player as unknown as { halt?: () => void }).halt?.(); } catch {}
}

/** Encodes sampled raw camera frames to small JPEGs for the in-app self-view. */
export function previewEncodeArgs(): string[] {
  const filter = `scale=${PREVIEW_W}:${PREVIEW_H},format=yuvj420p`;
  return [
    '-hide_banner', '-loglevel', 'error',
    '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-s', `${VIDEO_W}x${VIDEO_H}`, '-r', String(VIDEO_FPS), '-i', 'pipe:0',
    '-an', '-vf', filter, '-f', 'image2pipe', '-vcodec', 'mjpeg', '-q:v', '6', 'pipe:1',
  ];
}

/** Normalizes a sender's reported orientation to 0, 90, 180 or 270 degrees clockwise. */
export function orientationDegrees(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return (((Math.round(value / 90) % 4) + 4) % 4) * 90;
}

/**
 * What WhatsApp Web's renderer does with a received H.264 frame: turn it by the
 * rotation its sender reported (a phone held in portrait sends landscape-coded
 * frames with a 90/270 degree hint), swap its displayed width and height for a
 * quarter turn, and keep that displayed aspect ratio. No padding to 16:9.
 */
export function remoteVideoArgs(plan: MediaPlan, orientation = 0): string[] {
  const turn = orientationDegrees(orientation);
  const rotate = turn === 90 ? 'transpose=1,' : turn === 270 ? 'transpose=2,' : turn === 180 ? 'hflip,vflip,' : '';
  const filter = `${rotate}scale=${REMOTE_MAX}:${REMOTE_MAX}:force_original_aspect_ratio=decrease:force_divisible_by=2,format=yuvj420p`;
  // No `-fflags nobuffer` here: it drops the H.264 access units that carry the SPS/PPS.
  return [
    '-hide_banner', '-loglevel', 'error', '-flags', 'low_delay',
    '-f', 'h264', '-i', 'pipe:0', '-an', '-vf', filter,
    '-f', 'image2pipe', '-vcodec', 'mjpeg', '-q:v', '5', 'pipe:1',
  ];
}

export type FrameSource = 'remote' | 'local';

interface RemoteDecoder {
  process: ChildProcess;
  stream: Readable;
  orientation: number;
  device?: string;
  touched: number;
}

interface MediaSessionOptions {
  call: VoipCall;
  plan: MediaPlan;
  onFrame?: (jpeg: Buffer, source: FrameSource, sender?: string) => void;
  onRemoteStopped?: (sender?: string) => void;
  canWatch?: (sender: string) => boolean;
  onProblem?: (what: string, error?: unknown) => void;
  spawn?: (cmd: string, args: string[], stdio: ('ignore' | 'pipe')[]) => ChildProcess;
}

/** Moves audio and video between one call and the desktop's devices. */
export class MediaSession {
  #call: VoipCall;
  #plan: MediaPlan;
  #onFrame?: (jpeg: Buffer, source: FrameSource, sender?: string) => void;
  #onRemoteStopped?: (sender?: string) => void;
  #canWatch?: (sender: string) => boolean;
  #onProblem: (what: string, error?: unknown) => void;
  #spawnProcess: NonNullable<MediaSessionOptions['spawn']>;
  #destroyed = false;
  #procs = new Set<ChildProcess>();
  #mic?: ChildProcess;
  #micStream?: PassThrough;
  #player?: AudioPlayer;
  #audioResource?: AudioResource;
  #audioSub?: { unsubscribe(): void };
  #incoming?: Readable;
  #speaker?: ChildProcess;
  #speakerMuted = false;
  #cam?: ChildProcess;
  #camStream?: PassThrough;
  #videoPlayer?: VideoPlayer;
  #videoResource?: VideoResource;
  #videoSub?: { unsubscribe(): void };
  #remote = false;
  #remoteDecoders = new Map<string, RemoteDecoder>();
  #remoteListener?: (frame: ReceivedVideoFrame) => void;
  #remoteSweep?: ReturnType<typeof setInterval>;
  #preview?: ChildProcess;
  #previewPending: Buffer = Buffer.alloc(0);
  #previewFrames = 0;
  #lastPreview = 0;
  #previewSplitter = new JpegSplitter();

  constructor(options: MediaSessionOptions) {
    this.#call = options.call;
    this.#plan = { ...options.plan };
    this.#onFrame = options.onFrame;
    this.#onRemoteStopped = options.onRemoteStopped;
    this.#canWatch = options.canWatch;
    this.#onProblem = options.onProblem ?? ((what, error) => log('warn', `call ${what}`, error));
    this.#spawnProcess = options.spawn ?? ((cmd, args, stdio) =>
      spawn(cmd, args, { stdio: stdio as never, shell: false, windowsHide: true }));
  }

  get destroyed() { return this.#destroyed; }
  get videoActive() { return Boolean(this.#videoPlayer); }
  get remoteActive() { return this.#remote; }

  #spawn(cmd: string, args: string[], stdio: ('ignore' | 'pipe')[]): ChildProcess {
    const child = this.#spawnProcess(cmd, args, stdio);
    this.#procs.add(child);
    child.once('close', () => { this.#procs.delete(child); });
    return child;
  }

  #kill(child: ChildProcess | undefined) {
    if (!child) return;
    if (child.exitCode === null) {
      try { child.kill(); } catch {}
    }
  }

  #problem(what: string, error?: unknown) {
    if (!this.#destroyed) this.#onProblem(what, error);
  }

  startAudio() {
    if (this.#destroyed || this.#incoming) return;
    try { this.#startMicrophone(); } catch (error) { this.#problem('microphone', error); }
    this.#incoming = this.#call.receiver.subscribe();
    this.#incoming.on('error', error => this.#problem('audio', error));
    this.#startSpeaker();
  }

  #startMicrophone() {
    // Microphone -> PCM -> AudioPlayer -> call.
    const mic = this.#spawn(this.#plan.ffmpeg, audioCaptureArgs(this.#plan), ['ignore', 'pipe', 'pipe']);
    this.#mic = mic;
    const micStream = new PassThrough();
    micStream.on('error', () => {});
    this.#micStream = micStream;
    let micErr = '';
    mic.stderr!.on('data', d => { micErr = (micErr + String(d)).slice(-2_000); });
    mic.stdout!.pipe(micStream);
    mic.once('error', error => {
      if (this.#mic !== mic) return;
      this.#problem('microphone', error);
      micStream.destroy(error);
    });
    mic.once('close', code => {
      if (this.#mic !== mic) return;
      if (code && code !== 0) this.#problem('microphone', new Error(micErr.trim() || `FFmpeg exited with ${code}`));
      micStream.end();
    });
    try {
      const resource = createAudioResource(micStream, { inputType: StreamType.Raw });
      const player = createAudioPlayer({ behaviors: { noSubscriber: 'pause' } });
      player.on('error', error => this.#problem('audio', error));
      this.#audioResource = resource;
      this.#player = player;
      this.#audioSub = this.#call.subscribe(player);
      player.play(resource);
    } catch (error) {
      this.#stopMicrophone();
      throw error;
    }

  }

  #stopMicrophone() {
    const mic = this.#mic;
    this.#mic = undefined;
    const stream = this.#micStream;
    this.#micStream = undefined;
    stopPlayer(this.#player);
    try { this.#audioSub?.unsubscribe(); } catch {}
    this.#player = undefined;
    this.#audioSub = undefined;
    this.#audioResource = undefined;
    this.#kill(mic);
    stream?.destroy();
  }

  #startSpeaker() {
    const incoming = this.#incoming;
    if (!incoming || this.#speaker) return;
    if (this.#speakerMuted) {
      incoming.resume();
      return;
    }
    // Call -> PCM -> default FFplay output, or a named PulseAudio sink.
    const route = this.#plan.speaker;
    const speaker = this.#spawn(route ? this.#plan.ffmpeg : this.#plan.ffplay,
      route ? pulsePlaybackArgs(route) : playbackArgs(), ['pipe', 'ignore', 'pipe']);
    this.#speaker = speaker;
    let speakerErr = '';
    speaker.stderr!.on('data', d => { speakerErr = (speakerErr + String(d)).slice(-2_000); });
    speaker.stdin!.on('error', () => {});
    speaker.once('error', error => { if (this.#speaker === speaker) this.#problem('audio playback', error); });
    speaker.once('close', code => {
      if (this.#speaker !== speaker) return;
      this.#stopSpeaker();
      if (code && code !== 0) this.#problem('audio playback', new Error(speakerErr.trim() || `Playback exited with ${code}`));
    });
    incoming.pipe(speaker.stdin!);
  }

  #stopSpeaker() {
    const speaker = this.#speaker;
    this.#speaker = undefined;
    if (speaker?.stdin) {
      this.#incoming?.unpipe(speaker.stdin);
      speaker.stdin.destroy();
    }
    this.#kill(speaker);
    this.#incoming?.resume();
  }

  setSpeakerMuted(muted: boolean) {
    if (this.#destroyed || this.#speakerMuted === muted) return;
    this.#speakerMuted = muted;
    if (muted) this.#stopSpeaker();
    else {
      try { this.#startSpeaker(); } catch (error) {
        this.#speakerMuted = true;
        throw error;
      }
    }
  }

  async setDevice(kind: CallDeviceKind, route: InputSpec | undefined) {
    if (this.#destroyed) throw new Error('This call has already ended.');
    const slot = kind === 'microphone' ? 'audio' : kind === 'camera' ? 'video' : 'speaker';
    const previous = this.#plan;
    const current = previous[slot];
    if (current?.format === route?.format && current?.input === route?.input) return;
    if (kind === 'microphone' && !route) throw new Error('No microphone was found for calls.');

    const stop = kind === 'microphone' ? () => this.#stopMicrophone()
      : kind === 'camera' ? () => this.disableVideo() : () => this.#stopSpeaker();
    const start = kind === 'microphone' ? () => this.#startMicrophone()
      : kind === 'camera' ? () => this.enableVideo() : () => this.#startSpeaker();
    const running = kind === 'camera' ? Boolean(this.#videoPlayer) : Boolean(this.#incoming);
    const oldCapture = kind === 'microphone' ? this.#mic : kind === 'camera' ? this.#cam : undefined;
    // FFmpeg may still hold the capture device while exiting. This matters when
    // the default and the named route refer to the same physical device.
    if (running) {
      const closed = oldCapture?.pid && oldCapture.exitCode === null && oldCapture.signalCode === null
        ? waitForExit(oldCapture)
        : undefined;
      stop();
      await closed;
      if (this.#destroyed) throw new Error('This call has already ended.');
    }
    this.#plan = { ...previous, [slot]: route };
    if (!running) return;
    try {
      start();
      const capture = kind === 'microphone' ? this.#mic : kind === 'camera' ? this.#cam : undefined;
      if (capture) await waitForCapture(capture, kind);
    } catch (error) {
      if (this.#destroyed) throw error;
      stop();
      this.#plan = previous;
      try { start(); } catch (recovery) { this.#problem(kind, recovery); }
      throw error;
    }
  }

  /** Starts the camera and feeds it to the call. Throws when there is no camera. */
  enableVideo() {
    if (this.#destroyed || this.#videoPlayer) return;
    if (!this.#plan.video) throw new Error('No camera was found for video calls.');
    const cam = this.#spawn(this.#plan.ffmpeg, videoCaptureArgs(this.#plan), ['ignore', 'pipe', 'pipe']);
    this.#cam = cam;
    const stream = new PassThrough();
    stream.on('error', () => {});
    this.#camStream = stream;
    let camErr = '';
    cam.stderr!.on('data', d => { camErr = (camErr + String(d)).slice(-2_000); });
    cam.stdout!.pipe(stream);
    cam.once('error', error => {
      if (this.#cam !== cam) return;
      this.#problem('camera', error);
      stream.destroy(error);
    });
    cam.once('close', code => {
      if (this.#cam !== cam) return;
      if (code && code !== 0) this.#problem('camera', new Error(camErr.trim() || `FFmpeg exited with ${code}`));
      stream.end();
    });
    const resource = createVideoResource(stream, {
      width: VIDEO_W, height: VIDEO_H, fps: VIDEO_FPS, inputType: VideoStreamType.Raw, bitrate: VIDEO_BITRATE,
    });
    // A second, lighter FFmpeg turns sampled raw frames into a small self-view.
    const preview = this.#spawn(this.#plan.ffmpeg, previewEncodeArgs(), ['pipe', 'pipe', 'pipe']);
    this.#preview = preview;
    this.#previewPending = Buffer.alloc(0);
    this.#previewFrames = 0;
    this.#lastPreview = 0;
    this.#previewSplitter = new JpegSplitter();
    let previewErr = '';
    preview.stderr!.on('data', d => { previewErr = (previewErr + String(d)).slice(-2_000); });
    preview.stdin!.on('error', () => {});
    preview.once('error', error => { if (this.#preview === preview) this.#problem('self view', error); });
    preview.once('close', code => {
      if (this.#preview === preview && code && code !== 0) this.#problem('self view', new Error(previewErr.trim() || `FFmpeg exited with ${code}`));
    });
    preview.stdout!.on('data', (chunk: Buffer) => {
      if (this.#preview !== preview) return;
      for (const jpeg of this.#previewSplitter.push(chunk)) {
        const now = performance.now();
        if (now - this.#lastPreview < PREVIEW_GAP_MS) continue;
        this.#lastPreview = now;
        try { this.#onFrame?.(jpeg, 'local'); } catch (error) { this.#problem('self view', error); }
      }
    });
    // Every raw frame also goes to the preview encoder at a low sampling rate.
    stream.on('data', (chunk: Buffer) => {
      const encoder = this.#preview;
      if (this.#camStream !== stream || !encoder || encoder.exitCode !== null) return;
      this.#previewPending = this.#previewPending.length ? Buffer.concat([this.#previewPending, chunk]) : chunk;
      while (this.#previewPending.length >= FRAME_BYTES) {
        const frame = this.#previewPending.subarray(0, FRAME_BYTES);
        this.#previewPending = this.#previewPending.subarray(FRAME_BYTES);
        if (this.#previewFrames++ % PREVIEW_EVERY === 0 && !encoder.stdin!.writableNeedDrain) {
          try { encoder.stdin!.write(frame); } catch {}
        }
      }
      if (this.#previewPending.length > FRAME_BYTES * 2) {
        // Drop only whole frames so the remainder stays aligned with the next raw frame.
        this.#previewPending = this.#previewPending.subarray(this.#previewPending.length - (this.#previewPending.length % FRAME_BYTES));
      }
    });
    const player = createVideoPlayer({ behaviors: { noSubscriber: 'pause' } });
    player.on('error', error => this.#problem('video', error));
    this.#videoResource = resource;
    this.#videoPlayer = player;
    this.#videoSub = this.#call.subscribe(player);
    player.play(resource);
  }

  #stopPreview() {
    const preview = this.#preview;
    this.#preview = undefined;
    this.#previewPending = Buffer.alloc(0);
    try { preview?.stdin?.destroy(); } catch {}
    this.#kill(preview);
  }

  disableVideo() {
    stopPlayer(this.#videoPlayer);
    try { this.#videoSub?.unsubscribe(); } catch {}
    this.#videoSub = undefined;
    this.#videoPlayer = undefined;
    this.#videoResource = undefined;
    this.#stopPreview();
    const cam = this.#cam;
    this.#cam = undefined;
    this.#kill(cam);
    this.#camStream?.destroy();
    this.#camStream = undefined;
  }

  #dropRemoteDecoder(sender: string, notify: boolean) {
    const decoder = this.#remoteDecoders.get(sender);
    if (!decoder) return;
    this.#remoteDecoders.delete(sender);
    decoder.stream.unpipe();
    decoder.stream.destroy();
    decoder.process.stdin?.destroy();
    this.#kill(decoder.process);
    if (notify) this.#onRemoteStopped?.(sender || undefined);
  }

  stopRemoteVideo(jid?: string) {
    for (const [sender, decoder] of this.#remoteDecoders) {
      if ((!sender && !this.#call.isGroup) || (jid && (sender === jid || decoder.device === jid))) {
        this.#dropRemoteDecoder(sender, true);
      }
    }
  }

  /** One keyframe-gated stream per sender. Never pass the group's mixed call id to the decoder. */
  #startRemoteDecoder(sender: string, orientation: number, device?: string) {
    const existing = this.#remoteDecoders.get(sender);
    if (!existing && this.#remoteDecoders.size >= MAX_REMOTE_DECODERS) return;
    this.#dropRemoteDecoder(sender, false);
    const stream = this.#call.receiver.video(device || sender || undefined);
    let decoder: ChildProcess;
    try {
      decoder = this.#spawn(this.#plan.ffmpeg, remoteVideoArgs(this.#plan, orientation), ['pipe', 'pipe', 'pipe']);
    } catch (error) {
      stream.destroy();
      this.#onRemoteStopped?.(sender || undefined);
      this.#problem('remote video', error);
      return;
    }
    const live: RemoteDecoder = { process: decoder, stream, orientation, device, touched: performance.now() };
    this.#remoteDecoders.set(sender, live);
    let err = '';
    decoder.stderr!.on('data', d => { err = (err + String(d)).slice(-2_000); });
    decoder.stdin!.on('error', () => {});
    const failed = (error?: unknown) => {
      if (this.#remoteDecoders.get(sender) !== live) return;
      this.#dropRemoteDecoder(sender, true);
      if (error) this.#problem('remote video', error);
    };
    decoder.once('error', failed);
    decoder.once('close', code => failed(code ? new Error(err.trim() || `FFmpeg exited with ${code}`) : undefined));
    stream.on('error', failed);
    stream.pipe(decoder.stdin!);
    const splitter = new JpegSplitter();
    let lastFrame = -Infinity;
    decoder.stdout!.on('data', (chunk: Buffer) => {
      if (this.#remoteDecoders.get(sender) !== live) return;
      for (const jpeg of splitter.push(chunk)) {
        const now = performance.now();
        if (now - lastFrame < REMOTE_FPS_GAP_MS) continue;
        lastFrame = now;
        try { this.#onFrame?.(jpeg, 'remote', sender || undefined); } catch (error) { this.#problem('remote video', error); }
      }
    });
  }

  /**
   * Decodes the other side's H.264 stream into JPEG frames for the app. Like
   * WhatsApp Web's renderer, follows the rotation the sender reports and keeps
   * the rotated aspect ratio, so a portrait phone arrives as a portrait picture.
   */
  watchRemoteVideo() {
    if (this.#destroyed || this.#remote) return;
    this.#remote = true;
    const receiver = this.#call.videoReceiver;
    if (receiver && typeof receiver.on === 'function') {
      this.#remoteListener = (frame: ReceivedVideoFrame) => {
        const sender = this.#call.isGroup ? frame.sender : '';
        if (this.#call.isGroup && (!sender || this.#canWatch?.(sender) === false)) return;
        if (sender && this.#remoteDecoders.has('')) this.#dropRemoteDecoder('', true);
        const device = sender ? frame.device || sender : undefined;
        const orientation = orientationDegrees(frame.orientation);
        const active = this.#remoteDecoders.get(sender);
        if (!active || active.orientation !== orientation || active.device !== device) {
          this.#startRemoteDecoder(sender, orientation, device);
        } else {
          active.touched = performance.now();
        }
      };
      receiver.on('frame', this.#remoteListener);
    }
    this.#remoteSweep = setInterval(() => {
      const time = performance.now();
      for (const [sender, decoder] of this.#remoteDecoders) {
        if (time - decoder.touched > REMOTE_IDLE_MS) this.#dropRemoteDecoder(sender, true);
      }
    }, REMOTE_IDLE_MS / 2);
    if (!this.#call.isGroup) this.#startRemoteDecoder('', 0);
  }

  destroy() {
    if (this.#destroyed) return;
    this.#destroyed = true;
    this.#stopMicrophone();
    this.#stopSpeaker();
    this.#incoming?.destroy();
    this.#incoming = undefined;
    this.disableVideo();

    if (this.#remoteListener) {
      try { this.#call.videoReceiver?.off('frame', this.#remoteListener); } catch {}
      this.#remoteListener = undefined;
    }
    this.#remote = false;
    clearInterval(this.#remoteSweep);
    for (const sender of this.#remoteDecoders.keys()) this.#dropRemoteDecoder(sender, false);

    for (const proc of this.#procs) this.#kill(proc);
  }
}
