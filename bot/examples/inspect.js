import { setTimeout as wait } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { Bot } from '../bot.js';
import { DaemonClient } from '../client.js';
import { formatText } from '../format.js';
import { maskAttachment } from '../mask.js';
import { idString } from '../protocol.js';

const marker = '[bot] ';
const usage = '원본 메시지에 답장으로 !json 또는 !copy를 보내세요. !send <json>과 !fmt <text>는 owner 전용입니다. (!help)';
const suffix = ' …(잘림)';

const isObject = v => v !== null && typeof v === 'object' && !Array.isArray(v) && !JSON.isRawJSON?.(v);
// Preserve large numeric mention IDs on runtimes with lossless JSON support.
const parse = text => JSON.parse(text, (_, v, ctx) =>
  JSON.rawJSON && ctx?.source && Number.isInteger(v) && !Number.isSafeInteger(v) ? JSON.rawJSON(ctx.source) : v);

function jsonReply({ kind, type_name, attachment, message }) {
  const masked = kind === 1 && attachment == null
    ? { message_len: Array.from(message ?? '').length }
    : maskAttachment(attachment);
  let title = `type ${kind} (${type_name})`;
  if (kind === 71 || kind === 100) {
    for (const [field, label] of [['TP', ''], ['SID', 'SID=']]) {
      const value = masked?.P?.[field];
      if (typeof value === 'number' || typeof value === 'string') {
        title += ` · ${label}${String(value).replace(/[\r\n\u2028\u2029]+/gu, ' ')}`;
      }
    }
  }
  const text = title + '\n' + JSON.stringify(masked);
  const limit = 900 - Array.from(marker).length;
  const scalars = Array.from(text);
  return scalars.length <= limit ? text : scalars.slice(0, limit - Array.from(suffix).length).join('') + suffix;
}

function errorMessage(code) {
  switch (code) {
    case 'not_found':
    case 'missing_log': return '캐시에서 원본을 찾을 수 없음';
    case 'offline': return '현재 오프라인 상태';
    case 'rate_limited': return '요청 한도 초과';
    case 'deleted_message': return '삭제된 메시지';
    case 'unsupported_forward_type': return '복사할 수 없는 메시지 형식';
    case 'timeout':
    case 'disconnected':
    case 'storage': return '처리 결과를 확인할 수 없음';
    default: return '요청을 처리할 수 없음';
  }
}

export function inspectBot(chats, options = {}) {
  const allowChats = chats?.split(',').map(id => id.trim());
  if (!allowChats?.every(id => /^\d+$/.test(id))) {
    throw new Error('KAKAOLAB_BOT_CHATS must list comma-separated chat IDs');
  }
  const { client = new DaemonClient(), cooldownMs = 2000, owners = process.env.KAKAOLAB_BOT_OWNERS,
    log = console.warn } = options;
  const ownerIds = new Set(owners?.trim() ? owners.split(',').map(id => idString(id.trim())) : []);
  const bot = new Bot({ ...options, client, cooldownMs, allowChats, prefix: '!', marker });
  if (!ownerIds.size) log('KAKAOLAB_BOT_OWNERS is not configured, !send and !fmt disabled');
  bot.command('help', ctx => ctx.reply(usage));
  bot.command('send', async ctx => {
    if (!ownerIds.has(ctx.authorId)) return ctx.reply('!send는 owner만 사용할 수 있음');
    let spec;
    try {
      spec = parse(ctx.rest);
      if (!isObject(spec)) return ctx.reply('JSON 객체를 입력하세요');
      // Checked before type: a flattened attachment can overwrite it with its own "type".
      const unknown = Object.keys(spec).filter(key => !['type', 'msg', 'extra'].includes(key));
      if (unknown.length) {
        const names = Array.from(unknown.join(', ')).slice(0, 60).join('');
        return ctx.reply(`${names}: 첨부 내용은 "extra":{…} 안에 넣으세요`);
      }
      if (!Number.isInteger(spec.type) || spec.type <= 0) return ctx.reply('type은 양의 정수여야 함');
      if (typeof spec.extra === 'string') spec.extra = parse(spec.extra);
      if ('extra' in spec && !isObject(spec.extra)) return ctx.reply('extra는 JSON 객체여야 함');
      if (/<(?:id|len \d+|\d+자)>/.test(JSON.stringify(spec.extra))) {
        return ctx.reply('<id>처럼 !json이 가린 값은 실제 값으로 바꿔야 함');
      }
    } catch { return ctx.reply('올바른 JSON을 입력하세요'); }
    return send(ctx, spec);
  });
  bot.command('fmt', ctx => {
    if (!ownerIds.has(ctx.authorId)) return ctx.reply('!fmt는 owner만 사용할 수 있음');
    const formatted = formatText(ctx.rest);
    if (!formatted.msg.trim()) return ctx.reply('사용법: !fmt <text>');
    return send(ctx, { type: 1, ...formatted });
  });

  async function send(ctx, spec) {
    try {
      return await ctx.sendRaw(spec);
    } catch ({ code, message }) {
      if (cooldownMs) await wait(cooldownMs, undefined, { ref: false });
      if (code === 'raw_rejected' && message?.includes('signature field')) {
        return ctx.reply('서명 필드(A/K/ka)가 있는 메시지는 보내지 않음');
      }
      if (code === 'rate_limited') return ctx.reply('너무 빨리 보내서 전송하지 않음. 잠시 뒤 다시 보내세요');
      return ctx.reply(Array.from(`전송 실패: ${code} ${message}`).slice(0, 200).join(''));
    }
  }

  async function handle(ctx, copy) {
    const log = ctx.event.chat_log;
    if (ctx.args.length || log.kind !== 26 || !log.src_log_id) return ctx.reply(usage);
    let sourceId;
    try { sourceId = idString(log.src_log_id); }
    catch { return ctx.reply(usage); }

    let source;
    try { source = await client.inspect(ctx.chatId, sourceId); }
    catch (error) { return ctx.reply(errorMessage(error.code)); }
    if (source.hidden) return ctx.reply('가려진 메시지');
    if (!copy) return ctx.reply(jsonReply(source));
    if (source.kind !== 1 && source.kind !== 2) {
      return ctx.reply(`type ${source.kind} (${source.type_name})은 아직 복사할 수 없음`);
    }
    try {
      return await ctx.forward(sourceId);
    } catch (error) {
      // A failed forward consumed a write. Give the notice its own slot, never retry the copy.
      if (cooldownMs) await wait(cooldownMs, undefined, { ref: false });
      return ctx.reply(errorMessage(error.code));
    }
  }
  bot.command('json', ctx => handle(ctx, false));
  bot.command('copy', ctx => handle(ctx, true));
  return bot;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await inspectBot(process.env.KAKAOLAB_BOT_CHATS).start();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
