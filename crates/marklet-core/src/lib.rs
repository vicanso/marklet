pub mod attachments;
pub mod config;
pub mod engine;
pub mod evals;
pub mod evolution;
pub mod llm;
pub mod memory;
pub mod notify;
pub mod panels;
pub mod registry;
pub mod shell_env;
pub mod store;
pub mod supervisor;
pub mod testing;
pub mod widgets;

pub fn engine_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Installs `rustls`'s `ring` crypto provider once per process before constructing TLS clients.
pub fn ensure_tls_provider() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
