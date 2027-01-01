# release を出す

image は public で、だれでも取って中を見られます。**出すのは release の workflow（`.github/workflows/release.yml`）だけ**で、手元から `push` しません（手元の build には、commit していない file と、自分の home の path が入りうるため）。CLI は image に入れず、release に file も付けません。

1. `Cargo.toml` の `[workspace.package]` の `version` を上げ、`CHANGELOG.md` の「次のバージョン（まだ出していない）」の節の見出しを `## <version>` に替える（節が無ければ `## <version>` の節を足す）PR を merge する。節の頭には、バージョン全体で API と DB の移行が変わったかを書く。`README.md`・[動かす](run.md) に書いたバージョンも一緒に替える（忘れると、CI と push の前の確かめの `ci/check-docs-version.sh` が落ちる。`v<version>` のような置き字は見ない）。
2. main のその commit に `git tag v<version>` を打ち、tag の commit が origin の main に在るのを確かめてから push する。
3. job `check`（書き込みの権限が無い）が、tag と `Cargo.toml`・CHANGELOG.md が合い、CHANGELOG.md に「次のバージョン」の節が残っていないか（`ci/check-release-version.sh`）・tag が main の上にあるか・image の中身（下の「image に入る物」）・動くか（`ci/smoke-image.sh`）を見る。**1 つでも落ちれば、image は出ない。**
4. job `push` が、確かめたその image を、作り直さずに `ghcr.io/uraitakahito/actions-stopwatch:v<version>` に置き、release に digest と中身の一覧を書く。置くのは、同じ tag が ghcr.io に無いと確かに分かった時だけ（`ci/check-image-absent.sh`）。もうあれば止め、あるか無いかを聞けない時も、3 度聞いてから何も置かずに止める。
5. job `docs` が、tag の commit の本を GitHub Pages に出す。`docs / deploy` が skipped でなく通ったことと、[動かす](run.md) が新しいバージョンを指すことを見る。
6. 動かしている物を新しいバージョンにする（初めてなら[初めて起こす](run.md#初めて起こす)、2 度目からは[バージョンを上げる](run.md#バージョンを上げる)）。

## 落ちた時

| 落ちた job | すること |
|---|---|
| `check` | 何も出ていない。出した tag は打ち直さず、直して次のバージョンを出す。通信の切れなどで落ちたなら、落ちた job だけを再実行する |
| `push` の、image を置く前 | 同じ |
| `push` の、image を置いた後 | 再実行しない（「同じ tag がもうある」で落ちる）。本は `gh workflow run docs.yml --ref v<version>` で出し、release は手で書く |
| `docs` | 落ちた job だけを再実行する |

GitHub Pages の環境 `github-pages` は、`main` と tag `v*` からの公開を許す設定にします。tag を続けて打つ時は、前の release が終わってから打ちます（本は終わりに出るので、後から終わった方が残ります）。

tag に `-rc.` の付く物（`v<version>-rc.<n>`）は、GitHub の pre-release になります。作り方と確かめは同じです。移行を比べる元にはならないので、共有の環境を rc で起こしません。文書のバージョンも、前に出したバージョンを指したままにします。

出した移行の SQL（前の release の `crates/store/migrations/` の file）は替えません。当てた移行の checksum が DB に残っていて、替えると DB が開けなくなるためです。直す時は新しい移行を足します。CI と push の前の確かめの `ci/check-migrations.sh` が見ます。

## image に入る物

入ってよい物を決めてあり、CI の job `image` と release の `check` が、どちらも `ci/check-image.sh` で確かめます。1 つでも違えば落ちます。

| 見る物 | 決まり | 書いてある所 |
|---|---|---|
| build の中に入る物 | 名指した source だけ（履歴・CI の設定・手元の file は入れない） | `.dockerignore` |
| image の file | binary 3 つ（`actions-stopwatch-launcher`・`-server`・`-collector`）・空の `/data`・許しの文の `/licenses`（file 7 つ）だけ。layer は 3 枚 | `ci/image-contents.txt` |
| 許しの文（`/licenses`） | binary ごとの第三者の crate の一覧 3 つ（`….third-party.txt`）・Rust の std（`rust-std-COPYRIGHT.html`）・musl libc（`musl-COPYRIGHT`）・LICENSE の file も authors も持たない crate の著作権の行（`third-party-holders.txt`）・この repo の `actions-stopwatch-LICENSE` | `about.toml`・`about.hbs`・`licenses/`・`ci/check-licenses.sh` |
| 設定 | 環境変数は DB の path と待ち受けの 2 つだけ。label は `org.opencontainers.image.source`・`version`・`revision` だけ。port は 8809 だけ | `ci/check-image.sh` の頭 |
| binary の中の字 | home の path・mail の形・秘密の鍵や token の頭が無い。gitleaks も掛ける | `ci/scan-binary.sh`・`ci/strings-deny.txt`・`ci/strings-allow.txt` |
| 動くか | 起きる・外の Host と browser からの書き込みを断る・書いて読み返す・収集だけが落ちても起き直る・合図で自分から終わる・起こし直しても残る | `ci/smoke-image.sh` |

- 許しの文の一覧は、build の段で cargo-about が `Cargo.lock` から作ります。許しの式を読めない crate があれば build が落ちます。`ci/check-licenses.sh` が落ちたら、その crate の中に LICENSE の file が在れば `about.toml` に clarify を足し、無ければ upstream の著作権の行を `licenses/third-party-holders.txt` に足します。`deny.toml` に許しを足したら、`about.toml` の `accepted` にも足します。
- musl libc は Rust に入っている物が link されます（build の段の Alpine の物ではない）。Rust のバージョンを替える時は、Rust の source の `src/ci/docker/scripts/musl.sh` の `MUSL=` を見て、替わっていれば `licenses/musl-COPYRIGHT` も替えます。
- build に秘密は要りません。`Containerfile` に `ARG` を書かず、`--build-arg`・`--secret` を使いません。

## 機微な物が出てしまった時

GitHub の package の画面で、そのバージョンを消します。秘密なら、すぐ替えます（消しても、pull した人の手元には残る前提で動きます）。直して次のバージョンを出し、`ci/` の決まりに、同じ物を止める形を足します。

package は初めの release から public なので、人が見て止められるのは tag を打つ前だけです。`ci/`・`.dockerignore`・`Containerfile` の決まりを緩める PR は、よく見てから merge します。
