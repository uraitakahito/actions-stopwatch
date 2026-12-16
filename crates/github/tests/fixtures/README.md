# 試験の材料

GitHub の API が実際に返した応答から、使う欄だけを抜き出した物（公開の repo の run）。`run` は `GET /repos/{repo}/actions/runs/{id}/attempts/{n}`、`jobs` は同じ path の `/jobs` の応答。

| file | 何が起きた run か |
|---|---|
| `runner-lost-attempt-{1,2,3}` | job `cli` に runner が付かず、15 分で 2 度取り消された。3 度目は 5 分待って動いた。ほかの job は 1 度目の物が引き継がれている |
| `rerun-failed-attempt-{1,2,3}` | job `web` が落ち、落ちた job だけを 2 度流し直した |
| `needs-skipped-attempt-{1,2}` | 初めの job に runner が付かずに取り消され、`needs` で待っていた job（`push`・`docs`）が飛ばされた |
