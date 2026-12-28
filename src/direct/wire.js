// Runs a script of the test in the page's own world, as Playwright's `evaluate` does with a text, and gives
// its value in the form that Playwright writes: `{v}` for what JSON lacks, `{d}` a date, `{o}` the names and
// values of an object in their order, `{a}` a list. Unlike there, `{c}` is an object inside itself.
async (source) => {
  const kindOf = (value) => Object.prototype.toString.call(value).slice(8, -1);
  const is = (value, name) => (typeof globalThis[name] === 'function' && value instanceof globalThis[name]) || kindOf(value) === name;
  const inside = [];
  const write = (value, isWrapped = false) => {
    if (typeof value === 'object' && value !== null && !isWrapped) {
      for (const name of ['Window', 'Document', 'Node']) {
        if (typeof globalThis[name] === 'function' && value instanceof globalThis[name]) return `ref: <${name}>`;
      }
    }
    if (value === undefined || typeof value === 'symbol') return { v: 'undefined' };
    if (value === null) return { v: 'null' };
    if (typeof value === 'bigint') return { bi: `${value}` };
    if (typeof value === 'number') return Number.isFinite(value) && !Object.is(value, -0) ? value : { v: Object.is(value, -0) ? '-0' : `${value}` };
    if (typeof value === 'function') return undefined;
    if (typeof value !== 'object') return value;
    if (value instanceof Error || Object.getPrototypeOf(value)?.name === 'Error') return { e: { n: value.name, m: value.message } };
    if (is(value, 'Date')) return { d: value.toJSON() };
    if (is(value, 'URL')) return { u: value.toJSON() };
    if (is(value, 'RegExp')) return { r: value.source };
    if (ArrayBuffer.isView(value) && !(value instanceof DataView)) return { ta: Array.from(value, (item) => write(item)) };
    if (is(value, 'ArrayBuffer')) return { ab: '' };
    if (inside.includes(value)) return { c: true };
    inside.push(value);
    try {
      if (Array.isArray(value)) {
        const a = [];
        for (let at = 0; at < value.length; at++) a.push(write(value[at]) ?? { v: 'null' });
        return { a };
      }
      const o = [];
      for (const k of Object.keys(value)) {
        let item;
        try {
          item = value[k];
        } catch {
          continue;
        }
        o.push({ k, v: k === 'toJSON' && typeof item === 'function' ? { o: [] } : (write(item) ?? { v: 'undefined' }) });
      }
      let own;
      try {
        if (o.length === 0 && typeof value.toJSON === 'function') own = { json: value.toJSON() };
      } catch {}
      return own ? (write(own.json, true) ?? { v: 'undefined' }) : { o };
    } finally {
      inside.pop();
    }
  };
  let value = globalThis.eval(source);
  if (typeof value === 'function') value = value(undefined);
  value = await value;
  try {
    return write(value) ?? { v: 'undefined' };
  } catch {
    return { v: 'undefined' };
  }
}
