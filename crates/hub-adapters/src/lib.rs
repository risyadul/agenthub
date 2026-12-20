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
