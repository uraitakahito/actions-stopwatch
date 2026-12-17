#!/usr/bin/env bash
# ci/check-image-absent.sh の試験。偽の docker を PATH の頭に置き、ある・無い・決められない、の形で打つ。
# 網にも本物の docker にも触らない。期待と違えば、その場合を出して exit 1。CI の job `test` が流す。
# 使い方: ci/test-check-image-absent.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/check-image-absent.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0

# 偽の docker: 打たれた引数を calls.txt に書き、打たれた回の番号の file（1・2…。無ければ last）の字を誤りに出して 1 で終わる。
# 中身が「ある」なら、manifest を出して 0 で終わる。
mkdir "$work/bin"
cat >"$work/bin/docker" <<'FAKE'
#!/usr/bin/env bash
echo "$*" >>"$FAKE_DIR/calls.txt"
answer="$FAKE_DIR/$(grep -c '' "$FAKE_DIR/calls.txt")"
[ -f "$answer" ] || answer="$FAKE_DIR/last"
if [ "$(cat "$answer")" = ある ]; then echo '{"schemaVersion": 2}'; exit 0; fi
cat "$answer" >&2
exit 1
FAKE
chmod +x "$work/bin/docker"

ref=ghcr.io/example/app:v1.0.0
# $1 は場合の名、$2 は期待する exit、$3 は期待する聞いた回数、$4 は出力に在るべき字、残りは回ごとの docker の答え（終わりの物が続く）。
expect() {
  local name=$1 want=$2 calls=$3 text=$4 got=0 count n=1
  shift 4
  rm -f "$work"/[0-9] "$work/last"
  : >"$work/calls.txt"
  for answer in "$@"; do
    printf '%s\n' "$answer" >"$work/$n"
    printf '%s\n' "$answer" >"$work/last"
    n=$((n + 1))
  done
  PATH="$work/bin:$PATH" FAKE_DIR="$work" CHECK_IMAGE_WAIT=0 "$script" "$ref" >"$work/out.txt" 2>&1 || got=$?
  count=$(grep -cxF -- "--debug manifest inspect $ref" "$work/calls.txt" || true)
  if [ "$got" = "$want" ] && [ "$count" = "$calls" ] && grep -qF -- "$text" "$work/out.txt"; then
    echo "ok: ${name}（exit ${got}・聞いたのは ${count} 回）"
  else
    echo "NG: ${name}: exit ${got}・聞いたのは ${count} 回（期待は exit ${want}・${calls} 回・「${text}」の字）" >&2
    sed 's/^/  /' "$work/out.txt" >&2
    fail=1
  fi
}
# docker が --debug で出す、元の誤りの行（$1 は「continuing」の前の字、$2 は型、$3 は誤り）と、終わりの字。
debug() { printf 'time="2026-01-01T00:00:00Z" level=debug msg="%scontinuing on error (%s) %s"' "$1" "$2" "$3"; }
none="no such manifest: $ref"
unknown="$(debug 'not ' errcode.Errors 'manifest unknown')
manifest unknown"
unknown_message="$(debug '' errcode.Errors 'manifest unknown: no such tag')
$none"
unauthorized="$(debug '' errcode.Errors 'unauthorized: authentication required')
$none"
unreadable="$(debug '' '*client.UnexpectedHTTPResponseError' 'error parsing HTTP 404 response body: invalid character: \"manifest unknown\"')
$none"
denied="$(debug 'not ' errcode.Errors denied)
denied"
server_error="$(debug 'not ' '*client.UnexpectedHTTPStatusError' 'received unexpected HTTP status: 503 Service Unavailable')
received unexpected HTTP status: 503 Service Unavailable"
dns='Get "https://ghcr.io/v2/": dial tcp: lookup ghcr.io on 127.0.0.53:53: server misbehaving'

list="$(debug 'not ' '*errors.errorString' "$ref is a manifest list")"
child="$(debug 'not ' errcode.Errors 'manifest unknown')
manifest unknown"
connect='time="2026-01-01T00:00:00Z" level=debug msg="error Get \"https://ghcr.io/v2/\": EOF with repo endpoint {}"'

expect "ある" 1 1 "もうある" ある
expect "無い（registry の標準の文）" 0 1 "まだ無い" "$unknown"
expect "無い（registry が文を足した。docker の終わりの字は no such manifest）" 0 1 "まだ無い" "$unknown_message"
# ここから下は「決められない」。終わりの字が「no such manifest」でも、無いとは読まない。
expect "認証の落ち（終わりの字は no such manifest）" 3 3 "unauthorized" "$unauthorized"
expect "読めない答え（中に manifest unknown の字がある）" 3 3 "決められない" "$unreadable"
expect "tag は一覧を指し、中の image が 1 つ無い" 3 3 "is a manifest list" "$list
$child"
expect "初めは繋がらず、次に一覧の中の image が無い" 3 3 "EOF" "$connect
$child"
expect "元の誤りの無い no such manifest" 3 3 "決められない" "$none"
expect "許しの落ち" 3 3 "denied" "$denied"
expect "registry の 503" 3 3 "503" "$server_error"
expect "名を引けない" 3 3 "server misbehaving" "$dns"
expect "字の無い落ち" 3 3 "決められない" ""
# 聞き直して決まる。
expect "1 度落ちて、無いと分かる" 0 2 "まだ無い" "$dns" "$unknown"
expect "2 度落ちて、あると分かる" 1 3 "もうある" "$server_error" "$dns" ある

got=0
"$script" >"$work/out.txt" 2>&1 || got=$?
if [ "$got" = 2 ] && grep -q '使い方' "$work/out.txt"; then
  echo "ok: 引数が無ければ断る（exit 2）"
else
  echo "NG: 引数が無い時に exit ${got}（期待は 2）" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  echo "check-image-absent.sh の試験に落ちた" >&2
  exit 1
fi
echo "check-image-absent.sh の試験: 通った"
