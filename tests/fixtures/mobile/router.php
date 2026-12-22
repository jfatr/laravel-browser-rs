<?php

declare(strict_types=1);

// The same three routes as the application in tests/mobile.rs, for the same app. Files go to the
// directory in FIXTURE_DISK, with the case each request belongs to.
$disk = getenv('FIXTURE_DISK');
$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
$body = file_get_contents('php://input');
file_put_contents("$disk/cases.log", ($_SERVER['HTTP_X_LARAVEL_TEST_CASE'] ?? 'none')."\n", FILE_APPEND);

if ($path === '/api/uploads') {
    $file = 'invoices/'.basename(json_decode($body, true)['name']);
    header('Content-Type: application/json');
    echo json_encode(['url' => "http://{$_SERVER['HTTP_HOST']}/s3/$file", 'path' => $file]);
} elseif ($_SERVER['REQUEST_METHOD'] === 'PUT' && str_starts_with($path, '/s3/invoices/')) {
    @mkdir("$disk/invoices");
    file_put_contents("$disk/invoices/".basename($path), $body);
} elseif ($path === '/api/invoices') {
    $file = 'invoices/'.basename(json_decode($body, true)['path']);
    http_response_code(is_file("$disk/$file") ? 201 : 422);
    echo 'Invoice received';
} else {
    http_response_code(404);
}
