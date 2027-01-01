#!/usr/bin/env bash
# 出したバージョンを書き写した所（README.md・本の run.md）のバージョンが、Cargo.toml のバージョンと同じかを見る。
# release の手順（docs/src/release.md）の 1 で、バージョンを上げる PR に書き写すのを忘れると、ここで落ちる。
#   見る形: image の名 `actions-stopwatch:v<バージョン>` と、行の頭の `v<バージョン> を出した`（バージョンは `<数>.<数>.<数>`（4 つ以上の組も当てて落とす）と、付くなら `-rc.1` などの後ろ。
#   `v<version>` のような置き字は見ない）
#   1. 当たったバージョンが、全て Cargo.toml の初めの `version = "…"` の行の値と同じ
#   2. 見る file のどれにも、当たる物が 1 つはある（書き写す所を消して、確かめが空振りするのを止める）
#   3. --released を前に付けた file（既定は README.md）には、行の頭の `v<バージョン> を出した` が 1 つはある
#      （1 文の書き方が替わって、同じ行の image の名だけが見られて通るのを止める）
# Cargo.toml のバージョンが pre-release（`-` の付く物。rc など）の時は、docs は前に出したバージョンを指したままにする
# （動かすのは、出したバージョン）。その間は 1 の代わりに、当たったバージョンが全て同じで、pre-release でも、
# これから出すバージョン（1.3.0-rc.1 の時の 1.3.0）でもないことを見る。
# 1 つでも外れれば、file と行を出して exit 1。
# 使い方: ci/check-docs-version.sh [Cargo.toml の path [[--released] file…]]
#   （既定は repo の Cargo.toml と --released README.md・docs/src/run.md）
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cargo=${1:-$root/Cargo.toml}
[ "$#" -gt 0 ] && shift
if [ "$#" -eq 0 ]; then
  set -- --released "$root/README.md" "$root/docs/src/run.md"
fi

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$cargo" | head -1)
if [ -z "$version" ]; then
  echo "NG: $cargo に \`version = \"…\"\` の行が無い" >&2
  exit 1
fi

python3 - "$version" "$@" <<'PY'
import re, sys

version, args = sys.argv[1], sys.argv[2:]
files, released = [], False
for a in args:
    if a == '--released':
        released = True
        continue
    files.append((a, released))
    released = False

prerelease = '-' in version
# バージョンの後ろの文の点（「…v2.2.2.」）をバージョンに含めず、v1.2.30・v1.2.3.4 の頭だけを当てることもしない（1.2.3.4 は 1.2.3.4 で当てて落とす）。
ver = r'(\d+(?:\.\d+){2,}(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?)(?![0-9A-Za-z]|\.[0-9A-Za-z])'
image = re.compile(r'actions-stopwatch:v' + ver)
head = re.compile(r'^v' + ver + r' を出した')
bad, seen = [], []
for path, need_head in files:
    found = heads = 0
    for n, line in enumerate(open(path, encoding='utf-8'), 1):
        hits = [(m.group(1), 'image') for m in image.finditer(line)]
        hits += [(m.group(1), 'head') for m in head.finditer(line)]
        for got, kind in hits:
            found += 1
            heads += kind == 'head'
            seen.append((got, f'{path}:{n}'))
            if prerelease:
                if '-' in got:
                    bad.append(f'{path}:{n}: pre-release のバージョン {got} を書いている（出したバージョンのままにする）: {line.strip()[:120]}')
                elif got == version.split('-')[0]:
                    bad.append(f'{path}:{n}: まだ出していないバージョン {got} を書いている（{version} の間は、出したバージョンのままにする）: {line.strip()[:120]}')
            elif got != version:
                bad.append(f'{path}:{n}: バージョンが {got}（Cargo.toml は {version}）: {line.strip()[:120]}')
    if found == 0:
        bad.append(f'{path}: 出したバージョンを書いた所（actions-stopwatch:v<バージョン> か、行の頭の v<バージョン> を出した）が無い')
    elif need_head and heads == 0:
        bad.append(f'{path}: 行の頭の「v<バージョン> を出した」の 1 文が無い（書き方が替わると、その 1 文のバージョンを見られない）')
if prerelease:
    kinds = sorted({got for got, _ in seen})
    if len(kinds) > 1:
        bad.append(f'書き写したバージョンがそろっていない（{"・".join(kinds)}）: ' + '・'.join(f'{w} は {g}' for g, w in seen))
for b in bad:
    print(b, file=sys.stderr)
if bad:
    print(f'NG: 書き写したバージョンが Cargo.toml のバージョン {version} と合わない（上の行）。release の手順（docs/src/release.md）の 1 で、バージョンを上げる PR に一緒に直す', file=sys.stderr)
    sys.exit(1)
if prerelease:
    print(f'ok: Cargo.toml のバージョン {version} は pre-release。書き写したバージョンは、全て出したバージョン {seen[0][0]} でそろっている')
else:
    print(f'ok: 書き写したバージョンは、全て Cargo.toml のバージョン {version} と同じ')
PY
