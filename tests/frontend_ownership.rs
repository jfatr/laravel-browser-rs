//! A frontend port held by a server this crate didn't start.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::LazyLock;

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3199)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9890)
});

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

fn serve_a_stranger() {
    let listener = TcpListener::bind("127.0.0.1:3199").expect("port 3199 is free");
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
        }
    });
}

#[laravel::test(app = application)]
#[should_panic(expected = "port 3199 is already served by a process laravel-browser didn't start")]
async fn a_frontend_port_held_by_another_server_fails(app: Application) {
    serve_a_stranger();
    let _web = app.browse(&WEB).await;
}
