// Runs a script of the test in the page's own world, as Playwright's `evaluate` does: an expression or
// statements, or a function, which is called. Gives the JSON text of what `playwright-rs` makes of its
// value, so that a date, a node or a cycle is the same on both engines.
async (source, argument) => {
  const kindOf = (value) => Object.prototype.toString.call(value).slice(8, -1);
  const text = JSON.stringify;
  const isError = (value) => value instanceof Error || ['Error', 'DOMException'].includes(kindOf(value));
  // What was written of each object. Inside itself an object is null, and later it is a copy.
  const written = new Map();
  const write = (value) => {
    if (typeof value === 'string' || typeof value === 'boolean') return text(value);
    if (typeof value === 'bigint') return text(`${value}`);
    if (typeof value === 'number') return !Number.isFinite(value) ? 'null' : Object.is(value, -0) ? '-0.0' : `${value}`;
    if (typeof value !== 'object' || value === null) return 'null';
    if (typeof Window === 'function' && value instanceof Window) return '"ref: <Window>"';
    if (typeof Document === 'function' && value instanceof Document) return '"ref: <Document>"';
    if (typeof Node === 'function' && value instanceof Node) return '"ref: <Node>"';
    if (isError(value)) {
      const summary = `${value.name}: ${value.message}`;
      const stack = `${value.stack}`.startsWith(summary) ? value.stack : `${summary}\n${value.stack}`;
      return text({ m: value.message, n: value.name, s: stack });
    }
    if (['Date', 'URL'].includes(kindOf(value))) return write(value.toJSON());
    if (kindOf(value) === 'RegExp') return text(`/${value.source}/${value.flags}`);
    if (kindOf(value) === 'ArrayBuffer') return '{}';
    if (ArrayBuffer.isView(value) && !(value instanceof DataView)) {
      // Its elements one by one, or its bytes when playwright-rs doesn't know the elements.
      const known = typeof (value[0] ?? 0) === 'number';
      const elements = known ? value : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      return `[${Array.from(elements, write).join()}]`;
    }
    if (written.has(value)) return written.get(value);
    written.set(value, 'null');
    let result;
    if (Array.isArray(value)) {
      const items = [];
      for (let at = 0; at < value.length; at++) items.push(write(value[at]));
      result = `[${items.join()}]`;
    } else {
      const fields = [];
      for (const name of Object.keys(value)) {
        let field;
        try {
          field = value[name];
        } catch {
          continue;
        }
        if (name === 'toJSON' && typeof field === 'function') fields.push(`${text(name)}:{}`);
        else fields.push(`${text(name)}:${write(field)}`);
      }
      if (fields.length === 0 && typeof value.toJSON === 'function') result = write(value.toJSON());
      else result = `{${fields.join()}}`;
    }
    written.set(value, result);
    return result;
  };
  let value = (0, eval)(source);
  if (typeof value === 'function') value = value(argument);
  return write(await value);
}
