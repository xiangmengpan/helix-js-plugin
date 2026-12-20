//! DAP 命令入口与按职责拆分的子模块。
//!
//! 公开命令与 `helix.dap.*` 派发函数保留在 `commands::dap::*` 路径下；
//! 各子模块只通过本模块的 re-export 或 `super::<module>` 互相调用。

mod action;
mod breakpoints;
mod dispatch;
pub mod layout;
mod pickers;
mod sessions;
mod snapshots;
mod start;
mod terminal;
mod views;

pub use breakpoints::*;
pub use dispatch::*;
pub use layout::*;
pub use pickers::*;
pub use sessions::*;
pub use snapshots::*;
pub use start::*;
pub use terminal::*;
pub use views::*;
