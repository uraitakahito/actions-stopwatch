# actions-stopwatch

GitHub Actions の run・job・step の時刻を GitHub の API から定期的に読み、runner を待った時間と動いていた時間に分けて SQLite に残すサービスです。手元の container 1 つで動かし、API と CLI で読みます。画面は持ちません（画面は、API を読む側が描きます）。

作りかけで、まだ release はありません。今あるのは workspace・CI・この本の骨組みです。作り方は[開発](development.md)に書いています。
