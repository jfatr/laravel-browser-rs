// Runs after `page.js` when the browser is Blood Browser, for what it is known to get wrong (0.1.12). Each guard
// answers as Chrome would. Where it can't tell, the step fails and says to run the test on Chrome.
__direct.guards ??= (() => {
  const { fail, describe, outOf } = __direct.base;
  const ON_CHROME = 'run this test on Chrome';

  // --- A click ignores `clip-path` -------------------------------------------------------------------
  // Pixels of a length along a side of `size`, or `NaN` for any other than these.
  const pixels = (text, size) => {
    const [, part, sign, more] = /^calc\((-?[\d.]+)% ([+-]) ([\d.]+)px\)$/.exec(text) ?? [];
    if (part) return (part * size) / 100 + Number(sign + more);
    const [, number, unit] = /^(-?[\d.]+)(px|%)$/.exec(text) ?? [];
    if (unit) return unit === '%' ? (number * size) / 100 : Number(number);
    return text === '0' ? 0 : NaN;
  };
  const words = (text) => text.match(/calc\([^()]*\)|[^\s]+/g) ?? [];
  // Whether a shape has the point, from the corner of its box, or null for one that isn't read here.
  const has = (shape, x, y, width, height) => {
    const [, name, inner] = /^(inset|circle|ellipse|polygon)\((.*)\)$/.exec(shape) ?? [];
    if (!name) return null;
    if (name === 'polygon') {
      const points = inner.replace(/^(?:nonzero|evenodd),\s*/, '').split(/,\s*/).map(words);
      const corners = points.map(([left, top]) => [pixels(left, width), pixels(top, height)]);
      if (corners.flat().some(Number.isNaN)) return null;
      let [turns, crossings] = [0, 0];
      corners.forEach(([left, top], at) => {
        const [toLeft, toTop] = corners[(at + 1) % corners.length];
        if (top > y === toTop > y || x >= left + ((y - top) * (toLeft - left)) / (toTop - top)) return;
        turns += toTop > top ? 1 : -1;
        crossings++;
      });
      return inner.startsWith('evenodd') ? crossings % 2 === 1 : turns !== 0;
    }
    if (name === 'inset') {
      const [sides, round] = inner.split(/\s*\bround\s+/).map(words);
      const [top, right = top, bottom = top, left = right] = sides;
      const edges = [y - pixels(top, height), width - x - pixels(right, width), height - y - pixels(bottom, height), x - pixels(left, width)];
      if (edges.some(Number.isNaN)) return null;
      if (edges.some((edge) => edge <= 0)) return false;
      if (!round) return true;
      // Where the corners are, whatever their curve, nothing here can tell.
      const radius = Math.max(...round.map((length) => pixels(length, Math.max(width, height))));
      return Math.min(edges[0], edges[2]) >= radius || Math.min(edges[1], edges[3]) >= radius ? true : null;
    }
    const [size, place = '50% 50%'] = inner.split(/\s*\bat\s+/);
    const [left, top] = words(place);
    const [across, down] = [x - pixels(left, width), y - pixels(top, height)];
    const sizes = words(size);
    const radii = name === 'circle' ? [pixels(sizes[0] ?? '', Math.hypot(width, height) / Math.SQRT2)] : [pixels(sizes[0] ?? '', width), pixels(sizes[1] ?? '', height)];
    const distance = Math.hypot(across / radii[0], down / (radii[1] ?? radii[0]));
    return Number.isNaN(distance) ? null : distance < 1;
  };
  // A box that is moved keeps its lengths. One that is turned or scaled doesn't.
  const isPlain = (element) => {
    for (let around = element; around; around = outOf(around)) {
      const { transform, rotate, scale, zoom } = getComputedStyle(around);
      const isMoved = /^(?:none|matrix\(1, 0, 0, 1, .*\))?$/.test(transform);
      if (!isMoved || ![rotate, scale].every((one) => !one || one === 'none') || Number(zoom || 1) !== 1) return false;
    }
    return true;
  };
  // Why the point isn't in what is seen of the element there.
  const cut = ([x, y], element) => {
    for (let around = element; around; around = around.assignedSlot ?? outOf(around)) {
      const shape = getComputedStyle(around).clipPath || 'none';
      if (shape !== 'none') {
        const [box, ...others] = around.getClientRects();
        const isRead = box && others.length === 0 && !(around instanceof SVGElement) && isPlain(around);
        const isIn = isRead ? has(shape, x - box.left, y - box.top, box.width, box.height) : null;
        const reason = `the clip-path of ${describe(around)}, which Blood Browser ignores`;
        if (isIn === null) fail('element', `can't tell what is seen through ${reason}: ${ON_CHROME}`);
        if (!isIn) return `the point is cut away by ${reason}: if it can be clicked, ${ON_CHROME}`;
      }
      // What is on top of the page isn't in the shape of what is around it.
      if (around.matches(':modal, :popover-open')) return null;
    }
    return null;
  };

  // --- Enter sends a form that has several text fields and no submit button --------------------------
  const texts = ['text', 'search', 'tel', 'url', 'email', 'password', 'number'];
  const isText = (control) => control.localName === 'input' && texts.includes(control.type);
  let enter = null;
  const roots = new WeakSet();
  const onSubmit = (event) => {
    // One that a script of the page asks for while it hears the key goes on.
    if (!enter || !event.isTrusted || event.submitter || enter.events.some(({ eventPhase }) => eventPhase !== Event.NONE)) return;
    const { target: form } = event;
    if (enter.origin.form !== form) return;
    const controls = [...form.getRootNode().querySelectorAll('button, input')].filter((control) => control.form === form);
    if (controls.some(({ type }) => type === 'submit' || type === 'image')) return;
    if (isText(enter.origin) && controls.filter(isText).length === 1) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  const watch = (root) => {
    if (roots.has(root)) return;
    roots.add(root);
    root.addEventListener('submit', onSubmit, { capture: true });
  };
  const onKey = (event) => {
    if (!event.isTrusted) return;
    if (event.key !== 'Enter' || event.type === 'keyup') {
      enter = null;
      return;
    }
    const origin = event.composedPath()[0];
    if (origin.getRootNode?.() instanceof ShadowRoot) watch(origin.getRootNode());
    enter = { origin, events: event.type === 'keydown' ? [event] : [...(enter?.events ?? []), event] };
  };
  const listen = () => {
    addEventListener('submit', onSubmit, { capture: true });
    for (const type of ['keydown', 'keypress', 'keyup']) addEventListener(type, onKey, { capture: true });
  };
  listen();

  return {
    cut,
    // Again, in a document that took the listeners of its window away.
    watch: listen,
    // A field takes nothing of a text beyond its `maxlength`, where Chrome takes what fits.
    fits: (control, value) => {
      const isLimited = control.localName === 'textarea' || (isText(control) && control.type !== 'number');
      if (!isLimited || control.maxLength < 0 || value.length <= control.maxLength) return value;
      // Chrome doesn't cut a letter of several units.
      if (!/^[\0-\x7f]*$/.test(value)) fail('element', `the text is longer than the maxlength of ${describe(control)}: ${ON_CHROME}`);
      return value.slice(0, control.maxLength);
    },
    // Whether a script can be read, without running it.
    compiles: (source) => {
      try {
        new Function(source);
        return true;
      } catch (error) {
        if (error instanceof SyntaxError) return false;
        throw error;
      }
    },
    // A number field loses what it has when a key makes it no number for a moment, as `1.` does.
    types: (control, text) => {
      if (control.type === 'number' && /[^\d\r\n\t]/.test(text)) fail('element', `Blood Browser types only digits into ${describe(control)}: ${ON_CHROME}`);
    },
  };
})();
