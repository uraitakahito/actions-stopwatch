# actions-stopwatch

GitHub Actions の run・job・step の時刻を GitHub の API から定期的に読み、runner を待った時間と動いていた時間に分けて SQLite に残すサービスです。手元の container 1 つで動かし、API と CLI で読みます。画面は持ちません。API を読んで見せる画面は、別の repo の [stopwatch-view](https://github.com/uraitakahito/stopwatch-view) で作っています（まだ作りかけです）。

v0.2.0 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v0.2.0`）。起こし方と CLI の入れ方は[動かす](run.md)にあります。

先に [GitHub App](github-app.md) を用意します。記録した run は [CLI](cli.md) と API で読みます。直近の run を[その場で測る](probe.md)だけなら、App も server も要りません。時間の分け方は[測り方](measuring.md)、作り方は[開発](development.md)に書いています。
