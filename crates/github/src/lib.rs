//! GitHub に聞く部品。
//!
//! - [`api`] — 応答の JSON の形と、core の型への直し
//! - [`auth`] — 名乗り方（GitHub App・決まった token）
//! - [`client`] — HTTPS で聞く

pub mod api;
pub mod auth;
pub mod client;
