pub mod config;
pub mod engine;
pub mod evals;
pub mod llm;
pub mod registry;
pub mod shell_env;
pub mod store;
pub mod testing;

pub fn engine_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
