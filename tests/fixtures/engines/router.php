<?php
// The pages that both browser engines and Pest Browser visit: `php -S 127.0.0.1:0 router.php`.
declare(strict_types=1);

$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
$text = static fn (mixed $value): string => htmlspecialchars((string) $value, ENT_QUOTES);
$page = static function (string $title, string $body) use ($text): void {
    header('Content-Type: text/html; charset=UTF-8');
    echo '<!doctype html><html lang="en"><head><title>', $text($title), '</title><link rel="icon" href="data:,">',
        '<style>body{font:16px sans-serif;margin:20px}[hidden]{display:none}</style></head><body>', $body, '</body></html>';
};
$redirect = static function (string $to): void {
    header("Location: {$to}", true, 302);
};

switch ($path) {
    case '/':
        $page('Home', <<<'HTML'
            <button type="button" id="submit-btn" onclick="document.getElementById('result').textContent='Button Pressed'">Submit</button>
            <div id="result"></div>
            <a href="/about">About Us</a>
            HTML);
        break;
    case '/about':
        $page('About', '<h1>About Page</h1><a href="/">Home</a>');
        break;
    case '/form':
        $page('Form', <<<'HTML'
            <h1>New report</h1>
            <form method="post" action="/reports">
              <label for="name">Name</label> <input id="name" name="name">
              <label>Notes <textarea id="notes" name="notes"></textarea></label>
              <select id="lang" name="lang"><option value="es">Spanish</option><option value="en">English</option></select>
              <label><input id="urgent" name="urgent" type="checkbox" value="1"> Urgent</label>
              <label><input id="copy" name="copy" type="checkbox" value="1" checked> Copy</label>
              <input name="side" type="radio" value="L"> <input name="side" type="radio" value="R">
              <button>Save report</button>
            </form>
            HTML);
        break;
    case '/reports':
        $fields = array_map(static fn (string $name): string => $name.'='.($_POST[$name] ?? '-'), ['name', 'notes', 'lang', 'urgent', 'copy', 'side']);
        $page('Saved', '<h1>Report saved</h1><p id="fields">'.$text(implode(';', $fields)).'</p>');
        break;
    case '/list':
        $page('List', <<<'HTML'
            <button id="add">Add row</button> <button id="clear" disabled>Clear</button>
            <p id="status">Loading</p><ul id="rows"></ul><p id="empty">No rows</p>
            <script>
              const [add, clear, rows, empty, status] = ['add', 'clear', 'rows', 'empty', 'status'].map(id => document.getElementById(id));
              const update = () => { clear.disabled = rows.children.length === 0; empty.hidden = rows.children.length > 0 };
              add.onclick = () => setTimeout(() => {
                rows.insertAdjacentHTML('beforeend', `<li>Row ${rows.children.length + 1} <button>Remove</button></li>`); update();
              }, 10);
              clear.onclick = () => { rows.replaceChildren(); update() };
              rows.onclick = event => { event.target.closest('li').remove(); update() };
              setTimeout(() => status.textContent = 'Ready', 30);
            </script>
            HTML);
        break;
    case '/late':
        $page('Late', <<<'HTML'
            <p id="state">waiting</p>
            <script>
              setTimeout(() => {
                document.body.insertAdjacentHTML('beforeend', '<button id="late" disabled>Continue</button>');
                const late = document.getElementById('late');
                late.onclick = () => document.getElementById('state').textContent = 'continued';
                setTimeout(() => late.disabled = false, 40);
              }, 40);
            </script>
            HTML);
        break;
    case '/login':
        if ($_SERVER['REQUEST_METHOD'] === 'POST') {
            if (($_POST['password'] ?? '') !== 'secret') {
                $redirect('/login?failed=1');
                break;
            }
            setcookie('user', (string) $_POST['email'], ['path' => '/', 'httponly' => true, 'samesite' => 'Lax']);
            $redirect('/dashboard?welcome=1');
            break;
        }
        $page('Sign in', (isset($_GET['failed']) ? '<p role="alert">Wrong password</p>' : '').<<<'HTML'
            <form method="post"><input name="email" type="email" aria-label="Email"><input name="password" type="password" aria-label="Password"><button>Sign in</button></form>
            HTML);
        break;
    case '/dashboard':
        if (! isset($_COOKIE['user'])) {
            $redirect('/login');
            break;
        }
        $page('Dashboard', '<h1>Hello '.$text($_COOKIE['user']).'</h1><nav><a href="/list">Rows</a> <a href="/logout">Sign out</a></nav>');
        break;
    case '/logout':
        setcookie('user', '', ['expires' => 1, 'path' => '/']);
        $redirect('/login');
        break;
    case '/headers':
        echo '<p id="log">'.$text(($_SERVER['HTTP_X_ROLE'] ?? 'none').' '.($_SERVER['HTTP_X_OTHER'] ?? 'none').' '.($_SERVER['HTTP_COOKIE'] ?? 'no cookies')).'</p>';
        break;
    case '/private':
        // What the scenario says is right: `user:password`.
        $given = ($_SERVER['PHP_AUTH_USER'] ?? '-').':'.($_SERVER['PHP_AUTH_PW'] ?? '-');
        if ($given !== ($_GET['is'] ?? '')) {
            header('WWW-Authenticate: Basic realm="'.$path.'"', true, 401);
            $page('Private', '<p id="log">refused '.$text($given).'</p>');
            break;
        }
        $page('Private', '<p id="log">'.$text($given).'</p>');
        break;
    case '/hides.css':
        usleep((int) ($_GET['ms'] ?? 0) * 1000);
        header('Content-Type: text/css');
        echo '#a { display: none }';
        break;
    case '/no-style':
        header("Content-Security-Policy: style-src 'none'");
        $page('No style', '<p id="log">as it was</p>');
        break;
    case '/no-eval':
        header("Content-Security-Policy: script-src 'unsafe-inline'");
        $page('No eval', <<<'HTML'
            <p id="log"></p>
            <script>try { eval('1'); log.textContent = 'allowed' } catch { log.textContent = 'forbidden' }</script>
            HTML);
        break;
    case '/remember':
        echo '<script>localStorage.setItem("role","admin");sessionStorage.setItem("tab","1")</script>';
        break;
    case '/remembered':
        echo '<p id="log"></p><script>document.getElementById("log").textContent=JSON.stringify([{...localStorage},{...sessionStorage}])</script>';
        break;
    case '/console':
        $page('Console', '<button id="break">Break</button><script>console.log("loaded", 1); console.error("bad thing"); document.getElementById("break").onclick = () => { throw new Error("broken button") }</script>');
        break;
    case '/redirects':
        $page('Moving', '<p>Moving</p><script>location.href = "/about?from=script"</script>');
        break;
    case '/slow':
        // Going back asks for it again.
        header('Cache-Control: no-store');
        usleep((int) ($_GET['ms'] ?? 0) * 1000);
        $page('Slow', '<p>Slow page</p>');
        break;
    case '/renders':
        // Pages that show their text late: as a framework does, in many small steps or in one long one, after a
        // request, or after some time.
        $page('Late', <<<'HTML'
            <main id="app">Loading</main>
            <script>
              const app = document.getElementById('app');
              const row = (at) => `<section class="card"><h3>Row ${at}</h3><p>Some <b>text</b> of ${at}</p><button>Open</button></section>`;
              const done = () => { app.insertAdjacentHTML('beforeend', '<p>All done</p>'); window.rendered = performance.now() };
              const ways = {
                rows: () => {
                  let at = 0;
                  const { port1, port2 } = new MessageChannel();
                  port1.onmessage = () => {
                    app.insertAdjacentHTML('beforeend', row(at));
                    if (++at < 1500) port2.postMessage(0); else done();
                  };
                  port2.postMessage(0);
                },
                tree: () => setTimeout(() => {
                  const end = performance.now() + 400;
                  let html = '';
                  for (let at = 0; performance.now() < end; at++) html = Array.from({ length: 200 }, (_, one) => row(at + one)).join('');
                  app.innerHTML = html;
                  done();
                }, 50),
                request: async () => { for (let at = 0; at < 5; at++) await (await fetch('/slow?ms=60')).text(); done() },
                // Busy from 400 ms on, for longer than an assertion waits. It shows its text at the end, or a moment later.
                busy: (until) => setTimeout(() => { while (performance.now() < until); done() }, 400),
                after: (until) => setTimeout(() => { while (performance.now() < until); setTimeout(done, 200) }, 400),
                timer: (at) => setTimeout(done, at || 300),
                frames: () => { let left = 30; const next = () => (left-- > 0 ? requestAnimationFrame(next) : done()); next() },
                idle: () => requestIdleCallback(() => requestIdleCallback(done)),
              };
              const [way, time] = location.search.slice(1).split('-');
              ways[way](Number(time ?? 0));
            </script>
            HTML);
        break;
    case '/nothing':
        http_response_code(204);
        break;
    case '/file':
        header('Content-Disposition: attachment; filename="report.txt"');
        header('Content-Type: text/plain');
        echo 'report';
        break;
    case '/upload':
        $file = $_FILES['f'];
        $page('Uploaded', '<p id="got">'.$text(implode(' ', [$file['name'], $file['type'], $file['size'], file_get_contents($file['tmp_name'])])).'</p>');
        break;
    case '/html':
        // The body of a scenario that tests/engines.rs holds itself.
        $page('Scenario', $_GET['body'] ?? '');
        break;
    default:
        http_response_code(404);
        $page('Not found', '<h1>Not found</h1>');
}
