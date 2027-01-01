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

  // Resolves at the next change of the document, or after `limit` for what changes without one,
  // such as a style sheet's animation or a field's value.
  //
  // The last look took `cost`. A page that changes in many small steps, as a framework that renders does,
  // would spend its time on our looks if one came after each step, and never finish. So the next one waits
  // until the page is quiet for as long as a look takes, or for eight times that, up to 100 ms.
  // It never waits beyond `left`.
  const TAKEN = 'another step has the pointer';
  // The waits of the aims that found the pointer taken, which end when it is let go.
  const queue = new Set();
  const change = (limit, cost, left, isQueued) =>
    new Promise((resolve) => {
      const start = now();
      const rest = Math.min(8 * cost, 100, left);
      const quiet = Math.min(Math.max(cost, 10), rest);
      let [last, timer] = [null, 0];
      const done = () => {
        clearTimeout(timer);
        observer.disconnect();
        queue.delete(done);
        resolve();
      };
      if (isQueued) queue.add(done);
      const check = () => {
        const due = last === null ? start + Math.max(limit, rest) : Math.min(last + quiet, start + rest);
        const early = due - now();
        if (early <= 0) done();
        else timer = setTimeout(check, early);
      };
      const observer = new MutationObserver(() => {
        const isFirst = last === null;
        last = now();
        if (rest === 0) done();
        else if (isFirst) {
          clearTimeout(timer);
          check();
        }
      });
      observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
      check();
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

  // What one look at the page found out about its elements. Nothing changes during it.
  let memo = null;
  const remember = (what, element, compute) => {
    if (!memo) return compute();
    const known = (memo[what] ??= new Map());
    if (!known.has(element)) known.set(element, compute());
    return known.get(element);
  };
  const during = (look) => {
    if (memo) return look();
    memo = {};
    try {
      return look();
    } finally {
      memo = null;
    }
  };

  // --- The tree, across shadow roots --------------------------------------------------------------
  const isElement = (node) => node.nodeType === Node.ELEMENT_NODE;
  const isText = (node) => node.nodeType === Node.TEXT_NODE;
  // In capitals for SVG too. A form's field may be called `tagName`.
  const tagOf = (element) => (typeof element.tagName === 'string' ? element.tagName.toUpperCase() : 'FORM');
  const outOf = (element) => element.parentElement ?? element.parentNode?.host ?? null;
  const closest = (element, css) => {
    for (let around = element; around; around = around.getRootNode().host) {
      const found = around.closest(css);
      if (found) return found;
    }
    return null;
  };
  const styleOf = (element, pseudo) => remember(`style${pseudo ?? ''}`, element, () => getComputedStyle(element, pseudo));
  // The light tree of each root first, and then the shadow roots in it.
  const everywhere = (scope, css) => {
    const found = [];
    const look = (root) => {
      found.push(...root.querySelectorAll(css));
      if (root.shadowRoot) look(root.shadowRoot);
      for (const element of root.querySelectorAll('*')) if (element.shadowRoot) look(element.shadowRoot);
    };
    look(scope);
    return found;
  };

  // --- What is seen -------------------------------------------------------------------------------
  const isTextShown = (node) => {
    const range = document.createRange();
    range.selectNode(node);
    const { width, height } = range.getBoundingClientRect();
    return width > 0 && height > 0;
  };
  const isStyledVisible = (element) => element.checkVisibility() && styleOf(element).visibility === 'visible';
  const isVisible = (element) => {
    if (styleOf(element).display === 'contents') {
      return [...element.childNodes].some((child) => (isElement(child) ? isVisible(child) : isText(child) && isTextShown(child)));
    }
    if (!isStyledVisible(element)) return false;
    const { width, height } = element.getBoundingClientRect();
    return width > 0 && height > 0;
  };

  // --- Texts --------------------------------------------------------------------------------------
  const isSkipped = (element) => ['SCRIPT', 'NOSCRIPT', 'STYLE'].includes(element.nodeName) || !!document.head?.contains(element);
  // All of an element's text, and each run of its own between two elements.
  const textOf = (root) =>
    remember('text', root, () => {
      if (isSkipped(root)) return { full: '', runs: [] };
      if (root instanceof HTMLInputElement && ['submit', 'button', 'reset'].includes(root.type)) return { full: root.value, runs: [root.value] };
      let [full, run] = ['', ''];
      const runs = [];
      for (const child of root.childNodes) {
        if (isText(child)) {
          full += child.nodeValue;
          run += child.nodeValue;
        } else if (child.nodeType !== Node.COMMENT_NODE) {
          if (run) runs.push(run);
          run = '';
          if (isElement(child)) full += textOf(child).full;
        }
      }
      if (run) runs.push(run);
      if (root.shadowRoot) full += textOf(root.shadowRoot).full;
      return { full, runs };
    });

  // --- What needs `selectors.js` only sometimes ---------------------------------------------------
  // The driver answers this failure by loading it, and runs the step again.
  const selectors = () => __direct.selectors ?? fail('load', 'selectors.js is not here yet');
  // One element's CSS, without anything that Playwright reads in a way of its own.
  const SIMPLE = /^(?:css=)?(?=.)((?:[a-zA-Z][\w-]*)?(?:[#.][a-zA-Z_][\w-]*|\[[a-zA-Z_][\w-]*(?:=(?:"[^"\\\n\r\f]*"|[a-zA-Z_][\w-]*))?\])*)$/;
  const find = (selector) => {
    const [, css] = SIMPLE.exec(selector) ?? [];
    return css ? everywhere(document, css) : selectors().find(selector);
  };
  const refsOf = (element, attribute) => {
    const root = element.getRootNode();
    const ids = (element.getAttribute(attribute) ?? '').split(/[ \t\n\f\r]+/).filter(Boolean);
    return root.querySelector ? [...new Set(ids.map((id) => root.querySelector(`#${CSS.escape(id)}`)).filter(Boolean))] : [];
  };
  const isDisabledNatively = (element) => {
    if (!['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'OPTION', 'OPTGROUP'].includes(tagOf(element))) return false;
    if (element.hasAttribute('disabled') || (tagOf(element) === 'OPTION' && element.closest('optgroup[disabled]'))) return true;
    const group = element.closest('fieldset[disabled]');
    return !!group && !group.querySelector(':scope > legend')?.contains(element);
  };
  const isDisabled = (element) => {
    if (isDisabledNatively(element)) return true;
    for (let around = element; around; around = outOf(around)) if (around.hasAttribute('aria-disabled')) return selectors().roles().isDisabled(element);
    return false;
  };
  // Null when it is nothing that can be checked.
  const checkedState = (element) =>
    tagOf(element) === 'INPUT' && ['checkbox', 'radio'].includes(element.type) ? element.checked : selectors().roles().checkedState(element);
  // Null when it is nothing that can be written to.
  const isReadonly = (element) =>
    ['INPUT', 'TEXTAREA', 'SELECT'].includes(tagOf(element)) ? element.hasAttribute('readonly') : selectors().roles().isReadonly(element);

  // --- Finding ------------------------------------------------------------------------------------
  const describe = (element) => {
    const attributes = [...element.attributes].slice(0, 4).map(({ name, value }) => ` ${name}="${value.slice(0, 40)}"`);
    const text = normalize(textOf(element).full).slice(0, 40);
    return `<${element.localName}${attributes.join('')}>${text}</${element.localName}>`;
  };
  const only = (selector) => {
    const found = find(selector);
    if (found.length > 1) fail('strict', `strict mode violation: ${selector} resolved to ${found.length} elements: ${found.slice(0, 3).map(describe).join(', ')}`);
    return found[0] ?? null;
  };

  // --- State of an element ------------------------------------------------------------------------
  // What a step on an element acts on: the control that a label is for, or the button around a part of it.
  const controlOf = (element) => {
    if (element.matches('input, textarea, select') || element.isContentEditable) return element;
    const control = element.closest('button, [role=button], [role=checkbox], [role=radio]') ?? element;
    if (control.matches('a, input, textarea, button, select, option, optgroup, [role=link], [role=button], [role=checkbox], [role=radio]')) return control;
    return control.closest('label')?.control ?? control;
  };
  const isChecked = (element) => checkedState(controlOf(element)) ?? fail('element', 'Not a checkbox or radio button');
  // Whether the frame of this document can be seen, and those around it: see `frames.rs`.
  let isFrameSeen = true;
  const isSeen = (element) => isFrameSeen && isVisible(element);
  const missing = (element, states) => {
    if (!element.isConnected) return 'element was detached from the DOM';
    for (const state of states) {
      if (state === 'visible' && !isSeen(element)) return 'element is not visible';
      if (state === 'enabled' && isDisabled(controlOf(element))) return 'element is not enabled';
      if (state === 'editable' && isReadonly(controlOf(element))) return 'element is not editable';
      if (state === 'interactive' && closest(controlOf(element), '[inert]')) return 'element is inert';
    }
    return null;
  };

  // Tries `attempt` until it gives something other than a reason to wait.
  const waiting = async (what, timeout, attempt, kind = 'timeout') => {
    const deadline = now() + timeout;
    for (let round = 0, reason = null; ; round++) {
      const start = now();
      // What it waits for later, such as frames, takes nothing from the page.
      const looking = attempt(round);
      const cost = now() - start;
      const result = await looking;
      if (typeof result !== 'string') return result;
      reason = result;
      const left = deadline - now();
      if (left <= 0) return fail(kind, `${what}: ${Math.round(timeout)} ms exceeded, ${reason}`);
      await change(Math.min(left, 50), cost, left, reason === TAKEN);
    }
  };

  // --- Clicking -----------------------------------------------------------------------------------
  // One pointer step at a time has it, from its last look at the element until it knows where its input landed.
  // Another one that aims meanwhile waits, or each would judge the input of the other.
  let guard = null;
  const free = () => {
    guard = null;
    for (const done of [...queue]) done();
  };
  // The aims that are looking. One whose step ended meanwhile is out, and leaves no guard.
  const aiming = new Set();
  const topmost = ([x, y]) => {
    let element = document.elementFromPoint(x, y);
    while (element?.shadowRoot) {
      const inner = element.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === element) break;
      element = inner;
    }
    return element;
  };
  const hit = (point, target) => {
    const element = topmost(point);
    const cut = __direct.guards?.cut(point, element);
    if (cut) return cut;
    for (let around = element; around; around = around.assignedSlot ?? outOf(around)) if (around === target) return null;
    return element ? `${describe(element)} intercepts pointer events` : 'element is outside of the viewport';
  };
  // What each kind of step looks at. The moves of a click or a drag are of no concern, as in Playwright.
  const guarded = {
    mouse: ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu'],
    hover: ['mousemove'],
  };
  const watch = () => {
    for (const [kind, type] of Object.entries(guarded).flatMap(([kind, types]) => types.map((type) => [kind, type]))) {
      // Registered before any script of the page runs, so a click that would land elsewhere reaches nothing.
      addEventListener(
        type,
        (event) => {
          if (guard?.kind !== kind || !event.isTrusted) return;
          guard.result ??= hit([event.clientX, event.clientY], guard.target) ?? 'done';
          if (guard.result !== 'done') {
            event.preventDefault();
            event.stopImmediatePropagation();
          }
        },
        { capture: true, passive: false },
      );
    }
  };
  watch();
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
  // An assertion reads text as playwright-rs does: only white space counts for nothing, not the invisible
  // letters that a selector leaves out too.
  const collapsed = (text) => text.split(/[\t-\r \x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/).filter(Boolean).join(' ');
  const innerText = (element) => element.innerText ?? fail('element', 'Node is not an HTMLElement');
  const valueOf = (element) => {
    const control = controlOf(element);
    return ['INPUT', 'TEXTAREA', 'SELECT'].includes(control.nodeName) ? control.value : fail('element', 'Node is not an <input>, <textarea> or <select> element');
  };

  // The frames that steps went through, so that they find them again.
  const numbers = new WeakMap();
  const entered = new Map();
  const frameOf = (number) => entered.get(number)?.deref() ?? null;
  // How the inside of a frame lies in this document: where it begins, and how large its pixels are. Null when it
  // is turned, which no two numbers say.
  const insideOf = (element) => {
    for (let around = element; around; around = around.assignedSlot ?? outOf(around)) {
      const { transform, rotate, offsetPath } = styleOf(around);
      const { a, b, c, d, is2D } = new DOMMatrix(transform === 'none' ? '' : transform);
      if (!is2D || b !== 0 || c !== 0 || a <= 0 || d <= 0 || rotate !== 'none' || (offsetPath ?? 'none') !== 'none') return null;
    }
    const { left, top, width, height } = element.getBoundingClientRect();
    const { paddingLeft, paddingTop } = styleOf(element);
    const [across, down] = [width / element.offsetWidth, height / element.offsetHeight];
    return {
      x: left + (element.clientLeft + parseFloat(paddingLeft)) * across,
      y: top + (element.clientTop + parseFloat(paddingTop)) * down,
      across,
      down,
    };
  };

  const present = (selector) => find(selector)[0] ?? fail('element', `Element not found: ${selector}`);
  // The same one for all the looks of a `step` inside of a frame, until it says `leave`. An element that nothing
  // refers to any more is as good as removed.
  const held = new Map();
  const first = (selector, step) => {
    if (!step) return present(selector);
    if (!held.has(step)) held.set(step, new WeakRef(present(selector)));
    return held.get(step).deref() ?? document.createElement('i');
  };
  let moving = null;
  let upload = null;
  let dragging = null;
  const operations = {
    aim: async ({ selector, timeout, steady, enabled, force, events, step }) => {
      // A busy page can skip a move for a frame, so what was seen moving has to stay for longer.
      let time = 15;
      let turns = 0;
      const isTaken = () => guard !== null && guard.step !== step && ++turns > 0;
      const take = (target, kind) => {
        if (aiming.has(step)) guard = { target, step, kind, result: null };
      };
      if (events) aiming.add(step);
      try {
        return await waiting(
          `click ${selector}`,
          timeout,
          strictly(selector, [], async (element, round) => {
            if (force) {
              if (isTaken()) return TAKEN;
              element.scrollIntoViewIfNeeded(true);
              const point = pointOf(element) ?? fail('element', isVisible(element) ? 'Element is outside of the viewport' : 'Element is not visible');
              const cut = __direct.guards?.cut(point, topmost(point));
              if (cut) fail('element', cut);
              // Its input lands wherever it lands.
              take(element, null);
              return { point };
            }
            if (steady && !(await isSteady(element, time))) {
              if (element.isConnected) time = 60;
              return 'element is not stable';
            }
            const reason = missing(element, enabled ? ['visible', 'enabled', 'interactive'] : ['visible']);
            if (reason) return reason;
            // Before it scrolls, which would move the page under the input of the other step.
            if (isTaken()) return TAKEN;
            const scroll = SCROLLS[(round - turns) % SCROLLS.length];
            if (scroll) element.scrollIntoView({ ...scroll, behavior: 'instant' });
            else element.scrollIntoViewIfNeeded(true);
            const point = pointOf(element);
            if (!point) return 'element is outside of the viewport';
            const isField = element.matches('input, textarea, select') || element.isContentEditable;
            const target = (!isField && element.closest('button, [role=button], a, [role=link]')) || element;
            const obstacle = hit(point, target);
            if (obstacle) return obstacle;
            take(target, events);
            return { point };
          }),
        );
      } finally {
        aiming.delete(step);
      }
    },
    // The first half of going into a frame: its element, if it is there.
    enter: ({ selector }) => {
      const element = only(selector);
      if (!element) return null;
      if (!['IFRAME', 'FRAME'].includes(element.nodeName)) fail('element', `${selector} is ${describe(element)}, and an <iframe> was expected`);
      if (!numbers.has(element)) {
        numbers.set(element, entered.size + 1);
        entered.set(entered.size + 1, new WeakRef(element));
      }
      return { number: numbers.get(element), isSeen: isSeen(element) };
    },
    // Where a point, or a box, inside of a frame is in this document. A step of the pointer also wants the frame to
    // be still and to get what lands there, unless it is forced. One with `events` then stops what lands on
    // something else, as in `aim`.
    outside: async ({ number, point, box, steady, isChecked, events, step }) => {
      const element = frameOf(number);
      if (!element?.isConnected) return { reason: 'the frame was detached from the DOM' };
      // The step may end meanwhile, and then leaves no guard.
      if (events) aiming.add(step);
      const isStill = !steady || (await isSteady(element));
      const isOver = events && !aiming.delete(step);
      if (!isStill || isOver) return { reason: 'the frame is not stable' };
      const inside = insideOf(element);
      if (!inside) return fail('element', `the frame ${describe(element)} is turned, and its points can't be told`);
      const outer = ([x, y]) => [inside.x + x * inside.across, inside.y + y * inside.down];
      if (box) {
        const [x, y] = outer([box.x, box.y]);
        return { box: { x, y, width: box.width * inside.across, height: box.height * inside.down } };
      }
      const there = outer(point);
      if (events && guard !== null && guard.step !== step) return { reason: TAKEN };
      const obstacle = isChecked ? hit(there, element) : __direct.guards?.cut(there, topmost(there));
      if (obstacle) return { reason: obstacle };
      if (events) {
        guard = { target: element, step, kind: events, result: null };
      }
      return { point: there };
    },
    // No timer here: Chrome holds a page's timers back until the frame after an input.
    landed: ({ step, isInside }) => {
      if (!step || guard?.step !== step) return 'done';
      // The input may go to what covers the frame, where nobody inside of it hears of it.
      const result = guard.result ?? (isInside && guard.kind ? 'the input did not reach the frame' : 'done');
      free();
      return result;
    },
    leave: ({ step }) => {
      held.delete(step);
      aiming.delete(step);
      if (guard?.step === step) free();
    },
    fill: ({ selector, value, timeout }) =>
      waiting(
        `fill ${selector}`,
        timeout,
        strictly(selector, ['visible', 'enabled', 'editable', 'interactive'], (element) => {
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
          return { typed: true, value: __direct.guards?.fits(control, value) };
        }),
      ),
    // A field that takes the focus here has its caret at the start, and one that had it keeps its caret.
    focus: ({ selector, timeout, keep, text }) =>
      waiting(
        `focus ${selector}`,
        timeout,
        strictly(selector, [], (element) => {
          const control = controlOf(element);
          __direct.guards?.types(control, text ?? '');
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
        strictly(selector, ['visible', 'enabled', 'interactive'], (element) => {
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
          if (chosen.some(isDisabled)) return 'option being selected is not enabled';
          control.value = undefined;
          for (const option of chosen) option.selected = true;
          announce(control);
          return { selected: chosen.map((option) => option.value) };
        }),
      ),
    // The first half of an upload: an input that can take so many files.
    takesFiles: ({ selector, count, timeout }) =>
      waiting(
        `upload to ${selector}`,
        timeout,
        strictly(selector, [], (element) => {
          const input = controlOf(element);
          if (input.nodeName !== 'INPUT') fail('element', 'Node is not an HTMLInputElement');
          if (count > 1 && !input.multiple && !input.webkitdirectory) fail('element', 'Non-multiple file input can only accept single file');
          if (input.webkitdirectory) fail('element', '[webkitdirectory] input requires passing a path to a directory');
          if (input.type !== 'file') fail('element', 'Not an input[type=file] element');
          upload = { input, carrier: document.createElement('input') };
          Object.assign(upload.carrier, { type: 'file', multiple: true });
          return {};
        }),
      ),
    // The other half: copies of the files that the carrier has by now, so the page can read them after
    // the test deletes them. False when the input isn't there any more.
    giveFiles: async ({ files }) => {
      const { input, carrier } = upload ?? {};
      upload = null;
      if (!input) return false;
      const carried = [...carrier.files];
      const wanted = files.filter(({ content }) => content === null).length;
      if (carried.length !== wanted) fail('element', `Chrome read ${carried.length} of ${wanted} files`);
      const copy = async ({ name, type, content }) => {
        const file = content === null ? carried.shift() : null;
        const bytes = file ? await file.arrayBuffer() : Uint8Array.from(atob(content), (letter) => letter.charCodeAt(0));
        return new File([bytes], name, { type: type ?? (file?.type || 'application/octet-stream') });
      };
      const copies = await Promise.all(files.map(copy));
      if (!input.isConnected) return false;
      const all = new DataTransfer();
      for (const file of copies) all.items.add(file);
      input.files = all.files;
      announce(input);
      return true;
    },
    read: ({ selector, what, name, timeout }) =>
      waiting(
        `${what} ${selector}`,
        timeout,
        strictly(selector, [], (element) => {
          const read = {
            text: () => innerText(element),
            content: () => element.textContent,
            html: () => element.innerHTML,
            indeterminate: () => element.indeterminate === true && !element.checked,
            attribute: () => element.getAttribute(name),
            value: () => valueOf(element),
            checked: () => isChecked(element),
            enabled: () => !isDisabled(controlOf(element)),
            editable: () => {
              const control = controlOf(element);
              const isFixed = isReadonly(control) ?? fail('element', 'Element is not an <input>, <textarea>, <select> or [contenteditable] and does not have a role allowing [aria-readonly]');
              return !isDisabled(control) && !isFixed;
            },
          }[what];
          return { value: read() };
        }),
      ),
    count: ({ selector }) => find(selector).length,
    focused: ({ selector }) => find(selector).some((element) => element.getRootNode().activeElement === element),
    // What a field without a selector names: an id, a name, or else a text.
    field: ({ name }) => {
      const found = find(`[id=${JSON.stringify(name)}], [name=${JSON.stringify(name)}]`);
      if (found.some((element) => element.getAttribute('id') === name)) return `[id=${JSON.stringify(name)}]`;
      if (found.length > 0) return `[name=${JSON.stringify(name)}]`;
      return `internal:text=${JSON.stringify(name)}s`;
    },
    contents: ({ selector }) => find(selector).map((element) => element.textContent ?? ''),
    // Whether one of the first hundred is visible: Pest looks at no more.
    seen: ({ selector }) => find(selector).slice(0, 100).some(isSeen),
    title: () => document.title,
    compiles: ({ source }) => __direct.guards.compiles(source),
    url: () => document.URL,
    // Opening a document takes the listeners of its window away, ours too. They come before those of its scripts.
    write: ({ html }) => {
      const before = document.documentElement;
      document.open();
      watch();
      __direct.guards?.watch();
      document.write(html);
      document.close();
      return { isNew: document.documentElement !== before };
    },
    loaded: ({ timeout }) => waiting('the content', timeout, () => (document.readyState === 'complete' ? {} : 'it is still loading')),
    tree: () => selectors().tree(),
    selectorOf: ({ reference }) => selectors().selectorOf(reference),
    source: () => (document.doctype ? new XMLSerializer().serializeToString(document.doctype) : '') + (document.documentElement?.outerHTML ?? ''),
    // Until the first match is there, visible, or none of these. Two matches of a strict one end the wait.
    await: ({ selector, state, strict, timeout }) =>
      waiting(`wait for ${selector} to be ${state}`, timeout, () => {
        const element = strict ? only(selector) : (find(selector)[0] ?? null);
        const holds = {
          attached: () => element !== null,
          detached: () => element === null,
          visible: () => element !== null && isSeen(element),
          hidden: () => element === null || !isSeen(element),
        }[state]();
        return holds ? {} : `element is not ${state}`;
      }),
    // Whether the next move of the pointer begins a drag of the browser, that the page didn't prevent.
    watchDrag: () => {
      let begun = null;
      const onDrag = (event) => (begun = event);
      const onMove = () =>
        (dragging = new Promise((resolve) => {
          addEventListener('dragstart', onDrag, { once: true, capture: true });
          setTimeout(() => resolve(begun !== null && !begun.defaultPrevented), 0);
        }).finally(() => removeEventListener('dragstart', onDrag, { capture: true })));
      dragging = null;
      addEventListener('mousemove', onMove, { once: true, capture: true });
    },
    dragged: async () => (await dragging) ?? false,
    texts: ({ selector }) => find(selector).map((element) => element.innerText ?? ''),
    visible: ({ selector }) => {
      const element = only(selector);
      return element !== null && isSeen(element);
    },
    expectText: ({ selector, text, not, timeout }) => {
      const wanted = collapsed(text);
      return waiting(
        `expected ${selector} ${not ? 'not ' : ''}to contain ${JSON.stringify(wanted)}`,
        timeout,
        strictly(selector, [], (element) => {
          const shown = collapsed(innerText(element));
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
            return (element !== null && isSeen(element)) === visible ? {} : `but it was ${visible ? 'hidden' : 'visible'}`;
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
          const actual = { value: () => valueOf(element), checked: () => isChecked(element), enabled: () => !isDisabled(controlOf(element)) }[what]();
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
    // For a picture: no caret and, when it `stops` them, animations at their end or, when they have none,
    // at their start.
    still: async ({ stops }) => {
      await document.fonts.ready;
      const style = document.createElement('style');
      style.textContent = '* { caret-color: transparent !important }';
      document.documentElement.append(style);
      const endless = [];
      for (const animation of stops ? document.getAnimations() : []) {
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
          return { x: x + scrollX, y: y + scrollY, width, height, fits: width <= innerWidth && height <= innerHeight };
        }),
      ),
    // The next three act on the first element that matches now, as on a handle of Playwright.
    rect: ({ selector }) => {
      const [element] = find(selector);
      if (!element?.checkVisibility({ contentVisibilityAuto: false })) return null;
      const { x, y, width, height } = element.getBoundingClientRect();
      return { x, y, width, height };
    },
    scroll: ({ selector, timeout, step }) => {
      const element = first(selector, step);
      return waiting(`scroll to ${selector}`, timeout, async () => {
        if (!(await isSteady(element))) return 'element is not stable';
        if (!element.isConnected) return fail('element', 'Element is not attached to the DOM');
        if (!element.checkVisibility()) return 'element is not visible';
        element.scrollIntoViewIfNeeded(true);
        return {};
      });
    },
    state: ({ selector, state, timeout, step }) => {
      const element = first(selector, step);
      return waiting(`wait until ${selector} is ${state}`, timeout, async () => {
        if (state === 'stable') return (await isSteady(element)) ? {} : 'element is not stable';
        if (!element.isConnected) return state === 'hidden' ? {} : fail('element', 'Element is not attached to the DOM');
        const control = controlOf(element);
        if (state === 'editable' && isReadonly(control) === null) fail('element', 'Element is not an <input>, <textarea>, <select> or [contenteditable] element');
        const holds = {
          visible: () => isSeen(element),
          hidden: () => !isSeen(element),
          enabled: () => !isDisabled(control),
          disabled: () => isDisabled(control),
          editable: () => !isDisabled(control) && !isReadonly(control),
        }[state]();
        return holds ? {} : `element is not ${state}`;
      });
    },
  };

  return {
    // What `selectors.js` and `blood.js` take from here, and where they go. Chrome needs no guards.
    base: { fail, describe, normalize, during, remember, tagOf, isElement, isText, outOf, closest, styleOf, everywhere, isTextShown, isStyledVisible, isVisible, isSkipped, textOf, refsOf, isDisabledNatively },
    selectors: null,
    guards: null,
    // None in a document that came after the one of the upload.
    carrier: () => upload?.carrier ?? null,
    frameOf,
    run: async (operation, argument) => {
      if ('isFrameSeen' in argument) ({ isFrameSeen } = argument);
      try {
        return { ok: (await operations[operation](argument)) ?? null };
      } catch (error) {
        return { kind: error.kind ?? 'script', message: String(error.message ?? error) };
      }
    },
  };
})();
