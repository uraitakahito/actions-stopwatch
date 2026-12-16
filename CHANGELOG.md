# 変えたこと

版ごとに、API と DB の移行が変わったかを書く。

## 出していない物

- workspace・CI・本の骨組みを置いた。
- `actions-stopwatch probe <owner>/<name>` を足した。直近の run をその場で GitHub に聞き、待ちと実行に分けて出す。`--save <file>` で SQLite の DB にも残す。
- DB の表（`repos`・`attempts`・`jobs`・`steps`）を足した。
- `actions-stopwatch check-app` を足した。GitHub App の認証が通るかを確かめる。
- DB の表（`api_calls`・`api_hold`）を足した。GitHub に聞く数の上限を、process をまたいで守る。
- API の server（`actions-stopwatch-server`）を足した。残した run と、測る repo を返す。
- `actions-stopwatch repo add`・`repo list`・`repo remove`・`runs` を足した。API の server に頼む。
