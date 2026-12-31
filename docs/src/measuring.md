# 測り方

GitHub の API から run・job・step の時刻と状態を読み、引き算で長さを出します。

## GitHub から読む物

API の path は、どれも `https://api.github.com/repos/{owner}/{repo}` の後に続く部分です。たとえば、この repo の run の一覧は次の URL で、公開の repo なのでブラウザで開けます。

<https://api.github.com/repos/uraitakahito/actions-stopwatch/actions/runs>

path や repo の名が違う時のほか、private の repo を認証なしで開いた時にも、404（Not Found）が返ります。

| 読む物と API | 使う項目 | 何に使うか |
|---|---|---|
| **run の一覧**<br>`/actions/runs` | `id`・`run_attempt`・`status`・`conclusion`・`run_started_at` | どの run の、何回目の実行を測るかを決める。`run_started_at` を試みの始まりとする |
| **試み 1 つ**<br>`/actions/runs/{id}/attempts/{n}` | 一覧と同じ | 一覧に出ない、前の試みを読む |
| **run 1 つ**（収集だけ）<br>`/actions/runs/{id}` | 一覧と同じ | 終わる前に一覧に載らなくなった run の続きを読む |
| **job と step**<br>`/actions/runs/{id}/attempts/{n}/jobs` | job の `created_at`・`started_at`・`completed_at`・`status`・`conclusion`・`runner_name`・`run_attempt`<br>step（`steps`）の `started_at`・`completed_at`・`status`・`conclusion` | 時刻から、待ちと実行の長さを出す。ほかの項目で、数えない job を見分ける。最後に終わった job の `completed_at` を試みの終わりとする |
| **job の注記**（収集だけ）<br>`/check-runs/{job の id}/annotations` | `message` | 取り消された job が、時間の上限（`timeout-minutes`）で切れた物かを見分ける |

- 「収集だけ」の物は、[測り続ける収集](cli.md)が読み、[その場で測る `probe`](probe.md) は読みません。
- job は、`probe` ではその場で、収集では試みが終わってから読みます。
- workflow・branch・job・step の名なども同じ応答から読みますが、表示に使うだけで、長さの計算には使いません。

## 待ちと実行

job ごとに、上の「job と step」の応答にある 3 つの時刻から分けます。

| 区間 | 始まり | 終わり |
|---|---|---|
| runner 待ち | `created_at` | `started_at` |
| 実行 | `started_at` | `completed_at` |

`needs` で前の job を待つ job は、前の job が終わった時に作られます（`created_at` がその時刻になる）。前の job を待った時間は、runner 待ちに入りません。

終わっていない job は、測った時刻までを数えます。

### 計算の例

GitHub が実際に返した job 1 つの応答です（step と、名のほかの計算に使わない項目は省いています）。

```json
{
  "name": "cli",
  "run_attempt": 3,
  "status": "completed",
  "conclusion": "success",
  "created_at": "2026-12-10T18:55:17Z",
  "started_at": "2026-12-10T19:00:21Z",
  "completed_at": "2026-12-10T19:02:07Z",
  "runner_name": "GitHub Actions 1000048525"
}
```

`status` が `completed` で `runner_name` に名があるので、runner の上で動いて終わった job です。`completed_at` が `created_at` より後なので、前の試みから引き継がれた物でもありません。3 つの時刻をそのまま引きます。

| 区間 | 引き算 | 長さ（分:秒） |
|---|---|---|
| runner 待ち | `started_at` 19:00:21 − `created_at` 18:55:17 | 5:04 |
| 実行 | `completed_at` 19:02:07 − `started_at` 19:00:21 | 1:46 |

`probe` は、この job を次のように出します。

```text
  待ち    5:04  実行    1:46  cli
```

## 時刻どおりに読むと間違える物

- **runner が付かないまま取り消された job**: `started_at` に、作られた時刻が入っています。そのまま引くと「待ち 0 分・実行 15 分」になるので、取り消しで終わって runner の名（`runner_name`）が無い job は、全部を runner 待ちと数えます。
- **再実行した run**: GitHub の run の一覧には、いちばん新しい試みしか出ません。前の試みも聞いて、再実行した分は別に測ります。試みの始まりは、run が作られた時刻ではなく `run_started_at` です。
- **引き継がれた job**: 落ちた job だけを再実行すると、通っていた job が新しい試みにも並びます。`completed_at` が `created_at` より後でない物がそれで、その試みでは動いていないので数えません。
- **飛ばされた job**: 数えません。
- **取り消しのほかの形で終わり、runner の名が無い job**（承認を断られた job など）: 動いていないので数えません。
- **step の無い job**: 数か月前の run では、動いて終わった job でも、GitHub が step を 1 つも返さないことがあります。動いたかは、step の数でなく runner の名で見分けます。
- **動いている途中で取り消された job の step**: GitHub は、その時の step を「動いている」のまま残します。job の終わりまでと数えます。

## 分けられない物

`concurrency` の順番待ちと、環境の承認待ちの間は、数えません。ただし、その後で動いた job の `created_at` が順番待ちの前なら、終わった後の記録からは runner 待ちと見分けられず、待ちに入ります。その間に取り消された job も、同じ訳で待ちに入ります。
