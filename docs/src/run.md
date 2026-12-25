# 動かす

release の image を、container を動かす道具で動かします。Docker でも Apple Container（`container` CLI）でも動きます。1 つの container の中で、API の server と収集の 2 つが動きます。host（動かす環境）の `127.0.0.1` だけに出し、LAN にもインターネットにも開きません。CLI（`actions-stopwatch`）は image に入れず、使う環境に入れます（下の「CLI を入れる」）。

> [!WARNING]
> container を起こす・止める・バージョンを上げる・消すのと、data の volume（`actions-stopwatch-data-v1`）に触るのは、**決まった担当だけ**がします。repo の `.claude/roles/config.jsonc` の環境 `actions-stopwatch` に当たる命令は、ほかの担当には断られます。
>
> 止めている間は run が記録されず、API を読む側の画面でも CI が出なくなります。止まっていた間の run は、起こした後に GitHub から取り直します。
>
> 環境 `actions-stopwatch` は Apple Container で動いています。触る時は、下の命令の先頭の `docker` を `container` に替えて打ちます。

## 道具ごとの違い

下の命令は Docker の形で書いています。**Apple Container では、先頭の `docker` を `container` に替えます。** 替えるだけでは済まない所は、次の 5 つです。

| すること | Docker | Apple Container |
|---|---|---|
| release の digest と見比べる | `docker image inspect` の `RepoDigests` | `container image inspect` の `variants`（「初めて起こす」） |
| 動いている container の一覧 | `docker ps` | `container list` |
| ほかの container から名前で読む | network を作って、両方をつなぐ | DNS の domain を作る（「container の名前と DNS」） |
| host を起こし直した後 | Docker を起こしてから `docker start` | `container system start` を打ってから `container start` |
| volume を 2 つの container に同時に付ける | できる（写す時は、それでも止める） | できない |

ほかの道具（Podman など）では確かめていません。

## 動かす物

| 物 | 値 |
|---|---|
| image | `ghcr.io/uraitakahito/actions-stopwatch:v<version>`（[release](https://github.com/uraitakahito/actions-stopwatch/releases) に digest がある。CPU は arm64 だけで、amd64 の image は出していない） |
| container | `actions-stopwatch.box`（`127.0.0.1:8809` → 中の 8809。メモリは 512 MiB、CPU は 1） |
| URL | host の CLI と、host で API を呼ぶ側からは `http://127.0.0.1:8809/`。同じ network の container からは `http://actions-stopwatch.box:8809/` に `Host: 127.0.0.1` を付けて（下の「container の名前と DNS」） |
| DB | 名前つきの volume `actions-stopwatch-data-v1`（中の `/data/actions-stopwatch.db`） |
| 秘密鍵 | GitHub App の `.pem` を置いた host の folder を、読み取り専用で `/keys` に付ける。image にも volume にも入れない |
| 設定 | `ACTIONS_STOPWATCH_APP_ID`（App ID）と `ACTIONS_STOPWATCH_APP_KEY_FILE`（中の `.pem` の path）を渡す。ほかは image の既定のままでよい（一覧は[開発](development.md)の「収集」） |

## container の名前と DNS

host の CLI からだけ読むなら、この節の用意は要りません。ほかの container から API を読む時は、同じ network につなぎ、名前（`actions-stopwatch.box`）で引きます。IP アドレスは起こし直すと替わりうるためです。

**Docker**: 既定の network（`bridge`）では、名前で引けません。network を作り、起こした後の `actions-stopwatch.box` をつなぎます。読む側の container も、同じ network につなぎます（`docker run` の `--network actions-stopwatch` か、同じ `docker network connect`）。止めて起こし直してもつながったままですが、container を消して作り直した時は、`docker network connect` を打ち直します。

```sh
docker network create actions-stopwatch      # 初めての時だけ
docker network connect actions-stopwatch actions-stopwatch.box
```

**Apple Container**: 名前の `.` の後ろ（`box`）を DNS の domain として、同じ network（`default`）の container に名前で答えます。domain `box` が無ければ、起こす前に作ります。

```sh
container system dns list                    # domain box が出るか
sudo container system dns create box         # 出なければ作る
```

server が受けるのは、`Host` が `127.0.0.1`・`localhost` の要求だけです（ほかは 403）。browser で開いたほかのページに読ませない・書かせないためです。同じ network の container から読む側は、`Host: 127.0.0.1` に付け替えて送ります。`Origin` の付いた書く要求も 403 です。

同じ network の container は、この道で、測った run をみな読めます。公開でない repo を測るなら、その repo の名・branch・job の名と run の URL も読めるので、信じない container をこの network に置きません。

## 初めて起こす

先に [GitHub App](github-app.md) を用意し、`.pem` だけを置いた folder を作ります（folder ごと container に見えるので、ほかの物を置きません）。

```sh
docker image pull ghcr.io/uraitakahito/actions-stopwatch:v0.2.0
docker image inspect --format '{{json .RepoDigests}}' ghcr.io/uraitakahito/actions-stopwatch:v0.2.0   # release の digest と同じか（Apple Container は下の命令）
docker volume create actions-stopwatch-data-v1
docker run -d --name actions-stopwatch.box -p 127.0.0.1:8809:8809 \
  -v actions-stopwatch-data-v1:/data -v "<鍵の folder>:/keys:ro" \
  -e ACTIONS_STOPWATCH_APP_ID=<App ID> -e ACTIONS_STOPWATCH_APP_KEY_FILE=/keys/<.pem の file の名> \
  -m 512M --cpus 1 ghcr.io/uraitakahito/actions-stopwatch:v0.2.0
```

Apple Container では、digest は次の命令で見ます。`container image list` に出る digest は、Apple Container が付ける別の値です。release の digest は、`container image inspect` の `variants` の中に出ます。

```sh
container image inspect ghcr.io/uraitakahito/actions-stopwatch:v0.2.0 | grep -o '"digest" *: *"sha256:[0-9a-f]*"'   # release の digest がこの中にあるか
```

- volume を作るのは初めての時だけです。
- 起きる時に、まだ当てていない移行の SQL（`crates/store/migrations/`）を DB に当てます。
- 起こした後、測る repo を CLI で足します（[`repo add`](cli.md#測る-repo-を決める)）。先に App にも足しておきます。

> [!WARNING]
> `-p` には必ず `127.0.0.1:` を書きます。`-p 8809:8809` と書くと LAN に開きます。
>
> 28.0.0 より前の Docker Engine では、`127.0.0.1:` を書いても、同じ LAN の機械から届くことがあります（[Docker の文書](https://docs.docker.com/engine/network/port-publishing/)）。28.0.0 以後を使います。

## 止める・起こし直す

```sh
docker stop actions-stopwatch.box
docker start actions-stopwatch.box
```

- 止める合図（SIGTERM）は、server と収集の両方に渡ります。受けている要求と、書きかけの記録を終えてから止まります（4 秒たっても終わらなければ落とします）。
- server か収集の片方だけが落ちた時は、container の中で 1 秒後に起こし直します。続けて落ちる間は、60 秒まで間を空けます。
- host を起こし直すと止まったままになります。Docker を起こし（Apple Container なら `container system start` を打ち）、`docker start actions-stopwatch.box` を打って、「確かめる」をします。

## 確かめる

1. `docker ps`（Apple Container なら `container list`）に `actions-stopwatch.box` が出る。
2. `curl -s http://127.0.0.1:8809/healthz` が `{"status":"ok","version":"<version>","now":"…"}` を返す（`version` が起こしたバージョン）。
3. `lsof -nP -iTCP:8809 -sTCP:LISTEN` が `127.0.0.1:8809` だけを出す（`*:` で始まる行があれば LAN に開いている）。Linux の Docker では、頭に `sudo` を付ける（付けないと何も出ない）。
4. `actions-stopwatch status` が「収集は動いている」と出し、測る repo の一覧の時刻が新しい。server が答えていても、収集は止まっていることがある（「止まっている」「認証が通らない」など、訳が出る）。
5. ほかの container から名 `actions-stopwatch.box` が引ける（Apple Container で、ほかの container から API を読む時だけ）。起こし直した後は、host の port が戻っても、DNS が新しい IP を答えるまで 1 分を超えることがある（2026-12-25 に artifact-shelf を 2.2.0 に上げた時は約 76 秒。その間、lightboard から artifact-shelf の名が引けず、lightboard の `/api/pages` が 503 だった）。下の 2 行目が、`container list` に出る `actions-stopwatch.box` の IP を返せば引けた。何も返らない・前の IP が返る間は、10 秒ほど置いて打ち直す。3 分を過ぎても返らなければ、`container system dns list` に `box` が在るかを見る。在るのに返らなければ、名で呼ぶ側がつながるかを見て、つながらなければ落ちとして扱う（roster を使う host では `roster ask tpm` で知らせる）。

   ```sh
   container network inspect default | grep ipv4Gateway   # DNS の番地（status.ipv4Gateway）
   dig +short @<dns-address> actions-stopwatch.box
   ```

6. 訳が分からなければ `docker logs actions-stopwatch.box` を見る。鍵と token は記録に出ない。測る repo の名は出るので、公開でない repo を測るなら、記録を写して公開の所に貼らない。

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

**バージョンを上げる前と、volume に触る前**に取ります。止めてから、volume を別の container に付けて写します。Docker は、動いている container の volume もほかの container に付けられますが、書いている途中の DB を写すと壊れた写しになりうるので、止めます。Apple Container は、動いている container と同時には付けられません。

**写しの folder は、毎回新しく作ります**（日付とバージョンの名など）。前の写しが残る folder に重ねると、前の `-wal` が混ざり、戻した時に DB が壊れます。写しがもう在る folder なら、下の命令は写さずに落ちます。

```sh
docker stop actions-stopwatch.box
docker run --rm -v actions-stopwatch-data-v1:/data -v "<写しの folder>:/out" public.ecr.aws/docker/library/rust:1.100.0-alpine sh -c 'test ! -e /out/actions-stopwatch.db && cp /data/actions-stopwatch.db* /out/'
docker start actions-stopwatch.box
```

動かす image は空で `cp` も無いので、写す時だけ、shell のある image を借ります。写しには測った run がみな入るので、この repo にも CI にも置きません。

## バージョンを上げる

1. [CHANGELOG.md](https://github.com/uraitakahito/actions-stopwatch/blob/main/CHANGELOG.md) で、API と移行の SQL が変わるかを見る。移行が足されたバージョンは、起こした後に前のバージョンへ戻せない（前のバージョンは、知らない移行の当たった DB を開かない）。
2. 新しいバージョンの image を pull し、digest を release の値と見比べる（「初めて起こす」の命令）。
3. 「DB を写して残す」をする。
4. 止めて container を消し、新しいバージョンで起こす。volume はそのまま付くので、data は残る。

   ```sh
   docker stop actions-stopwatch.box
   docker rm actions-stopwatch.box
   ```

   続けて、「初めて起こす」の `docker run` を新しいバージョンで打つ。Docker で network につないでいたなら、`docker network connect` も打ち直す。
5. 「確かめる」をする。駄目なら、止めて消し、前のバージョンで起こす（移行が足されていたら、3 の写しを戻してから）。
6. 古い image を `docker image rm` で消し、CLI も入れ直す。

## 写しを戻す

```sh
docker stop actions-stopwatch.box
docker run --rm -v actions-stopwatch-data-v1:/data -v "<写しの folder>:/in:ro" public.ecr.aws/docker/library/rust:1.100.0-alpine sh -c 'test -s /in/actions-stopwatch.db && rm -f /data/actions-stopwatch.db* && cp /in/actions-stopwatch.db* /data/'
docker start actions-stopwatch.box
```

起こしたら「確かめる」をします。写した後の run は、GitHub から取り直します。

## volume を消す

> [!CAUTION]
> `docker volume rm actions-stopwatch-data-v1` は、**測った run をみな消します**。測る repo の一覧も消えます。repo を足し直しても、取り直すのは足す 1 日前より後に始まった run だけで、それより前の記録は、取っておいた写しからしか戻せません。
