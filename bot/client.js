import { EventEmitter } from 'node:events';
import { lstatSync, readdirSync } from 'node:fs';
import { createConnection } from 'node:net';
import { dirname, extname, join } from 'node:path';
import { DaemonError, idString, parseLine, requestLine } from './protocol.js';

export { DaemonError };
/** @typedef {import('./protocol.js').Id} Id */
/** @typedef {import('node:stream').Duplex} Duplex */
/** @typedef {number | string} Integer */
/** @typedef {{chat_id: Integer, log_id: Integer}} Target */
/** @typedef {Target & {msg_id: Integer, send_at: Integer, prev_id: Integer}} WriteResult */
/** @typedef {{type: number, msg?: string, extra?: Record<string, unknown>}} RawMessage */
/** @typedef {{event: 'state', user_id: Integer, state: 'connecting'|'online'|'disconnected'|'backoff'|'stopped',
 * delay_ms?: number, reason?: string, code?: string, status?: number|null}} State */
/** @typedef {{chat_id: Integer, type: string|null, name: string|null, unread: boolean,
 * last_log_id: Integer, watermark: Integer}} Chat */

/** @param {string} path @param {boolean} directory */
function checkPrivate(path, directory) {
  const stat = lstatSync(path);
  const mode = directory ? 0o700 : 0o600;
  if (stat.uid !== process.geteuid() || (stat.mode & 0o7777) !== mode ||
      !(directory ? stat.isDirectory() : stat.isSocket())) {
    throw new DaemonError('permission', directory
      ? 'expected own 0700 runtime directory' : 'expected own 0600 Unix socket');
  }
}

function discover(userId) {
  const dir = process.env.XDG_RUNTIME_DIR
    ? join(process.env.XDG_RUNTIME_DIR, 'kakaolab') : `/tmp/kakaolab-${process.geteuid()}`;
  checkPrivate(dir, true);
  if (userId !== undefined) return join(dir, idString(userId) + '.sock');
  const files = readdirSync(dir).filter(name => extname(name) === '.sock');
  if (files.length !== 1) throw new DaemonError('socket', files.length
    ? 'multiple sockets, set KAKAOLAB_USER_ID' : 'no daemon socket found');
  return join(dir, files[0]);
}

// Pin discovery across both channels and restarts. Re-check metadata on every dial.
function unixTransport(socketPath, userId) {
  let path = socketPath;
  return () => {
    path ??= discover(userId);
    if (socketPath == null) checkPrivate(dirname(path), true);
    if (Buffer.byteLength(path) > 107) throw new DaemonError('socket', 'Unix socket path too long');
    checkPrivate(path, false);
    return createConnection({ path });
  };
}

function asError(error) {
  if (error instanceof DaemonError) return error;
  return new DaemonError(error.code ?? 'io', error.message);
}

/** Decode UTF-8 across chunks, and discard incomplete lines on disconnect.
 * @param {Duplex} stream @param {(row: any) => void} receive
 * @param {(error: DaemonError) => void} lost
 */
function watch(stream, receive, lost) {
  let tail = '';
  let ended = false;
  function finish(error = new DaemonError('disconnected', 'daemon disconnected')) {
    if (ended) return;
    ended = true;
    stream.destroy();
    lost(asError(error));
  }
  stream.once('end', finish);
  stream.once('close', () => finish());
  stream.on('error', finish);
  stream.setEncoding('utf8');
  stream.on('data', chunk => {
    const lines = (tail + chunk).split('\n');
    tail = lines.pop();
    for (const line of lines) {
      if (ended || stream.destroyed) return;
      let row;
      try {
        row = parseLine(line);
      } catch {
        return finish(new DaemonError('protocol', 'invalid daemon JSON'));
      }
      receive(row);
    }
  });
  return finish;
}

function responseError(row) {
  if (row.ok === false && typeof row.error?.code === 'string' && typeof row.error.message === 'string') {
    return new DaemonError(row.error.code, row.error.message);
  }
  if (row.ok !== true || !Object.hasOwn(row, 'result')) {
    return new DaemonError('protocol', 'invalid daemon response');
  }
}

/** Local IPC only. Each transport call returns a fresh writable Duplex. */
export class DaemonClient extends EventEmitter {
  #transport;
  #timeout;
  #next = 1;
  #pending = new Map();
  #commands;
  #subscription;
  #watching = false;
  #closed = false;
  #retry;
  #delay = 1000;

  /** @param {{socketPath?: string, userId?: Id, timeoutMs?: number,
   * transport?: (channel: 'command'|'subscription') => Duplex}} [options] */
  constructor({ socketPath, userId = process.env.KAKAOLAB_USER_ID, timeoutMs = 15000, transport } = {}) {
    super();
    if (!Number.isInteger(timeoutMs) || timeoutMs <= 0 || timeoutMs > 2147483647) {
      throw new RangeError('invalid timeoutMs');
    }
    this.#timeout = timeoutMs;
    this.#transport = transport ?? unixTransport(socketPath, userId);
  }

  #connectCommands() {
    const stream = this.#transport('command');
    const finish = watch(stream, row => {
      const error = responseError(row);
      if (row.id === null || !Number.isSafeInteger(row.id)) {
        return finish(error ?? new DaemonError('protocol', 'invalid response id'));
      }
      const pending = this.#pending.get(row.id);
      if (!pending) return; // Late response to an expired request.
      this.#pending.delete(row.id);
      clearTimeout(pending.timer);
      if (error) pending.reject(error);
      else pending.resolve(row.result);
      if (this.#closed && !this.#pending.size) finish();
    }, error => {
      this.#commands = undefined;
      for (const { timer, reject } of this.#pending.values()) {
        clearTimeout(timer);
        reject(error);
      }
      this.#pending.clear();
    });
    return { stream, finish };
  }

  /** @param {string} cmd @param {Record<string, any>} [args] @returns {Promise<any>} */
  async request(cmd, args = {}) {
    if (this.#closed) throw new DaemonError('closed', 'client closed');
    if (cmd === 'subscribe') throw new DaemonError('bad_request', 'use events() to subscribe');
    const id = this.#next++;
    const line = requestLine(id, cmd, args);
    try {
      this.#commands ??= this.#connectCommands();
    } catch (error) {
      throw asError(error);
    }
    const { stream, finish } = this.#commands;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#pending.delete(id);
        reject(new DaemonError('timeout', `${cmd} timed out`));
        if (!this.#pending.size) finish();
      }, this.#timeout);
      this.#pending.set(id, { resolve, reject, timer });
      try { stream.write(line); } catch (error) { finish(error); }
    });
  }

  /** @returns {Promise<State>} */
  status() { return this.request('status'); }
  /** @returns {Promise<Chat[]>} */
  chats() { return this.request('chats'); }
  /** @param {Id} chatId @param {number} [limit]
   * @returns {Promise<Array<Target & {author_id: Integer, message?: string, hidden: boolean, deleted: boolean}>>} */
  history(chatId, limit = 20) { return this.request('history', { chat_id: chatId, limit }); }
  /** @param {Id} chatId @param {Id} logId
   * @returns {Promise<Target & {kind: number, type_name: string, message?: string, attachment: unknown,
   * hidden: boolean, deleted: boolean, src_log_id?: Integer}>} */
  inspect(chatId, logId) { return this.request('inspect', { chat_id: chatId, log_id: logId }); }
  /** @param {Id} chatId @param {string} text @returns {Promise<WriteResult>} */
  send(chatId, text) { return this.request('send', { chat_id: chatId, text }); }
  /** @param {Id} chatId @param {RawMessage} spec @returns {Promise<WriteResult>} */
  sendRaw(chatId, { type, msg, extra }) {
    const args = { chat_id: chatId, type };
    if (msg !== undefined) args.msg = msg;
    if (extra !== undefined) args.extra = extra;
    return this.request('send_raw', args);
  }
  /** @param {Id} chatId @param {Id} logId @param {string} text @returns {Promise<WriteResult>} */
  reply(chatId, logId, text) { return this.request('reply', { chat_id: chatId, log_id: logId, text }); }
  /** @param {Id} chatId @param {Id} logId @param {string} item @returns {Promise<Target>} */
  react(chatId, logId, item) { return this.request('react', { chat_id: chatId, log_id: logId, item }); }
  /** @param {Id} chatId @param {Id} logId @param {string} item @returns {Promise<Target>} */
  unreact(chatId, logId, item) { return this.request('unreact', { chat_id: chatId, log_id: logId, item }); }
  /** @param {Id} chatId @param {Id} logId @returns {Promise<Target>} */
  markRead(chatId, logId) { return this.request('mark_read', { chat_id: chatId, log_id: logId }); }

  /** Subscribe once. Listen for 'event' (all rows), 'state' or 'reconnect'. */
  events() {
    if (this.#closed) throw new DaemonError('closed', 'client closed');
    if (!this.#watching) {
      this.#watching = true;
      queueMicrotask(() => this.#subscribe());
    }
    return this;
  }

  #reconnect(error) {
    if (this.#closed) return;
    const delayMs = this.#delay;
    this.#delay = Math.min(30000, delayMs * 2);
    this.#retry = setTimeout(() => this.#subscribe(), delayMs);
    this.emit('reconnect', { delayMs, error });
  }

  #subscribe() {
    if (this.#closed) return;
    let stream;
    try { stream = this.#transport('subscription'); }
    catch (error) { return this.#reconnect(asError(error)); }

    const id = this.#next++;
    let acknowledged = false;
    const timer = setTimeout(() => finish(new DaemonError('timeout', 'subscribe timed out')), this.#timeout);
    const finish = watch(stream, row => {
      if (!acknowledged) {
        const error = responseError(row);
        if (error || row.id !== id || row.result?.subscribed !== true) {
          return finish(error ?? new DaemonError('protocol', 'invalid subscribe acknowledgement'));
        }
        acknowledged = true;
        clearTimeout(timer);
        return;
      }
      if (typeof row.event !== 'string') return finish(new DaemonError('protocol', 'expected event'));
      if (row.event === 'state') {
        this.#delay = 1000;
        this.emit('state', row);
      }
      this.emit('event', row);
    }, error => {
      clearTimeout(timer);
      this.#subscription = undefined;
      this.#reconnect(error);
    });
    this.#subscription = finish;
    try { stream.write(requestLine(id, 'subscribe', {})); } catch (error) { finish(error); }
  }

  /** @param {{drain?: boolean}} [options] Keep existing request deadlines while draining. */
  close({ drain = false } = {}) {
    this.#closed = true;
    clearTimeout(this.#retry);
    const error = new DaemonError('closed', 'client closed');
    this.#subscription?.(error);
    if (!drain || !this.#pending.size) this.#commands?.finish(error);
  }
}
