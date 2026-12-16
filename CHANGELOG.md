# 変えたこと

版ごとに、API と DB の移行が変わったかを書く。

## 出していない物

- workspace・CI・本の骨組みを置いた。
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
