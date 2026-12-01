pub mod config;
pub mod engine;
pub mod llm;
pub mod registry;
pub mod store;

pub fn engine_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
