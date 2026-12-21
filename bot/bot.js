import { DaemonClient } from './client.js';
import { idString } from './protocol.js';

/** @typedef {import('./protocol.js').Id} Id */
/**
 * @typedef {object} Context
 * @property {Record<string, any>} event Original daemon event
 * @property {string | undefined} chatId
 * @property {string | undefined} logId
 * @property {string | undefined} authorId
 * @property {string} text
 * @property {string[]} args
 * @property {string} rest Command arguments with internal and trailing whitespace intact
 * @property {(spec: import('./client.js').RawMessage) => Promise<import('./client.js').WriteResult | false>} sendRaw
 * @property {(text: string) => Promise<import('./client.js').WriteResult | false>} reply
 * @property {(item: string) => Promise<import('./client.js').Target | false>} react
 * @property {(sourceLogId: Id) => Promise<import('./client.js').Target | false>} forward
 */
/** @typedef {(ctx: Context) => unknown} Handler */

function optionalId(value) {
  if (value != null && value !== 0) return idString(value);
}

export class Bot {
  #client;
  #allowed;
  #self;
  #prefix;
  #marker;
  #cooldown;
  #max;
  #last = new Map();
  #attempts = [];
  #commands = new Map();
  #listeners = new Map();
  #started = false;
  #stopped = false;
  #log;

  /**
   * @param {{allowChats: Id[], prefix?: string, marker?: string, selfUserId?: Id,
   * cooldownMs?: number, maxRepliesPerMinute?: number, client?: DaemonClient,
   * log?: (message: string) => void}} options
   */
  constructor({ allowChats, prefix = '!', marker = '[bot] ', selfUserId, cooldownMs = 2000,
    maxRepliesPerMinute = 10, client = new DaemonClient(), log = console.warn } = {}) {
    if (!Array.isArray(allowChats) || !allowChats.length) throw new Error('allowChats is required');
    if (typeof prefix !== 'string' || !prefix.trim() || typeof marker !== 'string' || !marker.trim()) {
      throw new Error('prefix and marker must be nonempty');
    }
    if (!Number.isFinite(cooldownMs) || cooldownMs < 0 ||
        !Number.isSafeInteger(maxRepliesPerMinute) || maxRepliesPerMinute < 1) {
      throw new RangeError('invalid bot limits');
    }
    this.#allowed = new Set(allowChats.map(idString));
    this.#self = selfUserId === undefined ? undefined : idString(selfUserId);
    this.#client = client;
    this.#prefix = prefix;
    this.#marker = marker;
    this.#cooldown = cooldownMs;
    this.#max = maxRepliesPerMinute;
    this.#log = log;
  }

  /** @param {string} name @param {Handler} handler */
  command(name, handler) {
    if (!name || /\s/.test(name)) throw new Error('expected a command name without whitespace');
    this.#commands.set(name.toLowerCase(), handler);
    return this;
  }

  /** @param {string} eventType @param {Handler} handler */
  on(eventType, handler) {
    if (!this.#listeners.has(eventType)) this.#listeners.set(eventType, new Set());
    this.#listeners.get(eventType).add(handler);
    return this;
  }

  async start() {
    if (this.#started || this.#stopped) throw new Error('bot cannot be restarted');
    this.#started = true;
    process.once('SIGINT', this.stop);
    process.once('SIGTERM', this.stop);
    try {
      this.#self ??= idString((await this.#client.status()).user_id);
      if (this.#stopped) return;
      this.#client.events().on('event', this.#receive).on('reconnect', this.#reconnecting);
    } catch (error) {
      if (this.#stopped) return;
      this.stop();
      throw error;
    }
  }

  stop = () => {
    this.#stopped = true;
    process.off('SIGINT', this.stop);
    process.off('SIGTERM', this.stop);
    this.#client.off('event', this.#receive).off('reconnect', this.#reconnecting);
    this.#client.close({ drain: this.#self !== undefined });
  };

  #reconnecting = ({ delayMs, error }) => {
    this.#log(`subscription disconnected (${error.code}), reconnecting in ${delayMs} ms`);
  };

  // Reserve synchronously before awaiting IPC, including failed or uncertain writes.
  async #write(chatId, logId, action, value) {
    if (this.#stopped || !chatId || !logId || !this.#allowed.has(chatId)) return false;
    const now = performance.now();
    while (now - this.#attempts[0] >= 60000) this.#attempts.shift();
    const last = this.#last.get(chatId);
    const cooldown = last !== undefined && now - last < this.#cooldown;
    if (cooldown || this.#attempts.length >= this.#max) {
      this.#log(`dropped ${action} in ${chatId} (${cooldown ? 'cooldown' : 'minute limit'})`);
      return false;
    }
    this.#last.set(chatId, now);
    this.#attempts.push(now);
    try {
      if (action === 'raw') {
        // Suffix, not prefix: richText/spoilers offsets in extra count from the start of msg.
        if (typeof value.msg === 'string' && value.msg) value = { ...value, msg: `${value.msg} ${this.#marker.trim()}` };
        return await this.#client.sendRaw(chatId, value);
      }
      if (action === 'forward') {
        return await this.#client.request('forward', { chat_id: chatId, log_id: value, to_chat_id: chatId });
      }
      return action === 'reply'
        ? await this.#client.reply(chatId, logId, this.#marker + value)
        : await this.#client.react(chatId, logId, value);
    } catch (error) {
      this.#log(`${action} failed in ${chatId} (${error.code ?? 'error'})`);
      if (action === 'forward' || action === 'raw') throw error;
      return false;
    }
  }

  /** Read the command first, like a person would: a reply to an unread message looks automated.
   * A normal WRITE also advances the read mark, but shares (noSeen) and reactions do not. */
  async #command(handler, ctx) {
    try { await this.#client.markRead(ctx.chatId, ctx.logId); }
    catch (error) { this.#log(`mark_read failed (${error?.code ?? error?.name ?? 'error'})`); }
    await this.#invoke(handler, ctx);
  }

  async #invoke(handler, ctx) {
    try { await handler(ctx); }
    catch (error) { this.#log(`handler failed (${error?.name ?? 'error'})`); }
  }

  #receive = event => {
    try {
      const type = event.event;
      const chatId = optionalId(event.chat_id);
      const logId = optionalId(event.log_id);
      let authorId;
      if (type === 'state') {
        if (idString(event.user_id) !== this.#self) {
          this.stop();
          this.#log('daemon user changed, bot stopped');
          return;
        }
      } else if (type !== 'error') {
        if (!this.#allowed.has(chatId)) return;
        authorId = optionalId(event.chat_log?.author_id ?? event.author_id ?? event.user_id ?? event.by?.user_id);
        if (authorId === this.#self || event.own === true) return;
      }

      const text = event.chat_log?.message ?? '';
      const command = text.startsWith(this.#prefix) ? text.slice(this.#prefix.length) : '';
      const [word, ...tokens] = command.split(/\s+/u);
      // Phones auto-capitalize the first letter ("!Json"), so command names are case-insensitive.
      const name = word.toLowerCase();
      const ctx = {
        event, chatId, logId, authorId, text, args: tokens.filter(Boolean),
        rest: command.slice(word.length).trimStart(),
        sendRaw: spec => this.#write(chatId, logId, 'raw', spec),
        reply: value => this.#write(chatId, logId, 'reply', value),
        react: item => this.#write(chatId, logId, 'react', item),
        forward: sourceLogId => this.#write(chatId, logId, 'forward', sourceLogId),
      };
      // Edits, deleted logs and feed rows must never re-run a command.
      if (type === 'message' && !event.action && authorId && logId && this.#commands.has(name)) {
        void this.#command(this.#commands.get(name), ctx);
      }
      for (const handler of this.#listeners.get(type) ?? []) void this.#invoke(handler, ctx);
    } catch {
      this.#log('dropped invalid daemon event');
    }
  };
}
