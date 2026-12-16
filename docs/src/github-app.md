# GitHub App を用意する

認証が無いと、GitHub に聞けるのは 1 時間に 60 回までです。測り続けるには、読み取りだけの GitHub App を使います。App の回数は、普段の `gh` の回数とは別に数えられます。

1. GitHub の Settings → Developer settings → GitHub Apps で App を作ります。webhook は無効、Repository permissions は **Actions: Read-only** だけ（Metadata は自動で付く）、入れられる所は **Only on this account** にします。
2. 「Generate a private key」を押し、落ちた `.pem` を、自分だけが読める所に置きます（`chmod 600`）。
3. 「Install App」で、**Only select repositories** を選び、測る repo だけに入れます。

用意できたかを確かめます。

```sh
cargo run -- check-app --app-id <App ID> --app-key-file <.pem の file> <owner>/<name> ...
```

```text
App の認証が通った
残りの回数: 4999 / 5000（12-17 04:06:49 に戻る）
権限: actions:read metadata:read
App を入れた repo: 1
  ○ octo/hello
```

名指した repo に App が入っていなければ `×` を出し、失敗で終わります。Actions と Metadata の読み取りのほかの権限が付いていても、失敗で終わります。鍵と token は表示しません。

**測る repo を後から足す時は、先に App にも足します**（App の設定の「Install App」→ 歯車 → Repository access）。足し忘れると、その repo は `×` になり、測れません。

App ID と鍵の file は、環境変数 `ACTIONS_STOPWATCH_APP_ID`・`ACTIONS_STOPWATCH_APP_KEY_FILE` でも渡せます。

取り消された job が時間の上限（`timeout-minutes`）で切れたかは、job に付いた注記で見分けます。公開の repo では、上の権限だけで注記を読めます。公開でない repo の注記には Checks の読み取りが要り、読めなければ、ただの取り消しとして残ります。
