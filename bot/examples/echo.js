import { pathToFileURL } from 'node:url';
import { Bot } from '../bot.js';

/** @param {string | undefined} chats @param {object} [options] */
export function echoBot(chats, options = {}) {
  const allowChats = chats?.split(',').map(id => id.trim());
  if (!allowChats?.every(id => /^\d+$/.test(id))) {
    throw new Error('KAKAOLAB_BOT_CHATS must list comma-separated chat IDs');
  }
  const bot = new Bot({ ...options, allowChats, prefix: '!' });
  bot.command('ping', ctx => ctx.reply('pong'));
  bot.command('help', ctx => ctx.reply('!ping, !help, !echo <text>'));
  bot.command('echo', ctx => {
    const body = ctx.text.slice('!echo'.length).replace(/[\r\n\u2028\u2029]+/gu, ' ').trim();
    if (body) return ctx.reply(Array.from(body).slice(0, 200).join(''));
  });
  for (const type of ['state', 'error', 'message', 'reaction', 'typing', 'read', 'member', 'openchat']) {
    bot.on(type, ({ event, chatId, logId }) => {
      console.log([type, event.action ?? event.state ?? event.error?.code, chatId, logId].filter(Boolean).join(' '));
    });
  }
  return bot;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await echoBot(process.env.KAKAOLAB_BOT_CHATS).start();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
