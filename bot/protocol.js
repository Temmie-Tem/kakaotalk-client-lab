/** @typedef {string | bigint | number} Id */

export class DaemonError extends Error {
  /** @param {string} code @param {string} message */
  constructor(code, message) {
    super(message);
    this.name = 'DaemonError';
    this.code = code;
  }
}

/** Canonical positive i64 decimal, also used for allowlist comparisons.
 * @param {Id} value
 * @returns {string}
 */
export function idString(value) {
  if ((typeof value === 'string' && /^\+?\d+$/.test(value)) ||
      typeof value === 'bigint' || Number.isSafeInteger(value)) {
    const id = BigInt(value);
    if (id > 0n && id <= 9223372036854775807n) return id.toString();
  }
  throw new DaemonError('bad_request', 'expected a positive i64 ID (decimal string, bigint or safe integer)');
}

// Node 20 lacks JSON.parse reviver source text. Match whole quoted strings
// (including escapes) so numbers inside messages and keys stay untouched.
const token = /"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g;

/** @param {string} line */
export function parseLine(line) {
  const json = line.replace(token, raw => {
    if (raw[0] === '"' || raw.length < 16 || /[.eE]/.test(raw)) return raw;
    return Number.isSafeInteger(Number(raw)) ? raw : JSON.stringify(raw);
  });
  const value = JSON.parse(json);
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new DaemonError('protocol', 'expected a JSON object');
  }
  return value;
}

/** The command schema is flat. Only validated IDs are written as raw digits.
 * @param {number} id @param {string} cmd @param {Record<string, unknown>} args
 */
export function requestLine(id, cmd, args) {
  if (typeof cmd !== 'string' || !args || typeof args !== 'object' || Array.isArray(args)) {
    throw new DaemonError('bad_request', 'expected command name and argument object');
  }
  const fields = [];
  for (const [key, value] of Object.entries(args)) {
    const raw = key.endsWith('_id') ? idString(value) : JSON.stringify(value);
    if (raw === undefined) throw new DaemonError('bad_request', 'invalid argument');
    fields.push(JSON.stringify(key) + ':' + raw);
  }
  const line = `{"id":${id},"cmd":${JSON.stringify(cmd)},"args":{${fields.join(',')}}}\n`;
  if (Buffer.byteLength(line) > 65536) throw new DaemonError('bad_request', 'request exceeds 64 KiB');
  return line;
}
