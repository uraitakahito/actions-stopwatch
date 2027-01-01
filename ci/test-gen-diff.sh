#!/usr/bin/env bash
# ci/gen.sh --diff の試験: 定義を壊す形に変えると exit 1 になり、変えなければ通るか、を見る。
# 壊す変わりは 3 つ: 必須の項目を足す・項目の型を替える・操作を外す。それぞれ smithy diff の事の名（AddedRequiredMember など）が出るかも見る。
# 壊しても、バージョンの大きい数を上げていれば通すか（わざと入れる壊す変わり）、小さい数だけなら止めるかも見る。
# repo を一時の folder に clone し、今の ci/gen.sh・model/・Cargo.toml を写して commit し、今のバージョンの release の tag を打ってから
# （比べる相手を今の定義にする。本物の tag の定義が今と違っても試験は揺れない）、定義を書き替えて流す。
# repo の中の物は変えない。Smithy の CLI と jar は ci/gen.sh の cache を使う（CI では job model の cache）。
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# repo ごとに違う所: 書き替える定義の file と、壊す変わり 3 つの書き替え（perl の s///。1 つ目に当たった所だけ替える）。
model=model/model/actions-stopwatch.smithy
add_required='s/(\noperation GetHealth \{\n    input := \{)\}/$1\n        \@required\n        addedForTest: String\n    }/'
change_type='s/(\n        status): String\n/$1: Integer\n/'
remove_operation='s/(\n    operations: \[\n        GetHealth\n)        \w+\n/$1/'

ng() {
  echo "NG: $*" >&2
  exit 1
}

# 試すたびに、今の repo の写しを作り直し、今の定義に今のバージョンの tag を打つ（バージョンの後ろの - からは除く。gen.sh は - の付く tag を選ばない）。
fresh() {
  local version
  rm -rf "$work/repo"
  git clone --quiet "$root" "$work/repo"
  rm -rf "$work/repo/model"
  (cd "$root" && tar -c --exclude model/build ci/gen.sh model Cargo.toml) | tar -x -C "$work/repo"
  version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$work/repo/Cargo.toml" | head -1)
  [ -n "$version" ] || ng "Cargo.toml に version の行が無い"
  git -C "$work/repo" add ci/gen.sh model Cargo.toml
  git -C "$work/repo" -c user.name=test -c user.email=test@example.invalid commit --quiet --no-verify --allow-empty -m "今の定義"
  git -C "$work/repo" tag -f "v${version%%-*}" >/dev/null
}

# 定義を perl の置き換え（1 つ）で書き替える。当たらなければ試験の誤り。
edit() {
  cp "$work/repo/$model" "$work/before"
  perl -0pi -e "$1" "$work/repo/$model"
  ! cmp -s "$work/before" "$work/repo/$model" || ng "試験の書き替えが定義に当たらない: $1"
}

# バージョンの大きい数を上げる（1.0.0 からは 1 つ目の数、0.x の間は 2 つ目の数）。
bump_major() {
  local manifest="$work/repo/Cargo.toml" version major minor next
  version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$manifest" | head -1)
  IFS=. read -r major minor _ <<<"${version%%-*}"
  if [ "$major" = 0 ]; then next="0.$((minor + 1)).0"; else next="$((major + 1)).0.0"; fi
  perl -0pi -e "s/\\nversion = \"\\Q$version\\E\"\\n/\\nversion = \"$next\"\\n/" "$manifest"
  grep -qx "version = \"$next\"" "$manifest" || ng "試験のバージョンの上げが Cargo.toml に当たらない"
}

# バージョンの小さい数（1 つ目の数でも 0.x の 2 つ目の数でもない、3 つ目の数）を上げる。
bump_patch() {
  local manifest="$work/repo/Cargo.toml" version major minor patch next
  version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$manifest" | head -1)
  IFS=. read -r major minor patch <<<"${version%%-*}"
  next="$major.$minor.$((patch + 1))"
  perl -0pi -e "s/\\nversion = \"\\Q$version\\E\"\\n/\\nversion = \"$next\"\\n/" "$manifest"
  grep -qx "version = \"$next\"" "$manifest" || ng "試験のバージョンの上げが Cargo.toml に当たらない"
}

# 名: 書き替え（空なら書き替えない）: バージョンを上げるか（major・patch か空）: 待つ終わりのコード: 出るはずの字
run_case() {
  local name=$1 subst=$2 bump=$3 want=$4 expect=$5 code
  fresh
  [ -z "$subst" ] || edit "$subst"
  case "$bump" in
    major) bump_major ;;
    patch) bump_patch ;;
  esac
  set +e
  "$work/repo/ci/gen.sh" --diff >"$work/out" 2>&1
  code=$?
  set -e
  if [ "$code" != "$want" ] || ! grep -q -- "$expect" "$work/out"; then
    cat "$work/out" >&2
    ng "ci/gen.sh --diff が「${name}」を見分けなかった（終わりのコード ${code}。${want} のはず。「${expect}」が出るはず）"
  fi
  echo "ok: ${name}（終わりのコード ${code}）"
}

run_case "定義を変えない" "" "" 0 "壊す形に変わっていない"
run_case "必須の項目を足す" "$add_required" "" 1 AddedRequiredMember
run_case "項目の型を替える" "$change_type" "" 1 ChangedMemberTarget
run_case "操作を外す" "$remove_operation" "" 1 RemovedOperationBinding
run_case "操作を外し、バージョンの大きい数を上げる" "$remove_operation" major 0 "バージョンの大きい数を上げた"
run_case "操作を外し、バージョンの小さい数だけを上げる" "$remove_operation" patch 1 RemovedOperationBinding
echo "ci/gen.sh --diff は、壊す変わり 3 つを止め、変えない定義とバージョンの大きい数を上げた壊す変わりを通し、小さい数だけを上げた壊す変わりを止めた"
