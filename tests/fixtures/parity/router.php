<?php
declare(strict_types=1);

header('Content-Type: text/html; charset=UTF-8');
switch (parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH)) {
    case '/':
        echo <<<'HTML'
        <form>
            <button type="button" id="submit-btn" onclick="document.getElementById('result').textContent = 'Button Pressed'">Submit</button>
            <div id="result"></div>
        </form>
        <a href="/about">About Us</a>
        HTML;
        break;
    case '/about':
        echo 'About Page';
        break;
    default:
        http_response_code(404);
}
