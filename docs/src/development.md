# 開発

## 道具

- Rust は `rust-toolchain.toml` のバージョン（rustup が入れる）。
- 本は mdBook（`mdbook build docs`）。

## 確かめ

| 確かめ | 命令 | どこで流すか |
|---|---|---|
| 書き方 | `cargo fmt --all --check` | push の前と CI |
| lint | `cargo clippy --locked --all-targets -- -D warnings` | push の前と CI |
| 注の link | `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps` | push の前と CI |
| 試験 | `cargo test --locked` | push の前と CI |
| 本 | `mdbook build docs` | push の前と CI |
| 弱点と license | `cargo deny --workspace check advisories licenses` | CI（PR ごとと週に 1 度） |

push の前に流す物は `.claude/roles/config.jsonc` の `push` の欄に書く。CI の job には、どれも `timeout-minutes` を付ける。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`actions_stopwatch_core`） | 純粋な計算。DB も network も持たない（今は repo の名の読み） |
