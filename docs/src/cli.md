# 記録した run を見る

記録した run は、API の server を通して読みます。server を起こします。

```sh
ACTIONS_STOPWATCH_DB=<DB の file> cargo run -p actions-stopwatch-server
```

DB の file は、`probe --save` で残した物をそのまま渡せます。無ければ作ります。

測り続けるには、同じ DB の file で、収集も起こします（[GitHub App](github-app.md) が要ります）。

```sh
ACTIONS_STOPWATCH_DB=<DB の file> ACTIONS_STOPWATCH_APP_ID=<App ID> \
  ACTIONS_STOPWATCH_APP_KEY_FILE=<.pem の file> cargo run -p actions-stopwatch-collector
```

## run を並べる

```sh
cargo run -- runs
```

```text
octo/hello  ci.yml #384 試み 1  動いている  12-17 03:39:29 から  5:01  （pull_request・feature）
octo/hello  docs.yml #409 試み 1  通った  12-17 03:08:11 から  0:16  （push・main）
```

新しい順です。同じ run でも、再実行した分は別の行に表示します。長さは、runner を待った時間も入れた、始まりから終わりまで（動いている run は、GitHub から最後に受け取った時刻まで）です。job の時間の上限（`timeout-minutes`）で切れた run は「上限で切れた」と出ます。

出るのは、最後に記録した時の姿です。収集が止まっていると、動いている間に記録した run は、GitHub で終わった後も「動いている」のままです（長さは、止まった所で伸びなくなります）。収集が動いているかは [`status`](#収集の様子を見る) で見ます。収集を起こすか、`probe --save` をもう 1 度流すと直ります。

| オプション | 意味 |
|---|---|
| `--repo <owner>/<name>` | この repo の run だけ |
| `-L`, `--limit <数>` | 新しい方から何本まで（既定は 20、1000 まで） |

## 収集の様子を見る

```sh
cargo run -- status
```

```text
収集は待っている（10 分に送る回数を使い切った）  12-17 03:39:29 から  12-17 03:44:10 に続ける  最後に動いたのは 12-17 03:41:02
octo/hello  一覧は 12-17 03:38:51 の物
octo/other  一覧はまだ取れていない  続けて 2 回取れなかった: GitHub が 404 を返した（次は 12-17 03:42:40）
```

「待っている」は、訳が無くなれば自分で続けます。「止まっている」は、収集を起こすまで続きません。合図なしに落ちた時は、5 分たってから「止まっている」と出ます。

## 測る repo を決める

| 命令 | すること |
|---|---|
| `repo add <owner>/<name>` | 測る repo を足す。もう足してあれば、何も変わらない |
| `repo list` | 記録のある repo を並べる |
| `repo remove <owner>/<name> --yes` | 測るのをやめ、**その repo の記録もみな消す（戻せない）**。`--yes` が無ければ、何もせずに終わる |
| `repo sync --active <期間> [--dry-run]` | [GitHub App](github-app.md) を入れた repo のうち、期間（`1h`・`24h`・`7d`・`30d`）の内に run のあった物を足す。測っている repo は飛ばし、外しはしない。`--dry-run` なら、足す repo を出すだけ |

収集は、足した repo を数秒で見つけて読み始めます。残すのは、足す 1 日前より後に始まった run です。`repo sync --active 30d` で足しても、30 日分の run が残るわけではありません。

### run のあった repo をまとめて足す

```sh
cargo run -- repo sync --active 24h --dry-run \
  --app-id <App ID> --app-key-file <.pem の file>
```

```text
足す予定  octo/hello  最後の run 12-16 23:00:00
読めない  octo/other  GitHub が 404 を返した: /repos/octo/other/actions/runs?per_page=1
足す予定 1・測っている 3・期間の外 12・読めない 1（--dry-run なので足していない）
```

App ID と鍵の file は、環境変数 `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE` でも渡せます（[`check-app`](github-app.md) と同じ）。

- 見るのは、App を入れた repo だけです。App を入れていない repo は、run があっても出ません。App を入れる所を「All repositories」にすると、これから作る repo も見ます（[GitHub App を用意する](github-app.md)）。
- 測っていない repo ごとに、いちばん新しい run を 1 本だけ GitHub に聞き、その run の作られた時か始まった時（再実行した時）が期間の内なら足します。新しい run の無い repo で、古い run だけを再実行した物は拾えません。
- repo 1 つに 1 回、順に聞きます。App を入れた repo が多いと、その数だけ GitHub の回数を使います（収集とは別に数えます）。GitHub に待てと言われたら（回数を使い切った時も、二次の制限の時も）、残りは聞かずに止まり、戻る時刻を出して失敗で終わります。
- `repo list` で「測っていない（残した run があるだけ）」と出る repo も、期間の内に run があれば足します（足すと測り始めます）。
- 読めない repo があってもほかは続け、終わりに失敗で終わります。

## server の所

CLI は `http://127.0.0.1:8809` の server に聞きます。ほかの port なら、`--api <URL>` か環境変数 `ACTIONS_STOPWATCH_URL` で渡します。受けるのは `http://` だけで、host の名は `127.0.0.1` か `localhost` です（server がほかの名を断ります）。
