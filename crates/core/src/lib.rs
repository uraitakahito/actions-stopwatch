//! actions-stopwatch の純粋な計算。DB も network も持たず、渡された値だけから答えを出す。
//!
//! - [`timing`] — job の時刻を、runner を待った時間と動いていた時間に分ける
//! - [`run`] — run の試みと、その終わりの時刻
//! - [`repo`] — 測る repo の名の読み
//! - [`pace`] — GitHub に聞く間の置き方
//! - [`fetch`] — GitHub に後で聞く物の、状態の移り変わり
//! - [`cancel`] — 取り消された job の、取り消しの訳
//! - [`collector`] — 収集の状態の、移り変わりと訳

pub mod cancel;
pub mod collector;
pub mod fetch;
pub mod pace;
pub mod repo;
pub mod run;
pub mod timing;
