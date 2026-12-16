#!/usr/bin/env bash
# image の /licenses に置いた第三者の許しの文の一覧（cargo-about が作る *.third-party.txt）を見る。1 つでも違えば exit 1。
#   1. 一覧が 1 つ以上在り、頭の行が about.hbs の形で、crate が 1 つ以上載る
#   2. 型どおりの文の節（crate が LICENSE の file を持たず、cargo-about が SPDX の文で埋めた節。about.hbs が
#      「NOTE: generic license text.」の行を付ける）に載る crate が、みな authors を持つか、
#      third-party-holders.txt に著作権の行が在る（無いと、著作権の主の記しが一覧から落ちる）
#      見分けは cargo-about の節のまとまり方に頼る: 節は、許しと字が同じ crate の集まりで、source_path は最初に入った crate の物。
#      型の字と同じ字の file を持つ crate と混ざると、file の無い crate の節に NOTE が付かないことがあるが、それは
#      主の行を持たない許し（Apache-2.0 の本文・Unicode-3.0・BlueOak-1.0.0 など）の時だけで、MIT・BSD-3-Clause・Zlib の主の
#      行の落ちは見逃さない。逆に NOTE の節に file を持つ crate が混ざると、authors の無い crate で落ちる（止まりすぎの側）。
# 落ちたら: その crate の LICENSE の file が crate の中に在れば about.toml に clarify を足し、
# 無ければ upstream の LICENSE の著作権の行を licenses/third-party-holders.txt に足す。
# 使い方: ci/check-licenses.sh <licenses の folder>
set -euo pipefail

dir=${1:?使い方: ci/check-licenses.sh <licenses の folder>}
holders="$dir/third-party-holders.txt"
marker='NOTE: generic license text.'
fail=0
ng() {
  echo "NG: $*" >&2
  fail=1
}

[ -f "$holders" ] || ng "$holders が無い"
shopt -s nullglob
lists=("$dir"/*.third-party.txt)
[ "${#lists[@]}" -gt 0 ] || ng "$dir に *.third-party.txt が無い"

for list in ${lists[@]+"${lists[@]}"}; do
  name=$(basename "$list")
  [ "$(head -n 1 "$list")" = "Third-party licenses" ] || ng "$name: 頭の行が「Third-party licenses」でない"
  grep -q '^  - ' "$list" || ng "$name: crate が 1 つも載っていない"
  # 型どおりの文の節で、authors の無い crate の名を出す（節の区切りは 72 字の -）。
  while IFS= read -r crate; do
    grep -q "^$crate: " "$holders" 2>/dev/null ||
      ng "$name: $crate は LICENSE の file も authors も持たない。third-party-holders.txt に著作権の行を足す"
  done < <(awk -v marker="$marker" '
    /^-{72}$/ { generic = 0; next }
    index($0, marker) == 1 { generic = 1; next }
    generic && /^  - / && !/ \(authors: / { print $2 }
  ' "$list")
done

if [ "$fail" -ne 0 ]; then
  echo "許しの文の一覧の確かめに落ちた。" >&2
  exit 1
fi
echo "許しの文の一覧の確かめ: 通った（${#lists[@]} 個）"
