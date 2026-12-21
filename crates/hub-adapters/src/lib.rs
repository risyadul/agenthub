//! AgentHub harness adapters.
pub mod antigravity;
pub mod claude;
pub mod codex;
mod json;
pub mod traits;
pub use antigravity::AntigravityAdapter;
pub use claude::ClaudeAdapter;
pub use codex::CodexAdapter;
pub use traits::*;

// Planning and CAS rechecks must use the same set of harness destinations.
pub const ADAPTERS: &[&dyn HarnessAdapter] = &[&ClaudeAdapter, &CodexAdapter, &AntigravityAdapter];
pub mod skills;
