#!/usr/bin/env bash
# ci/check-docs-version.sh の試験。一時の folder に Cargo.toml と書き写した file を置き、通る形と落ちる形で打つ。
# 期待と違えば、その場合を出して exit 1。CI の job `test` が流す。
# 使い方: ci/test-check-docs-version.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/check-docs-version.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0

# $1 は場合の名、$2 は期待する exit（0 か 1）、残りは script の引数。
# 落ちる場合は、exit 1 に加えて、script 自身の「NG: 」の行を求める（script が無くて落ちたのを、通ったと見ない）。
expect() {
  local name=$1 want=$2 got=0
  shift 2
  "$script" "$@" >"$work/out.txt" 2>&1 || got=$?
  if [ "$got" = 1 ] && ! grep -q '^NG: ' "$work/out.txt"; then got="1（NG: の行が無い）"; fi
  if [ "$got" = "$want" ]; then
    echo "ok: ${name}（exit ${got}）"
  else
    echo "NG: ${name}: exit ${got}（期待は ${want}）" >&2
    sed 's/^/  /' "$work/out.txt" >&2
    fail=1
  fi
}

# $1 は file の名、残りは中身の行。
put() {
  local f=$work/$1
  shift
  printf '%s\n' "$@" >"$f"
}

put Cargo.toml '[workspace.package]' 'version = "1.2.3"' '' '[workspace.dependencies]' 'serde = { version = "1" }'
put rc.toml '[workspace.package]' 'version = "1.3.0-rc.1"'
put none.toml '[workspace]'
put index.md '# actions-stopwatch' '' 'v1.2.3 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v1.2.3`。直しのバージョン）。'
put run.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.2.3' \
  'container run -d --name actions-stopwatch.box ghcr.io/uraitakahito/actions-stopwatch:v<新しいバージョン>' \
  '| image | `ghcr.io/uraitakahito/actions-stopwatch:v<version>` |'
put old-image.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.2.2'
put old-head.md 'v1.2.2 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v1.2.3`）。'
put longer.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.2.30'
put placeholder-only.md '| image | `ghcr.io/uraitakahito/actions-stopwatch:v<version>` |'
put empty.md '# バージョンの無い file'
put dot.md 'English: run ghcr.io/uraitakahito/actions-stopwatch:v1.2.3.'
put four.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.2.3' 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.2.3.4'
put no-head.md '# actions-stopwatch' '' 'バージョン 1.2.3 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v1.2.3`）。'
put rc-image.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.3.0-rc.1'
put final.md 'container image pull ghcr.io/uraitakahito/actions-stopwatch:v1.3.0'
put old-index.md 'v1.2.2 を出した（image は `ghcr.io/uraitakahito/actions-stopwatch:v1.2.2`）。'

c=$work/Cargo.toml
r=$work/rc.toml
expect "書き写したバージョンが Cargo.toml と同じ（置き字は見ない）" 0 "$c" --released "$work/index.md" "$work/run.md"
expect "image のバージョンが古い" 1 "$c" "$work/index.md" "$work/old-image.md"
expect "行の頭の「を出した」のバージョンが古い" 1 "$c" "$work/old-head.md"
expect "バージョンの頭だけが同じ" 1 "$c" "$work/longer.md"
expect "バージョンの後ろに数が続く（正しいバージョンの行がほかに在っても）" 1 "$c" "$work/four.md"
expect "バージョンの後ろの文の点はバージョンに入れない" 0 "$c" "$work/dot.md"
expect "置き字だけの file（書き写す所が無い）" 1 "$c" "$work/index.md" "$work/placeholder-only.md"
expect "バージョンを書いた所が無い file" 1 "$c" "$work/index.md" "$work/empty.md"
expect "--released の file に「を出した」の 1 文が無い（image だけ新しい）" 1 "$c" --released "$work/no-head.md"
expect "--released でない file は「を出した」が無くてよい" 0 "$c" "$work/no-head.md"
expect "Cargo.toml にバージョンが無い" 1 "$work/none.toml" "$work/index.md"
expect "pre-release の間、docs は出したバージョンでそろっている" 0 "$r" --released "$work/old-index.md" "$work/old-image.md"
expect "pre-release の間、docs が rc の image を指す" 1 "$r" "$work/rc-image.md"
expect "pre-release の間、docs がこれから出すバージョンを指す" 1 "$r" "$work/final.md"
expect "pre-release の間、docs のバージョンがそろっていない" 1 "$r" --released "$work/old-index.md" "$work/run.md"
expect "pre-release の間も、書き写す所が無い file は落とす" 1 "$r" "$work/old-index.md" "$work/empty.md"

if [ "$fail" -ne 0 ]; then
  echo "check-docs-version.sh の試験に落ちた" >&2
  exit 1
fi
echo "check-docs-version.sh の試験: 通った"
