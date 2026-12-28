<?php
// The scenarios of tests/engines/scenarios.rs in Pest Browser, for a reference: see measure.py.

$base = static fn (): string => (string) getenv('ENGINES_URL');

it('press button', function () use ($base) {
    $page = visit($base().'/');
    expect($page->text('#result'))->toBe('');
    $page->press('Submit');
    expect($page->text('#result'))->toBe('Button Pressed');
});
it('click link', function () use ($base) {
    visit($base().'/')->click('About Us')->assertPathIs('/about')->assertSee('About Page');
});
it('form', function () use ($base) {
    $page = visit($base().'/form');
    $page->fill('#name', 'Quarter report')->fill('#notes', 'First line')->select('#lang', 'English')
        ->check('#urgent')->uncheck('#copy')->radio('side', 'R')
        ->assertValue('#lang', 'en')->assertChecked('#urgent');
    $page->press('Save report')->assertPathIs('/reports')->assertSee('Report saved');
    expect($page->text('#fields'))->toBe('name=Quarter report;notes=First line;lang=en;urgent=1;copy=-;side=R');
});
it('list', function () use ($base) {
    $page = visit($base().'/list');
    $page->assertSee('Ready')->assertVisible('#empty')->assertDisabled('#clear');
    foreach ([1, 2, 3] as $count) {
        $page->click('#add')->assertCount('#rows li', $count);
    }
    $page->assertMissing('#empty')->click('#rows li:has-text("Row 2") >> button')->assertDontSee('Row 2')
        ->assertCount('#rows li', 2)->click('#clear')->assertSee('No rows');
});
it('late', function () use ($base) {
    visit($base().'/late')->click('#late')->assertSee('continued');
});
it('login', function () use ($base) {
    $page = visit($base().'/dashboard');
    $page->assertPathIs('/login')->fill('email', 'taylor@laravel.com')->fill('password', 'secret')->press('Sign in')
        ->assertPathIs('/dashboard')->assertSee('Hello taylor@laravel.com')->click('Sign out')->assertPathIs('/login');
});
it('wrong password', function () use ($base) {
    visit($base().'/login')->fill('email', 'taylor@laravel.com')->fill('password', 'guess')->press('Sign in')
        ->assertSee('Wrong password')->assertDontSee('Hello');
});
it('keyboard', function () use ($base) {
    visit($base().'/form')->typeSlowly('#name', 'Annual', 0)->keys('#name', 'Backspace')->assertValue('#name', 'Annua')
        ->keys('#name', 'Enter')->assertSee('name=Annua;');
});
it('console', function () use ($base) {
    $page = visit($base().'/console');
    $page->assertNoJavaScriptErrors()->click('#break');
    // Its own assertion would repeat for five seconds before it fails.
    expect($page->page()->javaScriptErrors())->toHaveCount(1);
});
it('script', function () use ($base) {
    $page = visit($base().'/');
    expect($page->script('({ title: document.title, rows: [1, null, "two"] })'))->toBe(['title' => 'Home', 'rows' => [1, null, 'two']]);
    expect($page->script('fetch("/about").then(reply => reply.status)'))->toBe(200);
});
it('redirect', function () use ($base) {
    visit($base().'/redirects')->assertPathIs('/about')->assertSee('About Page')->assertQueryStringHas('from', 'script')
        ->press('Home')->assertPathIs('/');
});
it('screenshot', function () use ($base) {
    visit($base().'/form')->screenshot(fullPage: false, filename: 'engines');
});
