# actions-stopwatch

GitHub Actions の run と job の時刻を GitHub の API から定期的に読み、runner を待った時間と動いていた時間に分けて SQLite に残す、手元で動かすサービス。

公開の repo は名乗らずにその場で測れる（`probe`）。公開でない repo は、読み取りだけの GitHub App で測る（`probe --app` と収集。[GitHub App を用意する](docs/src/github-app.md)）。

v0.2.0 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v0.2.0`。CLI は image に入れず、手元で `cargo install` する）。変えたことは [CHANGELOG.md](CHANGELOG.md)。

- 本の原文: [docs/src/](docs/src/index.md)（[動かす](docs/src/run.md)・[開発](docs/src/development.md)）。公開した本: <https://uraitakahito.github.io/actions-stopwatch/>
- license: MIT（[LICENSE](LICENSE)）

A local service that polls the GitHub API for GitHub Actions runs and jobs, splits their time into waiting for a runner and running, and keeps it in SQLite. Public repositories can be probed without signing in; private repositories are read through a read-only GitHub App (`probe --app` and the collector).
