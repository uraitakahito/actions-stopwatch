#!/usr/bin/env bash
# file に書いた image（<registry>/<名>@sha256:<digest>）を、先に手元（runner）に取る。取り損ねたら、取りだけをやり直す。
# 後の docker build・docker run は、取ってある物を使う。
# 訳: registry（ECR Public・ghcr.io）との通信は、たまに切れる。2026-12-16 は、docker build が元の image の層を取る途中で
# 4 分止まり、DNS も引けずに落ちた。build ごとやり直すと、本物の落ちも 2 度流れて見えにくくなるので、やり直すのは取りだけ。
# digest で固めてあるので、取り直しても中身は変わらない。
#   - 1 回の取りは PULL_IMAGE_TRY_SECONDS 秒で切る（止まったまま待たない。ふつうは 10 秒ほど）。
#   - 待ちは PULL_IMAGE_WAIT 秒から倍ずつ、PULL_IMAGE_MAX_WAIT 秒まで延ばす。始めから PULL_IMAGE_TOTAL_SECONDS 秒たつまで取り直し、
#     その終わりの 1 回も取れなければ落ちる（数分続く不調を越えられる長さ。回数で切ると、DNS の誤りはすぐ返るので、数十秒で尽きる）。
#   - 在らない image・digest・CPU の違い（書き違い）と、取った物が digest と違う時は、待っても直らないので、やり直さずに落ちる。
# やり直したら warning を出す（通った回でも、起きたことが run の画面に残る）。
# 使い方: ci/pull-image.sh <file>…（例: ci/pull-image.sh Containerfile ci/upstream.env）
set -euo pipefail

if [ $# -eq 0 ]; then
  echo "使い方: ci/pull-image.sh <file>…" >&2
  exit 2
fi
try_seconds=${PULL_IMAGE_TRY_SECONDS:-120}
first_wait=${PULL_IMAGE_WAIT:-10}
max_wait=${PULL_IMAGE_MAX_WAIT:-60}
total_seconds=${PULL_IMAGE_TOTAL_SECONDS:-480}

# 取る前に、どの file にも image が在るかを見る（黙って 0 個を取って通らない）。注の行は読まない。
refs=()
for file in "$@"; do
  found=$(sed '/^[[:space:]]*#/d' "$file" | grep -oE '[a-z0-9.-]+\.[a-z]+/[A-Za-z0-9._/:-]+@sha256:[0-9a-f]{64}') || {
    echo "NG: $file に、digest の付いた image が無い" >&2
    exit 1
  }
  while IFS= read -r ref; do refs+=("$ref"); done <<<"$found"
done

log=$(mktemp)
trap 'rm -f "$log"' EXIT
SECONDS=0
for ref in "${refs[@]}"; do
  wait=$first_wait
  while true; do
    code=0
    timeout -k 5 "$try_seconds" docker pull --quiet "$ref" >"$log" 2>&1 || code=$?
    [ "$code" -ne 0 ] || break
    cat "$log" >&2
    if grep -qiE 'manifest unknown|no matching manifest|not found|denied|repository does not exist|invalid reference|(manifest|layer|config) verification failed|unexpected commit digest' "$log"; then
      echo "::error::$ref が registry に無いか、取る許しが無いか、digest と違う（名か digest の書き違いなど。やり直さない）"
      exit 1
    fi
    why="誤りが返った"
    # 124 は timeout が切った印。TERM で終わらず KILL で切った時は 137。
    case "$code" in 124 | 137) why="${try_seconds} 秒で終わらないので切った" ;; esac
    left=$((total_seconds - SECONDS))
    if [ "$left" -le 0 ]; then
      echo "::error::$ref を取れないまま ${SECONDS} 秒たった（終わりの回は、${why}）"
      exit 1
    fi
    [ "$wait" -le "$max_wait" ] || wait=$max_wait
    [ "$wait" -le "$left" ] || wait=$left
    echo "::warning::$ref を取り損ねた（${why}。始めから ${SECONDS} 秒）。${wait} 秒待って取り直す"
    sleep "$wait"
    wait=$((wait * 2))
  done
  echo "取った: $ref"
done
