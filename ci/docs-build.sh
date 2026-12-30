#!/usr/bin/env bash
# 本（mdBook）を作り、作る間に ERROR・WARN の行が 1 つでも出たら落とす。CI の docs.yml と、push の前の確かめが使う。
#   - mdbook は、`{{#include …}}` の先の file が無くても ERROR の行を出すだけで exit 0 で終わる（0.5.4 で見た）。
#     そのままでは、図や埋めた file が消えても CI が落ちないので、出力の行の頭の水準（ERROR・WARN）で判じる。
#   - SUMMARY.md に在って file の無い章は、book.toml の `create-missing = false` で mdbook が自分で落ちる（exit 0 以外）。
#   - mdbook の出力は、そのまま出す（落ちた訳が CI の log に残る）。
# 試験は ci/test-docs-build.sh。
# 使い方: ci/docs-build.sh [本の folder]（既定は docs）
set -euo pipefail

book=${1:-docs}
out=$(mktemp)
trap 'rm -f "$out"' EXIT

status=0
mdbook build "$book" >"$out" 2>&1 || status=$?
cat "$out"
if [ "$status" -ne 0 ]; then
  echo "docs-build: mdbook build が exit ${status} で落ちた" >&2
  exit 1
fi

# 行の頭（前の空白の後）の水準だけを見る。色の印（ESC [ … m）は外してから見る（端末に出す時に付きうる）。
# 本文の中の「ERROR」の字（INFO の行の中など）は当てない。
if grep -Eq '^[[:space:]]*(ERROR|WARN)([[:space:]]|$)' < <(sed $'s/\x1b\\[[0-9;]*m//g' "$out"); then
  echo "docs-build: mdbook build が ERROR か WARN の行を出した（上の出力）" >&2
  exit 1
fi
