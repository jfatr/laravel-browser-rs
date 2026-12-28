// Looks in each frame of the page's drawing whether a script of the test gives something true, as Playwright's
// `waitForFunction` does. Only the script settles `done`: once stopped, or after its time, it stays as it is.
(source, time) => {
  const end = performance.now() + time;
  let isStopped = false;
  let asked = null;
  const done = new Promise((resolve, reject) => {
    const next = () => {
      if (isStopped || performance.now() > end) return;
      try {
        let value = asked ? asked(undefined) : globalThis.eval(source);
        if (!asked && typeof value === 'function') {
          asked = value;
          value = asked(undefined);
        }
        if (value) resolve(value);
        else requestAnimationFrame(next);
      } catch (error) {
        reject(error);
      }
    };
    next();
  }).then(() => true);
  // One that throws at once isn't an error of the page.
  done.catch(() => {});
  return { done, stop: () => (isStopped = true) };
}
