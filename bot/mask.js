const lengthOnly = new Set([
  'k', 'hfac', 'hfacl', 'kl', 'tk', 'token', 'accessToken', 'access_token', 'cdrToken', 'rsc',
]);
const id = /^\d{9,}$/;

function length(value) {
  if (Array.isArray(value)) return value.length;
  if (value && typeof value === 'object') return Object.keys(value).length;
  return Array.from(String(value ?? '')).length;
}

function mask(value, key, parent) {
  if (Array.isArray(value)) return value.map(item => mask(item, key, parent));
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).map(([name, child]) => {
      let result;
      if (lengthOnly.has(name)) result = `<len ${length(child)}>`;
      else if (parent === 'P' && key === 'A' && name === 'code') result = `<${length(child)}자>`;
      else result = mask(child, name, key);
      return [id.test(name) ? '<id>' : name, result];
    }));
  }
  if (Number.isInteger(value) && Math.abs(value) >= 100000000) return '<id>';
  if (typeof value === 'string') {
    if (/^-?\d{9,}$/.test(value)) return '<id>';
    // Keep custom schemes and the original path, stripping userinfo as well.
    const url = value.trim();
    if (/^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(url)) {
      return url.replace(/[?#].*$/s, '?…').replace(/^((?:[a-z][a-z\d+.-]*:)?\/\/)[^/]*@/i, '$1')
        .replace(/\d{9,}/g, '<id>');
    }
    // Relative paths ("/a/b/123…?fp=…") carry IDs and access queries too.
    if (/^\/[^\s]*$/.test(url)) return url.replace(/[?#].*$/s, '?…').replace(/\d{9,}/g, '<id>');
    return value.replace(/\d{9,}/g, '<id>');
  }
  return value;
}

/** Return a detached, masked copy of an attachment JSON value. */
export function maskAttachment(value) {
  return mask(value);
}
