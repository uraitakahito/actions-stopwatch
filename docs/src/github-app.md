# GitHub App を用意する

認証が無いと、GitHub に聞けるのは 1 時間に 60 回までで、公開の repo しか読めません。測り続ける時と、公開でない repo を測る時は、読み取りだけの GitHub App を使います（[`probe --app`](probe.md#公開でない-repo-を測る) も同じ App を使います）。App の回数は 1 時間に 5000 回で、普段の `gh` の回数とは別に数えられます。

1. GitHub の Settings → Developer settings → GitHub Apps で App を作ります。webhook は無効、Repository permissions は **Actions: Read-only**（Metadata は自動で付く）と、公開でない repo を測るなら **Checks: Read-only**、入れられる所は **Only on this account** にします。App で測れるのは、App を作った account の repo だけです（組織の repo は測れません）。
2. 「Generate a private key」を押し、落ちた `.pem` を、自分だけが読める所に置きます（`chmod 600`）。
3. 「Install App」で、**Only select repositories** を選び、測る repo だけに入れます。

用意できたかを確かめます。

```sh
cargo run -- check-app --app-id <App ID> --app-key-file <.pem の file> <owner>/<name> ...
```

```text
App の認証が通った
残りの回数: 4999 / 5000（12-17 04:06:49 に戻る）
権限: actions:read checks:read metadata:read
App を入れた account: octo
App を入れた repo: 1
  ○ octo/hello
```

名指した repo に App が入っていなければ `×` を出し、失敗で終わります（App を入れた account の外の repo には、訳も添えます）。Actions・Checks・Metadata の読み取りのほかの権限が付いていても、Actions の読み取りが無くても、失敗で終わります。Checks の読み取りが無い時は、その旨を出します（失敗にはしません）。鍵と token は表示しません。

**測る repo を後から足す時は、先に App にも足します**（App の設定の「Install App」→ 歯車 → Repository access）。足し忘れると、その repo は `×` になり、測れません。

App ID と鍵の file は、環境変数 `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE` でも渡せます。

取り消された job が時間の上限（`timeout-minutes`）で切れたかは、job に付いた注記で見分けます。公開の repo では、Actions の読み取りだけで注記を読めます。公開でない repo の注記には Checks の読み取りが要り、読めなければ、ただの取り消しとして残ります（run と job は測れます）。

## 公開でない repo を測る

1. 作った App に Checks を足していなければ、App の設定の Permissions & events → Repository permissions で **Checks: Read-only** を足して保存し、Settings → Applications → Installed GitHub Apps → その App で、権限の更新を承認します（承認するまで、足した権限は効きません）。動いている収集には、次に token を取り直す時（1 時間の内）から効きます。それまでに取り消された job は、ただの取り消しとして残ります。
2. 「Install App」→ 歯車 → Repository access に、測る repo を足します。
3. `check-app <owner>/<name>` で `○` と `checks:read` を見ます。
4. 測り続けるなら [`repo add`](cli.md#測る-repo-を決める)、その場で測るなら [`probe --app`](probe.md#公開でない-repo-を測る)。

収集と `probe --app` は、GitHub から token を取るたびに、読み取り（Actions・Checks・Metadata のうち App に許された物）だけを頼みます（`probe` は、測る repo 1 つにも絞ります）。GitHub が読み取りのほかの権限の付いた token を出したら、使わずに取り消して止めます。
