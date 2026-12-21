import assert from 'node:assert/strict';
import { Duplex } from 'node:stream';
import test from 'node:test';
import { setImmediate as turn } from 'node:timers/promises';
import { Bot } from '../bot.js';
import { DaemonClient } from '../client.js';
import { echoBot } from '../examples/echo.js';

const state = { event: 'state', state: 'online', user_id: 123 };
function message(text, chat_id = 7, author_id = 11) {
  return { event: 'message', chat_id, log_id: 8, chat_log: { chat_id, log_id: 8, author_id, message: text } };
}

// Exercise the real SDK from daemon event bytes through outbound command bytes.
async function setup(t, options = {}, factory = opts => new Bot(opts)) {
  const writes = [];
  const reads = [];
  const logs = [];
  let events;
  const client = new DaemonClient({
    transport(channel) {
      const stream = new Duplex({
        read() {},
        write(chunk, encoding, done) {
          const { id, cmd, args } = JSON.parse(chunk);
          if (cmd === 'mark_read') reads.push(args);
          else if (cmd !== 'subscribe' && cmd !== 'status') writes.push({ cmd, args });
          const result = cmd === 'status' ? state : cmd === 'subscribe' ? { subscribed: true } : {};
          this.push(JSON.stringify({ id, ok: true, result }) + '\n');
          if (cmd === 'subscribe') this.push(JSON.stringify(state) + '\n');
          done();
        },
      });
      if (channel === 'subscription') events = stream;
      return stream;
    },
  });
  const bot = factory({ allowChats: [7n, '9'], client, log: line => logs.push(line), ...options });
  t.after(() => bot.stop());
  await bot.start();
  await turn();
  async function push(...rows) {
    events.push(rows.map(row => typeof row === 'string' ? row : JSON.stringify(row)).join('\n') + '\n');
    for (let i = 0; i < 4; i++) await turn(); // mark_read round trip precedes each command handler
  }
  return { bot, client, writes, reads, logs, push };
}

test('allowlist and marker cannot silently default to unsafe values', () => {
  for (const allowChats of [undefined, [], ['*'], [0], [2 ** 53]]) {
    assert.throws(() => new Bot({ allowChats }));
  }
  assert.throws(() => new Bot({ allowChats: [1], marker: ' ' }));
  for (const chats of [undefined, '', ' ', '7,', 'bad', '0']) assert.throws(() => echoBot(chats));
});

test('filters unlisted, chatless and own messages before both types of handler', async t => {
  const { bot, writes, push } = await setup(t);
  const seen = [];
  bot.on('message', ctx => seen.push(ctx.authorId));
  bot.on('openchat', () => seen.push('link'));
  bot.command('hi', ctx => ctx.reply('hello'));
  await push(message('!hi', 5), message('!hi', 7, 123), { event: 'openchat', action: 'link' }, message('!hi'));
  assert.deepEqual(seen, ['11']);
  assert.deepEqual(writes, [{ cmd: 'reply', args: { chat_id: 7, log_id: 8, text: '[bot] hello' } }]);
});

test('large allowlist ID matches exactly, command context retains strings', async t => {
  const { bot, push } = await setup(t, { allowChats: [9007199254740993n], prefix: '/' });
  const seen = [];
  bot.command('go', ({ chatId, logId, authorId, text, args }) => seen.push({ chatId, logId, authorId, text, args }));
  await push('{"event":"message","chat_id":9007199254740992,"log_id":4,"chat_log":{"author_id":2,"message":"/go"}}',
    '{"event":"message","chat_id":9007199254740993,"log_id":9223372036854775807,"chat_log":{"author_id":2,"message":"/go a  b"}}');
  assert.deepEqual(seen, [{ chatId: '9007199254740993', logId: '9223372036854775807',
    authorId: '2', text: '/go a  b', args: ['a', 'b'] }]);
});

test('edits are observable but cannot retrigger a command; reactions target the same log', async t => {
  const { bot, push, writes } = await setup(t, { selfUserId: '123' });
  const actions = [];
  bot.command('like', ctx => ctx.react('1_2'));
  bot.on('message', ctx => actions.push(ctx.event.action));
  await push({ ...message('!like'), action: 'edit' }, { event: 'message', chat_id: 7, log_id: 8, action: 'delete' });
  assert.deepEqual(actions, ['edit', 'delete']);
  assert.deepEqual(writes, []);
  await push(message('!like'));
  assert.deepEqual(writes, [{ cmd: 'react', args: { chat_id: 7, log_id: 8, item: '1_2' } }]);
});

test('per-chat cooldown reserves before await, drops immediately and expires after 2s', async t => {
  const { bot, push, writes, logs } = await setup(t, { marker: '[local] ' });
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  bot.command('hi', ctx => ctx.reply('hello'));
  await push(message('!hi'), message('!hi'), message('!hi', 9));
  now = 1999;
  await push(message('!hi'));
  assert.equal(writes.length, 2);
  assert.equal(logs.filter(line => line.includes('cooldown')).length, 2);
  now = 2000;
  await push(message('!hi'));
  assert.deepEqual(writes.map(w => w.args.chat_id), [7, 9, 7]);
  assert.ok(writes.every(w => w.args.text === '[local] hello'));
});

test('rolling minute cap is global and drops instead of queuing', async t => {
  const { bot, push, writes, logs } = await setup(t, { cooldownMs: 0 });
  let now = 1000;
  t.mock.method(performance, 'now', () => now);
  bot.command('ping', ctx => ctx.reply('pong'));
  bot.command('like', ctx => ctx.react('1_2'));
  await push(...Array(10).fill(message('!ping')));
  now += 59999;
  await push(message('!ping', 9), message('!like'));
  assert.equal(writes.length, 10);
  assert.equal(logs.filter(line => line.includes('minute limit')).length, 2);
  now++;
  await push(message('!ping', 9));
  assert.equal(writes.length, 11);
});

test('throwing and rejecting handlers are isolated from other listeners and later events', async t => {
  const { bot, push, writes, logs } = await setup(t);
  bot.on('message', () => { throw new Error('oops'); });
  bot.command('broken', async () => { throw new Error('oops'); });
  bot.on('message', ctx => ctx.reply('still running'));
  await push(message('!broken'), message('next', 9));
  assert.equal(writes.length, 2);
  assert.equal(logs.filter(line => line.includes('handler failed')).length, 3);
});

test('different daemon user stops the bot before later events in the same chunk', async t => {
  const { bot, push, writes, logs } = await setup(t);
  bot.command('hi', ctx => ctx.reply('hello'));
  await push({ ...state, user_id: 456 }, message('!hi'));
  assert.deepEqual(writes, []);
  assert.match(logs[0], /user changed/);
});

test('shutdown removes signal listeners, closes channels and blocks delayed replies', async t => {
  const { bot, client, push, writes } = await setup(t);
  let later;
  bot.command('hi', ctx => { later = ctx.reply; });
  await push(message('!hi'));
  for (const signal of ['SIGINT', 'SIGTERM']) assert.ok(process.listeners(signal).includes(bot.stop));
  bot.stop();
  for (const signal of ['SIGINT', 'SIGTERM']) assert.ok(!process.listeners(signal).includes(bot.stop));
  assert.equal(await later('delayed'), false);
  await assert.rejects(client.status(), { code: 'closed' });
  assert.deepEqual(writes, []);
});

test('echo example parses exact commands, strips line breaks and limits Unicode to 200 code points', async t => {
  const printed = t.mock.method(console, 'log', () => {});
  const { push, writes } = await setup(t, { cooldownMs: 0 }, opts => echoBot('7, 9', opts));
  await push(message('!ping'), message('!help', 9), message('!echo a\r\nb\nc'), message('!echo ' + '😺'.repeat(205)),
    message('!echo   '), message('!echoed nope'), message('other !ping'), message('!ping', 3));
  assert.deepEqual(writes.map(w => w.args.text), [
    '[bot] pong', '[bot] !ping, !help, !echo <text>', '[bot] a b c', '[bot] ' + '😺'.repeat(200),
  ]);
  assert.ok(printed.mock.calls.some(call => call.arguments[0] === 'message 7 8'));
  assert.ok(printed.mock.calls.every(call => !call.arguments[0].includes('!')));
});

test('command names are case-insensitive (phones auto-capitalize)', async t => {
  const { bot, writes, push } = await setup(t, { cooldownMs: 0 });
  bot.command('Json', ctx => ctx.reply(ctx.args.join(',')));
  await push(message('!Json a'), message('!JSON b'), message('!json c'));
  await turn();
  assert.deepEqual(writes.map(w => w.args.text), ['[bot] a', '[bot] b', '[bot] c']);
});

test('a command is marked read before the bot acts on it', async t => {
  const { bot, writes, reads, push } = await setup(t);
  bot.command('hi', ctx => ctx.reply('hello'));
  await push(message('!hi'), message('plain text'));
  assert.deepEqual(reads, [{ chat_id: 7, log_id: 8 }]);
  assert.deepEqual(writes.map(w => w.cmd), ['reply']);
});

test('raw preserves command spacing and shares the reply limits', async t => {
  const { bot, push, writes, logs } = await setup(t, { maxRepliesPerMinute: 2 });
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  bot.command('raw', ctx => ctx.sendRaw({ type: 1, msg: ctx.rest }));
  bot.command('hi', ctx => ctx.reply('hi'));
  await push(message('!raw  a  b\n c'), message('!raw x'), message('!hi', 9));
  now += 2000;
  await push(message('!raw y'));
  assert.deepEqual(writes.map(w => w.cmd), ['send_raw', 'reply']);
  assert.deepEqual(writes[0].args, { chat_id: 7, type: 1, msg: 'a  b\n c [bot]' });
  assert.deepEqual(logs, ['dropped raw in 7 (cooldown)', 'dropped raw in 7 (minute limit)']);
});
