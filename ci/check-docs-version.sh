#!/usr/bin/env bash
# 出した版を書き写した所（README.md・本の index.md・run.md）の版が、Cargo.toml の版と同じかを見る。
# release の手順（docs/src/release.md）の 1 で、版を上げる PR に書き写すのを忘れると、ここで落ちる。
#   見る形: image の名 `actions-stopwatch:v<版>` と、行の頭の `v<版> を出した`（版は `<数>.<数>.<数>`（4 つ以上の組も当てて落とす）と、付くなら `-rc.1` などの後ろ。
#   `v<version>` のような置き字は見ない）
#   1. 当たった版が、みな Cargo.toml の初めの `version = "…"` の行の値と同じ
#   2. 見る file のどれにも、当たる物が 1 つはある（書き写す所を消して、確かめが空振りするのを止める）
#   3. --released を前に付けた file（既定は README.md と index.md）には、行の頭の `v<版> を出した` が 1 つはある
#      （1 文の書き方が替わって、同じ行の image の名だけが見られて通るのを止める）
# Cargo.toml の版が pre-release（`-` の付く物。rc など）の時は、docs は前に出した版を指したままにする
# （動かすのは、出した版）。その間は 1 の代わりに、当たった版がみな同じで、pre-release でも、
# これから出す版（1.3.0-rc.1 の時の 1.3.0）でもないことを見る。
# 1 つでも外れれば、file と行を出して exit 1。
# 使い方: ci/check-docs-version.sh [Cargo.toml の path [[--released] file…]]
#   （既定は repo の Cargo.toml と --released README.md・--released docs/src/index.md・docs/src/run.md）
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cargo=${1:-$root/Cargo.toml}
[ "$#" -gt 0 ] && shift
if [ "$#" -eq 0 ]; then
  set -- --released "$root/README.md" --released "$root/docs/src/index.md" "$root/docs/src/run.md"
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
# 版の後ろの文の点（「…v2.2.2.」）を版に含めず、v1.2.30・v1.2.3.4 の頭だけを当てることもしない（1.2.3.4 は 1.2.3.4 で当てて落とす）。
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
                    bad.append(f'{path}:{n}: pre-release の版 {got} を書いている（出した版のままにする）: {line.strip()[:120]}')
                elif got == version.split('-')[0]:
                    bad.append(f'{path}:{n}: まだ出していない版 {got} を書いている（{version} の間は、出した版のままにする）: {line.strip()[:120]}')
            elif got != version:
                bad.append(f'{path}:{n}: 版が {got}（Cargo.toml は {version}）: {line.strip()[:120]}')
    if found == 0:
        bad.append(f'{path}: 出した版を書いた所（actions-stopwatch:v<版> か、行の頭の v<版> を出した）が無い')
    elif need_head and heads == 0:
        bad.append(f'{path}: 行の頭の「v<版> を出した」の 1 文が無い（書き方が替わると、その 1 文の版を見られない）')
if prerelease:
    kinds = sorted({got for got, _ in seen})
    if len(kinds) > 1:
        bad.append(f'書き写した版がそろっていない（{"・".join(kinds)}）: ' + '・'.join(f'{w} は {g}' for g, w in seen))
for b in bad:
    print(b, file=sys.stderr)
if bad:
    print(f'NG: 書き写した版が Cargo.toml の版 {version} と合わない（上の行）。release の手順（docs/src/release.md）の 1 で、版を上げる PR に一緒に直す', file=sys.stderr)
    sys.exit(1)
if prerelease:
    print(f'ok: Cargo.toml の版 {version} は pre-release。書き写した版は、みな出した版 {seen[0][0]} でそろっている')
else:
    print(f'ok: 書き写した版は、みな Cargo.toml の版 {version} と同じ')
PY
