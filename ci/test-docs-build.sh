#!/usr/bin/env bash
# ci/docs-build.sh の試験。期待と違えば、その場合を出して exit 1。
#   - 旗なし: 偽の mdbook を PATH の頭に置き、決めた出力と exit で打つ（mdbook が要らない。CI の job `test` が流す）。
#   - --with-mdbook: 上に加え、本物の mdbook で、この repo の本の写しを作る（そのまま・include の先が無い・章の file が無い）。
#     mdbook のバージョンを上げて出力の形が変わった時に、検査が黙って通るようになっていないかを見る（docs.yml と push の前の確かめが流す）。
# 使い方: ci/test-docs-build.sh [--with-mdbook]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/docs-build.sh"
with_mdbook=0
case "${1:-}" in
  "") ;;
  --with-mdbook) with_mdbook=1 ;;
  *)
    echo "使い方: ci/test-docs-build.sh [--with-mdbook]" >&2
    exit 2
    ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0

# $1 は場合の名、$2 は期待する exit（0 か 1）、残りは ci/docs-build.sh に渡す引数。PATH は呼ぶ側が決める。
check() {
  local name=$1 want=$2 got=0
  shift 2
  "$script" "$@" >"$work/out.txt" 2>&1 || got=$?
  if [ "$got" -eq "$want" ]; then
    echo "ok: ${name}（exit ${got}）"
  else
    echo "NG: ${name}: exit ${got}（期待は ${want}）。出力:" >&2
    sed 's/^/  | /' "$work/out.txt" >&2
    fail=1
  fi
}

# 偽の mdbook: FAKE_DIR の output の字を出し、status の数で終わる。打たれた引数を args.txt に書く。
mkdir "$work/bin"
cat >"$work/bin/mdbook" <<'FAKE'
#!/usr/bin/env bash
printf '%s\n' "$*" >"$FAKE_DIR/args.txt"
cat "$FAKE_DIR/output"
exit "$(cat "$FAKE_DIR/status")"
FAKE
chmod +x "$work/bin/mdbook"

# $1 は場合の名、$2 は期待する exit、$3 は偽の mdbook の exit、$4 は偽の mdbook の出力（printf の形）。
fake() {
  # shellcheck disable=SC2059
  printf "$4" >"$work/output"
  printf '%s\n' "$3" >"$work/status"
  PATH="$work/bin:$PATH" FAKE_DIR="$work" check "偽: $1" "$2"
}

info=' INFO Book building has started\n INFO Running the html backend\n INFO HTML book written to docs/book\n'
fake "INFO だけ" 0 0 "$info"
fake "include の先が無い（ERROR の行。mdbook は exit 0）" 1 0 \
  ' INFO Book building has started\nERROR Error updating "{{#include ../figures/a.svg}}", Could not read file\n WARN Caused By: No such file or directory (os error 2)\n INFO Running the html backend\n'
fake "WARN の行だけ" 1 0 "$info"' WARN unknown config key\n'
fake "色の印の付いた ERROR の行" 1 0 ' INFO start\n\033[31mERROR\033[0m Error updating\n'
fake "行の頭に空白の無い WARN" 1 0 'WARN something\n'
fake "mdbook が exit 101 で落ちた" 1 101 'ERROR failed to read chapter a.md\n'
fake "mdbook が exit 1 で、出力が無い" 1 1 ''
fake "INFO の行の中の ERROR の字" 0 0 ' INFO page title: ERROR handling\n INFO WARN is a word here\n'
fake "ERROR で始まる別の語" 0 0 ' INFO start\nERRORS are fine\n'
fake "出力が無い（exit 0）" 0 0 ''

# 渡した folder が mdbook に届くか（既定は docs）。
fake "既定の folder" 0 0 "$info"
if [ "$(cat "$work/args.txt")" = "build docs" ]; then echo "ok: 既定の folder は docs"; else
  echo "NG: 既定の folder: mdbook に $(cat "$work/args.txt") を渡した（期待は build docs）" >&2
  fail=1
fi
printf '%s' "$info" >"$work/output"
PATH="$work/bin:$PATH" FAKE_DIR="$work" check "偽: folder を渡す" 0 other/book
if [ "$(cat "$work/args.txt")" = "build other/book" ]; then echo "ok: 渡した folder が届く"; else
  echo "NG: 渡した folder: mdbook に $(cat "$work/args.txt") を渡した（期待は build other/book）" >&2
  fail=1
fi

if [ "$with_mdbook" -eq 1 ]; then
  docs="$here/../docs"
  # $1 は場合の名、$2 は期待する exit。$work/book に写した本を作る。
  real() { check "本物の mdbook: $1" "$2" "$work/book"; }
  copy() {
    rm -rf "$work/book"
    cp -R "$docs" "$work/book"
    rm -rf "$work/book/book"
  }

  copy
  real "この repo の本のまま" 0

  copy
  printf '\n{{#include ../figures/missing-for-test.svg}}\n' >>"$work/book/src/index.md"
  real "include の先が無い" 1

  copy
  printf -- '- [欠けた章](missing-for-test.md)\n' >>"$work/book/src/SUMMARY.md"
  real "SUMMARY.md の章の file が無い" 1
fi

if [ "$fail" -ne 0 ]; then
  echo "docs-build.sh の試験に落ちた" >&2
  exit 1
fi
echo "docs-build.sh の試験: 通った"
