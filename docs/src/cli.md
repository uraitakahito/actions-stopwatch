# 残した run を読む

残した run は、API の server を通して読みます。server を起こします。

```sh
ACTIONS_STOPWATCH_DB=<DB の file> cargo run -p actions-stopwatch-server
```

DB の file は、`probe --save` で残した物をそのまま渡せます。無ければ作ります。

## run を並べる

```sh
cargo run -- runs
```

```text
octo/hello  ci.yml #384 試み 1  動いている  12-17 03:39:29 から  5:01  （pull_request・feature）
octo/hello  docs.yml #409 試み 1  通った  12-17 03:08:11 から  0:16  （push・main）
```

新しい順です。流し直した run は、試みごとに 1 行になります。長さは、runner を待った時間も入れた、始まりから終わりまで（動いている run は今まで）です。

出るのは、残した時の姿です。動いている間に残した run は、GitHub で終わった後も「動いている」のままで、長さも伸び続けます。`probe --save` をもう 1 度流すと直ります。

| 旗 | 意味 |
|---|---|
| `--repo <owner>/<name>` | この repo の run だけ |
| `--limit <数>` | 新しい方から何本まで（既定は 20、1000 まで） |

## 測る repo を決める

| 命令 | すること |
|---|---|
| `repo add <owner>/<name>` | 測る repo を足す。もう足してあれば、何も変わらない |
| `repo list` | 記録のある repo を並べる |
| `repo remove <owner>/<name> --yes` | 測るのをやめ、**その repo の記録もみな消す（戻せない）**。`--yes` が無ければ、何もせずに終わる |

足した repo を定期的に読みに行く所は、まだ作っていません。今は、足した時刻を覚えるだけです。

## server の所

CLI は `http://127.0.0.1:8809` の server に聞きます。ほかの port なら、`--api <URL>` か環境変数 `ACTIONS_STOPWATCH_URL` で渡します。受けるのは `http://` だけで、host の名は `127.0.0.1` か `localhost` です（server がほかの名を断ります）。
