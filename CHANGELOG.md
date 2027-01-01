# 変えたこと

バージョンごとに、API と DB の移行が変わったかを書く。

## 0.5.0

API と DB の移行は変わらない（前の版へ戻せる）。ただし、repo を多く足した後に前の版へ戻す時は、前の版の既定（窓 `5,20,120,500`・全ての repo を 2 分ごと）では窓が足りない。`ACTIONS_STOPWATCH_CALLS=10,40,350,2000` と `ACTIONS_STOPWATCH_INTERVAL=900` を渡して起こす。

- 収集が一覧を聞く間を、repo の動きで替えるようにした。始まりから 1 日の内の試みが、1 時間の内に始まったか終わったか、まだ終わっていない repo は、今までどおり `ACTIONS_STOPWATCH_INTERVAL`（既定 2 分）ごと。ほかの静かな repo は、新しい `ACTIONS_STOPWATCH_IDLE_INTERVAL`（既定 15 分）ごと。静かな repo の新しい run は 15 分ほど遅れて見つかり、その後は 2 分ごとに聞く。
- GitHub に聞く窓の既定を `5,20,120,500` から `10,40,350,2000`（10 秒・1 分・10 分・1 時間）に上げた。
- 一覧の多さの警告を、1 時間の窓だけでなく 4 つの窓で見るようにした。動いている repo と静かな repo の間で見積もる。
- `actions-stopwatch repo sync --active <1h|24h|7d|30d> [--dry-run]` を足した。GitHub App を入れた repo のうち、期間の内に run のあった物を、測る repo に足す（測っている repo は飛ばし、外しはしない）。
- `probe`・`check-app` も、GitHub の二次の制限（待つ長さの付いた 403・429）で断られた時に、「GitHub に待てと言われた（二次の制限…）」と戻る時刻を出す（今までは、残りの回数を使い切った時だけ戻る時刻を出した）。収集の状態に残る、取れなかった訳の字も同じに出る。

## 0.4.0

API は変わらない。**DB の移行 `0006_attempts_started` が足された。この版で起こした後は、前の版（0.3.0）へ戻せない**（前の版は、知らない移行の当たった DB を開かない）。版を上げる前に、必ず DB の写しを取る（[動かす](docs/src/run.md) の「[DB を写して残す](docs/src/run.md#db-を写して残す)」。上げ方は同じページの「[バージョンを上げる](docs/src/run.md#バージョンを上げる)」）。駄目で前の版へ戻す時は、その写しを戻してから（同じページの「[写しを戻す](docs/src/run.md#写しを戻す)」）前の版で起こす。

- 期間に重なる試み（API の `ListRunTimelines`）と新しい順の試み（`ListRuns`）を、表 `attempts` の始まりの index（`started_at, run_id, number`。移行 `0006_attempts_started`）で引くようにした。前は頁ごとに表をみな読み、並べ直していたので、記録が増えるほど 1 頁が遅くなった。`ListRunTimelines` の初めの頁は、期間の前に始まって重なる試みのいちばん早い始まりから読む。答えの中身と並びは変わらない。

## 0.3.0

API は変わらない。**DB の移行 `0005_list_calls` が足された。この版で起こした後は、前の版（0.2.0）へ戻せない**（前の版は、知らない移行の当たった DB を開かない）。版を上げる前に、必ず DB の写しを取る（[動かす](docs/src/run.md) の「[DB を写して残す](docs/src/run.md#db-を写して残す)」。上げ方は同じページの「[バージョンを上げる](docs/src/run.md#バージョンを上げる)」）。駄目で前の版へ戻す時は、その写しを戻してから（同じページの「[写しを戻す](docs/src/run.md#写しを戻す)」）前の版で起こす。

- repo ごとの一覧が続けて取れなかった数と訳（API の `failures`・`error`）を、送った要求の記録（表 `api_calls`）から数えるようにした。一覧の回の最後に送った要求の行に、repo と取れた・取れないと訳の印を付け、最後に取れた回より後の取れない回を数える。表 `repos` の列 `list_failures`・`list_error` を消し、表 `api_calls` に列 `repo`・`listing`・`error` を足した（移行 `0005_list_calls`）。数は 0 から数え直す（前の版の値は引き継がない）。API と CLI に出る形は変わらない。一覧の要求を送らずに終わった回は数えず、log（warn）に出す。
- `actions-stopwatch probe` の `--runs <数>` を `--limit <数>`（短い名 `-L`）に替えた。`runs` の `--limit` と同じ名にした。前の名 `--runs` も当分は受け、同じに動くが、`--limit` に替わったことを stderr に出す。`--runs` は、`--limit` を入れたこの版の次の minor の版（0.4.0）で外す。手順書や script の `--runs` は、それまでに `--limit` に替える。
- `actions-stopwatch runs` の `--limit` にも、短い名 `-L` を足した（`gh run list` に揃えた）。

## 0.2.0

公開でない repo も、GitHub App で測れるようにした。API と DB の移行は変わらない（前の版へ戻せる）。

- `actions-stopwatch probe` に `--app`（と `--app-id`・`--app-key-file`、環境変数 `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE`）を足した。GitHub App として名乗り、App を入れた公開でない repo も測る。旗が無ければ、今までどおり名乗らない。App を入れた account の外の repo（組織の repo など）は、測る前に訳を出して止める。
- `probe --app` の `--save` は、DB を自分だけが読める file として作り、自分のほかにも読める DB には書き足さない。
- 収集と `probe --app` は、installation token を読み取り（Actions・Checks・Metadata のうち App に許された物）だけに絞って頼み（`probe` は測る repo 1 つにも）、読み取りのほかの権限が付いた token は使わずに取り消して止める。切れた token を取り直す時は、App に許された権限も読み直す（App に Checks を後から足すと、起こし直さずに 1 時間の内に効く）。
- `check-app` は Checks の読み取りを認める（公開でない repo の、取り消された訳に要る）。権限は token でなく App を入れた所の物を見る。Actions の読み取りが無い App は失敗にする。App を入れた account も出す。
- GitHub の 401・404 の訳の字を、名乗り方（名乗らない・token・App）で分けた。token の誤りに「App ID か鍵の誤り」と出なくなった。

## 0.1.0

初めの release。

- `actions-stopwatch probe <owner>/<name>` を足した。直近の run をその場で GitHub に聞き、待ちと実行に分けて出す。`--save <file>` で SQLite の DB にも残す。
- DB の表（`repos`・`attempts`・`jobs`・`steps`）を足した。
- `actions-stopwatch check-app` を足した。GitHub App の認証が通るかを確かめる。
- DB の表（`api_calls`・`api_hold`）を足した。GitHub に聞く数の上限を、process をまたいで守る。
- API の server（`actions-stopwatch-server`）を足した。残した run と、測る repo を返す。
- 収集（`actions-stopwatch-collector`）を足した。測る repo の run・試み・job を定期的に GitHub に聞いて残す。DB の表と列が増えた（移行 `0003_fetch`）。API は変わらない。
- `actions-stopwatch repo add`・`repo list`・`repo remove`・`runs` を足した。API の server に頼む。
- 収集の状態（動いている・待っている・止まっている）と訳を残し、API（`GetCollectorState`・`ListCollectorEvents`）と `actions-stopwatch status` で読めるようにした。API の試みに `hitTimeLimit`・`jobsKnown`・`seenAt` を足した。動いている試みの長さは、今までではなく `seenAt` までになった。DB の表と列が増えた（移行 `0004_collector`）。
- container の image（`Containerfile`）と、release の workflow を足した。中で server と収集を起こし、片方だけが落ちたら起こし直す起動役（`actions-stopwatch-launcher`）も足した。
- server は、止める合図から 3 秒たっても終わらない要求を、待たずに切る。
