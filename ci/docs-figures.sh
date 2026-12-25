#!/usr/bin/env bash
# 本の図を描く・描いた物が元より古くないかを見る。
#   元: docs/figures/<名>.json（Archify の図の JSON。今は ERD の erd.json）
#       docs/figures/<名>.archify.md（Archify の解説のページの下書き。今は表ごとの解説の tables.archify.md）
#   描いた物: docs/src/figures/<名>.html（Archify の操作できるページ。1 つの file で閉じ、本の目次から開く）
# 使い方:
#   ARCHIFY=<Archify の bin/archify.mjs の path> ci/docs-figures.sh   描き直す（node が要る。Archify のバージョンは下の ARCHIFY_VERSION）
#   ci/docs-figures.sh --check                                    HTML が元と合うかを見るだけ（node も Archify も要らない。push の前と CI）
# 描く時は、HTML の 2 行目に注 `<!-- 元: docs/figures/<元の file 名> sha256:<hash> Archify <バージョン> -->` を書く。
# --check は、この hash と元の今の中身の hash を比べ、違えば（元を直して描き直していない）落ちる。
# 描き方は docs/src/development.md の「本の図を描き直す」。
set -euo pipefail

ARCHIFY_VERSION=3.3.5
root=$(cd "$(dirname "$0")/.." && pwd)
check=false
if [ "${1:-}" = "--check" ]; then check=true; fi

shopt -s nullglob
sources=("$root"/docs/figures/*.json "$root"/docs/figures/*.archify.md)
if [ "${#sources[@]}" -eq 0 ]; then
  echo "NG: docs/figures/ に図の元（*.json・*.archify.md）が無い" >&2
  exit 1
fi

if ! $check; then
  archify=${ARCHIFY:?ARCHIFY に Archify の bin/archify.mjs の path を入れる}
  have=$(node -p 'require(process.argv[1]).version' "$(dirname "$archify")/../package.json")
  if [ "$have" != "$ARCHIFY_VERSION" ]; then
    echo "NG: Archify のバージョンが ${have}（$ARCHIFY_VERSION で描く。上げる時は、この file の ARCHIFY_VERSION を直して、図をみな描き直す）" >&2
    exit 1
  fi
fi

# macOS には sha256sum が無いので、shasum を使う（ci/gen.sh と同じ形）。
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }

status=0
for src in "${sources[@]}"; do
  base=$(basename "$src")
  case "$base" in
    *.archify.md) name=${base%.archify.md} ;;
    *) name=${base%.json} ;;
  esac
  rel=docs/figures/$base
  file=$root/docs/src/figures/$name.html
  note="<!-- 元: $rel sha256:$(sha256 "$src") Archify $ARCHIFY_VERSION -->"
  if $check; then
    if [ ! -s "$file" ]; then
      echo "NG: docs/src/figures/$name.html が無い（ci/docs-figures.sh で描く）" >&2
      status=1
    elif [ "$(sed -n 2p "$file")" != "$note" ]; then
      echo "NG: docs/src/figures/$name.html が、元（${rel}）の今の中身から描いた物でない（ci/docs-figures.sh で描き直して、元と一緒に commit する）" >&2
      status=1
    fi
    continue
  fi
  tmp=$(mktemp -d)
  case "$base" in
    *.archify.md)
      # 解説のページは、本の中の置き場に直に描く（ページに入る元の path が、置き場からの相対の path になり、描く機械によらない）。
      # 描いた物の横に出る記録（*.delivery.json など）は要らないので消す。
      rm -f "$file"
      node "$archify" finalize explainer "$src" "$file" --json >"$tmp/out.json" 2>&1 \
        || { cat "$tmp/out.json" >&2; echo "NG: $rel を描けない" >&2; exit 1; }
      rm -f "$root/docs/src/figures/$name".*.json
      mv "$file" "$tmp/$name.html"
      ;;
    *)
      type=$(node -p 'require(process.argv[1]).diagram_type' "$src")
      node "$archify" render "$type" "$src" "$tmp/$name.html" --quality showcase >/dev/null 2>&1
      # 図の脇の札（cards）は字だけなので、札の行の `[字](<ページ>.html#<欄>)` を、同じ置き場のページへの link にする
      # （ERD の札「表ごとの解説」から、表ごとの解説のページの表の欄へ飛ぶ）。
      sed -E '/^ *<li>/ s/\[([^]]+)\]\(([A-Za-z0-9._-]+\.html(#[A-Za-z0-9_-]+)?)\)/<a href="\2">\1<\/a>/g' "$tmp/$name.html" > "$tmp/linked.html"
      mv "$tmp/linked.html" "$tmp/$name.html"
      ;;
  esac
  # 1 行目（<!DOCTYPE html>）の次に注を入れる。
  { sed -n 1p "$tmp/$name.html"; echo "$note"; sed '1d' "$tmp/$name.html"; } > "$file"
  echo "描いた: docs/src/figures/$name.html"
  rm -r "$tmp"
done

if $check && [ "$status" = 0 ]; then
  echo "OK: 本の図は元と合う（元 ${#sources[@]} つ）"
fi
exit "$status"
