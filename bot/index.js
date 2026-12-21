export { DaemonClient, DaemonError } from './client.js';
export { Bot } from './bot.js';
export { formatText } from './format.js';

import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// Some Node releases run the directory entry point for `node --test bot/`.
if (process.argv[1] && resolve(process.argv[1]) === dirname(fileURLToPath(import.meta.url))) {
  await import('./test/client.test.js');
  await import('./test/bot.test.js');
  await import('./test/mask.test.js');
  await import('./test/format.test.js');
  await import('./test/inspect.test.js');
}
