// Playwright's selectors, read and matched as its 1.65 does. This is our own code: the parsers, the
// evaluator and the computation of accessible names were written for it, against the behaviour of
// Playwright's `selectorParser`, `selectorEvaluator` and `roleUtils` (Apache-2.0, Copyright (c)
// Microsoft Corporation), whose order of steps and lists of roles it has to share to give the same
// elements. `tests/engines` compares both.
//
// A selector that isn't read here is an error. It never matches nothing, because an assertion that
// something is absent would pass.
//
// It is loaded into a document when a step needs it first: a new process takes a millisecond to read it.
// `page.js` finds the simplest selectors by itself, and has what both use.
__direct.selectors ??= (({ fail, normalize, during, remember, tagOf, isElement, isText, outOf, closest, styleOf, everywhere, isTextShown, isStyledVisible, isVisible, isSkipped, textOf, refsOf, isDisabledNatively }) => {
  const refuse = (reason, source) => fail('selector', `${reason}: ${source}`);
  const inOrder = (elements) => {
    const all = [...new Set(elements)];
    if (all.every((element) => element.getRootNode() === document)) {
      return all.sort((a, b) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
    }
    // Where each is from the document down: what is in a shadow root comes after its host's children.
    const placeOf = (element) => {
      const place = [];
      for (let at = element; at; at = outOf(at)) {
        const siblings = [...(at.parentNode?.children ?? [])];
        place.unshift(siblings.indexOf(at) + (at.parentElement ? 0 : (at.parentNode?.host?.childElementCount ?? 0)));
      }
      return place;
    };
    const places = new Map(all.map((element) => [element, placeOf(element)]));
    return all.sort((a, b) => {
      const [one, other] = [places.get(a), places.get(b)];
      const at = one.findIndex((step, index) => step !== other[index]);
      return at < 0 ? -1 : at >= other.length ? 1 : one[at] - other[at];
    });
  };

  const flat = (text) => (text.flat ??= normalize(text.full));
  const contains = (wanted) => {
    const part = normalize(wanted).toLowerCase();
    return (text) => flat(text).toLowerCase().includes(part);
  };
  const isWhole = (wanted) => {
    const whole = normalize(wanted);
    return (text) => flat(text) === whole;
  };
  const hasRun = (wanted) => {
    const whole = normalize(wanted);
    return (text) => (!whole && text.runs.length === 0) || text.runs.some((run) => normalize(run) === whole);
  };
  const expression = (pattern, flags, source) => {
    try {
      return new RegExp(pattern, flags);
    } catch (error) {
      return refuse(error.message, source);
    }
  };
  const tests = (pattern) => (text) => {
    pattern.lastIndex = 0;
    return pattern.test(typeof text === 'string' ? text : text.full);
  };
  // Whether an element's text matches: not at all, or also that of a part of it, or its own alone.
  const depthOf = (element, matches) => {
    if (isSkipped(element) || !matches(textOf(element))) return 'none';
    const inside = [...element.children, ...(element.shadowRoot ? [element.shadowRoot] : [])];
    return inside.some((part) => matches(textOf(part))) ? 'around' : 'deepest';
  };
  const bySlashes = (source) => {
    const end = source.lastIndexOf('/');
    return source[0] === '/' && end > 0 ? tests(expression(source.slice(1, end), source.slice(end + 1), source)) : null;
  };
  // The text of `text=`: a part of a text, or in quotes a whole run.
  const looseText = (source) => {
    const pattern = bySlashes(source);
    if (pattern) return { matches: pattern };
    const quote = source.length > 1 && ['"', "'"].includes(source[0]) && source.at(-1) === source[0];
    return quote ? { matches: hasRun(source.slice(1, -1).replace(/\\([\s\S])/g, '$1')), around: true } : { matches: contains(source), isPart: true };
  };
  // The text of `internal:text=` and its kin, which Playwright's `getBy...` write: JSON and a flag.
  const givenText = (source) => {
    const pattern = bySlashes(source);
    if (pattern) return { matches: pattern };
    const [, written, flag] = /^("[\s\S]*")([is]?)$/.exec(source) ?? refuse('expected a text in quotes, followed by i or s', source);
    let text;
    try {
      text = JSON.parse(written);
    } catch {
      refuse('malformed text', source);
    }
    return flag === 'i' ? { matches: contains(text), isPart: true } : { matches: isWhole(text) };
  };
  const byText = (scope, { matches, isPart, around }) => {
    let without = null;
    return [...(isElement(scope) ? [scope] : []), ...everywhere(scope, '*')].filter((element) => {
      // What isn't in a text isn't in a part of it either.
      if (isPart && without?.contains(element)) return false;
      const depth = depthOf(element, matches);
      if (depth === 'none') without = element;
      return depth === 'deepest' || (depth === 'around' && around);
    });
  };

  const words = (list) => new Set(list.split(' '));
  const unescaped = (text) =>
    text.replace(/\\(?:([0-9a-f]{1,6})\s?|(\r\n|[\n\r\f])|([\s\S]))/gi, (_, code, line, letter) => {
      if (line) return '';
      if (!code) return letter;
      const point = parseInt(code, 16);
      return point === 0 || point > 0x10ffff || (point >= 0xd800 && point < 0xe000) ? '\ufffd' : String.fromCodePoint(point);
    });
  // A document that asks for no role doesn't pay for them.
  let known = null;
  const roles = () => (known ??= readRoles());

  // --- Roles, their states and names --------------------------------------------------------------
  function readRoles() {
    const ROLES = words(
      'alert alertdialog application article banner blockquote button caption cell checkbox code columnheader combobox complementary ' +
        'contentinfo definition deletion dialog directory document emphasis feed figure form generic grid gridcell group heading img ' +
        'insertion link list listbox listitem log main mark marquee math meter menu menubar menuitem menuitemcheckbox menuitemradio ' +
        'navigation none note option paragraph presentation progressbar radio radiogroup region row rowgroup rowheader scrollbar search ' +
        'searchbox separator slider spinbutton status strong subscript superscript switch tab table tablist tabpanel term textbox time ' +
        'timer toolbar tooltip tree treegrid treeitem',
    );
    // Global attributes give an element back the role that `presentation` took. Two don't count on these.
    const GLOBAL = 'atomic busy controls current describedby details dropeffect flowto grabbed hidden keyshortcuts live owns relevant'.split(' ');
    const UNLABELLED = words('caption code deletion emphasis generic insertion paragraph presentation strong subscript superscript');
    const NAMELESS = words('caption code definition deletion emphasis generic insertion mark paragraph presentation strong subscript suggestion superscript term time');
    const NAMED_BY_CONTENT = words('button cell checkbox columnheader gridcell heading link menuitem menuitemcheckbox menuitemradio option radio row rowheader switch tab tooltip treeitem');
    // These give their content to the name of what they are in.
    const CONTENT_INSIDE = new Set([
      '',
      ...words('caption code contentinfo definition deletion emphasis insertion list listitem mark none paragraph presentation region row rowgroup section strong subscript superscript table term time'),
    ]);
    const TAKES = {
      checked: words('checkbox menuitemcheckbox option radio switch menuitemradio treeitem'),
      pressed: words('button'),
      selected: words('gridcell option row tab rowheader columnheader treeitem'),
      expanded: words('application button checkbox combobox gridcell link listbox menuitem row rowheader tab treeitem columnheader menuitemcheckbox menuitemradio switch'),
      level: words('heading listitem row treeitem'),
      disabled: words(
        'application button composite gridcell group input link menuitem scrollbar separator tab checkbox columnheader combobox grid listbox menu ' +
          'menubar menuitemcheckbox menuitemradio option radio radiogroup row rowheader searchbox select slider spinbutton switch tablist textbox ' +
          'toolbar tree treegrid treeitem',
      ),
      readonly: words('checkbox combobox grid gridcell listbox radiogroup slider spinbutton textbox columnheader rowheader searchbox switch treegrid'),
    };

    const isLabelledExplicitly = (element) => element.hasAttribute('aria-label') || element.hasAttribute('aria-labelledby');
    const hasTabIndex = (element) => element.hasAttribute('tabindex') && !Number.isNaN(Number(element.getAttribute('tabindex')));
    const hasGlobal = (element, role) =>
      GLOBAL.some((name) => element.hasAttribute(`aria-${name}`)) ||
      (!UNLABELLED.has(role) && isLabelledExplicitly(element)) ||
      (role !== 'generic' && element.hasAttribute('aria-roledescription'));
    const isFocusable = (element) => {
      if (isDisabledNatively(element)) return false;
      const tag = tagOf(element);
      if (['BUTTON', 'DETAILS', 'SELECT', 'TEXTAREA'].includes(tag) || hasTabIndex(element)) return true;
      return ['A', 'AREA'].includes(tag) ? element.hasAttribute('href') : tag === 'INPUT' && !element.hidden;
    };

    const SECTIONING =
      'article:not([role]), aside:not([role]), main:not([role]), nav:not([role]), section:not([role]), [role=article], [role=complementary], [role=main], [role=navigation], [role=region]';
    const landmark = (role) => (element) => (closest(element, SECTIONING) ? null : role);
    const linked = (element) => (element.hasAttribute('href') ? 'link' : null);
    const NATIVE = {
      A: linked,
      AREA: linked,
      FOOTER: landmark('contentinfo'),
      HEADER: landmark('banner'),
      FORM: (element) => (isLabelledExplicitly(element) ? 'form' : null),
      SECTION: (element) => (isLabelledExplicitly(element) ? 'region' : null),
      IMG: (element) =>
        element.getAttribute('alt') === '' && !element.getAttribute('title') && !hasGlobal(element) && !hasTabIndex(element) ? 'presentation' : 'img',
      INPUT: (element) => {
        const type = element.type.toLowerCase();
        if (['email', 'search', 'tel', 'text', 'url', ''].includes(type)) {
          const [list] = refsOf(element, 'list');
          if (list && tagOf(list) === 'DATALIST') return 'combobox';
          return type === 'search' ? 'searchbox' : 'textbox';
        }
        const roles = { hidden: null, number: 'spinbutton', range: 'slider', checkbox: 'checkbox', radio: 'radio' };
        if (type in roles) return roles[type];
        return ['file', 'button', 'image', 'reset', 'submit'].includes(type) ? 'button' : 'textbox';
      },
      SELECT: (element) => (element.multiple || element.size > 1 ? 'listbox' : 'combobox'),
      TD: (element) => {
        const table = closest(element, 'table');
        return table && ['grid', 'treegrid'].includes(writtenRole(table)) ? 'gridcell' : 'cell';
      },
      TH: (element) => {
        const scope = element.getAttribute('scope');
        if (['col', 'colgroup'].includes(scope)) return 'columnheader';
        if (['row', 'rowgroup'].includes(scope)) return 'rowheader';
        const beside = [element.previousElementSibling, element.nextElementSibling];
        const row = element.parentElement;
        if (!beside[0] && !beside[1]) {
          const table = row && tagOf(row) === 'TR' && closest(row, 'table');
          return table && table.rows.length <= 1 ? null : 'columnheader';
        }
        if (beside.every((cell) => cell && tagOf(cell) === 'TH')) return 'columnheader';
        const hasData = (cell) => cell && tagOf(cell) === 'TD' && (cell.textContent.trim() || cell.children.length > 0);
        return beside.some(hasData) ? 'rowheader' : 'columnheader';
      },
    };
    const FIXED = {
      article: 'ARTICLE', complementary: 'ASIDE', blockquote: 'BLOCKQUOTE', button: 'BUTTON', caption: 'CAPTION', code: 'CODE', listbox: 'DATALIST',
      definition: 'DD', deletion: 'DEL', group: 'DETAILS FIELDSET OPTGROUP', term: 'DFN DT', dialog: 'DIALOG', emphasis: 'EM', figure: 'FIGURE',
      heading: 'H1 H2 H3 H4 H5 H6', separator: 'HR', document: 'HTML', insertion: 'INS', listitem: 'LI', main: 'MAIN', mark: 'MARK', math: 'MATH',
      list: 'MENU OL UL', meter: 'METER', navigation: 'NAV', option: 'OPTION', status: 'OUTPUT', paragraph: 'P', progressbar: 'PROGRESS',
      search: 'SEARCH', strong: 'STRONG', subscript: 'SUB', superscript: 'SUP', img: 'SVG', table: 'TABLE', rowgroup: 'TBODY TFOOT THEAD',
      textbox: 'TEXTAREA', time: 'TIME', row: 'TR',
    };
    for (const [role, tags] of Object.entries(FIXED)) for (const tag of tags.split(' ')) NATIVE[tag] = () => role;
    // A list or table that is only for show takes the roles of its parts with it.
    const PARTS = {
      DD: 'DL DIV', DIV: 'DL', DT: 'DL DIV', LI: 'OL UL', TBODY: 'TABLE', TD: 'TR', TFOOT: 'TABLE', TH: 'TR', THEAD: 'TABLE', TR: 'THEAD TBODY TFOOT TABLE',
    };
    const isForShow = (role) => role === 'none' || role === 'presentation';
    const writtenRole = (element) => (element.getAttribute('role') ?? '').toLowerCase().split(' ').map((role) => role.trim()).find((role) => ROLES.has(role)) ?? null;
    const keepsRole = (element, role) => hasGlobal(element, role) || isFocusable(element);
    const nativeRole = (element) => {
      const tag = tagOf(element);
      const role = Object.hasOwn(NATIVE, tag) ? NATIVE[tag](element) : null;
      if (!role) return null;
      for (let part = element, whole = outOf(part); whole && PARTS[tagOf(part)]?.split(' ').includes(tagOf(whole)); part = whole, whole = outOf(part)) {
        const written = writtenRole(whole);
        if (isForShow(written) && !keepsRole(whole, written)) return written;
      }
      return role;
    };
    const roleOf = (element) =>
      remember('role', element, () => {
        const written = writtenRole(element);
        if (!written) return nativeRole(element);
        if (!isForShow(written)) return written;
        const native = nativeRole(element);
        return keepsRole(element, native) ? native : written;
      });

    // States that roles have.
    const isTrue = (value) => value?.toLowerCase() === 'true';
    const isDisabled = (element) => {
      if (isDisabledNatively(element)) return true;
      if (!TAKES.disabled.has(roleOf(element))) return false;
      for (let around = element; around; around = outOf(around)) {
        const written = around.getAttribute('aria-disabled')?.toLowerCase();
        if (written === 'true' || written === 'false') return written === 'true';
      }
      return false;
    };
    // Null when it is nothing that can be checked.
    const checkedState = (element, mixed) => {
      const isInput = tagOf(element) === 'INPUT';
      if (mixed && isInput && element.indeterminate) return 'mixed';
      if (isInput && ['checkbox', 'radio'].includes(element.type)) return element.checked;
      if (!TAKES.checked.has(roleOf(element))) return null;
      const written = element.getAttribute('aria-checked')?.toLowerCase();
      return mixed && written === 'mixed' ? 'mixed' : written === 'true';
    };
    // Null when it is nothing that can be written to.
    const isReadonly = (element) => {
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(tagOf(element))) return element.hasAttribute('readonly');
      if (TAKES.readonly.has(roleOf(element))) return isTrue(element.getAttribute('aria-readonly'));
      return element.isContentEditable ? false : null;
    };
    const stateOf = {
      checked: (element) => checkedState(element, true) ?? false,
      pressed: (element) => {
        const written = roleOf(element) === 'button' ? element.getAttribute('aria-pressed')?.toLowerCase() : null;
        return written === 'mixed' ? written : written === 'true';
      },
      selected: (element) => (tagOf(element) === 'OPTION' ? element.selected : TAKES.selected.has(roleOf(element)) && isTrue(element.getAttribute('aria-selected'))),
      // Undefined when nothing says it.
      expanded: (element) => {
        if (tagOf(element) === 'DETAILS') return element.open;
        const written = TAKES.expanded.has(roleOf(element)) ? element.getAttribute('aria-expanded') : null;
        return written === null ? undefined : isTrue(written);
      },
      level: (element) => {
        const native = /^H([1-6])$/.exec(tagOf(element));
        if (native) return Number(native[1]);
        const written = TAKES.level.has(roleOf(element)) ? Number(element.getAttribute('aria-level') ?? NaN) : 0;
        return Number.isInteger(written) && written >= 1 ? written : 0;
      },
      disabled: isDisabled,
    };

    // What assistive technology is told.
    const isIgnored = (element) => ['STYLE', 'SCRIPT', 'NOSCRIPT', 'TEMPLATE'].includes(tagOf(element));
    const isInHidden = (element) =>
      remember('hidden', element, () => {
        if (element.parentElement?.shadowRoot && !element.assignedSlot) return true;
        if (styleOf(element).display === 'none' || isTrue(element.getAttribute('aria-hidden'))) return true;
        const around = outOf(element);
        return !!around && isInHidden(around);
      });
    const isHidden = (element) => {
      if (isIgnored(element)) return true;
      const isSlot = element.nodeName === 'SLOT';
      if (styleOf(element).display === 'contents' && !isSlot) {
        return ![...element.childNodes].some((child) => (isElement(child) ? !isHidden(child) : isText(child) && isTextShown(child)));
      }
      const isListed = element.nodeName === 'OPTION' && element.closest('select');
      return (!isListed && !isSlot && !isStyledVisible(element)) || isInHidden(element);
    };

    // What isn't drawn, such as what is written inside a `<meter>`, has no style at all.
    const isApart = ({ display }) => (display || 'inline') !== 'inline';

    // The text that a style sheet adds. Undefined when there is none, or it isn't all text.
    const generated = (element, pseudo) => {
      const style = styleOf(element, pseudo);
      if (!style.content || ['none', 'normal'].includes(style.content) || style.display === 'none' || style.visibility === 'hidden') return undefined;
      let pieces = style.content.match(/"(?:[^"\\]|\\[\s\S])*"|attr\(\s*[\w-]+\s*\)|\S/g) ?? [];
      // After a slash comes what to say instead. Without one an element's own content is a picture.
      const slash = pieces.indexOf('/');
      if (slash < 0 && !pseudo) return undefined;
      pieces = pieces.slice(slash + 1);
      let text = '';
      for (const piece of pieces) {
        const [, attribute] = /^attr\(\s*([\w-]+)/.exec(piece) ?? [];
        if (attribute) text += element.getAttribute(attribute) ?? '';
        else if (piece.length > 1) text += unescaped(piece.slice(1, -1));
        else return undefined;
      }
      return pseudo && isApart(style) ? ` ${text} ` : text;
    };

    // The text that stands for an element in a name. `as` says what asked for it: the element's own name
    // (`self`), that of something the element is in (`part`, or `caption-part` for its caption or legend), a
    // `reference`, a `label` or a `description`. A hidden element that one of these names is read, with
    // what is hidden in it: `open`.
    const alternative = (element, how) => {
      const text = told(element, how);
      // Another element says the name of a drawing, and of what `aria-labelledby` names.
      if (text.trim() && tagOf(element) !== 'SVG' && !element.hasAttribute('aria-labelledby')) how.from?.add(element);
      return text;
    };
    const told = (element, how) => {
      const { as, open, seen, all } = how;
      if (seen.has(element)) return '';
      if (!all && (isIgnored(element) || (!open && isHidden(element)))) {
        seen.add(element);
        return '';
      }
      const inside = as === 'self' ? { ...how, as: 'part' } : how;
      const references = element.ariaLabelledByElements ?? refsOf(element, 'aria-labelledby');
      const isReferred = references.length > 0;
      if (as !== 'reference') {
        const name = references.map((other) => alternative(other, { all, seen, as: 'reference', open: isHidden(other) })).join(' ');
        if (name) return name;
      }
      const role = roleOf(element) ?? '';
      const tag = tagOf(element);
      const attribute = (name) => element.getAttribute(name) ?? '';
      const given = (text) => {
        seen.add(element);
        return text ?? '';
      };

      // A control inside a name tells its value.
      if (['reference', 'label', 'part', 'caption-part'].includes(as) && !(element.labels && [...element.labels].includes(element)) && !references.includes(element)) {
        if (role === 'textbox' || role === 'searchbox') return given(['INPUT', 'TEXTAREA'].includes(tag) ? element.value : element.textContent);
        if (role === 'combobox' || role === 'listbox') {
          seen.add(element);
          const owned = (around, css) => [
            ...around.querySelectorAll(css),
            ...refsOf(around, 'aria-owns').flatMap((other) => [...(other.matches(css) ? [other] : []), ...other.querySelectorAll(css)]),
          ];
          let chosen = [];
          if (tag === 'SELECT') {
            chosen = [...element.selectedOptions];
            if (chosen.length === 0 && element.options.length > 0) chosen = [element.options[0]];
          } else {
            const list = role === 'listbox' ? element : owned(element, '*').find((part) => roleOf(part) === 'listbox');
            if (list) chosen = owned(list, '[aria-selected="true" i]').filter((part) => roleOf(part) === 'option');
          }
          if (chosen.length === 0 && tag === 'INPUT') return given(element.value);
          return chosen.map((option) => alternative(option, inside)).join(' ');
        }
        if (['progressbar', 'scrollbar', 'slider', 'spinbutton', 'meter'].includes(role)) {
          return given(element.getAttribute('aria-valuetext') ?? element.getAttribute('aria-valuenow') ?? element.getAttribute('value'));
        }
        if (role === 'menu') return given('');
      }
      if (attribute('aria-label').trim()) return given(attribute('aria-label'));

      if (!isForShow(role)) {
        const labels = () =>
          [...(element.labels ?? [])]
            .map((label) => alternative(label, { all, seen, as: 'label', open: isHidden(label) }))
            .filter(Boolean)
            .join(' ');
        const isLabelled = element.labels?.length > 0;
        const firstText = (...names) => names.map(attribute).find((text) => text.trim());
        const captionOr = (caption, other) => {
          seen.add(element);
          const child = [...element.children].find((part) => tagOf(part) === caption);
          // What asked for this element still asks for its caption.
          return child ? alternative(child, { ...inside, open: open || isHidden(child), as: inside.as === 'part' ? 'caption-part' : inside.as }) : other;
        };
        if (tag === 'INPUT' && ['button', 'submit', 'reset'].includes(element.type)) {
          if (element.value.trim()) return given(element.value);
          return given({ submit: 'Submit', reset: 'Reset' }[element.type] ?? attribute('title'));
        }
        if (tag === 'INPUT' && ['file', 'image'].includes(element.type)) {
          seen.add(element);
          if (isLabelled && as !== 'reference') return labels();
          return element.type === 'file' ? 'Choose File' : (firstText('alt', 'title') ?? 'Submit');
        }
        if (!isReferred && ['BUTTON', 'OUTPUT', 'TEXTAREA', 'SELECT', 'INPUT', 'METER', 'PROGRESS'].includes(tag)) {
          seen.add(element);
          if (isLabelled) return labels();
          const hasPlaceholder = tag === 'TEXTAREA' || (tag === 'INPUT' && ['text', 'password', 'number', 'search', 'tel', 'email', 'url'].includes(element.type));
          if (tag !== 'BUTTON') return attribute('title') || (hasPlaceholder ? attribute('placeholder') : '');
        }
        if (!isReferred && tag === 'FIELDSET') return captionOr('LEGEND', attribute('title'));
        if (!isReferred && tag === 'FIGURE') return captionOr('FIGCAPTION', attribute('title'));
        if (tag === 'IMG' || tag === 'AREA') return given(attribute('alt').trim() ? attribute('alt') : attribute('title'));
        if (tag === 'TABLE') {
          const caption = captionOr('CAPTION', null);
          if (caption !== null) return caption;
          if (attribute('summary')) return attribute('summary');
        }
        if (tag === 'SVG' || element.ownerSVGElement) {
          seen.add(element);
          const title = [...element.children].find((child) => tagOf(child) === 'TITLE' && child.ownerSVGElement);
          if (title) return alternative(title, { ...inside, as: 'reference', open: open || isHidden(title) });
          if (element.ownerSVGElement && tag === 'A' && attribute('xlink:title').trim()) return attribute('xlink:title');
        }
      }

      const isNamedByContent =
        NAMED_BY_CONTENT.has(role) || (as.endsWith('part') && CONTENT_INSIDE.has(role)) || (tag === 'SUMMARY' && !isForShow(role)) || !['self', 'part'].includes(as);
      if (isNamedByContent) {
        seen.add(element);
        const text = contentOf(element, inside);
        if (as === 'self' ? text.trim() : text) return text;
      }
      seen.add(element);
      return (!isForShow(role) || ['IFRAME', 'FRAME'].includes(tag)) && attribute('title').trim() ? attribute('title') : '';
    };
    const contentOf = (element, how) => {
      let text = generated(element, '::before') ?? '';
      const own = generated(element);
      const read = (node, isSlotted) => {
        if (node.assignedSlot && !isSlotted) return;
        if (isElement(node)) {
          const part = alternative(node, how);
          text += isApart(styleOf(node)) || node.nodeName === 'BR' ? ` ${part} ` : part;
        } else if (isText(node)) {
          const around = node.parentElement;
          const isShut = around && ((around.shadowRoot && !node.assignedSlot) || (tagOf(around) === 'DETAILS' && !around.open));
          if (how.all || how.open || !isShut) text += node.nodeValue;
        }
      };
      const slotted = element.nodeName === 'SLOT' ? element.assignedNodes() : [];
      if (own !== undefined) text += own;
      else if (slotted.length > 0) for (const node of slotted) read(node, true);
      else for (const node of [...element.childNodes, ...(element.shadowRoot?.childNodes ?? []), ...refsOf(element, 'aria-owns')]) read(node, false);
      return text + (generated(element, '::after') ?? '');
    };
    const nameOf = (element, all = false) =>
      remember(all ? 'fullname' : 'name', element, () =>
        NAMELESS.has(roleOf(element)) ? '' : normalize(alternative(element, { as: 'self', open: false, seen: new Set(), all })),
      );
    // A name with the elements whose text is in it.
    const sourcedName = (element) => {
      const from = new Set();
      const name = NAMELESS.has(roleOf(element)) ? '' : normalize(alternative(element, { as: 'self', open: false, seen: new Set(), from }));
      from.delete(element);
      return { name, from };
    };
    const descriptionOf = (element, all) => {
      if (!element.hasAttribute('aria-describedby')) return normalize(element.getAttribute('aria-description') ?? element.getAttribute('title'));
      const parts = refsOf(element, 'aria-describedby');
      return normalize(parts.map((part) => alternative(part, { as: 'description', open: isHidden(part), seen: new Set(), all })).join(' '));
    };
    return { ROLES, TAKES, roleOf, stateOf, nameOf, sourcedName, descriptionOf, generated, isHidden, isDisabled, checkedState, isReadonly };
  }

  // --- `name[attribute="value"i]` -----------------------------------------------------------------
  const ATTRIBUTE =
    /\s*\[\s*("(?:[^"\\]|\\[\s\S])+"|'(?:[^'\\]|\\[\s\S])+'|[\w\u0080-\uffff-]+)\s*(?:([*^$|~]?=)\s*(?:\/((?:[^/\\[]|\\[\s\S]|\[(?:[^\]\\]|\\[\s\S])*\])+)\/([dgimsuvy]*)|("(?:[^"\\]|\\[\s\S])*"|'(?:[^'\\]|\\[\s\S])*')\s*([isIS]?)|([\w\u0080-\uffff+.-]*)))?\s*\]/y;
  const bare = (quoted) => quoted.slice(1, -1).replace(/\\([\s\S])/g, '$1');
  const attributesOf = (source) => {
    const [head, name] = /^\s*([\w\u0080-\uffff-]*)/.exec(source);
    const attributes = [];
    let at = head.length;
    for (;;) {
      ATTRIBUTE.lastIndex = at;
      const found = ATTRIBUTE.exec(source);
      if (!found) break;
      at = ATTRIBUTE.lastIndex;
      const [, key, operator, pattern, flags, quoted, flag, word] = found;
      if (pattern !== undefined && operator !== '=') refuse(`${operator} takes no regular expression`, source);
      const plain = { true: true, false: false }[word] ?? word;
      if (typeof plain === 'boolean' && operator !== '=') refuse(`${operator} takes a text`, source);
      const attribute = /^["']/.test(key) ? bare(key) : key;
      if (attributes.some((other) => other.name === attribute)) refuse(`${attribute} is given twice`, source);
      attributes.push({
        name: attribute,
        operator,
        value: pattern !== undefined ? expression(pattern, flags, source) : quoted !== undefined ? bare(quoted) : plain,
        exact: flag?.toLowerCase() !== 'i',
      });
    }
    if (source.slice(at).trim() || (!name && attributes.length === 0)) refuse('malformed selector', source);
    return { name, attributes };
  };
  const compares = ({ operator, value, exact }) => {
    if (value instanceof RegExp) return tests(value);
    const fold = (text) => (exact ? text : text.toUpperCase());
    const wanted = fold(value);
    const holds = {
      '=': (text) => text === wanted,
      '*=': (text) => text.includes(wanted),
      '^=': (text) => text.startsWith(wanted),
      '$=': (text) => text.endsWith(wanted),
      '|=': (text) => text === wanted || text.startsWith(`${wanted}-`),
      '~=': (text) => text.split(' ').includes(wanted),
    }[operator];
    return (text) => holds(fold(text));
  };

  const roleEngine = (isInternal) => (source) => {
    const { ROLES, TAKES, roleOf, stateOf, nameOf, descriptionOf, isHidden } = roles();
    const { name, attributes } = attributesOf(source);
    const role = name.toLowerCase();
    if (!ROLES.has(role)) refuse('unknown role', source);
    let all = false;
    const checks = [];
    for (const { name: key, operator, value, exact } of attributes) {
      if (key === 'name' || key === 'description') {
        if (typeof value !== 'string' && !(value instanceof RegExp)) refuse(`${key} takes a text`, source);
        // The loose texts of `getByRole` are a part of the name.
        const holds = compares({
          operator: isInternal && !exact && operator === '=' ? '*=' : operator,
          value: typeof value === 'string' ? normalize(value) : value,
          exact,
        });
        checks.push((element) => holds(key === 'name' ? nameOf(element, all) : descriptionOf(element, all)));
        continue;
      }
      const isLevel = key === 'level';
      const wanted = isLevel ? Number(value ?? NaN) : operator ? value : true;
      const isKnown = key === 'include-hidden' || Object.hasOwn(stateOf, key);
      const isValid = isLevel ? operator === '=' && !Number.isNaN(wanted) : typeof wanted === 'boolean' || (wanted === 'mixed' && ['checked', 'pressed'].includes(key));
      if (!isKnown || !isValid || !['=', undefined].includes(operator)) refuse(`unsupported attribute ${key}`, source);
      if (key !== 'disabled' && TAKES[key] && !TAKES[key].has(role)) refuse(`${key} is not for the role ${role}`, source);
      if (key === 'include-hidden') all = wanted;
      else checks.unshift((element) => stateOf[key](element) === wanted);
    }
    return (scope) => everywhere(scope, '*').filter((element) => roleOf(element) === role && (all || !isHidden(element)) && checks.every((check) => check(element)));
  };

  // --- CSS, with Playwright's own pseudo-classes and across shadow roots --------------------------
  const NAME = String.raw`(?:[\w\u0080-\uffff-]|\\(?:[0-9a-fA-F]{1,6}\s?|[^\n\r\f0-9a-fA-F]))+`;
  const TOKENS = {
    space: /\s+/y,
    name: new RegExp(NAME, 'y'),
    simple: new RegExp(`\\*|[#.]?${NAME}`, 'y'),
    string: /"((?:[^"\\\n\r\f]|\\[\s\S])*)"|'((?:[^'\\\n\r\f]|\\[\s\S])*)'/y,
    number: /[+-]?(?:\d+\.?\d*|\.\d+)(?=\s*[,)])/y,
    attribute: /\[(?:[^\]"'\\]|\\[\s\S]|"(?:[^"\\]|\\[\s\S])*"|'(?:[^'\\]|\\[\s\S])*')*\]/y,
  };
  // The pseudo-classes that are read here, by what they take. The browser reads the others.
  const SELECTORS = words('not is where has');
  const STRINGS = words('text text-is text-matches has-text');
  const LEFT_OUT = words('light above below left-of right-of near');
  const parseCss = (source) => {
    let at = 0;
    const unexpected = () => refuse(at < source.length ? `unexpected ${JSON.stringify(source[at])} at ${at} of the selector` : 'unexpected end of the selector', source);
    const take = (token) => {
      TOKENS[token].lastIndex = at;
      const found = TOKENS[token].exec(source);
      if (found) at = TOKENS[token].lastIndex;
      return found;
    };
    const eat = (letter) => source[at] === letter && !!++at;
    const list = (item) => {
      const items = [];
      do {
        take('space');
        items.push(item());
        take('space');
      } while (eat(','));
      return items;
    };
    const argument = () => {
      const string = take('string');
      if (string) return unescaped(string[1] ?? string[2]);
      const number = take('number');
      return number ? Number(number[0]) : complex();
    };
    // What the browser reads, with its parentheses.
    const verbatim = () => {
      const start = at;
      for (let depth = 0; at < source.length; ) {
        if (take('string')) continue;
        if (source[at] === '\\') at++;
        else if (source[at] === '(') depth++;
        else if (source[at] === ')' && depth-- === 0) return source.slice(start, at++);
        at++;
      }
      return unexpected();
    };
    const check = (name, given) => {
      const [first, second] = given;
      const isText = (value) => typeof value === 'string';
      const isValid = SELECTORS.has(name)
        ? given.length > 0 && given.every((value) => typeof value === 'object')
        : STRINGS.has(name)
          ? isText(first) && (given.length === 1 || (name === 'text-matches' && given.length === 2 && isText(second)))
          : name === 'nth-match'
            ? given.length > 1 && Number.isInteger(given.at(-1)) && given.at(-1) >= 1 && given.slice(0, -1).every((value) => typeof value === 'object')
            : given.length === 0;
      if (!isValid) refuse(`wrong argument of :${name}`, source);
    };
    const compound = () => {
      const start = at;
      let css = '';
      const functions = [];
      for (;;) {
        // A sign of CSS that no selector has, though a name could begin like it.
        if (source.startsWith('-->', at)) unexpected();
        const simple = take('simple') ?? take('attribute');
        if (simple) css += simple[0];
        else if (eat(':')) {
          const written = (take('name') ?? unexpected())[0];
          const name = written.toLowerCase();
          const isCall = eat('(');
          if (LEFT_OUT.has(name)) refuse(`unsupported pseudo-class :${name}`, source);
          if (SELECTORS.has(name) || STRINGS.has(name) || ['scope', 'visible', 'nth-match'].includes(name)) {
            const given = isCall ? list(argument) : [];
            if (isCall && !eat(')')) unexpected();
            check(name, given);
            functions.push(FUNCTIONS[name](given, source));
          } else css += `:${written}${isCall ? `(${verbatim()})` : ''}`;
        } else break;
      }
      if (at === start) unexpected();
      if (css) {
        try {
          document.createDocumentFragment().querySelector(css);
        } catch {
          refuse('invalid selector', source);
        }
      }
      return { css, functions };
    };
    // Compounds, each with how the next one follows it.
    function complex() {
      const parts = [];
      take('space');
      if ('>+~'.includes(source[at] ?? ' ')) parts.push({ css: '', functions: [FUNCTIONS.scope()] });
      else parts.push(compound());
      for (;;) {
        const isApart = !!take('space');
        if ('>+~'.includes(source[at] ?? ' ')) {
          parts.at(-1).next = source[at++];
          take('space');
        } else if (at === source.length || source[at] === ',' || source[at] === ')') {
          return { parts, hasScope: parts.some(({ functions }) => functions.some((one) => one.isScope)) };
        } else if (isApart) parts.at(-1).next = ' ';
        else unexpected();
        parts.push(compound());
      }
    }
    // Playwright writes names again for the browser, which takes these for something else then. Ours would match
    // nothing.
    if (/^(?:[^\\]|\\[^])*?\\(?:0{6}|0{1,5}(?![0-9a-f]))/i.test(source)) refuse('a selector has no \\0', source);
    const unquoted = source.replace(/"(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\[^])*'/g, '""');
    if (unquoted.match(new RegExp(NAME, 'g'))?.some((name) => name.includes('\\') && unescaped(name) === '-')) refuse('a selector has no name -', source);
    const selectors = list(argument);
    if (at < source.length || selectors.some((selector) => typeof selector !== 'object')) unexpected();
    return selectors;
  };

  // Each looks at an element `within` a scope, the one a selector is asked in, or gives its elements.
  const FUNCTIONS = {
    not: (list) => ({ holds: (element, within) => !list.some((selector) => isMatch(element, selector, within)) }),
    is: (list) => ({ holds: (element, within) => list.some((selector) => isMatch(element, selector, within)), all: (within) => select(within, list) }),
    where: (list) => FUNCTIONS.is(list),
    has: (list) => ({ holds: (element, within) => select({ ...within, scope: element }, list).length > 0 }),
    scope: () => ({ isScope: true, holds: (element, within) => element === asked(within), all: (within) => [asked(within)].filter(Boolean) }),
    visible: () => ({ holds: isVisible }),
    text: ([text]) => {
      const matches = contains(text);
      return { holds: (element) => depthOf(element, matches) === 'deepest' };
    },
    'text-is': ([text]) => {
      const matches = hasRun(text);
      return { holds: (element) => depthOf(element, matches) !== 'none' };
    },
    'text-matches': ([pattern, flags], source) => {
      const matches = tests(expression(pattern, flags, source));
      return { holds: (element) => depthOf(element, matches) === 'deepest' };
    },
    'has-text': ([text]) => {
      const matches = contains(text);
      return { holds: (element) => !isSkipped(element) && matches(textOf(element)) };
    },
    'nth-match': (given) => {
      const all = (within) => select(within, given.slice(0, -1)).slice(given.at(-1) - 1, given.at(-1));
      return { holds: (element, within) => all(within).includes(element), all };
    },
  };
  const asked = ({ scope, origin }) => {
    const element = origin ?? scope;
    return element.nodeType === Node.DOCUMENT_NODE ? element.documentElement : isElement(element) ? element : null;
  };
  // `:scope` is the scope itself, so it has to be looked for from outside it.
  const around = (within, { hasScope }) => {
    const outside = hasScope && isElement(within.scope) ? outOf(within.scope) : null;
    return outside ? { scope: outside, origin: within.origin ?? within.scope } : within;
  };
  const holdsAll = (element, { css, functions }, within) =>
    element !== within.scope && (!css || element.matches(css)) && functions.every(({ holds }) => holds(element, within));
  // Whether what comes before part `at` holds, going back from an element that part `at` matches.
  const isPreceded = (element, parts, at, within) => {
    if (at === 0) return true;
    const part = parts[at - 1];
    const back = part.next === ' ' || part.next === '>' ? outOf : (one) => one.previousElementSibling;
    const isFar = part.next === ' ' || part.next === '~';
    for (let other = element; other !== within.scope && (other = back(other)); ) {
      if (holdsAll(other, part, within) && isPreceded(other, parts, at - 1, within)) return true;
      if (!isFar) return false;
    }
    return false;
  };
  const isMatch = (element, selector, within) => {
    const inside = around(within, selector);
    const { parts } = selector;
    return holdsAll(element, parts.at(-1), inside) && isPreceded(element, parts, parts.length - 1, inside);
  };
  const select = (within, list) => {
    const found = list.flatMap((selector) => {
      const inside = around(within, selector);
      const { parts } = selector;
      const { css, functions } = parts.at(-1);
      const source = css && css !== '*' ? null : functions.find(({ all }) => all);
      return (source ? source.all(inside) : everywhere(inside.scope, css || '*')).filter(
        (element) => functions.every((one) => one === source || one.holds(element, inside)) && isPreceded(element, parts, parts.length - 1, inside),
      );
    });
    return list.length > 1 ? inOrder(found) : found;
  };

  // --- The parts between `>>` ---------------------------------------------------------------------
  const byAttribute = (name) => (source) => {
    const css = `[${name}=${JSON.stringify(source)}]`;
    return (scope) => {
      try {
        return everywhere(scope, css);
      } catch {
        return refuse('invalid selector', source);
      }
    };
  };
  const oneAttribute = (source) => {
    const { name, attributes } = attributesOf(source);
    const [attribute] = attributes;
    if (name || attributes.length !== 1 || (typeof attribute.value !== 'string' && !(attribute.value instanceof RegExp))) refuse('malformed selector', source);
    const { value, exact } = attribute;
    const part = exact ? '' : value.toLowerCase();
    const holds = value instanceof RegExp ? tests(value) : exact ? (text) => text === value : (text) => text.toLowerCase().includes(part);
    return { name: attribute.name, holds };
  };
  const labelsOf = (element) => {
    const references = element.ariaLabelledByElements ?? refsOf(element, 'aria-labelledby');
    if (references.length > 0) return references.map(textOf);
    const label = element.getAttribute('aria-label');
    if (label?.trim()) return [{ full: label, runs: [label] }];
    const takesLabel = ['BUTTON', 'METER', 'OUTPUT', 'PROGRESS', 'SELECT', 'TEXTAREA'].includes(element.nodeName) || (element.nodeName === 'INPUT' && element.type !== 'hidden');
    return takesLabel ? [...(element.labels ?? [])].map(textOf) : [];
  };
  const nested = (source) => {
    let inner;
    try {
      inner = JSON.parse(source);
    } catch {}
    return parse(typeof inner === 'string' ? inner : refuse('expected a selector in quotes', source));
  };
  // Keeps the elements of the part before that hold.
  const filter = (holds) => Object.assign((scope) => (isElement(scope) && holds(scope) ? [scope] : []), { isFilter: true });
  const ENGINES = {
    css: (source) => {
      const list = parseCss(source);
      return (scope) => select({ scope }, list);
    },
    text: (source) => {
      const wanted = looseText(source);
      return (scope) => byText(scope, wanted);
    },
    role: roleEngine(false),
    id: byAttribute('id'),
    'data-testid': byAttribute('data-testid'),
    'data-test-id': byAttribute('data-test-id'),
    'data-test': byAttribute('data-test'),
    xpath: (source) => (scope) => {
      const path = source.startsWith('/') && scope.nodeType !== Node.DOCUMENT_NODE ? `.${source}` : source;
      try {
        const found = document.evaluate(path, scope, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE);
        return Array.from({ length: found.snapshotLength }, (_, at) => found.snapshotItem(at)).filter(isElement);
      } catch {
        return refuse('invalid XPath', source);
      }
    },
    visible: (source) => (['true', 'false'].includes(source) ? filter((element) => isVisible(element) === (source === 'true')) : refuse('visible= takes true or false', source)),
    'internal:role': roleEngine(true),
    'internal:text': (source) => {
      const wanted = givenText(source);
      return (scope) => byText(scope, wanted);
    },
    'internal:has-text': (source) => {
      const { matches } = givenText(source);
      return filter((element) => matches(textOf(element)));
    },
    'internal:has-not-text': (source) => {
      const { matches } = givenText(source);
      return filter((element) => !matches(textOf(element)));
    },
    'internal:label': (source) => {
      const { matches } = givenText(source);
      return (scope) => everywhere(scope, '*').filter((element) => labelsOf(element).some(matches));
    },
    'internal:attr': (source) => {
      const { name, holds } = oneAttribute(source);
      return (scope) => everywhere(scope, `[${CSS.escape(name)}]`).filter((element) => holds(element.getAttribute(name)));
    },
    'internal:testid': (source) => {
      const { name, holds } = oneAttribute(source);
      const names = name.split(',');
      const css = names.map((one) => `[${CSS.escape(one)}]`).join();
      return (scope) => everywhere(scope, css).filter((element) => names.some((one) => element.hasAttribute(one) && holds(element.getAttribute(one))));
    },
    'internal:has': (source) => {
      const inner = nested(source);
      return filter((element) => run(inner, element).length > 0);
    },
    'internal:has-not': (source) => {
      const inner = nested(source);
      return filter((element) => run(inner, element).length === 0);
    },
    'internal:chain': (source) => {
      const inner = nested(source);
      return (scope) => run(inner, scope);
    },
  };
  // These take all the elements of the part before at once.
  const WHOLE = {
    nth: (source) => {
      if (!/^-?\d+$/.test(source)) refuse('nth= takes a whole number', source);
      const at = Number(source);
      return (found) => (at === -1 ? found.slice(-1) : found.slice(at, at + 1));
    },
    'internal:and': (source) => {
      const inner = nested(source);
      return (found, root) => run(inner, root).filter((element) => found.includes(element));
    },
    'internal:or': (source) => {
      const inner = nested(source);
      return (found, root) => inOrder([...found, ...run(inner, root)]);
    },
  };

  // Splits at each `>>` outside quotes. An apostrophe inside the text of `text=` is a letter.
  const split = (source) => {
    if (!source.includes('>>')) return [source.trim()];
    const parts = [];
    let [start, quote] = [0, null];
    for (let at = 0; at < source.length; at++) {
      const letter = source[at];
      if (letter === '\\') at++;
      else if (letter === quote) quote = null;
      else if (quote) continue;
      else if (`"'\``.includes(letter)) {
        if (!/^\s*text\s*=.+$/.test(source.slice(start, at))) quote = letter;
      } else if (letter === '>' && source[at + 1] === '>') {
        parts.push(source.slice(start, at));
        start = ++at + 1;
      }
    }
    return [...parts, source.slice(start)].map((part) => part.trim());
  };
  const parsed = new Map();
  const parse = (selector) => {
    const known = parsed.get(selector);
    if (known) return known;
    const steps = split(selector).map((part, index) => {
      const equals = part.indexOf('=');
      const engine = part.slice(0, Math.max(equals, 0)).trim();
      let [name, body] = ['css', part];
      if (/^[\w+:*-]+$/.test(engine)) [name, body] = [engine, part.slice(equals + 1)];
      else if (part.length > 1 && ['"', "'"].includes(part[0]) && part.at(-1) === part[0]) name = 'text';
      else if (/^\(*\/\//.test(part) || part.startsWith('..')) name = 'xpath';
      if (Object.hasOwn(WHOLE, name)) return index > 0 ? { whole: WHOLE[name](body) } : refuse(`${name}= can't be first`, selector);
      return { each: Object.hasOwn(ENGINES, name) ? ENGINES[name](body) : refuse('unsupported selector engine', part) };
    });
    // A page is asked for the same few selectors again and again while a step waits.
    if (parsed.size > 100) parsed.clear();
    parsed.set(selector, steps);
    return steps;
  };
  const run = (steps, root) => {
    let found = [root];
    for (const { whole, each } of steps) found = whole ? whole(found, root) : [...new Set(found.flatMap(each))];
    return found;
  };

  const find = (selector) => {
    const steps = parse(selector);
    if (steps[0].each.isFilter) refuse('there is nothing yet for the first part to filter', selector);
    return during(() => run(steps, document));
  };

  // --- The page as a tree of roles ----------------------------------------------------------------
  // The lines that Playwright's `ariaSnapshot` gives in its `ai` mode, but for what is inside frames.
  const INVALID = words('application checkbox columnheader combobox gridcell listbox radiogroup rowheader searchbox slider spinbutton switch textbox tree');
  // Their names say which one they are, even when the lines inside say the same.
  const IDENTIFIED = words(
    'alertdialog dialog banner complementary contentinfo form main navigation region search application document figure group grid ' +
      'listbox menu menubar radiogroup tablist tabpanel toolbar tree treegrid table columnheader rowheader',
  );
  const refs = new WeakMap();
  const referred = new Map();
  const refOf = (element) => {
    if (!refs.has(element)) {
      const ref = `e${referred.size + 1}`;
      refs.set(element, ref);
      referred.set(ref, new WeakRef(element));
    }
    return refs.get(element);
  };
  const boxOf = (element) => {
    const { display } = styleOf(element);
    if (display === 'contents') {
      const child = [...element.childNodes].find((node) => (isElement(node) ? isVisible(node) : isText(node) && isTextShown(node)));
      return { isSeen: !!child, isInline: !!child && isText(child) };
    }
    return { isSeen: isVisible(element), isInline: display === 'inline' && isStyledVisible(element) };
  };
  const isLine = (child) => typeof child === 'string';
  const nodeOf = (element) => {
    const { TAKES, roleOf, stateOf, checkedState, sourcedName } = roles();
    const isFrame = ['IFRAME', 'FRAME'].includes(element.nodeName);
    const role = isFrame ? 'iframe' : (roleOf(element) ?? 'generic');
    if (role === 'none' || role === 'presentation') return null;
    const { isSeen, isInline } = boxOf(element);
    if (role === 'generic' && isInline && element.childNodes.length === 1 && isText(element.firstChild)) return null;
    const { name, from } = isFrame ? { name: '', from: new Set() } : sourcedName(element);
    const { cursor, pointerEvents } = styleOf(element);
    const node = { role, name, from, element, children: [], props: [], marks: [] };
    node.ref = isFrame || (isSeen && pointerEvents !== 'none') ? refOf(element) : null;
    node.isPointed = cursor === 'pointer';
    node.isActive = document.activeElement === element && document.hasFocus();
    if (isFrame) return node;
    const mark = (what, value) => value && node.marks.push(value === true ? `[${what}]` : `[${what}=${value}]`);
    if (TAKES.checked.has(role)) mark('checked', checkedState(element, true));
    if (TAKES.disabled.has(role)) mark('disabled', stateOf.disabled(element));
    if (TAKES.expanded.has(role)) mark('expanded', stateOf.expanded(element));
    if (node.isActive) mark('active', true);
    if (INVALID.has(role)) {
      const invalid = element.getAttribute('aria-invalid')?.trim().toLowerCase();
      mark('invalid', !!invalid && invalid !== 'false' && (['grammar', 'spelling'].includes(invalid) ? invalid : true));
    }
    if (TAKES.level.has(role)) mark('level', stateOf.level(element) && String(stateOf.level(element)));
    if (TAKES.pressed.has(role)) mark('pressed', stateOf.pressed(element));
    if (TAKES.selected.has(role)) mark('selected', stateOf.selected(element));
    if (element.getAttribute('aria-hidden')?.toLowerCase() === 'true') {
      mark('aria-hidden', true);
      node.hasProps = true;
    }
    const isField = element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement;
    if (isField && !['checkbox', 'radio', 'file'].includes(element.type)) node.children.push(element.value);
    return node;
  };
  const grow = (root) => {
    const { isHidden, generated } = roles();
    const seen = new Set();
    const visit = (parent, item, isShown) => {
      if (seen.has(item)) return;
      seen.add(item);
      if (isText(item)) {
        const around = item.parentElement;
        const isShut = around && ((around.shadowRoot && !item.assignedSlot) || (tagOf(around) === 'DETAILS' && !around.open));
        if (isShown && !isShut && parent.role !== 'textbox') parent.children.push(item.nodeValue);
        return;
      }
      if (!isElement(item)) return;
      const isHere = !isHidden(item) || isVisible(item);
      const own = isHere ? nodeOf(item) : null;
      if (own) parent.children.push(own);
      const node = own ?? parent;
      const space = (styleOf(item).display || 'inline') !== 'inline' || item.nodeName === 'BR' ? ' ' : '';
      node.children.push(space, generated(item, '::before') ?? '');
      const slotted = item.nodeName === 'SLOT' ? item.assignedNodes() : [];
      if (slotted.length > 0) for (const child of slotted) visit(node, child, isHere);
      else {
        for (const child of item.childNodes) if (!child.assignedSlot) visit(node, child, isHere);
        for (const child of item.shadowRoot?.childNodes ?? []) visit(node, child, isHere);
      }
      for (const child of refsOf(item, 'aria-owns')) visit(node, child, isHere);
      node.children.push(generated(item, '::after') ?? '', space);
      if (node.role === 'link' && item.hasAttribute('href')) {
        node.props.push(['url', item.getAttribute('href').replace(/^(data:[^,]*,)[\s\S]*/, '$1\u2026')]);
      }
      const placeholder = item.getAttribute('placeholder');
      if (node.role === 'textbox' && placeholder !== null && placeholder !== node.name) node.props.push(['placeholder', placeholder]);
    };
    const top = { role: 'fragment', name: '', children: [], props: [], marks: [], from: new Set() };
    visit(top, root, true);
    return top;
  };
  // Takes out what says nothing: empty boxes, and names that the lines inside repeat.
  const trim = (top) => {
    const around = [];
    // Refs that are in a name, and whose own lines did not come yet.
    const pending = new Set();
    const isTarget = (node) => node.ref && node.isPointed && !around.some((other) => other.ref && other.isPointed);
    const isPlain = (node) => node.role === 'generic' && !node.isActive && !node.hasProps && node.props.length === 0;
    // What stays of a node, once what is inside it was trimmed.
    const left = (node) => {
      const kids = [];
      let text = '';
      const flush = () => {
        const line = normalize(text);
        if (line) kids.push(line);
        text = '';
      };
      for (const child of node.children) {
        if (isLine(child)) text += child;
        else {
          flush();
          kids.push(child);
        }
      }
      flush();
      node.children = kids.length === 1 && kids[0] === node.name ? [] : kids;
      if (node.role === 'img' && !node.name && node.children.length === 0 && !isTarget(node)) return [];
      if (node.ref && node.inside.length > 0) {
        if (!IDENTIFIED.has(node.role) && node.inside.every((ref) => !pending.has(ref))) node.name = '';
        else for (const ref of node.inside) pending.delete(ref);
      }
      const [child] = node.children;
      if (node.role === 'generic' && !node.hasProps && node.props.length === 0 && node.children.length === 1 && !isLine(child)) {
        if (isPlain(child) && !child.name && child.children.length === 1 && isLine(child.children[0])) node.children = child.children;
      }
      const parent = around.at(-1);
      if (parent?.name && isPlain(node)) {
        const [only] = node.children;
        const said = node.name ? (only === undefined ? node.name : null) : node.children.length === 1 && isLine(only) ? only : null;
        if (said === parent.name) {
          if (node.ref) pending.add(node.ref);
          return [];
        }
      }
      const isBox = node.role === 'generic' && !node.name && node.children.length < 2 && node.children.every((kid) => !isLine(kid) && kid.ref);
      return isBox && (node.children.length > 0 || !isTarget(node)) ? node.children : [node];
    };
    const walk = (node) => {
      around.push(node);
      node.children = node.children.flatMap((child) => {
        if (isLine(child)) return [child];
        child.inside = [...child.from].map((element) => shown.get(element)).filter((ref) => ref && ref !== child.ref);
        if (child.ref) {
          for (const ref of child.inside) pending.add(ref);
          if (child.role !== 'generic' || !child.children.every(isLine)) pending.delete(child.ref);
        }
        walk(child);
        return left(child);
      });
      around.pop();
    };
    const shown = new Map();
    const index = (node) => {
      if (node.ref) shown.set(node.element, node.ref);
      for (const child of node.children) if (!isLine(child)) index(child);
    };
    index(top);
    walk(top);
    left(top);
    return top.children;
  };
  const needsQuotes = (text) =>
    text === '' ||
    /^\s|\s$|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]|^-|[\n:](\s|$)|\s#|[\n\r]|^[&*\],?!>|@"'#%]|[{}`]|^\[/.test(text) ||
    !Number.isNaN(Number(text)) ||
    /^([yn~]|yes|no|true|false|on|off|null|[-+]?\.(inf|nan))$/i.test(text);
  const keyed = (text) => (needsQuotes(text) ? `'${text.replaceAll("'", "''")}'` : text);
  const valued = (text) =>
    needsQuotes(text) ? JSON.stringify(text).replace(/\\u00([0-9a-f]{2})|[\x7f-\x9f]/g, (found, code) => `\\x${code ?? found.charCodeAt(0).toString(16)}`) : text;
  const write = (nodes, depth, isInPointer) =>
    nodes.flatMap((node) => {
      const start = `${'  '.repeat(depth)}- `;
      if (isLine(node)) return [`${start}text: ${valued(node)}`];
      const isPointer = node.ref && node.isPointed && !isInPointer;
      const name = node.name && node.name.length <= 900 ? [JSON.stringify(node.name)] : [];
      const marks = [...node.marks, ...(node.ref ? [`[ref=${node.ref}]`] : []), ...(isPointer ? ['[cursor=pointer]'] : [])];
      const key = start + keyed([node.role, ...name, ...marks].join(' '));
      const { props, children } = node;
      if (props.length === 0 && children.length === 0) return [key];
      if (props.length === 0 && children.length === 1 && isLine(children[0])) return [`${key}: ${valued(children[0])}`];
      return [`${key}:`, ...props.map(([what, value]) => `  ${start}/${what}: ${valued(value)}`), ...write(children, depth + 1, isInPointer || isPointer)];
    });
  const tree = () => (document.body ? during(() => write(trim(grow(document.body)), 0, false).join('\n')) : '');

  // A selector that finds an element of the tree again in another run: what a person sees of it first.
  const selectorOf = (ref) => {
    const element = referred.get(ref)?.deref();
    if (!element?.isConnected) return fail('element', `no element has the ref ${ref} now`);
    const quote = (text) => `"${text.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"`;
    const { ROLES, roleOf, nameOf } = roles();
    const [role, name] = during(() => [roleOf(element), nameOf(element)]);
    const written = (attribute) => element.getAttribute(attribute)?.trim() && element.getAttribute(attribute);
    const options = [];
    if (written('data-testid')) options.push(`internal:testid=[data-testid=${quote(written('data-testid'))}s]`);
    if (ROLES.has(role) && name) options.push(`internal:role=${role}[name=${quote(name)}s]`);
    // One with a number is often of a row, or made for each page.
    if (written('id') && !/\d/.test(element.id)) options.push(`#${CSS.escape(element.id)}`);
    if (written('placeholder')) options.push(`internal:attr=[placeholder=${quote(written('placeholder'))}s]`);
    const unique = options.find((option) => {
      const found = find(option);
      return found.length === 1 && found[0] === element;
    });
    if (unique) return unique;
    if (ROLES.has(role)) options.push(`internal:role=${role}`);
    options.push(element.localName);
    const [first, place] = options.map((option) => [option, find(option).indexOf(element)]).find(([, at]) => at >= 0);
    return `${first} >> nth=${place}`;
  };

  return { roles, find, tree, selectorOf };
})(__direct.base);
