import assert from 'node:assert/strict';
import test from 'node:test';
import { setImmediate as turn } from 'node:timers/promises';
import { DaemonClient, DaemonError } from '../client.js';
import { inspectBot } from '../examples/inspect.js';

const sourceId = '9223372036854775807';

async function setup(t, options = {}) {
  const calls = [];
  const client = new DaemonClient();
  client.events = () => client;
  client.source = { kind: 1, type_name: 'text', message: '비밀😺', attachment: null };
  client.request = async (cmd, args) => {
    if (cmd === 'status') return { user_id: 123 };
    if (cmd === 'mark_read') { client.reads = (client.reads ?? 0) + 1; return {}; }
    calls.push({ cmd, args });
    if (cmd === client.fail) throw new DaemonError(client.code, client.detail ?? 'private daemon detail');
    return cmd === 'inspect' ? client.source : {};
  };
  const bot = inspectBot('7, 9', { cooldownMs: 0, log() {}, ...options, client });
  t.after(() => bot.stop());
  await bot.start();
  async function push(message, log = {}, chat_id = 7) {
    client.emit('event', { event: 'message', chat_id, log_id: 42,
      chat_log: { message, author_id: 11, kind: 26, src_log_id: sourceId, ...log } });
    for (let i = 0; i < 4; i++) await turn(); // mark_read precedes each command
  }
  const replies = () => calls.filter(c => c.cmd === 'reply').map(c => c.args.text);
  return { client, calls, push, replies };
}

test('inspect example requires a chat list and exact reply commands with a valid source', async t => {
  for (const chats of [undefined, '', '7,', 'bad', '0']) assert.throws(() => inspectBot(chats));
  const { calls, push, replies } = await setup(t);
  await push('!json', { author_id: 123 });
  await push('!copy', {}, 8);
  await push('!jsonx');
  await push('hello !copy');
  assert.deepEqual(calls, []);
  await push('!json', { kind: 1 });
  await push('!copy', { src_log_id: undefined });
  await push('!copy', { src_log_id: -1 });
  await push('!json 42');
  await push('!help');
  assert.equal(calls.length, 5);
  assert.equal(replies().length, 5);
  assert.match(replies().at(-1), /!send.*!fmt.*owner/);
  for (const text of replies()) assert.match(text, /^\[bot\] .*답장.*!json.*!copy/);
});

test('json looks up the precise source, replies to the trigger and only shows text length', async t => {
  const { calls, push } = await setup(t);
  await push('!json');
  assert.deepEqual(calls, [
    { cmd: 'inspect', args: { chat_id: '7', log_id: sourceId } },
    { cmd: 'reply', args: { chat_id: '7', log_id: '42', text: '[bot] type 1 (text)\n{"message_len":3}' } },
  ]);
});

test('json masks card metadata in the header and body, and handles scalar attachments', async t => {
  const { client, push, replies } = await setup(t);
  client.source = { kind: 71, type_name: 'card', message: 'private', attachment: {
    P: { TP: 'Feed', SID: '123456789', A: { code: 'secret' } }, K: { url: 'https://host/a?token=x' },
  } };
  await push('!json');
  client.source = { kind: 100, type_name: 'template card', attachment: { P: { SID: 'vote' } } };
  await push('!json');
  client.source = { kind: 1, type_name: 'text', attachment: false, message: 'private' };
  await push('!json');
  assert.deepEqual(replies(), [
    '[bot] type 71 (card) · Feed · SID=<id>\n{"P":{"TP":"Feed","SID":"<id>","A":{"code":"<6자>"}},"K":{"url":"https://host/a?…"}}',
    '[bot] type 100 (template card) · SID=vote\n{"P":{"SID":"vote"}}',
    '[bot] type 1 (text)\nfalse',
  ]);
});

test('900 Unicode scalars include the marker and truncation notice, without splitting emoji', async t => {
  const { client, push, replies } = await setup(t);
  const overhead = Array.from('[bot] type 2 (photo)\n{"name":""}').length;
  const name = '한' + '😺'.repeat(900 - overhead - 1);
  client.source = { kind: 2, type_name: 'photo', attachment: { name } };
  await push('!json');
  client.source.attachment.name += '글';
  await push('!json');
  const [full, clipped] = replies();
  assert.equal(full, '[bot] type 2 (photo)\n' + JSON.stringify({ name }));
  assert.equal(Array.from(clipped).length, 900);
  assert.match(clipped, /😺 …\(잘림\)$/u);
});

test('copy forwards only text and photos in the same chat, never the trigger or a hidden source', async t => {
  const { client, calls, push, replies } = await setup(t);
  await push('!copy');
  client.source = { kind: 2, type_name: 'photo' };
  await push('!copy', { src_log_id: 12 }, 9);
  client.source.hidden = true;
  await push('!copy');
  client.source = { kind: 71, type_name: 'card' };
  await push('!copy');
  assert.deepEqual(calls.filter(c => c.cmd === 'forward'), [
    { cmd: 'forward', args: { chat_id: '7', log_id: sourceId, to_chat_id: '7' } },
    { cmd: 'forward', args: { chat_id: '9', log_id: '12', to_chat_id: '9' } },
  ]);
  assert.deepEqual(replies(), ['[bot] 가려진 메시지', '[bot] type 71 (card)은 아직 복사할 수 없음']);
});

test('daemon errors give short Korean notices without retry or daemon details', async t => {
  const { client, calls, push, replies } = await setup(t);
  for (const [cmd, code, expected] of [
    ['inspect', 'not_found', /캐시/], ['inspect', 'offline', /오프라인/],
    ['forward', 'missing_log', /원본/], ['forward', 'timeout', /결과/],
    ['forward', 'rate_limited', /한도/], ['forward', 'other', /처리할 수 없음/],
  ]) {
    client.fail = cmd;
    client.code = code;
    await push('!copy');
    assert.match(replies().at(-1), expected);
  }
  assert.equal(calls.filter(c => c.cmd === 'forward').length, 4);
  assert.equal(replies().length, 6);
  assert.ok(replies().every(text => text.startsWith('[bot] ') && !text.includes('private')));
});

test('forwards and replies consume the same cooldown and minute budget', async t => {
  const { calls, push } = await setup(t, { cooldownMs: 2000, maxRepliesPerMinute: 2 });
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  await push('!copy');
  await push('!json');
  await push('!copy');
  await push('!help', {}, 9);
  now += 2000;
  await push('!copy');
  assert.deepEqual(calls.filter(c => c.cmd !== 'inspect').map(c => c.cmd), ['forward', 'reply']);
});

test('send and fmt require a configured owner', async t => {
  for (const owners of ['', '111']) {
    const warnings = [];
    const { push, replies, calls } = await setup(t, { owners, log: message => warnings.push(message) });
    if (!owners) assert.match(warnings[0], /!send.*!fmt/);
    await push('!send {}');
    await push('!fmt **a**');
    assert.deepEqual(calls.map(c => c.cmd), ['reply', 'reply']);
    assert.deepEqual(replies(), ['[bot] !send는 owner만 사용할 수 있음', '[bot] !fmt는 owner만 사용할 수 있음']);
  }
});

test('fmt sends type 1 with formatting before the bot suffix', async t => {
  const { push, calls } = await setup(t, { owners: '11' });
  await push('!fmt 😀  **가\n나**||다||', { kind: 1 });
  await push('!fmt 안녕~');
  assert.deepEqual(calls, [
    { cmd: 'send_raw', args: { chat_id: '7', type: 1, msg: '😀  가\n나다 [bot]',
      extra: { richText: { bold: [[4, 3]] }, spoilers: [{ loc: 7, len: 1 }] } } },
    { cmd: 'send_raw', args: { chat_id: '7', type: 1, msg: '안녕~ [bot]' } },
  ]);
});

test('fmt gives usage for empty or blank text and reports a failed send once', async t => {
  const { push, calls, replies, client } = await setup(t, { owners: '11' });
  await push('!fmt');
  await push('!fmt ** \n **');
  client.fail = 'send_raw';
  client.code = 'timeout';
  client.detail = 'no response';
  await push('!fmt **가**');
  assert.deepEqual(calls.map(c => c.cmd), ['reply', 'reply', 'send_raw', 'reply']);
  assert.deepEqual(replies(), ['[bot] 사용법: !fmt <text>', '[bot] 사용법: !fmt <text>',
    '[bot] 전송 실패: timeout no response']);
});

test('send checks JSON shape and forwards the owner’s stringified extra to the same chat', async t => {
  const { push, calls } = await setup(t, { owners: '12, 011' });
  for (const text of ['{', '[]', '{"type":0}', '{"type":1,"extra":"[]"}']) {
    await push('!send ' + text);
  }
  assert.deepEqual(calls.map(c => c.cmd), Array(4).fill('reply'));
  await push('!send ' + JSON.stringify({ type: 71, extra: '{"x":1}' }));
  assert.deepEqual(calls.slice(4), [{ cmd: 'send_raw', args: { chat_id: '7', type: 71, extra: { x: 1 } } }]);
});

test('fmt explains a local rate limit without retrying', async t => {
  const { client, push, replies, calls } = await setup(t, { owners: '11' });
  client.fail = 'send_raw';
  client.code = 'rate_limited';
  await push('!fmt a');
  assert.deepEqual(calls.map(c => c.cmd), ['send_raw', 'reply']);
  assert.match(replies()[0], /전송하지 않음/);
});

test('send explains flattened attachments and masked values instead of sending them', async t => {
  const { push, calls, replies } = await setup(t, { owners: '11' });
  await push('!send {"type":1,"msg":"x","mentions":[],"chat_id":9}');
  await push('!send {"type":12,"path":"1.webp","type":"image/webp"}');
  await push('!send {"type":1,"msg":"@a","extra":{"mentions":[{"at":[1],"len":1,"user_id":"<id>"}]}}');
  await push('!send {"type":2,"extra":{"url":"https://a.test/<id>/b","k":"<len 9>"}}');
  assert.deepEqual(calls.map(c => c.cmd), Array(4).fill('reply'));
  assert.match(replies()[0], /^\[bot\] mentions, chat_id: .*"extra"/);
  assert.match(replies()[1], /^\[bot\] path: .*"extra"/);
  for (const text of replies().slice(2)) assert.match(text, /실제 값/);
  await push('!send {"type":1,"msg":"<id>"}');
  assert.equal(calls.at(-1).cmd, 'send_raw');
});

test('send lets the daemon reject signatures and limits other failure replies to 200 scalars', async t => {
  const { client, push, replies, calls } = await setup(t, { owners: '11' });
  client.fail = 'send_raw';
  client.code = 'raw_rejected';
  client.detail = 'loco: raw WRITE rejected (signature field in extra)';
  await push('!send {"type":71,"extra":{"P":{"A":{}}}}');
  client.detail = '😺'.repeat(201);
  await push('!send {"type":16385,"msg":"x"}');
  assert.deepEqual(calls.map(c => c.cmd), ['send_raw', 'reply', 'send_raw', 'reply']);
  const prefix = '전송 실패: raw_rejected ';
  assert.deepEqual(replies(), ['[bot] 서명 필드(A/K/ka)가 있는 메시지는 보내지 않음',
    '[bot] ' + prefix + '😺'.repeat(200 - prefix.length)]);
});
