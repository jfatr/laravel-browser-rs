// Reads random selectors on random pages with Playwright's own injected script and with
// ours, `src/direct/selectors.js` and what `page.js` finds by itself, in one browser, and prints where they differ:
//   node benches/engines/selectors.cjs <folder of playwright-core> [seconds] [seed] [list]
// The list is a file with a selector on each line, as JSON, to read instead of random ones. A `1` before it says
// that both engines have to read it, and a `0` leaves it out: laravel-testing-rs writes such a list with
// `php migration/fixtures/selectors.php 50000`.
// Roles, names, states and visibility of every element are compared too. A selector that only the direct
// engine refuses is counted, not listed: `tests/engines/selectors.rs` holds those.
const fs = require('node:fs');
const path = require('node:path');

const [folder, seconds = '20', seed = '1', list] = process.argv.slice(2);
if (!(Number(seconds) > 0 && Number(seconds) < Infinity && Number.isInteger(Number(seed)))) {
  console.error('The seconds have to be a number above 0, and the seed a whole one');
  process.exit(2);
}
const { chromium } = require(path.resolve(folder));

// The injected script is a string in the bundle, the longest of those that find elements by role.
const bundle = fs.readFileSync(path.resolve(folder, 'lib/coreBundle.js'), 'utf8');
const strings = [...bundle.matchAll(/=\s*(['"`])((?:\\[\s\S]|(?!\1)[^\\]){20000,})\1/g)].flatMap(([, quote, text]) => {
  try {
    return [(0, eval)(quote + text + quote)];
  } catch {
    return [];
  }
});
const theirs = strings.filter((text) => text.includes('function getAriaRole(')).sort((a, b) => b.length - a.length)[0];
if (!theirs) throw new Error('no injected script in this playwright-core');
const source = (name) => fs.readFileSync(path.join(__dirname, '../../src/direct', name), 'utf8');
const ours = `${source('page.js').replace('    base: { ', '    base: { find, ')}
${source('selectors.js')}
globalThis.ours = { ...__direct.base, ...__direct.selectors.roles(), find: __direct.base.find };`;
const scripts = `globalThis.theirs = (() => {
  const module = { exports: {} };
  ${theirs}
  const script = new InjectedScript(window, { isUnderTest: false, sdkLanguage: 'javascript', testIdAttributeName: 'data-testid', stableRafCount: 1, browserName: 'chromium', customEngines: [] });
  return { script, getAriaRole, getElementAccessibleNameText, getElementAccessibleDescription, isElementHiddenForAria, isElementVisible,
    getAriaDisabled, getCheckedAllowMixed, getAriaExpanded, getAriaLevel, getAriaSelected, getAriaPressed, getReadonly, beginAriaCaches, endAriaCaches };
})(); ${ours}`;

const wanted = list
  ? fs.readFileSync(list, 'utf8').split('\n').filter((line) => line && line[0] !== '0').map((line) => JSON.parse(line.replace(/^1/, '')))
  : [];

// Runs in the page.
function compare({ seed, limit, wanted }) {
  let state = (seed * 2654435761) >>> 0 || 1;
  const random = (below) => {
    for (const [left, shift] of [[true, 13], [false, 17], [true, 5]]) state = (state ^ (left ? state << shift : state >>> shift)) >>> 0;
    return state % below;
  };
  const pick = (list) => list[random(list.length)];
  const oneIn = (times) => random(times) === 0;
  const list = (text) => text.split(' ');

  const TEXTS = ['Save', 'save all', 'Save  as', 'Más\u00a0', 'a>>b', '"q"', 'x\\y', 'Delete', '', '\n', 'OK', 'Sa\u00adve', 'é', '1'];
  const VALUES = ['Save', 'a"b', 'a\\', 'a\\"b', '>> b', 'x"i] >> foo=bar', 'x"i] >> div', 'x")) >> foo=1', 'x") b, *', 'a\nb', "it's", '', 'é\u00a0ñ', '](', '"', '\\', 'x" i', 'x"):near(b)'];
  const TAGS = list('div span p button a input select textarea label ul li ol table tr td th tbody h1 h3 section nav header footer main article form fieldset legend figure figcaption img svg title details summary dialog output progress meter option optgroup datalist slot b em i strong code br hr dl dt dd time iframe area caption thead menu aside template style script noscript address search');
  const ROLES = list('button link heading checkbox textbox none presentation listbox option combobox tab dialog img list listitem row grid cell menu menuitem switch generic group slider foo region paragraph treeitem progressbar searchbox alert');
  const TYPES = list('text checkbox radio submit button reset file image hidden email number range search password date tel url color');
  const PARTS = { table: 'tbody tr thead caption', tbody: 'tr', thead: 'tr', tr: 'td th', ul: 'li', ol: 'li', select: 'option optgroup', datalist: 'option', optgroup: 'option', dl: 'dt dd div', fieldset: 'legend input button', figure: 'figcaption img', svg: 'title a g', details: 'summary p' };
  const id = () => `i${random(12)}`;
  const flag = () => pick(['true', 'false']);
  // How rare each attribute is, and its value.
  const ATTRIBUTES = [
    [3, 'id', id], [3, 'class', () => pick(['a', 'b', 'c'])], [5, 'role', () => pick(ROLES) + (oneIn(6) ? ` ${pick(ROLES)}` : '')],
    [7, 'aria-label', () => pick(TEXTS)], [8, 'aria-labelledby', () => id() + (oneIn(2) ? ` ${id()}` : '')], [12, 'aria-describedby', id], [20, 'aria-owns', id],
    [12, 'aria-hidden', () => pick(['true', 'false', 'TRUE', ''])], [14, 'aria-disabled', flag], [14, 'aria-checked', () => pick(['true', 'false', 'mixed'])],
    [14, 'aria-selected', flag], [14, 'aria-expanded', flag], [20, 'aria-pressed', () => pick(['true', 'false', 'mixed'])], [20, 'aria-level', () => pick(['1', '2', 'x'])],
    [20, 'aria-valuetext', () => pick(TEXTS)], [20, 'aria-valuenow', () => '5'], [20, 'aria-roledescription', () => 'x'], [25, 'aria-live', () => 'polite'],
    [30, 'aria-description', () => pick(TEXTS)], [25, 'aria-readonly', flag], [8, 'title', () => pick(TEXTS)], [14, 'tabindex', () => pick(['0', '-1', 'x', ''])],
    [9, 'style', () => pick(['display:none', 'visibility:hidden', 'display:contents', 'display:inline-block', 'display:block', 'visibility:visible', 'opacity:0', 'width:0;height:0;overflow:hidden'])],
    [25, 'hidden', () => ''], [14, 'disabled', () => ''], [10, 'data-testid', () => pick(['t1', 't2', 'T1'])], [20, 'contenteditable', () => 'true'], [20, 'readonly', () => ''],
    [30, 'slot', () => 's'],
  ];
  let count = 0;
  const dress = (element) => {
    element.dataset.n = count++;
    for (const [rare, name, value] of ATTRIBUTES) if (oneIn(rare)) element.setAttribute(name, value());
    const some = (times, name, value) => oneIn(times) && element.setAttribute(name, value());
    const tag = element.localName;
    if (tag === 'input') {
      element.setAttribute('type', pick(TYPES));
      some(2, 'value', () => pick(TEXTS));
      some(3, 'checked', () => '');
      some(6, 'list', id);
      element.indeterminate = oneIn(12);
    }
    if (['input', 'textarea'].includes(tag)) some(3, 'placeholder', () => pick(TEXTS));
    if (['img', 'input', 'area'].includes(tag)) some(2, 'alt', () => pick(TEXTS));
    if (['a', 'area'].includes(tag) && !oneIn(4)) element.setAttribute('href', '#');
    if (tag === 'label') some(2, 'for', id);
    if (tag === 'select') some(4, 'multiple', () => ''), some(4, 'size', () => '3');
    if (tag === 'th') some(2, 'scope', () => pick(['col', 'row', 'x']));
    if (tag === 'table') some(4, 'summary', () => 'Sum');
    if (['details', 'dialog'].includes(tag)) some(2, 'open', () => '');
    if (tag === 'slot') some(2, 'name', () => 's');
  };
  const grow = (parent, depth) => {
    for (let left = random(4) + (depth === 0 ? 3 : 0); left > 0 && count < 70; left--) {
      if (oneIn(3)) {
        parent.append(pick(TEXTS));
        if (oneIn(9)) parent.append(document.createComment('c'));
        continue;
      }
      const parts = PARTS[parent.localName];
      const tag = parts && !oneIn(5) ? pick(list(parts)) : pick(TAGS);
      const isSvg = tag === 'svg' || parent.namespaceURI?.endsWith('svg');
      const element = isSvg ? document.createElementNS('http://www.w3.org/2000/svg', tag) : document.createElement(tag);
      dress(element);
      parent.append(element);
      if (!list('br hr img input area iframe style script').includes(tag) && depth < 6) grow(element, depth + 1);
      if (['style', 'script'].includes(tag)) element.append('/* Save */');
      if (['div', 'span', 'p', 'section'].includes(tag) && !isSvg && oneIn(12)) grow(element.attachShadow({ mode: 'open' }), depth + 1);
    }
  };

  const quoted = () => JSON.stringify(pick(TEXTS));
  const either = (...ways) => pick(ways)();
  const simple = () => pick(['div', 'span', 'button', 'a', 'input', 'label', 'li', '*', 'p', '.a', '.b', '#i1', '#i2', '[title]', '[data-testid=t1]', 'tr', 'td', '[role=button]', ':checked', ':disabled', ':first-child', ':nth-child(2n + 1)', 'b:last-child', 'option', 'h1']);
  // The browser reads the list after `of`, where Playwright's own pseudo-classes are a mistake.
  const siblings = () => {
    const one = () => pick([simple(), `${simple()}${pick(['.a', '[title]', ':not(.a)', ':is(.a, .b)', ':has(b)', ':has(> .a)', ':nth-child(odd of .b)', ':visible', ':has-text("Save")'])}`, `${simple()}${pick([' > ', ' ', ' + ', ' ~ '])}${simple()}`]);
    const all = Array.from({ length: 1 + random(3) }, one).join(pick([',', ', ']));
    return `:${pick(['nth-child', 'nth-last-child', 'NTH-CHILD'])}(${pick(['1', '2', 'odd', 'even', '2n+1', '-n + 2', ' n '])} of ${all})`;
  };
  const css = (depth) => {
    if (depth > 2) return simple();
    let source = simple();
    for (let left = random(3); left > 0; left--) {
      source += either(
        () => `:has(${pick(['', '', '> ', '+ ', '~ '])}${css(depth + 1)})`, () => `:has-text(${quoted()})`, () => `:text(${quoted()})`, () => `:text-is(${quoted()})`,
        () => ':visible', () => `:not(${css(depth + 1)})`, () => `:is(${css(depth + 1)}, ${css(depth + 1)})`, () => `:where(${simple()})`,
        () => ':text-matches("^sa", "i")', () => ':not(:visible)', () => ':scope', () => siblings(),
      );
    }
    return oneIn(4) ? source + pick([' > ', ' ', ' + ', ' ~ ']) + css(depth + 1) : source;
  };
  const role = () => {
    const name = either(() => quoted() + pick(['i', 's', '', 'I']), () => '/sa/i', () => 'Save');
    const more = ['[disabled]', '[checked]', '[checked=mixed]', '[pressed]', '[level=1]', '[expanded=false]', '[selected]', '[include-hidden]', '[include-hidden=true]', '[description="Save"i]', '[foo]'];
    return pick(ROLES) + (oneIn(3) ? '' : `[name=${name}]`) + (oneIn(6) ? pick(more) : '');
  };
  const given = () => either(() => quoted() + pick(['i', 's']), () => '/sa/i');
  // What a helper of a test makes of a value that it doesn't escape.
  const FRAMES = [
    (value) => `internal:role=button[name="${value}"i]`, (value) => `internal:role=button[name="${value}"s]`, (value) => `role=button[name="${value}"]`,
    (value) => `div:has-text("${value}")`, (value) => `li:has(b:text-is("${value}"))`, (value) => `a:text('${value}')`, (value) => `internal:text="${value}"i`,
    (value) => `internal:label="${value}"s`, (value) => `[title="${value}"]`, (value) => `div >> internal:has-text="${value}"i >> button`, (value) => `text="${value}"`,
    (value) => `internal:testid=[data-testid="${value}"s]`,
  ];
  const part = () =>
    either(
      () => css(0), () => css(0), () => `${css(0)}, ${css(0)}`, () => `text=${pick([...TEXTS, '"Save"', "'save all'", '/sa.e/i', '/^Save$/'])}`, () => '"Save"',
      () => `internal:role=${role()}`, () => `role=${role()}`, () => `internal:role=${role()}`, () => `internal:text=${given()}`, () => `internal:label=${given()}`,
      () => `internal:testid=[data-testid=${pick(['"t1"s', '"t1"i', '/t/'])}]`, () => 'internal:testid=["data-testid,id"="t1"s]',
      () => `internal:attr=[${pick(['title', 'placeholder', 'alt'])}=${quoted()}${pick(['i', 's'])}]`, () => `xpath=//${pick(['div', 'button', '*[@title]', 'li/..'])}`,
      () => '//span', () => `id=${id()}`, () => 'data-testid=t1', () => `:nth-match(${css(1)}, ${1 + random(3)})`, () => ':scope',
      () => pick(FRAMES)(pick(VALUES)), () => pick(['foo=bar', 'p[[', 'div >', 'b:contains("x")', 'internal:text=Save']),
    );
  const next = () =>
    either(
      () => `nth=${random(5) - 2}`, () => `visible=${flag()}`, () => `internal:has-text=${quoted()}${pick(['i', 's'])}`, () => `internal:has-not-text=${quoted()}i`,
      () => `internal:has=${JSON.stringify(selector(1))}`, () => `internal:has-not=${JSON.stringify(part())}`, () => `internal:and=${JSON.stringify(selector(1))}`,
      () => `internal:or=${JSON.stringify(selector(1))}`, () => `internal:chain=${JSON.stringify(part())}`, part, part, part,
    );
  const selector = (most) => {
    let source = part();
    for (let left = random(most + 1); left > 0; left--) source += pick([' >> ', '>>']) + next();
    return source;
  };

  const flat = (text) => text.replace(/\s+/g, ' ').trim();
  const orNull = (value) => (value === 'error' ? null : value);
  const { theirs, ours } = globalThis;
  const READS = {
    role: [(element) => theirs.getAriaRole(element), (element) => ours.roleOf(element)],
    hidden: [(element) => theirs.isElementHiddenForAria(element), (element) => ours.isHidden(element)],
    name: [(element) => flat(theirs.getElementAccessibleNameText(element, false)), (element) => ours.nameOf(element)],
    'name with hidden parts': [(element) => flat(theirs.getElementAccessibleNameText(element, true)), (element) => ours.nameOf(element, true)],
    description: [(element) => flat(theirs.getElementAccessibleDescription(element, false).text), (element) => ours.descriptionOf(element, false)],
    visible: [(element) => theirs.isElementVisible(element), (element) => ours.isVisible(element)],
    disabled: [(element) => theirs.getAriaDisabled(element), (element) => ours.stateOf.disabled(element)],
    checked: [(element) => orNull(theirs.getCheckedAllowMixed(element)), (element) => ours.checkedState(element, true)],
    expanded: [(element) => theirs.getAriaExpanded(element), (element) => ours.stateOf.expanded(element)],
    level: [(element) => theirs.getAriaLevel(element), (element) => ours.stateOf.level(element)],
    selected: [(element) => theirs.getAriaSelected(element), (element) => ours.stateOf.selected(element)],
    pressed: [(element) => theirs.getAriaPressed(element), (element) => ours.stateOf.pressed(element)],
    readonly: [(element) => orNull(theirs.getReadonly(element)), (element) => ours.isReadonly(element)],
  };
  const attempt = (read) => {
    try {
      return { value: read() };
    } catch (error) {
      return { error: String(error.message ?? error), kind: error.kind };
    }
  };
  const named = (elements) => elements.map((element) => element.dataset?.n ?? element.localName).join(' ');
  const totals = { pages: 0, elements: 0, selectors: 0, 'that match': 0, 'refused by both': 0, 'refused by ours alone': 0 };
  const differences = [];
  for (const end = performance.now() + limit; performance.now() < end && differences.length < 20; ) {
    count = 0;
    document.body.replaceChildren();
    document.head.innerHTML = `<title>Save</title><style>.a::before { content: "Pre " } .b::after { content: " \\201Cpost" attr(title); display: ${pick(['inline', 'block'])} }
      .c::before { content: ${pick(['counter(x)', '"x" / "alt"', 'none', 'url(x)'])} }</style>`;
    grow(document.body, 0);
    totals.pages++;
    const all = [];
    const walk = (root) => {
      for (const element of root.querySelectorAll('*')) {
        all.push(element);
        if (element.shadowRoot) walk(element.shadowRoot);
      }
    };
    walk(document.body);
    theirs.beginAriaCaches();
    ours.during(() => {
      for (const element of all) {
        totals.elements++;
        for (const [what, [one, other]] of Object.entries(READS)) {
          const [a, b] = [attempt(() => one(element)), attempt(() => other(element))];
          if (a.value !== b.value || !a.error !== !b.error) differences.push({ what, playwright: a, direct: b, element: element.outerHTML.slice(0, 300) });
        }
      }
    });
    theirs.endAriaCaches();
    for (let left = 150; left > 0; left--) {
      const source = wanted.length > 0 ? pick(wanted) : selector(3);
      totals.selectors++;
      const a = attempt(() => named(theirs.script.querySelectorAll(theirs.script.parseSelector(source), document)));
      const b = attempt(() => named(ours.find(source)));
      if (a.value) totals['that match']++;
      if (b.error && a.error) totals['refused by both']++;
      // Whether an expression is one, only the browser says: Playwright finds out when it has an element to try it on.
      else if (b.kind === 'selector' && (wanted.length === 0 || b.error.startsWith('Invalid regular expression'))) totals['refused by ours alone']++;
      else if (a.error || b.error || a.value !== b.value) differences.push({ selector: source, playwright: a, direct: b });
    }
  }
  return { totals, differences };
}

(async () => {
  const browser = await chromium.launch();
  const runs = await Promise.all(
    [0, 1, 2].map(async (worker) => {
      const page = await browser.newPage();
      await page.setContent('<!doctype html><body>');
      await page.evaluate(scripts);
      return page.evaluate(`(${compare})(${JSON.stringify({ seed: Number(seed) * 1000 + worker, limit: Number(seconds) * 1000, wanted })})`);
    }),
  );
  await browser.close();
  const totals = {};
  for (const run of runs) for (const [what, count] of Object.entries(run.totals)) totals[what] = (totals[what] ?? 0) + count;
  const differences = runs.flatMap((run) => run.differences);
  console.log(JSON.stringify({ ...totals, differences: differences.length }));
  for (const difference of differences.slice(0, 20)) console.log(JSON.stringify(difference));
  if (!totals['that match']) console.error('Nothing was compared');
  process.exitCode = differences.length > 0 || !totals['that match'] ? 1 : 0;
})();
