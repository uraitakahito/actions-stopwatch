#!/usr/bin/env bash
# file に書いた image（<registry>/<名>@sha256:<digest>）を、先に手元（runner）に取る。取り損ねたら、取りだけをやり直す。
# 後の docker build・docker run は、取ってある物を使う。
# four-keys-view の ci/pull-image.sh（FOURKEYS-3 のバージョン）を写した物（ACTSW-6）。直す時は、あちらとそろえる。
# 訳: registry（ECR Public・ghcr.io）との通信は、たまに切れる。2026-12-16 は、docker build が元の image の層を取る途中で
# 4 分止まり、DNS も引けずに落ちた（AI-90。その時の取り先は Docker Hub）。build ごとやり直すと、本物の落ちも 2 度流れて見えにくくなるので、やり直すのは取りだけ。
# digest で固めてあるので、取り直しても、取り先を替えても、中身は変わらない。
#   - 1 回の取りは PULL_IMAGE_TRY_SECONDS 秒で切る（止まったまま待たない。ふつうは 10 秒ほど）。
#   - 待ちは PULL_IMAGE_WAIT 秒から倍ずつ、PULL_IMAGE_MAX_WAIT 秒まで延ばす。始めから PULL_IMAGE_TOTAL_SECONDS 秒たつまで取り直し、
#     その終わりの 1 回も取れなければ落ちる（数分続く不調を越えられる長さ。回数で切ると、DNS の誤りはすぐ返るので、数十秒で尽きる）。
#   - 在らない image・digest・CPU の違い（書き違い）と、取った物が digest と違う時は、待っても直らないので、やり直さずに落ちる。
#   - login が断られた時（incorrect username or password・too many failed login attempts）も、やり直さずに落ちる。待っても直らず、続けて取りに行くと
#     断りが長引きうる（AI-92。Docker Hub が、runner の共用の login を断った）。unauthorized の字だけでは止めない。
#     release で image を置いた後の取り直しが、registry の一時の断りで落ちると、バージョンが半分だけ出た形になる。
#   - 取りすぎの断り（toomanyrequests）は 2 つある。
#     - 「Rate exceeded」は、ECR Public の login 無しの 1 秒に 1 回の上限。待てば越えられるので、取り直す。
#     - 「Data limit exceeded」は、ECR Public の login 無しの、取り元の IP ごとの月 500 GB の上限（上げられない）。GitHub の runner は
#       IP を多くの利用者と分け合うので、使い切った IP の runner に当たると、待っても取れない（four-keys-view の FOURKEYS-3。481 秒取り直して落ちた）。
#       この取り先は取り直さず、予備の取り先があればそこから同じ digest で取る（下の --contexts）。無ければすぐ落ちる。
# やり直したら・取り先を替えたら warning を出す（通った回でも、起きたことが run の画面に残る）。
#
# --contexts <file>: 予備の取り先を使ってよい印。ECR Public の Docker の公式の image（public.ecr.aws/docker/library/<名>）が
#   「Data limit exceeded」で断られたら、Google の Docker Hub の写し（mirror.gcr.io/library/<名>）から同じ digest で取り、
#   docker build に渡す旗（--build-context=<file に書いた名>=docker-image://<予備の名>）を 1 行ずつ <file> に書く
#   （予備を使わなければ空の file）。docker build は、file に書いた名（Containerfile の FROM の字）を、取ってある予備の物に替える
#   （名を付け替える docker tag では、build が元の取り先に聞きに行って落ちる）。旗が無ければ、予備は使わない。
# 使い方: ci/pull-image.sh [--contexts <file>] <file>…（例: ci/pull-image.sh --contexts "$RUNNER_TEMP/contexts.txt" Containerfile）
set -euo pipefail

usage() {
  echo "使い方: ci/pull-image.sh [--contexts <file>] <file>…" >&2
  exit 2
}
contexts=
if [ "${1:-}" = --contexts ]; then
  [ $# -ge 2 ] || usage
  contexts=$2
  shift 2
fi
[ $# -gt 0 ] || usage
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

# 予備の取り先の名を出す（無ければ何も出さない）。tag は落とし、digest で取る。
spare() {
  [ -n "$contexts" ] || return 0
  case "$1" in
    public.ecr.aws/docker/library/*)
      local name=${1#public.ecr.aws/docker/library/}
      name=${name%%@*}
      echo "mirror.gcr.io/library/${name%%:*}@${1##*@}"
      ;;
  esac
}

log=$(mktemp)
trap 'rm -f "$log"' EXIT
[ -z "$contexts" ] || : >"$contexts"
# 長さは、時計（date +%s）で数える。bash の SECONDS でなく date で読むのは、試験（ci/test-pull-image.sh）が偽の date と sleep で
# 時計を作り物にし、取りの回数を load の高さに依らずに決めるため（本物の時計で数えると、load が高い時に偽の docker を起こす手間が
# 長さを食い、取りの回数が減って試験が揺れた）。
started=$(date +%s)
for ref in "${refs[@]}"; do
  src=$ref
  wait=$first_wait
  while true; do
    code=0
    timeout -k 5 "$try_seconds" docker pull --quiet "$src" >"$log" 2>&1 || code=$?
    [ "$code" -ne 0 ] || break
    cat "$log" >&2
    if grep -qiE 'incorrect username or password|too many failed login attempts' "$log"; then
      echo "::error::$src の registry が login を断った（待っても直らず、続けて取りに行くと断りが長引きうるので、やり直さない）"
      exit 1
    fi
    if grep -qiE 'manifest unknown|no matching manifest|not found|denied|repository does not exist|invalid reference|(manifest|layer|config) verification failed|unexpected commit digest' "$log"; then
      echo "::error::$src が registry に無いか、取る許しが無いか、digest と違う（名か digest の書き違いなど。やり直さない）"
      exit 1
    fi
    if grep -qiE 'data limit exceeded' "$log"; then
      if [ "$src" != "$ref" ]; then
        echo "::error::予備の $src の registry も、取り元の IP の取りの量の上限で断った（待っても直らないので、やり直さない）"
        exit 1
      fi
      next=$(spare "$ref")
      if [ -z "$next" ]; then
        echo "::error::$src の registry が、取り元の IP の取りの量の上限で断った（待っても直らず、予備の取り先も無いので、やり直さない）"
        exit 1
      fi
      spent=$(($(date +%s) - started))
      echo "::warning::$src の registry が、取り元の IP の取りの量の上限で断った（始めから ${spent} 秒）。予備の $next から同じ digest で取る"
      src=$next
      wait=$first_wait
      continue
    fi
    why="誤りが返った"
    # 124 は timeout が切った印。TERM で終わらず KILL で切った時は 137。
    case "$code" in 124 | 137) why="${try_seconds} 秒で終わらないので切った" ;; esac
    spent=$(($(date +%s) - started))
    left=$((total_seconds - spent))
    if [ "$left" -le 0 ]; then
      echo "::error::$src を取れないまま ${spent} 秒たった（終わりの回は、${why}）"
      exit 1
    fi
    [ "$wait" -le "$max_wait" ] || wait=$max_wait
    [ "$wait" -le "$left" ] || wait=$left
    echo "::warning::$src を取り損ねた（${why}。始めから ${spent} 秒）。${wait} 秒待って取り直す"
    sleep "$wait"
    wait=$((wait * 2))
  done
  if [ "$src" != "$ref" ]; then
    echo "--build-context=$ref=docker-image://$src" >>"$contexts"
    echo "取った: ${ref}（予備の $src から）"
  else
    echo "取った: $ref"
  fi
done
