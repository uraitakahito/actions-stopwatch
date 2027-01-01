#!/usr/bin/env bash
# ci/check-migrations.sh の試験。一時の folder に git の repo を作り、移行の file と tag を置いて、通る形と落ちる形で打つ。
# 期待と違えば、その場合を出して exit 1。CI の job `test` が流す。
# 使い方: ci/test-check-migrations.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/check-migrations.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0
dir=crates/store/migrations

# $1 は場合の名、$2 は期待する exit（0 か 1）、$3 は repo の folder。
# 落ちる場合は、exit 1 に加えて、script 自身の「NG: 」の行を求める（script が無くて落ちたのを、通ったと見ない）。
expect() {
  local name=$1 want=$2 got=0
  "$script" "$3" >"$work/out.txt" 2>&1 || got=$?
  if [ "$got" = 1 ] && ! grep -q '^NG: ' "$work/out.txt"; then got="1（NG: の行が無い）"; fi
  if [ "$got" = "$want" ]; then
    echo "ok: ${name}（exit ${got}）"
  else
    echo "NG: ${name}: exit ${got}（期待は ${want}）" >&2
    sed 's/^/  /' "$work/out.txt" >&2
    fail=1
  fi
}

# git の repo を作る。手元の git の設定（署名・hook など）に左右されないよう、設定を名指す。
g() {
  git -C "$repo" -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false -c tag.gpgsign=false \
    -c core.hooksPath=/dev/null "$@"
}
# $1 は folder の名。0001 を入れた commit を 1 つ持つ repo を作り、$repo にする。
new_repo() {
  repo=$work/$1
  mkdir -p "$repo/$dir"
  git init -q "$repo"
  printf 'create table a (id integer);\n' >"$repo/$dir/0001_init.sql"
  g add -A
  g commit -q -m init
}
commit_all() {
  g add -A
  g commit -q -m "$1"
}

new_repo notag
expect "tag がまだ無い" 0 "$repo"

new_repo same
g tag v0.1.0
expect "tag の後に何も替えていない" 0 "$repo"
printf 'create table b (id integer);\n' >"$repo/$dir/0002_b.sql"
expect "新しい file を足した（commit していない）" 0 "$repo"
commit_all add
expect "新しい file を足した（commit した）" 0 "$repo"
printf -- '-- 足した行\n' >>"$repo/$dir/0002_b.sql"
expect "出していない file は替えてよい" 0 "$repo"

new_repo changed
g tag v0.1.0
printf 'create table a (id integer, x text);\n' >"$repo/$dir/0001_init.sql"
expect "出した file の中身を替えた（commit していない）" 1 "$repo"
commit_all change
expect "出した file の中身を替えた（commit した）" 1 "$repo"

new_repo removed
g tag v0.1.0
g rm -q "$dir/0001_init.sql"
g commit -q -m remove
expect "出した file を消した" 1 "$repo"

new_repo renamed
g tag v0.1.0
g mv "$dir/0001_init.sql" "$dir/0001_first.sql"
g commit -q -m rename
expect "出した file の名を替えた" 1 "$repo"

# rc の tag（- の付く物）は比べる元にしない。rc で足した file は、まだ出していないので替えてよい。
new_repo rc
g tag v0.1.0
printf 'create table b (id integer);\n' >"$repo/$dir/0002_b.sql"
commit_all add
g tag v0.2.0-rc.1
printf 'create table b (id integer, y text);\n' >"$repo/$dir/0002_b.sql"
expect "rc の tag の後に、rc で足した file を替えた" 0 "$repo"
printf 'create table a (id integer, x text);\n' >"$repo/$dir/0001_init.sql"
expect "rc の tag があっても、出したバージョンの file は替えられない" 1 "$repo"

# バージョンの並びは数で見る（v0.10.0 は v0.9.0 より後）。
new_repo order
g tag v0.9.0
printf 'create table b (id integer);\n' >"$repo/$dir/0002_b.sql"
commit_all add
g tag v0.10.0
printf 'create table b (id integer, y text);\n' >"$repo/$dir/0002_b.sql"
expect "最新の tag（v0.10.0）で出した file を替えた" 1 "$repo"

# 移行の入っていない tag しか無ければ、比べずに通す。
repo=$work/nodir
mkdir -p "$repo"
git init -q "$repo"
printf 'x\n' >"$repo/README.md"
commit_all readme
g tag v0.1.0
mkdir -p "$repo/$dir"
printf 'create table a (id integer);\n' >"$repo/$dir/0001_init.sql"
commit_all init
expect "移行の入った tag が無い" 0 "$repo"

# 履歴の浅い clone は、tag を見落とすので落とす。
new_repo deep
g tag v0.1.0
printf 'create table b (id integer);\n' >"$repo/$dir/0002_b.sql"
commit_all add
git clone -q --depth 1 "file://$repo" "$work/shallow" 2>/dev/null
expect "履歴の浅い clone" 1 "$work/shallow"

mkdir -p "$work/plain"
expect "git の repo でない" 1 "$work/plain"

if [ "$fail" -ne 0 ]; then
  echo "check-migrations.sh の試験に落ちた" >&2
  exit 1
fi
echo "check-migrations.sh の試験: 通った"
