#!/usr/bin/env bash
# image が、空の image の中で起き、server と収集がどちらも動き、外の Host と browser からの書き込みを断り、
# API で書いて読み返せ、収集だけが落ちても起き直り、止める合図で自分から終わり、同じ volume で起こし直しても書いた物が読めるかを見る。
# 使い方: ci/smoke-image.sh <image>
# 収集だけを落とす所は、host から container の中の process に sudo で合図を送る（空の image に kill が無いため）。Linux でだけ流せる。
# GitHub には認証の通らない token で聞く。repo を足した後の 1 度きりで断られ、収集は「認証が通らない」の待ちに入る。
# container の名は smoke-actions-stopwatch にする（.claude/roles/config.jsonc の環境 actions-stopwatch の match に当てないため）。
# 名と port は SMOKE_NAME・SMOKE_PORT で替えられる。
set -euo pipefail

usage='使い方: ci/smoke-image.sh <image>'
image=${1:?$usage}
if [ $# -ne 1 ]; then
  echo "$usage" >&2
  exit 2
fi
name=${SMOKE_NAME:-smoke-actions-stopwatch}
port=${SMOKE_PORT:-18809}
url=http://127.0.0.1:$port
tmp=$(mktemp -d)

# 後片付け: container と volume を消す（消す前に log を出す）。
cleanup() {
  if docker inspect "$name" >/dev/null 2>&1; then docker logs "$name" || true; fi
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker volume rm "$name-data" >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT

# 命令が通るまで、20 秒まで待つ。
until_ok() {
  for _ in $(seq 1 40); do
    if "$@"; then return; fi
    sleep 0.5
  done
  echo "NG: 20 秒待っても通らない: $*" >&2
  return 1
}
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
# GET の答えを jq で見る。
answers() { curl -fsS "$url$1" 2>/dev/null | jq -e "$2" >/dev/null; }
healthy() { answers /healthz '.status == "ok" and (.version | length > 0) and (.now | length > 0)'; }
collector_pid() { docker top "$name" -eo pid,args | awk '$2 ~ /actions-stopwatch-collector$/ { print $1 }'; }
restarted() {
  local now
  now=$(collector_pid)
  [ -n "$now" ] && [ "$now" != "$1" ]
}

docker run -d --name "$name" -p "127.0.0.1:$port:8809" -v "$name-data:/data" -e ACTIONS_STOPWATCH_TOKEN=smoke "$image"
until_ok healthy
until_ok answers /api/collector '.state == "running"'

# Host が 127.0.0.1・localhost でない要求は 403（container の名で来た物も。読む側は Host を付け替える）。
test "$(code -H 'Host: evil.example' "$url/healthz")" = 403
test "$(code -H 'Host: actions-stopwatch.box:8809' "$url/api/repos")" = 403
# browser の中のページからの書く要求（Origin の付いた PUT）も 403。断る答えは restJson1 の形（header に型の名・本文は JSON の message）。
for header in 'Host: evil.example' 'Origin: https://evil.example'; do
  test "$(curl -s -D "$tmp/head" -o "$tmp/body" -w '%{http_code}' -X PUT -H "$header" "$url/api/repos/smoke/one")" = 403
  tr -d '\r' <"$tmp/head" | grep -ix 'x-amzn-errortype: forbidden'
  jq -e '.message | length > 0' "$tmp/body" >/dev/null
done
answers /api/repos '.repos == []'

# 書いて読み返す（同じ物の送り直しも 200 で、行は増えない）。
read_back() { answers /api/repos '[.repos[].name] == ["smoke/one"]'; }
test "$(code -X PUT "$url/api/repos/smoke/one")" = 200
test "$(code -X PUT "$url/api/repos/smoke/one")" = 200
read_back
# 収集が server の書いた repo を見つけ、TLS で GitHub に届いて断られたところまで行く。
until_ok answers /api/collector '.state == "waiting" and .reason == "unauthorized"'

# 収集だけが落ちても、server は答え続け、起動役が起こし直す。
before=$(collector_pid)
test -n "$before"
sudo kill -KILL "$before"
healthy
until_ok restarted "$before"
read_back

# 止める合図（SIGTERM）で、自分から終わるか（PID 1 は受け口が無いと合図を無視する）。
docker stop "$name"
test "$(docker inspect -f '{{.State.ExitCode}}' "$name")" = 0
docker logs "$name" >"$tmp/log" 2>&1
grep 'signal SIGTERM' "$tmp/log"
grep 'launcher stopped' "$tmp/log"
# 起こし直した後も、volume の DB に書いた物が読める。
docker start "$name"
until_ok healthy
read_back
echo "image は動く: ${image}"
