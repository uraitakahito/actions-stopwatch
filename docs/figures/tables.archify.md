# actions-stopwatch の表ごとの解説 {#actions-stopwatch-tables}

actions-stopwatch の DB は SQLite の表 9 個で、**測った run**・**GitHub に聞くための控え**・**収集の状態** の 3 つに分かれる。

- 測る単位は run でなく試み。同じ run でも、再実行した分は `attempts` の別の行になる。
- `repos` → `attempts` → `jobs` → `steps` は外部キーでつながり、親の行を消すと子の行も消える。
- 終わった試みは、終わっていない頃の答えや job の無い答えでは書き替えない。
- 時刻は UNIX 秒の整数。`api_calls` と `api_hold` だけがミリ秒。

@answer scope="crates/store/migrations の 0001 から 0005 と、DB を読み書きする crates/store から読んだ"
@meta locale=ja
@source m-repos title="repos の表" path=crates/store/migrations/0001_init.sql lines=3:9
@source m-listing title="repos に足した一覧の列" path=crates/store/migrations/0003_fetch.sql lines=3:8
@source m-attempts title="attempts の表" path=crates/store/migrations/0001_init.sql lines=11:31
@source m-seen title="attempts に足した列" path=crates/store/migrations/0004_collector.sql lines=21:27
@source m-jobs title="jobs の表" path=crates/store/migrations/0001_init.sql lines=33:48
@source m-cancel title="jobs に足した列" path=crates/store/migrations/0003_fetch.sql lines=10:11
@source m-steps title="steps の表" path=crates/store/migrations/0001_init.sql lines=50:62
@source m-queue title="fetch_queue の表" path=crates/store/migrations/0003_fetch.sql lines=13:33
@source m-calls title="api_calls の表" path=crates/store/migrations/0002_api_calls.sql lines=3:8
@source m-list-calls title="api_calls に足した一覧の印の列" path=crates/store/migrations/0005_list_calls.sql lines=3:13
@source m-hold title="api_hold の表" path=crates/store/migrations/0002_api_calls.sql lines=10:17
@source m-events title="collector_events の表" path=crates/store/migrations/0004_collector.sql lines=3:13
@source m-heartbeat title="collector_heartbeat の表" path=crates/store/migrations/0004_collector.sql lines=15:19
@source store-rs title="試みと job を残す所" path=crates/store/src/lib.rs
@source repos-rs title="測る repo を足す所と消す所" path=crates/store/src/repos.rs
@source listing-rs title="一覧の取り進み" path=crates/store/src/listing.rs
@source queue-rs title="後で聞く物の並び" path=crates/store/src/queue.rs
@source calls-rs title="送った要求と待ち" path=crates/store/src/calls.rs
@source collector-rs title="収集の状態を残す所" path=crates/store/src/collector.rs

## 書く者と読む者 {#writers}

server と収集の 2 つの process が、同じ DB の file を開く。表は、DB を開いた process が新しくする。9 個の表の結びの全体は、本の目次の「DB の ER 図」にある。

| 書く者 | 書く表 | いつ |
| --- | --- | --- |
| 収集 | 9 個の表のどれも | GitHub の答えを受けた時と、送る前・状態が変わった時 |
| server | `repos` | 測る repo を足す時と外す時。外すと、つながる行もみな消える |
| [probe --save](https://uraitakahito.github.io/actions-stopwatch/probe.html#probe-save) | `repos`・`attempts`・`jobs`・`steps` | その場で測った run を残す時 |

## 状態と終わり方の列 {#status}

`attempts`・`jobs`・`steps` の `status` と `conclusion` は、GitHub の語のまま残す。知らない語が来たら `unknown` にする。

| 列 | 型 | 意味 |
| --- | --- | --- |
| `status` | `text` | 今の状態。`queued`・`in_progress`・`completed` など |
| `conclusion` | `text`・空も可 | 終わり方。`success`・`failure`・`cancelled` など。終わっていなければ空 |

## repos: 測る repo {#repos}

repo 1 つが 1 行。測る repo に足した時か、[probe --save](https://uraitakahito.github.io/actions-stopwatch/probe.html#probe-save) で初めて残した時に行ができる。行を消すと、その repo の試み・job・step・後で聞く物もみな消える（`api_calls` の一覧の印は、行を残して repo を空にする）。[](source:m-repos)[](source:m-listing)[](source:repos-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | この DB の中の番号（主キー） |
| `name` | `text` | repo の名（`owner/name`、一意）。大文字と小文字は分けない |
| `recorded_since` | `integer`・空も可 | これより後の run は、みな残っている。空なら、run を残しただけで測っていない repo |
| `listed_at` | `integer`・空も可 | 最後に取り終わった run の一覧の、聞き始めの時刻 |
| `next_list_at` | `integer`・空も可 | 次に一覧を聞く時刻。空なら、すぐ聞く |

一覧が続けて取れなかった数と、その訳は、この表に持たない。`api_calls` の一覧の印から数える（[api_calls](#api-calls)）。

`recorded_since` は足した時刻から始まり、初めの一覧を取り終わると 1 日前に戻る（1 日前の run から集めるため）。GitHub で repo の名が変わると `name` を書き替える。新しい名の行がもう在れば、2 つの行を 1 つに合わせる。[](source:listing-rs)

@erd id=run-model title="測った run の表"
| entity repos | repos |
| entity attempts | attempts |
| entity jobs | jobs |
| entity steps | steps |
| repos.id | integer | pk |
| attempts.run_id | integer | pk |
| attempts.number | integer | pk |
| attempts.repo | integer | fk | repos.id |
| jobs.run_id | integer | pk, fk | attempts.run_id |
| jobs.attempt | integer | pk, fk | attempts.number |
| jobs.id | integer | pk |
| steps.run_id | integer | pk, fk | jobs.run_id |
| steps.attempt | integer | pk, fk | jobs.attempt |
| steps.job | integer | pk, fk | jobs.id |
| steps.number | integer | pk |
| attempts > repos | many:one | repo = id |
| jobs > attempts | many:one | run_id・attempt |
| steps > jobs | many:one | run_id・attempt・job |

## attempts: run の試み {#attempts}

run を再実行するたびに 1 行を足す。終わっていない試みも入り、終わるまで書き替える。主キーは `run_id` と `number` の組。[](source:m-attempts)[](source:m-seen)[](source:store-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `run_id` | `integer` | GitHub の run の id。再実行しても変わらない |
| `number` | `integer` | 試みの番号（1 から） |
| `repo` | `integer` | `repos` の `id` |
| `run_number` | `integer` | workflow ごとの run の通し番号（GitHub の画面の `#376`） |
| `workflow` | `text` | workflow の file（`.github/workflows/ci.yml`） |
| `event` | `text` | run を起こした出来事（`push`・`pull_request` など） |
| `branch` | `text`・空も可 | run の branch |
| `commit_title` | `text`・空も可 | commit の文の 1 行目 |
| `url` | `text` | GitHub の run のページ |
| `started_at` | `integer` | この試みの始まり。再実行した試みの時間も、ここから測る |
| `updated_at` | `integer` | GitHub の側で最後に変わった時刻 |
| `ended_at` | `integer`・空も可 | 試みの終わり。終わっていなければ空 |
| `seen_at` | `integer` | この試みの姿を、GitHub から最後に受け取った時刻 |
| `jobs_known` | `integer` | 今の姿になってから job を聞いていれば 1 |

- GitHub は試みの終わりの時刻を返さないので、`ended_at` には最後に終わった job の時刻を使う。job が無ければ `updated_at` を使う。
- `jobs_known` が 0 なら、`jobs` に行が無くても、job が無いのか、まだ知らないのかは分からない。
- 終わった試みでも `action_required`（承認待ち）の物は、承認されると同じ番号のまま動き出すので書き替える。
- 終わっていない試みを GitHub が 1 日断り続けたら、その行を消す。残すと、ずっと動いているように見えるため。[](source:queue-rs)

## jobs: 試みの job {#jobs}

試みの job 1 つが 1 行。待ちは `created_at` から `started_at` まで、実行は `started_at` から `completed_at` まで。主キーは `run_id`・`attempt`・`id` の組。[](source:m-jobs)[](source:m-cancel)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `run_id`・`attempt` | `integer` | どの試みの job か。`attempts` の `run_id` と `number` |
| `id` | `integer` | GitHub の job の id |
| `name` | `text` | job の名 |
| `created_at` | `integer` | runner を待ち始めた時刻 |
| `started_at` | `integer`・空も可 | 動き始めた時刻。動いていない job には、作られた時刻が入る |
| `completed_at` | `integer`・空も可 | 終わった時刻 |
| `runner` | `text`・空も可 | 付いた runner の名。付かなかった job では空 |
| `cancel_reason` | `text`・空も可 | 取り消された訳。空なら、取り消されていないか、まだ聞いていない |

- `cancel_reason` は、`time_limit`（`timeout-minutes` で切れた）・`other`（人が止めたか、後の run に譲った）・`unclear`（見分けられない）のどれか。
- 訳を聞くのは、取り消しで終わった試みの、取り消された job だけ。[probe --save](https://uraitakahito.github.io/actions-stopwatch/probe.html#probe-save) は訳を聞かない。[](source:queue-rs)
- 再実行した試みには、前の試みから引き継がれた job も並ぶ。数えないのは読む側。

## steps: job の step {#steps}

job の step が 1 行。主キーは `run_id`・`attempt`・`job`・`number` の組。[](source:m-steps)[](source:store-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `run_id`・`attempt`・`job` | `integer` | どの job の step か。`jobs` の `run_id`・`attempt`・`id` |
| `number` | `integer` | job の中の step の番号 |
| `name` | `text` | step の名 |
| `started_at` | `integer`・空も可 | 始まり |
| `completed_at` | `integer`・空も可 | 終わり |

job を受け取るたびに、その job の step をみな入れ替える。答えに step が無ければ、前に残した step を消さない（GitHub は古い run の step を先に消すため）。

## fetch_queue: GitHub に後で聞く物 {#fetch-queue}

一覧だけでは足りない物を 1 件ずつ並べ、収集が順に聞く。取れたら行を消すので、残っている行は、まだ取れていない物かあきらめた物。`kind`・`run_id`・`number`・`job` の組で 1 件。[](source:m-queue)[](source:queue-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | 行の番号（主キー） |
| `repo` | `integer` | `repos` の `id` |
| `kind` | `text` | 聞く物の種類（下の表） |
| `run_id` | `integer` | GitHub の run の id |
| `number` | `integer` | 試みの番号。`run` では 0 |
| `job` | `integer` | job の id。`annotations` のほかは 0 |
| `later` | `integer` | 1 なら、送ってよい数に余りがある時だけ聞く |
| `due_at` | `integer` | これより前には聞かない |
| `state` | `text` | `queued`（番を待つ）・`retrying`（前に聞いてだめだった）・`given_up`（あきらめた） |
| `tries` | `integer` | 続けてだめだった数 |
| `refused_since` | `integer`・空も可 | GitHub が、この物だけを断り続けている初めの時刻 |
| `error` | `text`・空も可 | 取れなかった訳 |

| kind の語 | 聞く物 | 並ぶ時 |
| --- | --- | --- |
| `run` | run のいちばん新しい試み | 終わっていない run が、一覧に出なくなった |
| `attempt` | 番号で名指した試み | 再実行した run の、前の試みを終わりまで見ていない |
| `jobs` | 終わった試みの job | 試みが終わったと分かった |
| `annotations` | 取り消された job の注記 | 試みが取り消しで終わった |

だめだった物は、1 分から、続くたびに倍の間（1 時間まで）を空けて聞き直す。GitHub が 1 日断り続けたらあきらめ、行を `given_up` で残して 2 度と聞かない。`run` だけは行を消し、また要る時に初めから聞く。

@erd id=queue-model title="後で聞く物と結ぶ表"
| entity fetch_queue | fetch_queue |
| entity repos | repos |
| entity attempts | attempts |
| entity jobs | jobs |
| repos.id | integer | pk |
| fetch_queue.repo | integer | fk | repos.id |
| fetch_queue.run_id | integer | uk |
| fetch_queue.number | integer | uk |
| fetch_queue.job | integer | uk |
| attempts.run_id | integer | pk |
| attempts.number | integer | pk |
| jobs.id | integer | pk |
| fetch_queue > repos | many:one | repo = id |
| fetch_queue > attempts | many:one | run_id・number |
| fetch_queue > jobs | many:one | run_id・number・job |

`attempts` と `jobs` への結びは値だけで、外部キーは無い。まだ残していない試みも指すため。

## api_calls: 送った要求 {#api-calls}

収集が GitHub に要求を送る前に 1 行を足す。10 秒・1 分・10 分・1 時間の 4 つの窓で送った数を数え、次に送ってよいかを決める。窓の数えには、いちばん長い窓（1 時間）の中の行だけを使う。[](source:m-calls)[](source:calls-rs)

一覧の回の終わりになった要求（取り終えた最後のページか、取れなかった要求）には、repo と、取れたか・取れなかったかの印を付ける。一覧が続けて取れなかった数は、その repo の最後の「取れた」印より後の「取れなかった」印の数で、訳はいちばん新しい「取れなかった」印の訳。一覧の要求を送らずに落ちた回（token を取れなかった など）は、印を付ける行が無いので数えない。[](source:m-list-calls)[](source:listing-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | 行の番号（主キー）。送った順 |
| `at` | `integer` | 送った時刻（ミリ秒） |
| `repo` | `integer`・空も可 | 一覧の印の repo（`repos.id`）。印の無い行と、repo を外した後は空 |
| `listing` | `text`・空も可 | 一覧の印。`listed`（その回で一覧を取り終えた）・`failed`（その回で一覧が取れなかった）。`repo` が空の行は、印が無いと見る |
| `error` | `text`・空も可 | `failed` の訳 |

印の無い行は、いちばん長い窓（1 時間）より古くなったら、次に送る時に消す。印の行は、取れた回も取れなかった回も残し、一覧が取れた時に、その repo のそれより前で 7 日より古い印の行だけを消す（最後に取れた回と、その後の取れなかった回は、古くても残る）。repo を外すと、印の行の `repo` が空になり、印の無い行と同じく消える。送る前に残すので、送った直後に process が落ちても、数は少なくならない。`probe` はこの窓を通さない。

## api_hold: GitHub の答えで決まった待ち {#api-hold}

GitHub に断られた時と、残りの回数が 100 を切った時に、送らずに待つ終わりを残す。多くても 1 行で、過ぎた待ちは次の答えを受けた時に消す。[](source:m-hold)[](source:calls-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | いつも 1（主キー） |
| `until` | `integer` | この時刻まで送らない（ミリ秒）。今から 1 日を越えない |
| `reason` | `text` | `retry_after`（待つ長さを言われた）・`nearly_spent`（残りの回数が少ない）・`refused`（長さを言わずに断られた） |
| `refusals` | `integer` | 待つ長さを言われずに、続けて断られた数。待ちを倍にしていくのに使う |

## collector_events: 収集の状態が変わった所 {#collector-events}

収集の状態が変わるたびに 1 行を足し、`id` のいちばん大きい行が今の状態。同じ訳で待ちが延びただけなら、行を足さずに `resumes_at` を書き替える。[](source:m-events)[](source:collector-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | 足した順の番号（主キー） |
| `at` | `integer` | 状態が変わった時刻 |
| `state` | `text` | `running`（集めている）・`waiting`（送れずに待つ）・`stopped`（起きていない） |
| `reason` | `text`・空も可 | 待つか止まった訳。`running` では空 |
| `window` | `integer`・空も可 | 使い切った窓の長さ（秒）。訳が `call_limit` の時だけ |
| `resumes_at` | `integer`・空も可 | 待っている時の、また送れるようになる時刻 |

| state の語 | reason の語 | 意味 |
| --- | --- | --- |
| `waiting` | `call_limit` | 4 つの窓のどれかを使い切った。1 分を越える待ちだけを残す |
| `waiting` | `retry_after`・`nearly_spent`・`refused` | GitHub の答えで待つ（`api_hold` の `reason` と同じ語） |
| `waiting` | `github_failing`・`unauthorized` | GitHub に届かない・認証が通らない |
| `stopped` | `signal`・`heartbeat_lost` | 止める合図で終わった・合図の無いまま途絶えた |

## collector_heartbeat: 収集が最後に動いていた時刻 {#collector-heartbeat}

収集が動いている間、1 行だけを書き替え続ける。合図なしに落ちると、止まったと書く者が居ないので、この時刻で見分ける。[](source:m-heartbeat)[](source:collector-rs)

| 列 | 型 | 意味 |
| --- | --- | --- |
| `id` | `integer` | いつも 1（主キー） |
| `at` | `integer` | 収集が最後に動いていた時刻 |

5 分途絶えたら、server は収集が止まったと見て返す。`collector_events` に `heartbeat_lost` の行が入るのは、収集が次に動いた時。
