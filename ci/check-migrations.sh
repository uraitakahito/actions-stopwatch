#!/usr/bin/env bash
# 出した移行の SQL（crates/store/migrations/）を替えていないかを見る。替えていれば exit 1。
#   1. 最新の release の tag（v*。バージョンの後ろに - の付く物（rc など）は除く。ci/gen.sh --diff と同じ探し方）のうち、
#      crates/store/migrations/ の入った物を比べる元にする。そういう tag がまだ無ければ、比べずに通す
#   2. その tag に在る移行の file が、今の物（作業中の file）と同じ中身で、みな残っているか。
#      新しい file を足すのはよい。在った file の中身を替える・消す・名を替えるのは断る
# 訳: sqlx は当てた移行の checksum を DB（_sqlx_migrations）に残し、起きる時に file と突き合わせる。出した移行を替えると、
# そのバージョンで起こした共有の環境の DB が、次のバージョンで開けなくなる（起きる時に落ちる）。直す時は、新しい移行の file を足す。
# 履歴の浅い clone（tag が無い）では、比べる元を見落として通ってしまうので、落とす（CI は fetch-depth: 0 で取る）。
# 試験は ci/test-check-migrations.sh。macOS の bash（3.2）でも動く書き方にする。
# 使い方: ci/check-migrations.sh [repo の folder（既定は repo の一番上）]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=${1:-$(dirname "$here")}
dir=crates/store/migrations

ng() {
  echo "NG: $*" >&2
  exit 1
}

git -C "$root" rev-parse --git-dir >/dev/null 2>&1 || ng "git の repo でない: $root"
[ "$(git -C "$root" rev-parse --is-shallow-repository)" = false ] ||
  ng "履歴の浅い clone では、出したバージョンの tag を見落とす（git fetch --unshallow --tags か、CI は fetch-depth: 0）"

base=""
for tag in $(git -C "$root" tag --list 'v*' --sort=-version:refname | grep -v -- '-' || true); do
  if git -C "$root" cat-file -e "$tag:$dir" 2>/dev/null; then
    base=$tag
    break
  fi
done
if [ -z "$base" ]; then
  echo "移行の入った release の tag がまだ無いので、比べない"
  exit 0
fi

# tag の木と作業中の file を比べる（commit していない直しも見る）。足した file（A）だけを許す。
changed=$(git -C "$root" diff --no-renames --name-status "$base" -- "$dir/" | grep -v '^A' || true)
if [ -n "$changed" ]; then
  printf '%s\n' "$changed" | sed 's/^/  /' >&2
  ng "$base で出した移行の file を替えた・消した（上の行。M は替えた・D は消した）。出した移行は替えず、新しい file を足して直す"
fi
echo "$base で出した移行の file は、どれも替わっていない"
