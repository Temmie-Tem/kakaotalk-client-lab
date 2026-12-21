import assert from 'node:assert/strict';
import test from 'node:test';
import { maskAttachment } from '../mask.js';

test('photo keys and signed URLs are masked without changing the source', () => {
  const photo = {
    k: 'key', hfac: 'abcdef', rsc: '리소스', width: 3840,
    url: 'https://cdn.example/photo.jpg?sig=private#fragment',
    thumbnailUrl: 'https://user:pw@cdn.example:8080/thumb#private',
    kl: ['one', 'two'], hfacl: ['private'], meta: [{ tk: '한😺' }],
  };
  const original = structuredClone(photo);
  const masked = maskAttachment(photo);
  assert.deepEqual(masked, {
    k: '<len 3>', hfac: '<len 6>', rsc: '<len 3>', width: 3840,
    url: 'https://cdn.example/photo.jpg?…', thumbnailUrl: 'https://cdn.example:8080/thumb?…',
    kl: '<len 2>', hfacl: '<len 1>', meta: [{ tk: '<len 2>' }],
  });
  assert.notEqual(masked.meta, photo.meta);
  assert.notEqual(masked.meta[0], photo.meta[0]);
  assert.deepEqual(photo, original);
});

test('type 71 retains K and masks P.A.code only at that path, including in arrays', () => {
  const card = {
    P: { TP: 'Feed', SID: 'talk', A: { code: 'x'.repeat(44), token: 'secret' } },
    K: { ai: 123456789, ti: '12345678', code: 'normal', url: 'kakaolink://open/abc?key=x' },
  };
  assert.deepEqual(maskAttachment([card]), [{
    P: { TP: 'Feed', SID: 'talk', A: { code: '<44자>', token: '<len 6>' } },
    K: { ai: '<id>', ti: '12345678', code: 'normal', url: 'kakaolink://open/abc?…' },
  }]);
});

test('reply source IDs, long numeric object keys and nested tokens are masked', () => {
  const reply = { src_userId: 123456789, src_logId: '9223372036854775807', src_type: 1,
    '000000000': { accessToken: 'abc', access_token: 'defg', cdrToken: 'secret' } };
  assert.deepEqual(maskAttachment(reply), { src_userId: '<id>', src_logId: '<id>', src_type: 1,
    '<id>': { accessToken: '<len 3>', access_token: '<len 4>', cdrToken: '<len 6>' } });
  assert.deepEqual(maskAttachment([null, false, -100000000, 99999999, '000000001', 'just #text',
    'https://example.org/a']), [null, false, '<id>', 99999999, '<id>', 'just #text', 'https://example.org/a']);
  assert.equal(maskAttachment('https://example.org?signed'), 'https://example.org?…');
  assert.equal(maskAttachment('mailto:test@example.org?body=private'), 'mailto:test@example.org?…');
});

test('relative paths and embedded long numbers are masked', () => {
  const masked = maskAttachment({ DID: '/abc/def/123456789012345?fp=chp-secret', ME: 'call 01012345678 now?', U: 'https://h/x/123456789012?q=1' });
  assert.deepEqual(masked, { DID: '/abc/def/<id>?…', ME: 'call <id> now?', U: 'https://h/x/<id>?…' });
});
