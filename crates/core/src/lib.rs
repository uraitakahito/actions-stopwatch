//! actions-stopwatch の純粋な計算。DB も network も持たず、渡された値だけから答えを出す。
//!
//! 今あるのは、測る repo の名の読み（[`repo`]）だけ。待ちと実行の分け方は、次の段で足す。

pub mod repo;
