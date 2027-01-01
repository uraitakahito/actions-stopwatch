#!/usr/bin/env bash
# release の tag が、出すバージョンと合うかを見る。合わなければ exit 1（release の workflow は何も作らない）。
#   1. tag が `v<バージョン>` で、<バージョン> が Cargo.toml の初めの `version = "…"` の行の値と同じ
#   2. CHANGELOG.md に、そのバージョンの節（`## <バージョン>` の行）がある
#   3. CHANGELOG.md に「次のバージョン」の節（`## 次のバージョン` か前の字の `## 次の版` で始まる行）が残っていない
#      （バージョンを上げる PR で見出しを替え忘れると、その項がどのバージョンにも載らないまま出るため）
# 試験は ci/test-check-release-version.sh。
# 使い方: ci/check-release-version.sh <tag> [repo の folder（既定は repo の一番上）]
set -euo pipefail

tag=${1-}
here=$(cd "$(dirname "$0")" && pwd)
root=${2:-$(dirname "$here")}

ng() {
  echo "NG: $*" >&2
  exit 1
}

[ -f "$root/Cargo.toml" ] || ng "Cargo.toml が無い: $root"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
[ -n "$version" ] || ng "Cargo.toml に \`version = \"…\"\` の行が無い"
[ "$tag" = "v$version" ] || ng "tag「${tag}」が Cargo.toml のバージョン ${version} と合わない（tag は v${version}）"
[ -f "$root/CHANGELOG.md" ] || ng "CHANGELOG.md が無い"
grep -qxF "## $version" "$root/CHANGELOG.md" || ng "CHANGELOG.md に ${version} の節（## ${version}）が無い"
if grep -n -E '^## 次の(バージョン|版)' "$root/CHANGELOG.md" >&2; then
  ng "CHANGELOG.md に「次のバージョン」の節が残っている（バージョンを上げる PR で見出しを ## ${version} に替えるか、項を ## ${version} の節へ移す）"
fi
echo "tag ${tag} は Cargo.toml のバージョンと CHANGELOG.md の節に合う（「次のバージョン」の節は残っていない）"
