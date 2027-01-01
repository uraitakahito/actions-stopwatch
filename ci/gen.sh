#!/usr/bin/env bash
# 定義（model/）から、server の骨（crates/actions-stopwatch-sdk/）と CLI が使う呼ぶ側の crate（crates/actions-stopwatch-client/）を作り直す。
# 生成した物は repo に入れ、手で直さない。
#   ci/gen.sh           作り直して 2 つの crate を置き換える
#   ci/gen.sh --check   作り直した物と、入れてある物が同じかを見る（CI が流す）。違えば exit 1
#   ci/gen.sh --diff    定義を、定義の入った最新の release の tag（v*。バージョンの後ろに - の付く物（rc など）は除く）と比べ、壊す変わり（DANGER 以上）があれば exit 1（CI が流す）。
#                       わざと壊す時は、同じ PR で Cargo.toml のバージョンの大きい数（0.x の間は 2 つ目の数）を上げる。上げていれば比べずに通す
#                       （バージョンを上げてから、そのバージョンの tag を出すまでは、どの PR も比べない。バージョンは release の直前の PR で上げる）
#                       定義の入った tag がまだ無ければ、比べずに通す
#   ci/gen.sh --lock    生成器とその依存の jar の一覧（model/smithy-lock.json。smithy lock が書く）を作り直す。
#                       model/smithy-build.json の Maven の依存か取り先（.maven.repositories）を変えたら流し、一緒に commit する
#                       （Smithy の CLI が、取り先の並びの順に聞く）
# 要る物: curl（8.1 から。取り損ねの host を出すため）・unzip・jq・shasum か（sha256sum と sha1sum）・rustfmt（rustup。rust-toolchain.toml のバージョン）。Smithy の CLI は JRE を同梱しているので、Java は要らない。
# 生成器のバージョンは model/smithy-build.json に書く。そこに名指した Maven の物は、公開から 2 日たっていなければ使わない。
# 生成器とその依存の jar は、model/smithy-lock.json の一覧（バージョンと sha1）のとおりに取って確かめ、Smithy の CLI に classpath で渡す
# （下の 3。Smithy の CLI には Maven で依存を解かせない）。
# 作るのは repo の中（model/build。git は無視）。字の並びは rust-toolchain.toml のバージョンの rustfmt で整える（下の 5）。
# macOS の bash（3.2）でも動く書き方にする。
set -euo pipefail

SMITHY_VERSION=1.74.1
# release の digest（https://github.com/smithy-lang/smithy/releases/tag/1.74.1）。
# バージョンは model/smithy-build.json の trait の package（smithy-aws-traits など）と同じにする。上げる時は 2 か所と digest を一緒に替える。
# 上げたら、下の smithy_cp が寄りかかる CLI の形（lib/*.jar・bin/java・main class の software.amazon.smithy.cli.SmithyCli・
# 依存の空な設定で classpath の定義を読むこと）が変わっていないかも見る（変われば --check が落ちる）。
sha_for() {
  case "$1" in
    darwin-aarch64) echo ebb5e931936aa503055b4620c4981319f2b060656482553ada0151235ff0f1ac ;;
    darwin-x86_64) echo 06b5fa6660fd3ab0281511af1d04f3128e10fa6220c552bc2b94ff18d660886d ;;
    linux-aarch64) echo c563b5387c66fe04b8c459178dfcc08316798bc107c03fd92474dd8a0c028850 ;;
    linux-x86_64) echo 6b50c0b9f2443400bb7115b9badb54b3609816ec5fb4f625954eadd2f6b2f52a ;;
    *) return 1 ;;
  esac
}
MIN_AGE_SECONDS=$((2 * 24 * 60 * 60))
# つなぎの一時の失敗（github.com や Maven Central への時間切れ）は、少し待って送り直す。
# 送り直すのは時間切れ・429・5xx・つなぐ前の断り。404 などの書き違いは早く落とす（--retry-all-errors は使わない）。
# 429（混んだ時の断り）は、送り直しの 25 秒ほどでは収まらないことがある。github.com の zip は、CI では認証を付けて取り
# （下の fetch_smithy_cli）、Maven の物は、429 を返さない Google のミラーに先に聞き（下の fetch_first）、CI の cache にも置く。
CURL_RETRY="--retry 5 --retry-connrefused --retry-delay 5 --connect-timeout 20"
# Maven の物（pom の見出しと jar）を取る時の、1 回の要求の上限の秒（繋がった後に答えない置き場で止まり続けないため）。
POM_MAX_TIME=30
JAR_MAX_TIME=120

root=$(cd "$(dirname "$0")/.." && pwd)
# 作る crate: 生成器の plugin の名と、置き場。
crates="rust-server-codegen:crates/actions-stopwatch-sdk rust-client-codegen:crates/actions-stopwatch-client"
check=false
diff_mode=false
lock_mode=false
case "${1:-}" in
  --check) check=true ;;
  --diff) diff_mode=true ;;
  --lock) lock_mode=true ;;
  "") ;;
  *) echo "使い方: ci/gen.sh [--check|--diff|--lock]" >&2; exit 2 ;;
esac

ng() {
  echo "NG: $*" >&2
  exit 1
}
# Maven の物の取り先の並び（model/smithy-build.json の .maven.repositories の url）。並びの順に聞き、取れなければ次へ進む。
# 1 番目は Google の Maven Central のミラー（429 を返さないが、写しが数時間遅れる）、2 番目は Maven Central（予備）。
# 並びが無ければ止める（黙って Maven Central だけに戻さない）。
repos=$(jq -r '.maven.repositories // [] | .[] | .url // ""' "$root/model/smithy-build.json") ||
  ng "model/smithy-build.json を JSON として読めない"
[ -n "$repos" ] || ng "model/smithy-build.json に Maven の取り先（.maven.repositories）が無い"
for base in $repos; do
  echo "$base" | grep -Eqx 'https://[A-Za-z0-9.-]+(/[A-Za-z0-9._-]+)*' || ng "Maven の取り先の形が違う: $base"
done
# fetch_first <出す file> <置き場の中の path> <上限の秒> [curl の旗…]: 取り先の並びを順に試す。
# 取れたら、取れた host を fetched_host に置いて 0 を返す。404・送り直しの後も 429・5xx・時間切れなら、host と code の行を出して
# 次の取り先へ進む。みな落ちたら、最後に答えた host と code を fetch_where に置いて 1 を返す。
# 1 回の要求は上限の秒で切り、送り直しも上限の秒の内で止める（--retry-max-time）。答えない置き場で長く止まらないため。
# 404（ミラーにまだ写っていない）のほかで落ちた取り先は、この run の間はもう聞かない（同じ置き場で、jar ごとに待たないため）。
skipped_repos=" "
fetch_first() {
  local out=$1 path=$2 max=$3 base where
  shift 3
  fetch_where=
  for base in $repos; do
    case "$skipped_repos" in *" $base "*) continue ;; esac
    if where=$(curl -fsSL $CURL_RETRY --max-time "$max" --retry-max-time "$max" "$@" -o "$out" -w '%{urle.host} %{http_code}' "$base/$path"); then
      fetched_host=${where% *}
      return 0
    fi
    fetch_where=$where
    if [ "${where##* }" = 404 ]; then
      echo "${where% *} で 404。次の取り先へ: $path" >&2
    else
      skipped_repos="$skipped_repos$base "
      echo "${where% *} で ${where##* }。次の取り先へ（この run では、もう ${where% *} に聞かない）: $path" >&2
    fi
  done
  return 1
}
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
sha1() { if command -v sha1sum >/dev/null; then sha1sum "$1" | cut -d' ' -f1; else shasum -a 1 "$1" | cut -d' ' -f1; fi; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# zip を取る。CI で GITHUB_TOKEN が在れば、認証を付けて releases API から取る。
# 認証の無い github.com への要求は出どころの IP で数えられ、runner は IP を分け合うので、混むと 429 で断られる
# （断った host は確かめていない。次に落ちたら、curl_zip が出す host で見分ける。転送先の置き場が
# 断っていたなら、token では直らない）。
# token は CI（GITHUB_ACTIONS が true）でだけ GITHUB_TOKEN から読む（手元の shell にほかの用の token があっても、api.github.com へ
# 送らない）。命令の行に書かず、$work（終わりに消す）の中の file から -H @ で渡す（ps にも log にも出さない）。API が返す
# asset の転送先（置き場の host）へは、host が替わるので curl が Authorization を送らない（--location-trusted は使わない）。
# token が無い時（手元）は、認証なしで取る。API が断った時は、認証なしへ戻さずに落とす（黙って戻すと、CI の token の
# 道が壊れても気づかない）。取った後の digest の確かめは、どちらの道でも同じ。
# zip を取り損ねた時は、最後に答えた host と状態の code を出す（429 を返したのが github.com・api.github.com か、転送先の
# 置き場か、を次に見分けるため。転送先の URL は署名の query を持つので、全体は出さない）。
curl_zip() {
  local where
  where=$(curl -fsSL $CURL_RETRY -w '%{urle.host} %{http_code}' "$@") ||
    ng "Smithy の CLI の zip を取れない（最後に答えた host と code: ${where:-無し}）"
}
fetch_smithy_cli() {
  local out=$1 token="" auth release code hint="" asset
  [ "${GITHUB_ACTIONS:-}" != true ] || token=${GITHUB_TOKEN:-}
  if [ -z "$token" ]; then
    curl_zip -o "$out" "https://github.com/smithy-lang/smithy/releases/download/$SMITHY_VERSION/smithy-cli-$platform.zip"
    return
  fi
  auth="$work/github-auth"
  release="$work/github-release.json"
  (umask 077 && printf 'Authorization: Bearer %s\n' "$token" >"$auth")
  if ! code=$(curl -fsSL $CURL_RETRY -H "@$auth" -H 'Accept: application/vnd.github+json' -w '%{http_code}' -o "$release" \
    "https://api.github.com/repos/smithy-lang/smithy/releases/tags/$SMITHY_VERSION"); then
    [ "$code" != 401 ] || hint="。token が断られた。step の GITHUB_TOKEN を見る"
    ng "Smithy の $SMITHY_VERSION の release を GitHub の API で読めない（api.github.com が答えた code: ${code:-無し}${hint}）"
  fi
  asset=$(jq -r --arg name "smithy-cli-$platform.zip" '[.assets[] | select(.name == $name) | .url] | if length == 1 then .[0] else "" end' "$release") ||
    ng "Smithy の $SMITHY_VERSION の release の答えを jq で読めない（jq が無いか、api.github.com の答えが JSON でない）"
  # token を渡すのは GitHub の API の asset だけ（API の答えが思わぬ URL を返しても、そこへは送らない）。
  case "$asset" in
    https://api.github.com/repos/smithy-lang/smithy/releases/assets/*) ;;
    *) ng "Smithy の $SMITHY_VERSION の release に smithy-cli-$platform.zip の asset が無い" ;;
  esac
  curl_zip -H "@$auth" -H 'Accept: application/octet-stream' -o "$out" "$asset"
  rm -f "$auth"
}
# 1. Smithy の CLI を取る（バージョンと digest を確かめ、cache に置く）。
os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
[ "$arch" = arm64 ] && arch=aarch64
platform="$os-$arch"
want=$(sha_for "$platform") || ng "Smithy の CLI の無い platform: $platform"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/actions-stopwatch-smithy/$SMITHY_VERSION-$platform"
cli="$cache/smithy-cli-$platform"
smithy="$cli/bin/smithy"
# cache（手元の folder と、CI の actions/cache）には、取った zip を残す。毎回 zip の digest を見てから、zip から開き直す
# （開いた物を cache から戻してそのまま使うと、digest を見ないまま走らせることになるため）。
zip="$cache/cli.zip"
if [ ! -f "$zip" ] || [ "$(sha256 "$zip")" != "$want" ]; then
  rm -rf "$cache"
  mkdir -p "$cache"
  fetch_smithy_cli "$zip"
  got=$(sha256 "$zip")
  [ "$got" = "$want" ] || ng "Smithy の CLI の digest が違う（${got}。$want のはず）"
fi
rm -rf "$cache/smithy-cli-$platform"
unzip -q -o "$zip" -d "$cache"
[ -x "$smithy" ] || ng "Smithy の CLI の zip に bin/smithy が無い"

# 2. 生成器（Maven の物）が、公開から 2 日たっているか。
# 依存は JSON として読む（.maven.dependencies）。どれも group:artifact:バージョン の形でなければ断る。
# 公開の時刻は増えないので、一度 2 日を越えたと見た物は、cache に印を置き、次からは Maven Central に聞かない
# （CI で何度も流すと、Maven Central が 429 で断ることがあった）。
now=$(date -u +%s)
deps=$(jq -r '.maven.dependencies // [] | .[]' "$root/model/smithy-build.json") || ng "model/smithy-build.json を JSON として読めない"
[ -n "$deps" ] || ng "model/smithy-build.json に Maven の依存が無い"
# 置き場の名に決まりの秒を入れる（CI は前の cache を戻すので、決まりを変えた時に前の印を使わないため）。
aged="$cache/maven-aged-$MIN_AGE_SECONDS"
mkdir -p "$aged"
for dep in $deps; do
  echo "$dep" | grep -Eqx '[a-zA-Z0-9._-]+:[a-zA-Z0-9._-]+:[0-9][a-zA-Z0-9._-]*' || ng "Maven の依存の形が違う: $dep"
  [ -f "$aged/$dep" ] && continue
  group=${dep%%:*}
  rest=${dep#*:}
  artifact=${rest%%:*}
  version=${rest#*:}
  pom="$(echo "$group" | tr . /)/$artifact/$version/$artifact-$version.pom"
  # 取り損ねた時は、最後に答えた host と code を出す（無いと pipe の終わりで黙って curl の 22 で落ち、何が断ったか分からない。
  # Maven Central が 429 を返した時がそうだった）。
  fetch_first "$work/pom-head" "$pom" "$POM_MAX_TIME" -I ||
    ng "$dep の pom の見出しを取れない（最後に答えた host と code: ${fetch_where:-無し}）"
  modified=$(tr -d '\r' <"$work/pom-head" | sed -n 's/^[Ll]ast-[Mm]odified: //p')
  [ -n "$modified" ] || ng "$dep の公開の時刻を読めない（${fetched_host} の ${pom}）"
  if date -u -d "$modified" +%s >/dev/null 2>&1; then
    published=$(date -u -d "$modified" +%s)
  else
    published=$(LC_ALL=C date -u -j -f '%a, %d %b %Y %H:%M:%S GMT' "$modified" +%s)
  fi
  [ $((now - published)) -ge $MIN_AGE_SECONDS ] || ng "$dep は公開から 2 日たっていない（${modified}）"
  : >"$aged/$dep"
done

lock="$root/model/smithy-lock.json"
if $lock_mode; then
  # smithy lock は Maven で依存を解き、jar の一覧と sha1 を model/smithy-lock.json に書く。
  (cd "$root/model" && "$smithy" lock --quiet) || ng "smithy lock が落ちた"
  echo "作り直した: model/smithy-lock.json"
  exit 0
fi

# 3. 生成器とその依存の jar を、model/smithy-lock.json の一覧のとおりに取り、sha1 を見て、classpath にする。
# Smithy の CLI に Maven で依存を解かせると、smithy-rs の生成器の POM が名指す、無いバージョン（kotlin-stdlib-jdk8 の unspecified）の POM を
# 毎回 Maven Central に聞きに行く。404 なら捨てるが、429・5xx・時間切れだと「Failed to collect dependencies」で落ちる。
# 無い物は ~/.m2 の cache にも残らないので、cache でも防げない。一覧の jar を取るのは cache に無い時だけで、取る物はみな在る。
# 一覧が古いかは、名指した依存が一覧に在るかでだけ見る。依存を抜いた時も --lock で作り直す（抜いた jar が classpath に残るため）。
[ -f "$lock" ] || ng "model/smithy-lock.json が無い（ci/gen.sh --lock で作る）"
# 一覧の取り先の並びが、設定の並びと同じか（Smithy の CLI には依存を抜いた設定を渡すので、CLI の一覧の検査が働かない）。
lock_repos=$(jq -r '.repositories // [] | .[]' "$lock") || ng "model/smithy-lock.json を JSON として読めない"
[ "$lock_repos" = "$repos" ] ||
  ng "model/smithy-lock.json の取り先の並びが、model/smithy-build.json と違う（ci/gen.sh --lock で作り直す）"
for dep in $deps; do
  jq -e --arg d "$dep" '.artifacts | has($d)' "$lock" >/dev/null ||
    ng "$dep が model/smithy-lock.json に無い（model/smithy-build.json を変えたら ci/gen.sh --lock で作り直す）"
done
artifacts=$(jq -r '.artifacts | to_entries[] | "\(.key) \(.value.sha1)"' "$lock") || ng "model/smithy-lock.json を JSON として読めない"
[ -n "$artifacts" ] || ng "model/smithy-lock.json に jar が無い"
jars="$cache/jars"
: >"$work/fetched"
classpath="$cli/lib/*"
while read -r coord want_sha1; do
  echo "$coord" | grep -Eqx '[a-zA-Z0-9._-]+:[a-zA-Z0-9._-]+:[0-9][a-zA-Z0-9._-]*' || ng "model/smithy-lock.json の jar の形が違う: $coord"
  echo "$want_sha1" | grep -Eqx '[0-9a-f]{40}' || ng "model/smithy-lock.json の $coord の sha1 の形が違う"
  group=${coord%%:*}
  rest=${coord#*:}
  artifact=${rest%%:*}
  version=${rest#*:}
  path="$(echo "$group" | tr . /)/$artifact/$version/$artifact-$version.jar"
  jar="$jars/$path"
  if [ ! -f "$jar" ] || [ "$(sha1 "$jar")" != "$want_sha1" ]; then
    mkdir -p "$(dirname "$jar")"
    fetch_first "$jar.part" "$path" "$JAR_MAX_TIME" || {
      rm -f "$jar.part"
      ng "$coord の jar を取れない（最後に答えた host と code: ${fetch_where:-無し}）"
    }
    mv "$jar.part" "$jar"
    got=$(sha1 "$jar")
    # sha1 が違えば、次の取り先へ落とさずに止める（404 と違い、中身の誤りか差し替えなので、人が見る）。
    [ "$got" = "$want_sha1" ] || ng "$coord の jar の sha1 が違う（${fetched_host} から取った物が ${got}。$want_sha1 のはず）"
    echo "$fetched_host" >>"$work/fetched"
  fi
  classpath="$classpath:$jar"
done <<<"$artifacts"
# 取った jar の数を、取り先ごとに出す（cache から使った物は数えない。後で予備に落ちた数を数えるため）。
summary=
for base in $repos; do
  host=${base#https://}
  host=${host%%/*}
  n=$(grep -cx "$host" "$work/fetched" || true)
  summary="$summary${summary:+ / }$host $n 個"
done
echo "jar を取った先: $summary"
# Smithy の CLI には、model/smithy-build.json から Maven の依存を抜いた設定を渡し、jar は classpath に足して起こす。
# 依存の無い設定では Maven で何も解かず、定義（trait など）と生成器を classpath の jar から読む。
# maven の欄は消さずに依存だけを空にする。Smithy の CLI は、設定に maven の欄が在り SMITHY_DEPENDENCY_MODE が standard の時だけ、
# classpath の jar の中の定義を読む（ModelBuilder.shouldDiscoverDependencies）。手元の環境に左右されないよう、standard を名指す。
# 設定の置き場が変わるので、sources・imports は model/ からの絶対の path にする。
config="$work/smithy-build.json"
jq --arg dir "$root/model" '
  def abs: map(if startswith("/") then . else $dir + "/" + . end);
  .maven.dependencies = []
  | if has("sources") then .sources |= abs else . end
  | if has("imports") then .imports |= abs else . end
' "$root/model/smithy-build.json" >"$config" || ng "model/smithy-build.json から Smithy の CLI に渡す設定を作れない"
smithy_cp() {
  (cd "$root/model" && SMITHY_DEPENDENCY_MODE=standard "$cli/bin/java" -XX:-UsePerfData -classpath "$classpath" software.amazon.smithy.cli.SmithyCli "$@" -c "$config")
}

# 4. 壊す変わりを見る（--diff）。
if $diff_mode; then
  base=""
  for tag in $(git -C "$root" tag --list 'v*' --sort=-version:refname | grep -v -- '-'); do
    if git -C "$root" cat-file -e "$tag:model/smithy-build.json" 2>/dev/null; then
      base=$tag
      break
    fi
  done
  if [ -z "$base" ]; then
    echo "定義の入った release の tag がまだ無いので、比べない"
    exit 0
  fi
  # わざと入れる壊す変わりは、バージョン（Cargo.toml の初めの version）の大きい数を、比べる tag から上げて通す（比べない）。
  # 大きい数は、1.0.0 からは 1 つ目の数、0.x の間は 2 つ目の数（semver）。バージョンを上げずに壊すと、下で落ちる。
  now_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
  [ -n "$now_version" ] || ng "Cargo.toml に \`version = \"…\"\` の行が無い"
  IFS=. read -r old_major old_minor _ <<<"${base#v}"
  IFS=. read -r new_major new_minor _ <<<"$now_version"
  if { [ "$old_major" = 0 ] && { [ "$new_major" -gt 0 ] || [ "$new_minor" -gt "$old_minor" ]; }; } ||
    { [ "$old_major" != 0 ] && [ "$new_major" -gt "$old_major" ]; }; then
    echo "バージョンの大きい数を上げた（${base#v} → ${now_version}）ので、壊す変わりを許し、$base と比べない"
    exit 0
  fi
  # 古い定義は tag の model/ を一時の folder に取り出し、--mode project で比べる。--mode git は tag を repo の根に取り出し、
  # 設定（smithy-build.json）をそこで探すため、model/ の下に置いた設定が見つからず、古い定義を空として読んでいた
  # （何でも「足した」に見え、壊す変わりを 1 つも止めなかった）。取り出した model/ の設定の sources で古い定義を読む。
  old="$work/old"
  mkdir -p "$old"
  git -C "$root" archive "$base" model | tar -x -C "$old" || ng "$base の model/ を取り出せない"
  # 設定が無いと、Smithy は古い定義を空として読み、何でも通す（この欠陥に黙って戻る）ので、先に断る。
  [ -f "$old/model/smithy-build.json" ] || ng "$base の model/ に smithy-build.json が無い（古い定義を読めない）"
  smithy_cp diff --mode project --old "$old/model" --severity DANGER || ng "定義が $base から壊す形に変わった（上の DANGER・ERROR）"
  echo "定義は $base から壊す形に変わっていない"
  exit 0
fi

# 5. 作る（repo の中の model/build で。git は無視する）。
build="$root/model/build"
rm -rf "$build"
log="$build.log"
smithy_cp build --quiet >"$log" 2>&1 || {
  cat "$log" >&2
  rm -f "$log"
  ng "smithy build が落ちた"
}
rm -f "$log"
bad=0
for pair in $crates; do
  plugin=${pair%%:*}
  dir=${pair#*:}
  made="$build/smithy/source/$plugin"
  out="$root/$dir"
  [ -f "$made/Cargo.toml" ] || ng "$plugin の crate が作られていない"
  # 字の並びを整える。生成器も cargo fmt を流すが、作る folder が workspace の外の扱いになって落ちる（warning で続く）ので、
  # ここで rustfmt を直に流す。repo の中で打つので、rust-toolchain.toml のバージョンの rustfmt が使われる。
  (cd "$root" && find "$made" -name '*.rs' -print0 | xargs -0 rustfmt --edition 2021) || ng "rustfmt が落ちた（${plugin}）"
  # 生成した crate には clippy を掛けない。生成器が付ける断り（lib.rs の頭の allow）は、新しい Rust の lint に追いつかないので、
  # clippy の lint をまとめて外す 1 行を、頭に足す。
  lib="$made/src/lib.rs"
  [ -f "$lib" ] || ng "$plugin の lib.rs が無い"
  { echo '#![allow(clippy::all)]'; cat "$lib"; } >"$lib.new" && mv "$lib.new" "$lib"
  if [ "$plugin" = rust-client-codegen ]; then
    # 呼ぶ側の crate は、既定で https の client（rustls と aws-lc）を引く。CLI が呼ぶのは同じ host の中の http:// だけなので、
    # 既定の features から外し、その 2 つの features も消す（TLS の crate を build せず、license の見張りにも入れない）。
    manifest="$made/Cargo.toml"
    for line in 'default = \["rt-tokio", "rustls", "default-https-client"\]' \
      'rustls = \["aws-smithy-runtime/tls-rustls"\]' \
      'default-https-client = \["aws-smithy-runtime/default-https-client"\]'; do
      grep -qx "$line" "$manifest" || ng "$plugin の Cargo.toml の features が、思った形でない（ci/gen.sh を見直す）: $line"
    done
    sed -e 's/^default = \["rt-tokio", "rustls", "default-https-client"\]$/default = ["rt-tokio"]/' \
      -e '/^rustls = \["aws-smithy-runtime\/tls-rustls"\]$/d' \
      -e '/^default-https-client = \["aws-smithy-runtime\/default-https-client"\]$/d' \
      "$manifest" >"$manifest.new" && mv "$manifest.new" "$manifest"
  fi
  if $check; then
    if ! diff -r "$made" "$out" >"$work/diff.txt"; then
      head -50 "$work/diff.txt" >&2
      echo "NG: $dir/ が定義と合わない。ci/gen.sh を流して、作り直した物を commit する" >&2
      bad=1
    else
      echo "$dir/ は定義（model/）と合っている"
    fi
  else
    rm -rf "$out"
    mkdir -p "$(dirname "$out")"
    cp -R "$made" "$out"
    echo "作り直した: $dir/"
  fi
done
[ "$bad" = 0 ] || exit 1
