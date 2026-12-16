# actions-stopwatch

GitHub Actions の run と job の時刻を GitHub の API から定期的に読み、runner を待った時間と動いていた時間に分けて SQLite に残す、手元で動かすサービス。作りかけです。

- 本の原文: [docs/src/](docs/src/index.md)（[開発](docs/src/development.md)）
- 変えたこと: [CHANGELOG.md](CHANGELOG.md)・license: MIT（[LICENSE](LICENSE)）

A local service that polls the GitHub API for GitHub Actions runs and jobs, splits their time into waiting for a runner and running, and keeps it in SQLite. Work in progress.
