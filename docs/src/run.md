# 動かす

Apple Container（`container` CLI）で、release の image を動かします。1 つの container の中で、API の server と収集の 2 つが動きます。host（動かす環境）の `127.0.0.1` だけに出し、LAN にもインターネットにも開きません。CLI（`actions-stopwatch`）は image に入れず、使う環境に入れます（下の「CLI を入れる」）。

> [!WARNING]
> container を起こす・止める・バージョンを上げる・消すのと、data の volume（`actions-stopwatch-data-v1`）に触るのは、**決まった担当だけ**がします。repo の `.claude/roles/config.jsonc` の環境 `actions-stopwatch` に当たる命令は、ほかの担当には断られます。
>
> 止めている間は run が記録されず、API を読む側の画面でも CI が出なくなります。止まっていた間の run は、起こした後に GitHub から取り直します。

| 物 | 値 |
|---|---|
| image | `ghcr.io/uraitakahito/actions-stopwatch:v<version>`（[release](https://github.com/uraitakahito/actions-stopwatch/releases) に digest がある。arm64） |
| container | `actions-stopwatch.box`（`127.0.0.1:8809` → 中の 8809。メモリは 512 MiB、CPU は 1） |
| URL | host の CLI と、host で API を呼ぶ側からは `http://127.0.0.1:8809/`。同じ network の container からは `http://actions-stopwatch.box:8809/` に `Host: 127.0.0.1` を付けて |
| DB | 名前つきの volume `actions-stopwatch-data-v1`（中の `/data/actions-stopwatch.db`） |
| 秘密鍵 | GitHub App の `.pem` を置いた host の folder を、読み取り専用で `/keys` に付ける。image にも volume にも入れない |
| 設定 | `ACTIONS_STOPWATCH_APP_ID`（App ID）と `ACTIONS_STOPWATCH_APP_KEY_FILE`（中の `.pem` の path）を渡す。ほかは image の既定のままでよい（一覧は[開発](development.md)の「収集」） |

## container の名前と DNS

- Apple Container は、名前の `.` の後ろ（`box`）を DNS の domain として、同じ network（`default`）の container に名前で答えます。IP アドレスは起こし直すと替わりうるので、名前で引きます。
- domain `box` が host に在るかは `container system dns list` で見ます。無ければ、`sudo container system dns create box` で作ります。

server が受けるのは、`Host` が `127.0.0.1`・`localhost` の要求だけです（ほかは 403）。browser で開いたほかのページに読ませない・書かせないためです。同じ network の container から読む側は、`Host: 127.0.0.1` に付け替えて送ります。`Origin` の付いた書く要求も 403 です。

同じ network の container は、この道で、測った run をみな読めます。公開でない repo を測るなら、その repo の名・branch・job の名と run の URL も読めるので、信じない container をこの network に置きません。

## 初めて起こす

先に [GitHub App](github-app.md) を用意し、`.pem` だけを置いた folder を作ります（folder ごと container に見えるので、ほかの物を置きません）。

```sh
container system dns list                    # domain box が出るか
container image pull ghcr.io/uraitakahito/actions-stopwatch:v0.2.0
container image inspect ghcr.io/uraitakahito/actions-stopwatch:v0.2.0 | grep -o '"digest" *: *"sha256:[0-9a-f]*"'   # release の digest がこの中にあるか
container volume create actions-stopwatch-data-v1
container run -d --name actions-stopwatch.box -p 127.0.0.1:8809:8809 \
  -v actions-stopwatch-data-v1:/data -v "<鍵の folder>:/keys:ro" \
  -e ACTIONS_STOPWATCH_APP_ID=<App ID> -e ACTIONS_STOPWATCH_APP_KEY_FILE=/keys/<.pem の file の名> \
  -m 512M -c 1 ghcr.io/uraitakahito/actions-stopwatch:v0.2.0
```

- `container image list` に出る digest は、Apple Container が付ける別の値です。release の digest は、`container image inspect` の `variants` の中に出ます。
- `container volume create` は初めての時だけです。
- 起きる時に、まだ当てていない移行の SQL（`crates/store/migrations/`）を DB に当てます。
- 起こした後、測る repo を CLI で足します（[`repo add`](cli.md#測る-repo-を決める)）。先に App にも足しておきます。

> [!WARNING]
> `-p` には必ず `127.0.0.1:` を書きます。`-p 8809:8809` と書くと LAN に開きます。

## 止める・起こし直す

```sh
container stop actions-stopwatch.box
container start actions-stopwatch.box
```

- 止める合図（SIGTERM）は、server と収集の両方に渡ります。受けている要求と、書きかけの記録を終えてから止まります（4 秒たっても終わらなければ落とします）。
- server か収集の片方だけが落ちた時は、container の中で 1 秒後に起こし直します。続けて落ちる間は、60 秒まで間を空けます。
- host を起こし直すと止まったままになります。`container system start` の後に `container start actions-stopwatch.box` を打ち、「確かめる」をします。

## 確かめる

1. `container list` で `actions-stopwatch.box` が `running`。
2. `curl -s http://127.0.0.1:8809/healthz` が `{"status":"ok","version":"<version>","now":"…"}` を返す（`version` が起こしたバージョン）。
3. `lsof -nP -iTCP:8809 -sTCP:LISTEN` が `127.0.0.1:8809` だけを出す（`*:` で始まる行があれば LAN に開いている）。
4. `actions-stopwatch status` が「収集は動いている」と出し、測る repo の一覧の時刻が新しい。server が答えていても、収集は止まっていることがある（「止まっている」「認証が通らない」など、訳が出る）。
5. 訳が分からなければ `container logs actions-stopwatch.box` を見る。鍵と token は記録に出ない。測る repo の名は出るので、公開でない repo を測るなら、記録を写して公開の所に貼らない。

## CLI を入れる

使う環境で、この repo の clone の一番上で、出したバージョンの tag にして入れます。

```sh
git switch --detach v<version>
cargo install --path crates/cli --locked
actions-stopwatch status
```

入るのは `~/.cargo/bin/actions-stopwatch` です。Rust は `rust-toolchain.toml` のバージョンを使います。バージョンを上げた時は、新しい tag で打ち直します。

## 鍵を替える

`.pem` を同じ名で置き替えるだけです。前の鍵が GitHub で消されると認証が通らなくなり、収集が鍵の file を読み直して続けます。

## DB を写して残す

**バージョンを上げる前と、volume に触る前**に取ります。止めてから、volume を別の container に付けて写します（volume は、動いている container と同時には付けられません）。

**写しの folder は、毎回新しく作ります**（日付とバージョンの名など）。前の写しが残る folder に重ねると、前の `-wal` が混ざり、戻した時に DB が壊れます。写しがもう在る folder なら、下の命令は写さずに落ちます。

```sh
container stop actions-stopwatch.box
container run --rm -v actions-stopwatch-data-v1:/data -v "<写しの folder>:/out" public.ecr.aws/docker/library/rust:1.100.0-alpine sh -c 'test ! -e /out/actions-stopwatch.db && cp /data/actions-stopwatch.db* /out/'
container start actions-stopwatch.box
```

動かす image は空で `cp` も無いので、写す時だけ、shell のある image を借ります。写しには測った run がみな入るので、この repo にも CI にも置きません。

## バージョンを上げる

1. [CHANGELOG.md](https://github.com/uraitakahito/actions-stopwatch/blob/main/CHANGELOG.md) で、API と移行の SQL が変わるかを見る。移行が足されたバージョンは、起こした後に前のバージョンへ戻せない（前のバージョンは、知らない移行の当たった DB を開かない）。
2. 新しいバージョンの image を pull し、digest を release の値と見比べる（「初めて起こす」の命令）。
3. 「DB を写して残す」をする。
4. 止めて container を消し、新しいバージョンで起こす。volume はそのまま付くので、data は残る。

   ```sh
   container stop actions-stopwatch.box
   container rm actions-stopwatch.box
   ```

   続けて、「初めて起こす」の `container run` を新しいバージョンで打つ。
5. 「確かめる」をする。駄目なら、止めて消し、前のバージョンで起こす（移行が足されていたら、3 の写しを戻してから）。
6. 古い image を `container image delete` で消し、CLI も入れ直す。

## 写しを戻す

```sh
container stop actions-stopwatch.box
container run --rm -v actions-stopwatch-data-v1:/data -v "<写しの folder>:/in:ro" public.ecr.aws/docker/library/rust:1.100.0-alpine sh -c 'test -s /in/actions-stopwatch.db && rm -f /data/actions-stopwatch.db* && cp /in/actions-stopwatch.db* /data/'
container start actions-stopwatch.box
```

起こしたら「確かめる」をします。写した後の run は、GitHub から取り直します。

## volume を消す

> [!CAUTION]
> `container volume delete actions-stopwatch-data-v1` は、**測った run をみな消します**。測る repo の一覧も消えます。repo を足し直しても、取り直すのは足す 1 日前より後に始まった run だけで、それより前の記録は、取っておいた写しからしか戻せません。
