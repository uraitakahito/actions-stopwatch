# 開発

## 道具

- Rust は `rust-toolchain.toml` のバージョン（rustup が入れる）。
- 本は mdBook（`mdbook build docs`。確かめでは `ci/docs-build.sh` で作り、ERROR・WARN の行が出たら落とす）。本の図は [Archify](https://github.com/tt-a1i/archify) で描く（下の「[本の図を描き直す](#本の図を描き直す)」）。
- 試験は、App の秘密鍵をその場で作るために `openssl`（3 以上）を使う。鍵の file は repo に置かない。
- `ci/check-docs-version.sh` は `python3` を使う（標準の部品だけ）。`ci/gen.sh`・`ci/check-image.sh`・`ci/smoke-image.sh` は `jq` を使う。

## 確かめ

| 確かめ | 命令 | どこで流すか |
|---|---|---|
| 書き方 | `cargo fmt --all --check` | push の前と CI |
| lint | `cargo clippy --locked --all-targets -- -D warnings` | push の前と CI |
| 注の link | `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps` | push の前と CI |
| 試験 | `cargo test --locked` | push の前と CI |
| 生成した server の骨の試験 | `cargo test --locked -p actions_stopwatch_sdk` | CI |
| 生成した呼ぶ側の build | `cargo build --locked -p actions_stopwatch_client` | CI |
| 生成した物が定義と同じか | `ci/gen.sh --check` | CI（job は `model`） |
| 定義が最新の release から壊れていないか | `ci/gen.sh --diff`（その確かめの試験は `ci/test-gen-diff.sh`） | CI（job は `model`） |
| 本 | `ci/docs-build.sh`（`mdbook build docs` で作り、ERROR・WARN の行が出たら落とす。mdbook は `\{{#include …}}` の先が無くても exit 0 で終わるため。`SUMMARY.md` の章の file が無い時は、`docs/book.toml` の `create-missing = false` で mdbook が落ちる） | push の前と CI（job は `docs`） |
| 本の作りの検査の試験 | `ci/test-docs-build.sh`（偽の mdbook で、ERROR・WARN の行と exit を見る）。`--with-mdbook` を付けると、本物の mdbook で、この本の写し（そのまま・include の先が無い・章の file が無い）も作る | 偽の mdbook は CI（job は `test`）。`--with-mdbook` は push の前と CI（job は `docs`） |
| 本の図 | `ci/docs-figures.sh --check`（`docs/src/figures/` の HTML が、元の `docs/figures/` の file の今の中身から描いた物か） | push の前と CI（job は `docs`） |
| 出した release の DB の移行を替えていないか | `ci/check-migrations.sh`（試験は `ci/test-check-migrations.sh`） | push の前と CI |
| tag とバージョン・CHANGELOG が合うか（「次のバージョン」の節が残っていないかも） | `ci/check-release-version.sh <tag>`（試験は `ci/test-check-release-version.sh`） | release（試験は push の前と CI） |
| 文書に書いたバージョンが `Cargo.toml` のバージョンと同じか | `ci/check-docs-version.sh`（試験は `ci/test-check-docs-version.sh`） | push の前と CI |
| 元の image の取り直し | `ci/pull-image.sh [--contexts <file>] <file>`（試験は `ci/test-pull-image.sh`。`Containerfile` の元の image は ECR Public（`public.ecr.aws/docker/library/rust`）から取り、取り元の IP の取りの量の上限（login 無しは IP ごとに月 500 GB。GitHub の runner は IP を分け合うので、待っても直らない）で断られたら、`--contexts` の時は同じ digest を mirror.gcr.io（`mirror.gcr.io/library/rust`）から取り、`docker build --build-context` で `FROM` の名をそれに替える。Rust のバージョンを上げたら、mirror.gcr.io にも同じ digest があるかを `docker buildx imagetools inspect mirror.gcr.io/library/rust:<バージョン>-alpine` で見る） | CI と release |
| 同じ tag の image が無いか | `ci/check-image-absent.sh <image:tag>`（試験は `ci/test-check-image-absent.sh`） | release（試験は push の前と CI） |
| image の中身と、動くか | `ci/check-image.sh <image>`・`ci/smoke-image.sh <image>`（docker の要る Linux だけ。中身は[release を出す](release.md#image-に入る物)） | CI（job は `image`）と release |
| 弱点と license | `cargo deny --workspace check advisories licenses` | CI（PR ごとと週に 1 度） |

push の前に流す物は `.claude/roles/config.jsonc` の `push` の欄に書く。CI の job には、どれも `timeout-minutes` を付ける。

main には、CI の `test`・`model`・`image`・`advisories`・`docs` がみな通らないと merge できない決まり（GitHub の ruleset）がある。job の名を変えるか、PR で飛ぶ workflow にすると、merge が止まる。名を変える時は ruleset も一緒に変える。

job `advisories` の cargo-deny は、release の binary をバージョンと checksum で固定して置く。Dependabot は上げないので、上げる時は `.github/workflows/ci.yml` の `CARGO_DENY_VERSION` と `CARGO_DENY_SHA256` を一緒に替える（checksum は、[cargo-deny の release](https://github.com/EmbarkStudios/cargo-deny/releases) に付いている `…-x86_64-unknown-linux-musl.tar.gz.sha256` の値）。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`actions_stopwatch_core`） | 純粋な計算。DB も network も持たない（待ちと実行の分け方・repo の名の読み・GitHub に聞く間の置き方・収集の状態） |
| `crates/github`（`actions_stopwatch_github`） | GitHub の API の応答の形と、HTTPS で聞く部品 |
| `crates/store`（`actions_stopwatch_store`） | 測った run を残す SQLite の DB（表は `migrations/`。表の図は [DB の ER 図](figures/erd.html)、列の意味は [表ごとの解説](figures/tables.html)）。同じ run でも、再実行した分は別の行に残す。GitHub に送った時刻と、断られた後の待ち、収集の状態も残す |
| `crates/collector`（`actions-stopwatch-collector`） | 測る repo の run・試み・job を、定期的に GitHub に聞いて DB に残す process |
| `crates/server`（`actions-stopwatch-server`） | API の server。DB だけを読み書きし、GitHub には聞かない |
| `crates/launcher`（`actions-stopwatch-launcher`） | container の中で server と収集を起こし、落ちたら起こし直し、止める合図を渡す process |
| `crates/cli`（`actions-stopwatch-cli`） | CLI（`actions-stopwatch`） |
| `crates/actions-stopwatch-sdk`・`crates/actions-stopwatch-client` | 定義から作った server の骨と、呼ぶ側。手で直さない |

計算の試験は、GitHub が実際に返した応答（`crates/github/tests/fixtures/`）でも確かめる。

## API

定義は `model/model/actions-stopwatch.smithy`（Smithy）。変えたら `ci/gen.sh` を流し、作り直した 2 つの crate も一緒に commit する。生成器のバージョン（`model/smithy-build.json`）を変えた時は、先に `ci/gen.sh --lock` で jar の一覧を作り直す。

| 操作 | 道 | 中身 |
|---|---|---|
| `GetHealth` | `GET /healthz` | 動いているかと、server のバージョン・今の時刻 |
| `PutRepo` | `PUT /api/repos/{owner}/{name}` | 測る repo を足す |
| `ListRepos` | `GET /api/repos` | 記録のある repo をみな |
| `RemoveRepo` | `DELETE /api/repos/{owner}/{name}` | 測るのをやめ、その repo の記録もみな消す（戻せない） |
| `ListRuns` | `GET /api/runs` | run の試みを新しい順に |
| `GetRun` | `GET /api/runs/{runId}` | run 1 つの試みをみな。job と step まで |
| `ListRunTimelines` | `GET /api/run-timelines?from=…&to=…` | 期間に重なる試みを、待ちと実行の区間を付けて |
| `GetCollectorState` | `GET /api/collector` | 収集の今の状態と訳、repo ごとの一覧の取れ具合 |
| `ListCollectorEvents` | `GET /api/collector/events` | 収集の状態が変わった所を、新しい順に |

試みには、どこまで分かっているかも付く。`seenAt` は GitHub から最後に受け取った時刻で、終わっていない試みの区間も、ここまでとして数える（今までではないので、ふだんは収集の間（動いている repo は既定 2 分、静かな repo は既定 15 分）ほど遅れる）。収集が止まっていた間の試みは、期間の引き（`ListRunTimelines`）には出続けるので、絵にする側は `seenAt` で切る。`jobsKnown` が `false` なら、区間が空でも job が無いとは限らない。

時刻は RFC 3339。GitHub の `status`・`conclusion` は enum にせず字で返す（GitHub が語を足しても、読む側が壊れない）。

server は環境変数で決める: DB の path は `ACTIONS_STOPWATCH_DB`（必ず渡す）、待ち受ける所は `ACTIONS_STOPWATCH_LISTEN`（既定は `127.0.0.1:8809`）。認証は無いので、`Host` が `127.0.0.1`・`localhost` でない要求と、browser の中のページからの書く要求を断る。

## 収集

`actions-stopwatch-collector` は、server と同じ DB に書く。2 つの process は DB だけでつながる。環境変数で決める。

| 環境変数 | 中身 |
|---|---|
| `ACTIONS_STOPWATCH_DB` | DB の path（必ず渡す） |
| `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE` | GitHub App の番号と、秘密鍵の file。認証が通らなくなると file を読み直すので、鍵は置き替えるだけでよい |
| `ACTIONS_STOPWATCH_TOKEN` | App の代わりに使う token（手元の試し用）。App の 2 つと一緒には渡せない。値を環境変数で渡すので、子の process や container の設定に写りやすい。公開でない repo を測り続けるのには使わず、App を使う |
| `ACTIONS_STOPWATCH_INTERVAL` | 動いている repo（始まりから 1 日の内の試みが、1 時間の内に始まったか終わったか、まだ終わっていない repo）の一覧を聞く間の秒数（10〜3600。既定は 120） |
| `ACTIONS_STOPWATCH_IDLE_INTERVAL` | 静かな repo の一覧を聞く間の秒数（10〜3600。既定は 900。`ACTIONS_STOPWATCH_INTERVAL` より短くできない）。静かな repo の新しい run は、この間ほど遅れて見つかり、その後は動いている repo として聞く |
| `ACTIONS_STOPWATCH_CALLS` | 下の 4 つの窓の回数（既定は `10,40,350,2000`）。測る repo が多く、一覧だけでどれかの窓の半分を越えると、記録に警告が出る（前に動いていた repo と、新しく足した repo を、動いているとして見積もる） |

聞く順は、一覧 → 試み → job → 注記。要求は 1 つずつ送り、何を取り終えたかは DB に残すので、いつ止めても、次に起きた時に続きから取る。

- **一覧**: 前に聞き始めた時より 10 分前まで、ページをたどる。止まっていた間の run も、これで拾う。前と同じかは ETag で聞く。
- **再実行した run**: 一覧では、初めに作られた所に並ぶ。起きた時と 1 時間に 1 度は、1 日前まで遡って見る。間の試みも 1 つずつ聞いて残す。**作られて 1 日を過ぎた run の再実行は、見る範囲に載っていなければ拾えない。**
- **走っている run**: 一覧に載らなくなったら、番号で聞く。
- **取り消された job**: 付いている注記を読み、時間の上限（`timeout-minutes`）で切れた物を分ける。一覧と job の応答では、人が止めた物と見分けられない。判じる文は `crates/core/src/cancel.rs` の 1 か所に置く。見分けられない物と、注記を読む権限が無い物は、ただの取り消しとして扱い、記録に残す。
- **取れない物**: 1 件だけのせいなら、それを後に回し、ほかを先に聞く。GitHub が 1 日断り続けたら（無い・読めない形など）やめる。一覧の中に読めない形の物が混ざっていたら、それだけを飛ばし、記録に残す。届かない・認証が通らない時は、全体を 1 分から 10 分まで、続くほど長く待たせる。収集は終わらない。
- **承認を待つ run**: `action_required` で終わったことになる。承認されると同じ番号の試みのまま動き出すので、終わった試みのうち、これだけは書き替える。
- **名の変わった repo**: 応答の名に合わせて、記録を新しい名に移す。

### 状態

収集は、自分の状態を DB に残す。移り変わりの表は `crates/core/src/collector.rs` にあり、表に無い移り変わりは誤りになる。

| 状態 | いつ | 訳（API の `reason`） |
|---|---|---|
| `running` | 集めている | 無し |
| `waiting` | 送れない。時刻（`resumesAt`）が来れば、自分で続ける | `call_limit`・`retry_after`・`nearly_spent`・`refused`・`github_failing`・`unauthorized` |
| `stopped` | 起きていない | `signal`（止める合図で終わった）・`heartbeat_lost`（合図なしに途絶えた）・`never_started` |

- 自分で決めた窓の待ちは、1 分を越える物だけを `waiting` にする。短い待ちはふだんの間の置き方なので、`running` のまま。
- 合図なしに落ちると、止まったと書く者が居ない。収集は動いている間、時刻を残し続け、それが 5 分途絶えたら、読む側（server）が止まったと見る。落ちてから 5 分までは `running` と出る。
- `running` は、どの repo も取れていることではない。GitHub が 1 つの口だけ断り続ける間（5xx など）も、ほかを聞けるので `running` のまま。repo の `failures` が 0 でなければ、その repo の一覧は取れていない。`failures` は、一覧の要求を送って取れなかった回だけを数える（DB の `api_calls` の印から数える）。token が取れない時など、一覧の要求を送る前に落ちた回は数えず、収集の記録（warn）に残す。その間は収集の状態（`unauthorized`・`github_failing` など）を見る。

## GitHub に聞く間

要求は 1 つずつ送り、送る前に 4 つの窓を全て見る: 既定は 10 秒に 10 回・1 分に 40 回・10 分に 350 回・1 時間に 2000 回（`ACTIONS_STOPWATCH_CALLS` で替えられる。1 時間の 2000 回は、GitHub が App に許す 5000 回の 4 割）。変わっていなかった答え（304）も 1 回と数える。`probe` は認証も DB も無しで動くので、窓を通さない。

GitHub の答えでも待つ。

| 答え | 待つ長さ |
|---|---|
| `Retry-After` を付けて断られた | 言われた秒数 |
| 残りの回数が 100 を切った | 回数が戻る時刻まで |
| 待つ長さを言わずに、聞きすぎだと断られた | 1 分から、続くたびに倍（1 時間まで） |

どの待ちも、今から 1 日を越えない。送った時刻と待ちは DB に残すので、起こし直しても続く。時計が戻されて残した時刻が先になっていたら、今に寄せる（戻った分の時間、止まらないように）。

## 本の図を描き直す

本の図のページは 2 つで、どちらも [Archify](https://github.com/tt-a1i/archify) で描いた HTML を commit した物（本を作る時も CI も、Archify を取りに行かない）。`ci/docs-figures.sh` が、元の `docs/figures/` から `docs/src/figures/` に描く。

| ページ | 元 | 中身 |
|---|---|---|
| [DB の ER 図](figures/erd.html) | `docs/figures/erd.json`（Archify の ERD の JSON。書き方は Archify の `schemas/erd.schema.json`） | 操作できる ERD。表・列・結びのほか、DB の開き方・表ごとの解説への link・結びの種類・決まりを、図の脇の札（`cards`）に書く |
| [表ごとの解説](figures/tables.html) | `docs/figures/tables.archify.md`（Archify の解説のページの下書き。書き方は Archify の `references/explainer-authoring.md`） | 表ごとの列の型と意味・行を足す時と消す時・結ぶ表の小さな図 |

md のページでないので `SUMMARY.md` には載せず、目次の「作る」の終わりの「DB の ER 図」は `docs/sidebar-figures.js`（`docs/book.toml` の `additional-js`）が足す。表ごとの解説は目次に載せず、ERD の札「表ごとの解説」の表の名から、その表の欄へ飛ぶ。札は字だけなので、札の中の `[字](tables.html#<欄>)` を `ci/docs-figures.sh` が描く時に link にする。表ごとの解説の `probe --save` は、[その場で測る](probe.md#probe-save) の `--save` の行へ飛ぶ。解説のページの下書きに書ける外への link は `http(s)` の URL だけなので、公開した本の URL で書く。

1. 表や列を足したら（`crates/store/migrations/` に移行を足したら）、同じ PR で `docs/figures/erd.json` と `docs/figures/tables.archify.md` を直す。移行と図が合うかを見る確かめは無いので、ここは人が見る。
2. Archify を取って置き、`ARCHIFY` にその `bin/archify.mjs` の path を入れて描く（node が要る。Archify のバージョンは `ci/docs-figures.sh` の `ARCHIFY_VERSION` に固めてあり、違うと落ちる）。

   ```sh
   git clone --depth 1 --branch v3.3.5 https://github.com/tt-a1i/archify <置く folder>   # ARCHIFY_VERSION の tag
   node <置く folder>/archify/bin/archify.mjs validate erd docs/figures/erd.json --quality showcase
   ARCHIFY=<置く folder>/archify/bin/archify.mjs ci/docs-figures.sh
   ```

3. 元と HTML を、一緒に commit する。HTML の 2 行目の注の hash が元の今の中身と違うと、`ci/docs-figures.sh --check`（push の前と CI）が落ちる（描き直し忘れ）。

## 鍵と token

App の秘密鍵・JWT・installation token は、`Debug` でも誤りの文でも出ない型（`crates/github/src/auth.rs` の `Secret`・`AppKey`）で持つ。新しい誤りの文や記録を足す時も、この型の外に中身を出さない。試験（`crates/github/tests/app.rs`）が見ている。

installation token は 1 時間で切れるので、切れる 5 分前から取り直す。401 が返ったら捨て、次に聞く時に取り直す。App の入っている所（番号・account・許された権限）は覚えておき、取れなかった後の聞き直しは要求 1 回で済ませる（404 なら聞き直す）。切れた token の取り直しでは、許された権限が増えていないかを見るため、入っている所も聞き直す（1 時間に 1 回）。401 と、App 自身として聞いた答えに付く残りの回数は、測るのに使う回数の残りではないので、待ちの判断に使わない。

token を取る時は、入れた所の答え（`GET /app/installations`）に許された権限のうち、Actions・Checks・Metadata だけを読み取りで頼む（`auth.rs` の `READS`）。`probe --app` は、測る repo 1 つにも絞る。出た token の権限に読み取りのほかの物があれば、持たずに、その token で取り消して（`DELETE /installation/token`）から `Error::NotReadOnly` で止める。`check-app` が App に付いた権限を見るのも、token でなく入れた所の答え。

## 公開でない repo

公開でない repo の名・branch・workflow・job・step の名と run の URL を、公開の所（この repo・本・CI・issue）に出さない。

- 文書の例・試験の fixture・画面の写しは、作り物の名（`octo/hello` など）で書き、作り物の DB から撮る。動いている 8809 番から撮らない。
- 試験は偽の GitHub だけに聞く。本物の鍵と token を repo にも CI の secret にも置かない。
- 実物の公開でない repo での確かめは、開発の会話や PR の外（自分の terminal）でし、PR・commit・課題に写すのは作り物の名にする。

## TLS

TLS は rustls で、暗号の部品に ring、根の証明書に webpki-roots を使う。C の道具（cmake）と、動かす所の証明書の file が要らないため。
