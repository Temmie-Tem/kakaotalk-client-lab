import assert from 'node:assert/strict';
import { once } from 'node:events';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Duplex } from 'node:stream';
import test from 'node:test';
import { setImmediate as turn } from 'node:timers/promises';
import { DaemonClient, DaemonError } from '../client.js';

function harness(t, options = {}) {
  const channels = { command: [], subscription: [] };
  function transport(channel) {
    const lines = [];
    const stream = new Duplex({
      read() {},
      write(chunk, encoding, done) { lines.push(chunk.toString()); done(); },
    });
    function answer(index, result) {
      stream.push(JSON.stringify({ id: JSON.parse(lines[index]).id, ok: true, result }) + '\n');
    }
    channels[channel].push({ stream, lines, answer });
    return stream;
  }
  const client = new DaemonClient({ transport, ...options });
  t.after(() => client.close());
  return { ...channels, client };
}

// Independent of the experimental MockTimers API, which varies across Node 20+.
function clock(t) {
  const timers = new Map();
  let now = 0;
  t.mock.method(globalThis, 'setTimeout', (fn, ms) => {
    timers.set(fn, now + ms);
    return fn;
  });
  t.mock.method(globalThis, 'clearTimeout', fn => timers.delete(fn));
  return ms => {
    now += ms;
    for (const [fn, due] of timers) {
      if (due <= now) {
        timers.delete(fn);
        fn();
      }
    }
  };
}

test('matches concurrent requests by id, including out-of-order errors', async t => {
  const { client, command } = harness(t);
  const a = client.status();
  const b = client.chats();
  const c = client.history(7, 2);
  assert.equal(command.length, 1);
  const { stream, lines, answer } = command[0];
  assert.deepEqual(lines.map(line => JSON.parse(line)), [
    { id: 1, cmd: 'status', args: {} },
    { id: 2, cmd: 'chats', args: {} },
    { id: 3, cmd: 'history', args: { chat_id: 7, limit: 2 } },
  ]);
  answer(2, [{ log_id: 8 }]);
  stream.push('{"id":2,"ok":false,"error":{"code":"offline","message":"session is not online"}}\n');
  answer(0, { event: 'state', state: 'online', user_id: 4 });
  await assert.rejects(b, err => err instanceof DaemonError && err.code === 'offline' &&
    err.message === 'session is not online');
  assert.equal((await a).user_id, 4);
  assert.deepEqual(await c, [{ log_id: 8 }]);
});

test('per-request timeout ignores a late reply and never replays the write', async t => {
  const tick = clock(t);
  const { client, command } = harness(t, { timeoutMs: 50 });
  const first = client.send(1, 'hi');
  tick(10);
  const next = client.chats();
  tick(40);
  await assert.rejects(first, { name: 'DaemonError', code: 'timeout' });
  const { lines, answer } = command[0];
  answer(0, { log_id: 5 });
  answer(1, []);
  assert.deepEqual(await next, []);
  tick(50000);
  assert.equal(command.length, 1);
  assert.equal(lines.length, 2);
});

test('disconnect rejects pending work, new command opens a fresh channel', async t => {
  const { client, command } = harness(t);
  const write = client.send(3, 'hello');
  command[0].stream.push(null);
  await assert.rejects(write, { code: 'disconnected' });
  const fresh = client.status();
  assert.equal(command.length, 2);
  assert.deepEqual(command[1].lines.map(s => JSON.parse(s).cmd), ['status']);
  client.close();
  await assert.rejects(fresh, { code: 'closed' });
  await assert.rejects(client.chats(), { code: 'closed' });
});

test('draining stops new work but lets in-flight writes finish within their original deadline', async t => {
  const tick = clock(t);
  const { client, command } = harness(t, { timeoutMs: 100 });
  const confirmed = client.reply(1, 2, 'a');
  const uncertain = client.reply(3, 4, 'b');
  tick(90);
  client.close({ drain: true });
  await assert.rejects(client.status(), { code: 'closed' });
  command[0].answer(0, { log_id: 8 });
  assert.deepEqual(await confirmed, { log_id: 8 });
  assert.equal(command[0].stream.destroyed, false);
  tick(10);
  await assert.rejects(uncertain, { code: 'timeout' });
  assert.equal(command[0].stream.destroyed, true);
  assert.equal(command[0].lines.length, 2);
});

test('preserves i64 tokens in nested JSON and quoted message text in both directions', async t => {
  const { client, command } = harness(t);
  const chat = '9007199254740993';
  const log = 9223372036854775807n;
  const text = 'a "quote" \\ 9007199254740995\n한글';
  const a = client.send(chat, text);
  const b = client.reply(BigInt(chat), log.toString(), text);
  const { lines, stream } = command[0];
  assert.equal(lines[0], `{"id":1,"cmd":"send","args":{"chat_id":${chat},"text":${JSON.stringify(text)}}}\n`);
  assert.equal(lines[1], `{"id":2,"cmd":"reply","args":{"chat_id":${chat},"log_id":${log},"text":${JSON.stringify(text)}}}\n`);
  stream.push(`{"id":1,"ok":true,"result":{"chat_id":${chat},"log_id":${log}}}\n` +
    `{"id":2,"ok":true,"result":[{"message":${JSON.stringify(text)},"prev_id":9007199254740991}]}\n`);
  assert.deepEqual(await a, { chat_id: chat, log_id: log.toString() });
  assert.deepEqual(await b, [{ message: text, prev_id: Number.MAX_SAFE_INTEGER }]);
});

test('rejects invalid IDs, oversized UTF-8 and command-channel subscribe before connecting', async t => {
  const { client, command } = harness(t);
  for (const id of [0, -5, 9.5, 2 ** 53, '1,"log_id":2', 9223372036854775808n]) {
    await assert.rejects(client.send(id, 'x'), { code: 'bad_request' });
  }
  await assert.rejects(client.send(7, '한'.repeat(22000)), { code: 'bad_request' });
  await assert.rejects(client.request('subscribe'), { code: 'bad_request' });
  assert.equal(command.length, 0);
});

test('inspect keeps 64-bit source IDs and unmasked attachments on the local channel', async t => {
  const { client, command } = harness(t);
  const log = '9223372036854775807';
  const result = client.inspect(7, log);
  const { lines, stream } = command[0];
  assert.equal(lines[0], `{"id":1,"cmd":"inspect","args":{"chat_id":7,"log_id":${log}}}\n`);
  stream.push(`{"id":1,"ok":true,"result":{"attachment":{"k":"local","src_logId":${log}}}}\n`);
  assert.deepEqual(await result, { attachment: { k: 'local', src_logId: log } });
});

test('reaction, mark_read and generic helper fields match daemon', async t => {
  const { client, command } = harness(t);
  const results = [client.react('7', 8n, '1_2'), client.unreact(7, '8', '1_2'),
    client.markRead(7, 8), client.request('forward', { from_chat_id: '7', log_id: 8n, to_chat_id: 3 })];
  const { lines, answer } = command[0];
  const common = { chat_id: 7, log_id: 8 };
  assert.deepEqual(lines.map(line => JSON.parse(line)), [
    { id: 1, cmd: 'react', args: { ...common, item: '1_2' } },
    { id: 2, cmd: 'unreact', args: { ...common, item: '1_2' } },
    { id: 3, cmd: 'mark_read', args: common },
    { id: 4, cmd: 'forward', args: { from_chat_id: 7, log_id: 8, to_chat_id: 3 } },
  ]);
  lines.forEach((_, index) => answer(index, common));
  await Promise.all(results);
});

test('separate subscription handles fragmented UTF-8, coalesced events, state and error', async t => {
  const { client, command, subscription } = harness(t);
  const all = [];
  const events = client.events().on('event', row => all.push(row));
  assert.equal(client.events(), events);
  const state = once(events, 'state');
  const status = client.status();
  await turn();
  assert.equal(subscription.length, 1);
  const { stream, lines, answer } = subscription[0];
  assert.deepEqual(JSON.parse(lines[0]), { id: 2, cmd: 'subscribe', args: {} });
  answer(0, { subscribed: true });
  const bytes = Buffer.from('{"event":"state","user_id":7,"state":"online"}\n' +
    '{"event":"message","log_id":9007199254740995,"chat_log":{"message":"한글"}}\n' +
    '{"event":"read","chat_id":1}\n{"event":"error","error":{"code":"slow_subscriber","message":"event queue full"}}\n');
  const split = bytes.indexOf('한') + 1;
  stream.push(bytes.subarray(0, 3));
  stream.push(bytes.subarray(3, split));
  await turn();
  assert.equal(all.length, 1);
  stream.push(bytes.subarray(split));
  command[0].answer(0, { state: 'online' });
  await status;
  assert.deepEqual((await state)[0], all[0]);
  assert.deepEqual(all.map(e => e.event), ['state', 'message', 'read', 'error']);
  assert.equal(all[1].chat_log.message, '한글');
  assert.equal(all[1].log_id, '9007199254740995');
});

test('subscription reconnects at 1..30 seconds, resets on state and cancels on close', async t => {
  const tick = clock(t);
  const { client, subscription } = harness(t);
  const delays = [];
  client.events().on('reconnect', ({ delayMs }) => delays.push(delayMs));
  await turn();
  for (const delay of [1000, 2000, 4000, 8000, 16000, 30000, 30000]) {
    const before = subscription.length;
    subscription.at(-1).stream.push(null);
    await turn();
    assert.equal(delays.at(-1), delay);
    tick(delay - 1);
    assert.equal(subscription.length, before);
    tick(1);
    assert.equal(subscription.length, before + 1);
  }
  const { answer, stream } = subscription.at(-1);
  answer(0, { subscribed: true });
  stream.push('{"event":"state","user_id":7,"state":"connecting"}\n');
  stream.push(null);
  await turn();
  assert.equal(delays.at(-1), 1000);
  client.close();
  tick(60000);
  assert.equal(subscription.length, 8);
});

test('no events before subscribe acknowledgement, stalled handshake times out', async t => {
  const tick = clock(t);
  const { client, subscription } = harness(t, { timeoutMs: 50 });
  const errors = [];
  const received = [];
  client.events().on('reconnect', ({ error }) => errors.push(error.code)).on('event', e => received.push(e));
  await turn();
  subscription[0].stream.push('{"event":"message"}\n');
  await turn();
  tick(1000);
  tick(50);
  assert.deepEqual(errors, ['protocol', 'timeout']);
  assert.deepEqual(received, []);
});

test('discovery requires a private directory, unambiguous path and real socket', async t => {
  const temp = mkdtempSync(join(tmpdir(), 'kakaolab-test-'));
  const dir = join(temp, 'kakaolab');
  const old = { ...process.env };
  t.after(() => {
    for (const key of ['XDG_RUNTIME_DIR', 'KAKAOLAB_USER_ID']) {
      if (old[key] === undefined) delete process.env[key];
      else process.env[key] = old[key];
    }
    rmSync(temp, { recursive: true });
  });
  process.env.XDG_RUNTIME_DIR = temp;
  delete process.env.KAKAOLAB_USER_ID;
  mkdirSync(dir, { mode: 0o700 });
  const file = join(dir, '7.sock');
  writeFileSync(file, '', { mode: 0o600 });
  symlinkSync(file, join(dir, '8.sock'));
  chmodSync(dir, 0o750);
  await assert.rejects(new DaemonClient().status(), { code: 'permission' });
  chmodSync(dir, 0o700);
  await assert.rejects(new DaemonClient().status(), { code: 'socket' });
  process.env.KAKAOLAB_USER_ID = '8';
  await assert.rejects(new DaemonClient().status(), { code: 'permission' });
  await assert.rejects(new DaemonClient({ socketPath: file }).status(), { code: 'permission' });
});

test('optional Unix integration checks permissions before dial', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'kakaolab-sock-'));
  const socketPath = join(dir, '7.sock');
  const server = createServer(socket => socket.once('data', data => {
    const { id } = JSON.parse(data);
    socket.end(JSON.stringify({ id, ok: true, result: [] }) + '\n');
  }));
  const client = new DaemonClient({ socketPath });
  t.after(() => {
    client.close();
    server.close();
    rmSync(dir, { recursive: true });
  });
  try {
    server.listen(socketPath);
    await once(server, 'listening');
  } catch (error) {
    if (['EPERM', 'EACCES'].includes(error.code)) return t.skip('Unix socket bind denied');
    throw error;
  }
  chmodSync(socketPath, 0o660);
  await assert.rejects(client.chats(), { code: 'permission' });
  chmodSync(socketPath, 0o600);
  assert.deepEqual(await client.chats(), []);
});
