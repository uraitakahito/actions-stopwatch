# 変えたこと

版ごとに、API と DB の移行が変わったかを書く。

## 出していない物

- workspace・CI・本の骨組みを置いた。
- `actions-stopwatch probe <owner>/<name>` を足した。直近の run をその場で GitHub に聞き、待ちと実行に分けて出す。`--save <file>` で SQLite の DB にも残す。
- DB の表（`repos`・`attempts`・`jobs`・`steps`）を足した。
