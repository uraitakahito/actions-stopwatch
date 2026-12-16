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

main には、CI の `test`・`advisories`・`docs` がみな通らないと merge できない決まり（GitHub の ruleset）がある。job の名を変えるか、PR で飛ぶ workflow にすると、merge が止まる。名を変える時は ruleset も一緒に変える。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`actions_stopwatch_core`） | 純粋な計算。DB も network も持たない（待ちと実行の分け方・repo の名の読み） |
| `crates/github`（`actions_stopwatch_github`） | GitHub の API の応答の形と、HTTPS で聞く部品 |
| `crates/store`（`actions_stopwatch_store`） | 測った run を残す SQLite の DB（表は `migrations/`）。run は試みごとに 1 行 |
| `crates/cli`（`actions-stopwatch-cli`） | CLI（`actions-stopwatch`） |

計算の試験は、GitHub が実際に返した応答（`crates/github/tests/fixtures/`）でも確かめる。

TLS は rustls で、暗号の部品に ring、根の証明書に webpki-roots を使う。C の道具（cmake）と、動かす所の証明書の file が要らないため。
