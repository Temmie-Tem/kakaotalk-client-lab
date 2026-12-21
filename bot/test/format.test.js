import assert from 'node:assert/strict';
import test from 'node:test';
import { formatText } from '../format.js';

test('formatText uses UTF-16 offsets in the final text and emits only used keys', () => {
  assert.deepEqual(formatText('😀ab**굵게**'), { msg: '😀ab굵게', extra: { richText: { bold: [[4, 2]] } } });
  assert.deepEqual(formatText('**가😀**나다'), { msg: '가😀나다', extra: { richText: { bold: [[0, 3]] } } });
  assert.deepEqual(formatText('__가__  ~~나~~\n__다__'), {
    msg: '가  나\n다', extra: { richText: { italic: [[0, 1], [5, 1]], strike: [[3, 1]] } },
  });
  assert.deepEqual(formatText('가||😀\n나||'), { msg: '가😀\n나', extra: { spoilers: [{ loc: 1, len: 4 }] } });
});

test('marker kinds can nest or overlap', () => {
  assert.deepEqual(formatText('**a ||b|| c**'), {
    msg: 'a b c', extra: { richText: { bold: [[0, 5]] }, spoilers: [{ loc: 2, len: 1 }] },
  });
  assert.deepEqual(formatText('**a ||b** c||'), {
    msg: 'a b c', extra: { richText: { bold: [[0, 3]] }, spoilers: [{ loc: 2, len: 3 }] },
  });
});

test('plain, unmatched and empty markers stay literal, runs pair from the left', () => {
  for (const msg of ['', '안녕~ user_name * |', '**a __b ~~c ||', '****', '*****', '~~~']) {
    assert.deepEqual(formatText(msg), { msg });
  }
  assert.deepEqual(formatText('***a***'), { msg: '*a*', extra: { richText: { bold: [[0, 2]] } } });
  assert.deepEqual(formatText('__x*****a**'), { msg: '__x*****a**' });
  assert.deepEqual(formatText('**a*****b**'), { msg: 'a*b', extra: { richText: { bold: [[0, 1], [1, 2]] } } });
  assert.deepEqual(formatText('**__**x__'), { msg: '****x', extra: { richText: { italic: [[2, 3]] } } });
});

test('backslash escapes one marker character or backslash only', () => {
  assert.deepEqual(formatText('\\**a\\** \\_\\_ \\~\\~ \\|\\| \\\\ \\q\\'), { msg: '**a** __ ~~ || \\ \\q\\' });
  assert.deepEqual(formatText('\\***x**'), { msg: '*x', extra: { richText: { bold: [[1, 1]] } } });
});

test('each generated range slices out its original segment', () => {
  for (const [marker, kind] of [['**', 'bold'], ['__', 'italic'], ['~~', 'strike'], ['||', 'spoilers']]) {
    const segments = Array.from({ length: 40 }, (_, i) => '😀'.repeat(i % 5) + i + '\n한  글');
    const { msg, extra } = formatText(segments.map(s => marker + s + marker).join(' 😀 '));
    const ranges = kind === 'spoilers' ? extra.spoilers.map(({ loc, len }) => [loc, len]) : extra.richText[kind];
    assert.deepEqual(ranges.map(([start, len]) => msg.slice(start, start + len)), segments);
  }
});
