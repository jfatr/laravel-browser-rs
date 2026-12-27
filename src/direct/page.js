// Runs in an isolated world of every document: the page can't see it or replace what it uses, but
// both share the DOM. The driver calls `__direct.run(operation, argument)` once per step, and the
// step finds its element, waits for it and answers from in here, so waiting costs no round trips.
//
// What counts as visible, enabled, stable and hit follows Playwright's documented actionability
// checks. Waiting inside the page and answering once is the idea of the native browser driver
// proposed for Laravel's Rust framework (MIT, Copyright (c) Laravel Holdings Inc.).
globalThis.__direct ??= (() => {
  class Failure extends Error {
    constructor(kind, message) {
      super(message);
      this.kind = kind;
    }
  }
  const fail = (kind, message) => {
    throw new Failure(kind, message);
  };
  const now = () => performance.now();
  const normalize = (text) => (text ?? '').replace(/[\u200b\u00ad]/g, '').trim().replace(/\s+/g, ' ');
  const parentOf = (element) => element.assignedSlot ?? element.parentElement ?? element.getRootNode().host ?? null;
  const closest = (element, selector) => {
    for (let around = element; around; around = parentOf(around)) if (around.matches(selector)) return around;
    return null;
  };

  // Resolves at the next change of the document, or after `limit` for what changes without one,
  // such as a style sheet's animation or a field's value.
  const change = (limit) =>
    new Promise((resolve) => {
      const done = () => {
        clearTimeout(timer);
        observer.disconnect();
        resolve();
      };
      const observer = new MutationObserver(done);
      const timer = setTimeout(done, limit);
      observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    });
  // A hidden tab may never run an animation frame.
  const frame = () =>
    new Promise((resolve) => {
      const timer = setTimeout(resolve, 100);
      requestAnimationFrame(() => {
        clearTimeout(timer);
        resolve();
      });
    });

  // --- Selectors: the part of Playwright's syntax that the fixtures use ---------------------------
  const roots = (scope) => {
    const found = [scope];
    for (const element of scope.querySelectorAll('*')) if (element.shadowRoot) found.push(...roots(element.shadowRoot));
    if (scope.shadowRoot) found.push(...roots(scope.shadowRoot));
    return found;
  };
  const query = (scope, css) => {
    try {
      return roots(scope).flatMap((root) => [...root.querySelectorAll(css)]);
    } catch {
      return fail('selector', `unsupported or invalid selector: ${css}`);
    }
  };
  const skipped = (element) => ['SCRIPT', 'NOSCRIPT', 'STYLE', 'HEAD'].includes(element.nodeName) || document.head?.contains(element);
  const isButtonInput = (element) => element instanceof HTMLInputElement && ['submit', 'button', 'reset'].includes(element.type);
  const textOf = (element) => {
    if (isButtonInput(element)) return element.value;
    if (skipped(element)) return '';
    let text = '';
    for (const child of [...element.childNodes, ...(element.shadowRoot?.childNodes ?? [])]) {
      if (child.nodeType === Node.TEXT_NODE) text += child.nodeValue;
      else if (child.nodeType === Node.ELEMENT_NODE) text += textOf(child);
    }
    return text;
  };
  const ownText = (element) => {
    if (isButtonInput(element)) return [element.value];
    const runs = [];
    let run = '';
    for (const child of element.childNodes) {
      if (child.nodeType === Node.TEXT_NODE) run += child.nodeValue;
      else {
        if (run) runs.push(run);
        run = '';
      }
    }
    if (run) runs.push(run);
    return runs;
  };
  const unquote = (source) => {
    const quote = source[0];
    if ((quote !== '"' && quote !== "'") || source.length < 2 || source.at(-1) !== quote) return null;
    return source.slice(1, -1).replace(/\\(.)/g, '$1');
  };
  const matcher = (source) => {
    const expression = /^\/(.*)\/([a-z]*)$/s.exec(source);
    if (expression) {
      const pattern = new RegExp(expression[1], expression[2]);
      return { matches: (text) => pattern.test(normalize(text)) };
    }
    const exact = unquote(source);
    if (exact !== null) return { exact: true, wanted: normalize(exact), matches: (text) => normalize(text) === normalize(exact) };
    const wanted = normalize(source).toLowerCase();
    return { matches: (text) => normalize(text).toLowerCase().includes(wanted) };
  };
  // The deepest elements whose text matches. An exact text is that of the element or of one of its own runs.
  const byText = (scope, source) => {
    const { exact, matches } = matcher(source);
    return deepest(scope, (element) => matches(textOf(element)) || (exact && ownText(element).some(matches)));
  };
  const deepest = (scope, test) => {
    const own = scope.nodeType === Node.ELEMENT_NODE ? [scope] : [];
    return [...own, ...query(scope, '*')].filter(
      (element) => !skipped(element) && test(element) && ![...element.children, ...(element.shadowRoot?.children ?? [])].some((child) => !skipped(child) && test(child)),
    );
  };

  const ROLES = {
    button: 'button, summary, input[type=button], input[type=submit], input[type=reset], input[type=image], [role=button]',
    link: 'a[href], area[href], [role=link]',
    heading: 'h1, h2, h3, h4, h5, h6, [role=heading]',
    checkbox: 'input[type=checkbox], [role=checkbox]',
    radio: 'input[type=radio], [role=radio]',
    textbox: 'input:not([type]), input[type=text], input[type=email], input[type=tel], input[type=url], textarea, [role=textbox]',
    combobox: 'select:not([multiple]), [role=combobox]',
    option: 'option, [role=option]',
    tab: '[role=tab]',
    dialog: 'dialog, [role=dialog]',
  };
  const isExposed = (element) => !closest(element, '[aria-hidden=true]') && getComputedStyle(element).visibility === 'visible' && element.checkVisibility();
  // The usual sources of an accessible name, not the whole algorithm.
  const nameOf = (element) => {
    const labelled = (element.getAttribute('aria-labelledby') ?? '')
      .split(/\s+/)
      .map((id) => id && element.getRootNode().getElementById(id))
      .filter(Boolean);
    if (labelled.length > 0) return normalize(labelled.map(textOf).join(' '));
    const label = element.getAttribute('aria-label');
    if (label?.trim()) return normalize(label);
    if (isButtonInput(element)) return normalize(element.value || { submit: 'Submit', reset: 'Reset' }[element.type]);
    if (element.labels?.length > 0) return normalize([...element.labels].map(textOf).join(' '));
    if (element.matches('input, select, textarea')) return normalize(element.placeholder || element.title);
    let text = '';
    const read = (node) => {
      for (const child of [...node.childNodes, ...(node.shadowRoot?.childNodes ?? [])]) {
        if (child.nodeType === Node.TEXT_NODE) text += child.nodeValue;
        else if (child.nodeType === Node.ELEMENT_NODE && child.checkVisibility() && child.getAttribute('aria-hidden') !== 'true') {
          const alt = child.getAttribute('aria-label') ?? (child.matches('img') ? child.alt : null);
          const block = /^(block|flex|grid|table)/.test(getComputedStyle(child).display) ? ' ' : '';
          text += block;
          if (alt === null) read(child);
          else text += alt;
          text += block;
        }
      }
    };
    read(element);
    return normalize(text) || normalize(element.title);
  };
  const byRole = (scope, source) => {
    const parsed = /^([a-z]+)\s*(?:\[\s*name\s*=\s*("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')\s*([is]?)\s*\])?$/s.exec(source.trim());
    if (!parsed || !ROLES[parsed[1]]) return fail('selector', `unsupported role selector: ${source}`);
    const [, role, quoted, flag] = parsed;
    const wanted = quoted && normalize(unquote(quoted));
    return query(scope, ROLES[role]).filter((element) => {
      const explicit = element.getAttribute('role');
      if ((explicit && explicit.trim().split(/\s+/)[0] !== role) || !isExposed(element)) return false;
      if (wanted === undefined) return true;
      const name = nameOf(element);
      return flag === 's' ? name === wanted : name.toLowerCase().includes(wanted.toLowerCase());
    });
  };

  // Splits at a separator that is outside quotes, brackets and parentheses.
  const split = (source, separator) => {
    const parts = [];
    let quote = null;
    let depth = 0;
    let start = 0;
    for (let at = 0; at < source.length; at++) {
      const letter = source[at];
      if (letter === '\\') at++;
      else if (quote) quote = letter === quote ? null : quote;
      // An apostrophe inside `text=` is a letter, not a quote.
      else if (letter === '"' || (letter === "'" && !/^\s*text=[^'"]/.test(source.slice(start)))) quote = letter;
      else if ('[('.includes(letter)) depth++;
      else if (')]'.includes(letter)) depth--;
      else if (depth <= 0 && source.startsWith(separator, at)) {
        parts.push(source.slice(start, at));
        start = at + separator.length;
        at = start - 1;
      }
    }
    return [...parts, source.slice(start)].map((part) => part.trim());
  };
  // Playwright's own pseudo-classes, read only at the end of a selector.
  const EXTENSION = /:(has-text|text-is|text|visible)(?:\(((?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|[^()"'])*)\))?$/s;
  const byCss = (scope, source) => {
    const found = new Set();
    for (const part of split(source, ',')) {
      const tests = [];
      let css = part;
      for (let extension; (extension = EXTENSION.exec(css)); css = css.slice(0, extension.index)) {
        const [, name, argument] = extension;
        if (name === 'visible') tests.unshift(isVisible);
        else if (argument === undefined) fail('selector', `:${name} needs a text: ${source}`);
        else if (name === 'has-text') {
          const wanted = normalize(unquote(argument.trim()) ?? argument).toLowerCase();
          tests.unshift((element) => normalize(textOf(element)).toLowerCase().includes(wanted));
        } else {
          const text = unquote(argument.trim()) ?? argument;
          const deepest = new Set(byText(scope, name === 'text-is' ? JSON.stringify(text) : text));
          tests.unshift((element) => deepest.has(element));
        }
      }
      if (/:(has-text|text-is|text|visible)\b/.test(css)) fail('selector', `Playwright's pseudo-classes work only at the end of a selector here: ${source}`);
      for (const element of query(scope, css === '' || /[\s>+~]$/.test(css) ? `${css}*` : css)) if (tests.every((test) => test(element))) found.add(element);
    }
    return [...found];
  };
  const engines = {
    css: byCss,
    text: byText,
    role: byRole,
    // What `press` clicks: Playwright's `getByRole('button', { name }).or(getByRole('link', { name }))`.
    'button-or-link': (scope, name) => inOrder([...new Set(['button', 'link'].flatMap((role) => byRole(scope, `${role}[name=${name}i]`)))]),
    // Playwright's `getByText`: the deepest elements that contain a text, or whose whole text it is.
    'by-text': (scope, source) => {
      const { text, exact } = JSON.parse(source);
      const wanted = normalize(text);
      const matches = exact ? (shown) => normalize(shown) === wanted : (shown) => normalize(shown).toLowerCase().includes(wanted.toLowerCase());
      return deepest(scope, (element) => matches(textOf(element)));
    },
    id: (scope, id) => query(scope, `[id=${JSON.stringify(id)}]`),
    'data-testid': (scope, id) => query(scope, `[data-testid=${JSON.stringify(id)}]`),
    xpath: (scope, path) => {
      const found = document.evaluate(scope === document || !path.startsWith('/') ? path : `.${path}`, scope, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE);
      return Array.from({ length: found.snapshotLength }, (_, at) => found.snapshotItem(at));
    },
  };
  const inOrder = (elements) =>
    elements.sort((a, b) => (a === b ? 0 : a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
  const find = (selector) => {
    let found = [document];
    for (const part of split(selector, '>>')) {
      const [, engine, body] = /^([a-z][a-z-]*)=(.*)$/s.exec(part) ?? [];
      if (engine === 'nth') found = [found.at(Number(body))].filter(Boolean);
      else if (engine === 'visible') found = found.filter((element) => isVisible(element) === (body === 'true'));
      else {
        const [run, source] = engines[engine]
          ? [engines[engine], body]
          : /^\(*\/\//.test(part) || part.startsWith('..')
            ? [engines.xpath, part]
            : /^["']/.test(part)
              ? [engines.text, part]
              : engine
                ? fail('selector', `unsupported selector engine: ${part}`)
                : [engines.css, part];
        const elements = found.flatMap((scope) => run(scope, source));
        found = found.length > 1 ? inOrder([...new Set(elements)]) : elements;
      }
    }
    return found;
  };
  const describe = (element) => {
    const attributes = [...element.attributes].slice(0, 4).map(({ name, value }) => ` ${name}="${value.slice(0, 40)}"`);
    const text = normalize(textOf(element)).slice(0, 40);
    return `<${element.localName}${attributes.join('')}>${text}</${element.localName}>`;
  };
  const only = (selector) => {
    const found = find(selector);
    if (found.length > 1) fail('strict', `strict mode violation: ${selector} resolved to ${found.length} elements: ${found.slice(0, 3).map(describe).join(', ')}`);
    return found[0] ?? null;
  };

  // --- State of an element ------------------------------------------------------------------------
  const isVisible = (element) => {
    const style = getComputedStyle(element);
    if (style.display === 'contents') {
      return [...element.childNodes].some((child) => {
        if (child.nodeType === Node.ELEMENT_NODE) return isVisible(child);
        if (child.nodeType !== Node.TEXT_NODE) return false;
        const range = document.createRange();
        range.selectNode(child);
        const { width, height } = range.getBoundingClientRect();
        return width > 0 && height > 0;
      });
    }
    if (!element.checkVisibility() || style.visibility !== 'visible') return false;
    const { width, height } = element.getBoundingClientRect();
    return width > 0 && height > 0;
  };
  const controlOf = (element) => {
    if (element.matches('input, textarea, select') || element.isContentEditable) return element;
    return closest(element, 'button, [role=button], [role=checkbox], [role=radio]') ?? closest(element, 'label')?.control ?? element;
  };
  const isDisabled = (element) => {
    if (element.matches(':disabled')) return true;
    for (let around = element; around; around = parentOf(around)) {
      const aria = around.getAttribute('aria-disabled');
      if (aria === 'true') return true;
      if (aria === 'false') return false;
    }
    return false;
  };
  const isChecked = (element) => {
    const control = controlOf(element);
    if (control instanceof HTMLInputElement && ['checkbox', 'radio'].includes(control.type)) return control.checked;
    if (['checkbox', 'radio', 'switch', 'menuitemcheckbox', 'option', 'treeitem'].includes(control.getAttribute('role'))) return control.getAttribute('aria-checked') === 'true';
    return fail('element', 'Not a checkbox or radio button');
  };
  const missing = (element, states) => {
    if (!element.isConnected) return 'element was detached from the DOM';
    for (const state of states) {
      if (state === 'visible' && !isVisible(element)) return 'element is not visible';
      if (state === 'enabled' && isDisabled(controlOf(element))) return 'element is not enabled';
      if (state === 'editable' && (controlOf(element).readOnly || controlOf(element).getAttribute('aria-readonly') === 'true')) return 'element is not editable';
      if (state === 'interactive' && closest(element, '[inert]')) return 'element is inert';
    }
    return null;
  };

  // Tries `attempt` until it gives something other than a reason to wait.
  const waiting = async (what, timeout, attempt, kind = 'timeout') => {
    const deadline = now() + timeout;
    for (let round = 0, reason = null; ; round++) {
      const result = await attempt(round);
      if (typeof result !== 'string') return result;
      reason = result;
      const left = deadline - now();
      if (left <= 0) return fail(kind, `${what}: ${Math.round(timeout)} ms exceeded, ${reason}`);
      await change(Math.min(left, 50));
    }
  };

  // --- Clicking -----------------------------------------------------------------------------------
  let guard = null;
  const hit = ([x, y], target) => {
    let element = document.elementFromPoint(x, y);
    while (element?.shadowRoot) {
      const inner = element.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === element) break;
      element = inner;
    }
    for (let around = element; around; around = parentOf(around)) if (around === target) return null;
    return element ? `${describe(element)} intercepts pointer events` : 'element is outside of the viewport';
  };
  for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu']) {
    // Registered before any script of the page runs, so a click that would land elsewhere reaches nothing.
    addEventListener(
      type,
      (event) => {
        if (!guard || !event.isTrusted) return;
        guard.result ??= hit([event.clientX, event.clientY], guard.target) ?? 'done';
        if (guard.result !== 'done') {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
      },
      { capture: true, passive: false },
    );
  }
  // Whether it has the same place in frames at least 15 ms apart: the first frame after an idle time
  // comes at once, and a page's timers may not have run before the second.
  const isSteady = async (element, time = 15) => {
    await frame();
    const read = () => {
      const { x, y, width, height } = element.getBoundingClientRect();
      return `${x} ${y} ${width} ${height}`;
    };
    const before = read();
    for (const start = now(); now() - start < time; ) {
      await frame();
      if (read() !== before) return false;
    }
    return true;
  };
  const SCROLLS = [null, { block: 'end', inline: 'end' }, { block: 'center', inline: 'center' }, { block: 'start', inline: 'start' }];
  // An inline element is hit on its first piece, as Playwright does: on the checkbox of a label that
  // starts with one, not on the text after it.
  const piecesOf = (element) => {
    if (getComputedStyle(element).display !== 'inline' || element.childNodes.length === 0) return [...element.getClientRects()];
    return [...element.childNodes].flatMap((child) => {
      if (child.nodeType === Node.ELEMENT_NODE) return piecesOf(child);
      if (child.nodeType !== Node.TEXT_NODE) return [];
      const range = document.createRange();
      range.selectNode(child);
      return [...range.getClientRects()];
    });
  };
  const pointOf = (element) => {
    for (const box of [...piecesOf(element), ...element.getClientRects()]) {
      const [left, right] = [Math.max(box.left, 0), Math.min(box.right, innerWidth)];
      const [top, bottom] = [Math.max(box.top, 0), Math.min(box.bottom, innerHeight)];
      if (right > left && bottom > top && (right - left) * (bottom - top) > 0.99) return [(left + right) / 2, (top + bottom) / 2];
    }
    return null;
  };

  const strictly = (selector, states, then) => async (round) => {
    const element = only(selector);
    if (!element) return `waiting for ${selector}`;
    return missing(element, states) ?? then(element, round);
  };
  const editable = (element) => {
    const control = controlOf(element);
    if (control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement || control.isContentEditable) return control;
    return fail('element', 'Element is not an <input>, <textarea> or [contenteditable] element');
  };
  const typed = ['', 'text', 'email', 'number', 'password', 'search', 'tel', 'url'];
  const setDirectly = ['color', 'date', 'time', 'datetime-local', 'month', 'range', 'week'];
  const announce = (element) => {
    element.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    element.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const shownText = (element) => normalize(element.innerText ?? element.textContent);

  let moving = null;
  const operations = {
    aim: ({ selector, timeout, steady, enabled, force }) => {
      // A busy page can skip a move for a frame, so what was seen moving has to stay for longer.
      let time = 15;
      return waiting(
        `click ${selector}`,
        timeout,
        strictly(selector, [], async (element, round) => {
          if (force) {
            element.scrollIntoViewIfNeeded(true);
            return { point: pointOf(element) ?? fail('element', isVisible(element) ? 'Element is outside of the viewport' : 'Element is not visible') };
          }
          if (steady && !(await isSteady(element, time))) {
            if (element.isConnected) time = 60;
            return 'element is not stable';
          }
          const reason = missing(element, enabled ? ['visible', 'enabled', 'interactive'] : ['visible']);
          if (reason) return reason;
          const scroll = SCROLLS[round % SCROLLS.length];
          if (scroll) element.scrollIntoView({ ...scroll, behavior: 'instant' });
          else element.scrollIntoViewIfNeeded(true);
          const point = pointOf(element);
          if (!point) return 'element is outside of the viewport';
          const target = closest(element, 'button, [role=button], a, [role=link]') ?? element;
          const obstacle = hit(point, target);
          if (obstacle) return obstacle;
          guard = { target, result: null };
          return { point };
        }),
      );
    },
    // No timer here: Chrome holds a page's timers back until the frame after an input.
    landed: () => {
      const result = guard?.result ?? 'done';
      guard = null;
      return result;
    },
    fill: ({ selector, value, timeout }) =>
      waiting(
        `fill ${selector}`,
        timeout,
        strictly(selector, ['visible', 'enabled', 'editable'], (element) => {
          const control = editable(element);
          if (control instanceof HTMLInputElement && !typed.includes(control.type)) {
            if (!setDirectly.includes(control.type)) fail('element', `Input of type "${control.type}" cannot be filled`);
            control.focus();
            control.value = value.trim();
            if (control.value !== value.trim()) fail('element', 'Malformed value');
            announce(control);
            return { typed: false };
          }
          if (control.type === 'number' && value !== '' && Number.isNaN(Number(value.trim()))) fail('element', 'Cannot type text into input[type=number]');
          control.focus();
          if (control.isContentEditable) getSelection().selectAllChildren(control);
          else control.select();
          return { typed: true };
        }),
      ),
    // A field that takes the focus here has its caret at the start, and one that had it keeps its caret.
    focus: ({ selector, timeout, keep }) =>
      waiting(
        `focus ${selector}`,
        timeout,
        strictly(selector, [], (element) => {
          const control = controlOf(element);
          const had = control.getRootNode().activeElement === control;
          control.focus();
          if (!had && !keep && control instanceof HTMLInputElement && typed.includes(control.type)) {
            // An email or number field has no selection to set.
            try {
              control.setSelectionRange(0, 0);
            } catch {}
          }
          return {};
        }),
      ),
    select: ({ selector, choices, timeout }) =>
      waiting(
        `select ${selector}`,
        timeout,
        strictly(selector, ['visible', 'enabled'], (element) => {
          const control = controlOf(element);
          if (!(control instanceof HTMLSelectElement)) fail('element', 'Element is not a <select> element');
          let left = [...choices];
          const chosen = [];
          for (const option of control.options) {
            const label = normalize(option.label);
            if (!left.some((choice) => choice === option.value || normalize(choice) === label)) continue;
            left = left.filter((choice) => choice !== option.value && normalize(choice) !== label);
            chosen.push(option);
            if (!control.multiple) {
              left = [];
              break;
            }
          }
          if (left.length > 0) return 'did not find some options';
          if (chosen.some((option) => option.matches(':disabled'))) return 'option being selected is not enabled';
          control.focus();
          control.value = undefined;
          for (const option of chosen) option.selected = true;
          announce(control);
          return { selected: chosen.map((option) => option.value) };
        }),
      ),
    read: ({ selector, what, name, timeout }) =>
      waiting(
        `${what} ${selector}`,
        timeout,
        strictly(selector, [], (element) => {
          const read = {
            text: () => element.innerText ?? fail('element', 'Node is not an HTMLElement'),
            content: () => element.textContent,
            html: () => element.innerHTML,
            indeterminate: () => element.indeterminate === true && !element.checked,
            attribute: () => element.getAttribute(name),
            value: () => ('value' in controlOf(element) ? controlOf(element).value : fail('element', 'Node is not an <input>, <textarea> or <select> element')),
            checked: () => isChecked(element),
            enabled: () => !isDisabled(controlOf(element)),
          }[what];
          return { value: read() };
        }),
      ),
    count: ({ selector }) => find(selector).length,
    focused: ({ selector }) => find(selector).some((element) => element.getRootNode().activeElement === element),
    // What a field without a selector names: an id, a name, or else a text.
    field: ({ name }) => {
      const found = query(document, `[id=${JSON.stringify(name)}], [name=${JSON.stringify(name)}]`);
      if (found.some((element) => element.getAttribute('id') === name)) return `[id=${JSON.stringify(name)}]`;
      if (found.length > 0) return `[name=${JSON.stringify(name)}]`;
      return `by-text=${JSON.stringify({ text: name, exact: true })}`;
    },
    texts: ({ selector }) => find(selector).map((element) => element.innerText ?? element.textContent),
    visible: ({ selector }) => {
      const element = only(selector);
      return element !== null && isVisible(element);
    },
    expectText: ({ selector, text, not, timeout }) => {
      const wanted = normalize(text);
      return waiting(
        `expected ${selector} ${not ? 'not ' : ''}to contain ${JSON.stringify(wanted)}`,
        timeout,
        strictly(selector, [], (element) => {
          const shown = shownText(element);
          return shown.includes(wanted) !== not ? {} : `but its text was ${JSON.stringify(shown.slice(0, 200))}`;
        }),
        'assertion',
      );
    },
    // Two matches for a moment, such as a toast that repeats the page's text, don't end the wait.
    expectVisible: ({ selector, visible, timeout }) => {
      let strict = null;
      return waiting(
        `expected ${selector} to be ${visible ? 'visible' : 'hidden'}`,
        timeout,
        () => {
          try {
            strict = null;
            const element = only(selector);
            return (element !== null && isVisible(element)) === visible ? {} : `but it was ${visible ? 'hidden' : 'visible'}`;
          } catch (error) {
            if (error.kind !== 'strict') throw error;
            strict = error;
            return error.message;
          }
        },
        'assertion',
      ).catch((error) => {
        throw strict ?? error;
      });
    },
    expectState: ({ selector, what, wanted, timeout }) =>
      waiting(
        `expected ${selector} to have ${what} ${JSON.stringify(wanted)}`,
        timeout,
        strictly(selector, [], (element) => {
          const control = controlOf(element);
          const actual = { value: () => control.value, checked: () => isChecked(element), enabled: () => !isDisabled(control) }[what]();
          return actual === wanted ? {} : `but it was ${JSON.stringify(actual)}`;
        }),
        'assertion',
      ),
    expectCount: ({ selector, count, timeout }) =>
      waiting(
        `expected ${count} elements to match ${selector}`,
        timeout,
        () => {
          const found = find(selector).length;
          return found === count ? {} : `but ${found} did`;
        },
        'assertion',
      ),
    // For a picture: no caret, and animations at their end or, when they have none, at their start.
    still: () => {
      const style = document.createElement('style');
      style.textContent = '* { caret-color: transparent !important }';
      document.documentElement.append(style);
      const endless = [];
      for (const animation of document.getAnimations()) {
        if (animation.playState === 'idle' || animation.playbackRate === 0) continue;
        if (Number.isFinite(animation.effect?.getComputedTiming().endTime ?? 0)) {
          try {
            animation.finish();
          } catch {}
        } else {
          const at = animation.currentTime;
          animation.cancel();
          endless.push(() => {
            animation.play();
            animation.currentTime = at;
          });
        }
      }
      moving = () => {
        style.remove();
        for (const again of endless) again();
      };
      return { scale: 1 / devicePixelRatio, width: innerWidth, height: innerHeight, x: scrollX, y: scrollY };
    },
    moving: () => {
      moving?.();
      moving = null;
    },
    box: ({ selector, timeout }) =>
      waiting(
        `screenshot ${selector}`,
        timeout,
        strictly(selector, ['visible'], async (element) => {
          if (!(await isSteady(element))) return 'element is not stable';
          element.scrollIntoViewIfNeeded(true);
          const { x, y, width, height } = element.getBoundingClientRect();
          return { x: x + scrollX, y: y + scrollY, width, height };
        }),
      ),
  };

  return {
    run: async (operation, argument) => {
      try {
        return { ok: (await operations[operation](argument)) ?? null };
      } catch (error) {
        return { kind: error.kind ?? 'script', message: String(error.message ?? error) };
      }
    },
  };
})();
