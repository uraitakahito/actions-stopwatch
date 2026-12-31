# その場で測る

```sh
cargo run -- probe <owner>/<name>
```

直近の run を GitHub に聞き、job ごとに、runner を待った時間と動いていた時間を出します。`--app` を付けなければ認証なしで問い合わせるので、読めるのは公開の repo だけです。private repoは、`--app` で [GitHub App](github-app.md) として認証すると読めます（下の「公開でない repo を測る」）。

```text
ci.yml #376 試み 1  通った  12-17 02:18:26 から  待ち 0:04  実行 6:39  （push・main）
  待ち    0:04  実行    3:16  image
  待ち    0:02  実行    4:05  test
  待ち    0:02  実行    0:53  advisories
  待ち    0:02  実行    0:28  model
  待ち    0:04  実行    6:37  e2e
```

時間は `分:秒`、時刻は手元の時差です。初めの行の待ちと実行は、並んで動いた job の重なりを 1 度だけ数えた長さです。

| オプション | 意味 |
|---|---|
| `-L`, `--limit <数>` | 新しい方から何本の run を測るか（既定は 5、50 まで）。前の名 `--runs <数>` も当分は受け、`--limit` に替わったことを出して同じに動く（後の版で外す） |
| `--steps` | step ごとの時間も出す |
| <a id="probe-save"></a>`--save <file>` | 測った run を、SQLite の DB にも残す。file が無ければ作る。同じ run を何度残しても、行は増えない。取り消された訳（時間の上限で切れたか）は聞かないので、ただの取り消しとして残る |
| `--app` | GitHub App として認証する。App ID と鍵の file は、`--app-id <App ID>`・`--app-key-file <.pem の file>` か、環境変数 `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE` で渡す（`--app` が無ければ、どちらも見ない） |

認証なしの要求は、GitHub が 1 時間に 60 回まで（IP ごと）に絞っています。`probe` は、一覧に 1 回と、run 1 本につき 1 回（再実行した run は、前の試みごとに 2 回ずつ足す）使います。使い切ると、そこまでに測れた分と、いつ戻るかを出して、失敗で終わります（`--save` を付けていれば、測れた分は残っています）。

## 公開でない repo を測る

先に [GitHub App](github-app.md) を用意し、測る repo に App を入れておきます。App で測れるのは、App を作った account の repo だけです（組織の repo は測れません）。

```sh
cargo run -- probe <owner>/<name> --app
```

- GitHub App として認証すると、GitHub に聞ける回数は 1 時間に 5000 回になります（App の回数で、普段の `gh` の回数とは別。測り続ける収集と分け合います）。
- token は、測る repo 1 つと読み取り（Actions・Checks・Metadata のうち App に許された物）だけに絞って取ります。GitHub が読み取りのほかの権限の付いた token を出したら、使わずに取り消して止めます。
- 認証できなかった時（鍵の誤り・App を入れていない repo・App の account の外の repo）は、認証なしで聞き直さず、訳を出して失敗で終わります。

```text
$ cargo run -- probe some-org/hello --app
some-org/hello は、GitHub App を入れた account（octo）の repo でない。App で測れるのは、App を作った account の repo だけ（組織の repo は測れない）
```

公開でない repo の名・branch・workflow・job・step の名と run の URL は、出る表・誤りの字・`--save` の DB に入ります。

- `--app` で `--save` する DB は、自分だけが読める file（`600`）として作ります。もう在る file（横の `-wal`・`-shm` も）が自分のほかにも読めると、書き足す前に止まります。`chmod 600` にしてから打ち直します。
- DB は、repo にも CI にも置きません。表や誤りの字を issue や公開の所に貼る時は、repo の名を伏せます。
