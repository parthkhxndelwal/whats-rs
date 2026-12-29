import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { test } from 'node:test';
import { spawn, type ChildProcess } from 'node:child_process';
import { MediaSession } from '../src/media.ts';
import type { MediaPlan } from '../src/media.ts';

// `sort` (Windows) and `cat` (POSIX) keep reading stdin with unknown arguments.

const HANGING_TOOL = process.platform === 'win32' ? 'sort' : 'cat';
const PLAN: MediaPlan = {
  ffmpeg: HANGING_TOOL,
  ffplay: HANGING_TOOL,
  audio: { format: 'dshow', input: 'audio=Microphone' },
  video: { format: 'dshow', input: 'video=Camera' },
};

class FakeCall extends EventEmitter {
  isGroup = false;
  players: any[] = [];
  unsubscribed = 0;
  incoming = new PassThrough();
  receiver = {
    subscribe: () => this.incoming,
    video: () => new PassThrough(),
  };
  videoReceiver = new EventEmitter();
  subscribe(player: unknown) {
    this.players.push(player);
    return { unsubscribe: () => { this.unsubscribed++ } };
  }
}

class FakeProcess extends EventEmitter {
  pid = 123;
  exitCode: number | null = null;
  signalCode: string | null = null;
  stdin = new PassThrough();
  stdout = new PassThrough();
  stderr = new PassThrough();
  killed = false;
  received: Buffer[] = [];
  args: string[];
  constructor(args: string[]) {
    super();
    this.args = args;
    this.stdin.on('data', chunk => this.received.push(chunk));
  }
  kill() {
    this.killed = true;
    this.signalCode = 'SIGTERM';
    this.emit('close', null, this.signalCode);
    return true;
  }
}

function syntheticMedia() {
  const call = new FakeCall();
  const children: FakeProcess[] = [];
  const session = new MediaSession({
    call: call as never, plan: PLAN, onProblem: () => {},
    spawn: (_cmd, args) => {
      const child = new FakeProcess(args);
      children.push(child);
      queueMicrotask(() => {
        if (args.includes('audio=Broken')) {
          child.exitCode = 1;
          child.emit('close', 1);
        } else {
          child.stdout.write(Buffer.alloc(4));
        }
      });
      return child as unknown as ChildProcess;
    },
  });
  return { session, call, children };
}

test('speaker mute stops playback, drains incoming PCM, and reopens without replay', async () => {
  const { session, call, children } = syntheticMedia();
  try {
    session.startAudio();
    const [mic, speaker] = children;
    call.incoming.write(Buffer.from('before'));
    assert.equal(Buffer.concat(speaker!.received).toString(), 'before');
    session.setSpeakerMuted(true);
    assert.equal(speaker!.killed, true);
    assert.equal(mic!.killed, false);
    call.incoming.write(Buffer.from('muted'));
    await new Promise<void>(resolve => setImmediate(resolve));
    await session.setDevice('speaker', { format: 'pulse', input: 'alsa_output.usb' });
    assert.equal(children.length, 2);
    session.setSpeakerMuted(false);
    const resumed = children.at(-1)!;
    assert.deepEqual(resumed.args.slice(-4), ['pulse', '-device', 'alsa_output.usb', 'whats-rs call']);
    call.incoming.write(Buffer.from('after'));
    assert.equal(Buffer.concat(resumed.received).toString(), 'after');
    assert.equal(call.players.length, 1);
  } finally {
    session.destroy();
  }
});

test('microphone and camera can rebind while preserving the other media', async () => {
  const { session, children } = syntheticMedia();
  try {
    session.startAudio();
    const [firstMic, speaker] = children;
    await session.setDevice('microphone', { format: 'dshow', input: 'audio=USB' });
    assert.equal(firstMic!.killed, true);
    assert.equal(speaker!.killed, false);
    assert.ok(children.at(-1)!.args.includes('audio=USB'));
    await assert.rejects(session.setDevice('microphone', { format: 'dshow', input: 'audio=Broken' }), /Could not open/);
    assert.ok(children.at(-1)!.args.includes('audio=USB'), 'the last working capture is reopened');

    const before = children.length;
    await session.setDevice('camera', { format: 'dshow', input: 'video=USB' });
    assert.equal(children.length, before, 'an off camera must stay off');
    session.enableVideo();
    const camera = children[before]!;
    assert.ok(camera.args.includes('video=USB'));
    await session.setDevice('camera', PLAN.video);
    assert.equal(camera.killed, true);
    assert.ok(children.at(-2)!.args.includes('video=Camera'));
    assert.equal(session.videoActive, true);
    assert.equal(speaker!.killed, false);
  } finally {
    session.destroy();
  }
});

function breakStop(player: any) {
  const original = player.stop;
  player.stop = () => { throw new Error('stopped already'); };
  return () => {
    player.stop = original;
    try { original.call(player); } catch {}
    try { player.halt?.(); } catch {}
  };
}

test('MediaSession.destroy still tears down media and listeners when videoPlayer.stop throws', () => {
  const call = new FakeCall();
  const session = new MediaSession({
    call: call as never,
    plan: PLAN,
    spawn: (_cmd, args) => new FakeProcess(args) as unknown as ChildProcess,
  });
  let restore: (() => void) | undefined;
  try {
    session.enableVideo();
    session.watchRemoteVideo();
    assert.equal(session.videoActive, true);
    assert.equal(session.remoteActive, true);
    assert.equal(call.videoReceiver.listenerCount('frame'), 1);
    assert.equal(call.players.length, 1);
    restore = breakStop(call.players[0]);

    assert.doesNotThrow(() => session.destroy());
    assert.equal(session.destroyed, true);
    assert.equal(session.videoActive, false);
    assert.equal(session.remoteActive, false);
    assert.equal(call.unsubscribed, 1);
    assert.equal(call.videoReceiver.listenerCount('frame'), 0);
    assert.equal(call.players[0].timer, undefined, 'a throwing stop must not leave the video clock running');
  } finally {
    session.destroy();
    restore?.();
  }
});

test('MediaSession.disableVideo keeps cleaning up when videoPlayer.stop throws', () => {
  const call = new FakeCall();
  const session = new MediaSession({
    call: call as never,
    plan: PLAN,
    spawn: (_cmd, args) => new FakeProcess(args) as unknown as ChildProcess,
  });
  let restore: (() => void) | undefined;
  try {
    session.enableVideo();
    restore = breakStop(call.players[0]);
    assert.doesNotThrow(() => session.disableVideo());
    assert.equal(session.videoActive, false);
    assert.equal(call.unsubscribed, 1);
    assert.equal(session.destroyed, false);
    assert.equal(call.players[0].timer, undefined, 'disableVideo must halt the player even when stop throws');
  } finally {
    session.destroy();
    restore?.();
  }
});

test('a program that never started is never signalled', async () => {
  const child = spawn('/no/such/program');
  const failed = new Promise(resolve => child.once('error', resolve));
  // Signal 0 only asks whether there is something to signal.
  assert.equal(child.kill(0), false);
  await failed;
});
