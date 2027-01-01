// Adds a style sheet to the document, in the page's own world as Playwright does, so that the page's policy counts.
// It ends once the sheet is there, and fails when the page didn't take it.
({ content, url }) =>
  new Promise((resolve, reject) => {
    const element = document.createElement(url === null ? 'style' : 'link');
    const end = (settle, value) => {
      document.removeEventListener('securitypolicyviolation', onViolation);
      settle(value);
    };
    const onViolation = ({ target, violatedDirective, blockedURI, disposition }) => {
      // A policy that only reports refuses nothing.
      if (disposition === 'report') return;
      if (target !== element && blockedURI !== element.href) return;
      end(reject, new Error(`the page's Content Security Policy refuses the style: ${violatedDirective}`));
    };
    document.addEventListener('securitypolicyviolation', onViolation);
    element.onload = () => end(resolve);
    // The policy may be the reason, and says so in a later task.
    element.onerror = () => setTimeout(() => end(reject, new Error(`the page couldn't load the style${url === null ? '' : ` ${element.href}`}`)), 100);
    if (url === null) element.append(content);
    else Object.assign(element, { rel: 'stylesheet', href: url });
    (document.head ?? document.documentElement).append(element);
  })
