# actions-stopwatch の image。build の段で静的な binary と許しの文の一覧を作り、動かす段は空の image に
# binary 3 つ・空の /data・/licenses（配る時に添える許しの文）だけを置く。
# 起動役（/actions-stopwatch-launcher）が、隣に置いた server と収集を起こす。
# CLI は image に入れない（使う所で cargo install する。docs/src/run.md）。
# build の段の Rust のバージョンは rust-toolchain.toml と合わせる（合わないと、build の中で別のバージョンを取りに行く）。
# image は Amazon の ECR Public（Docker の公式の image の写し）から取る。ECR Public が取りの量の上限で断った時は、CI が同じ digest を
# mirror.gcr.io から取って build に渡す（ci/pull-image.sh の --contexts）。
FROM public.ecr.aws/docker/library/rust:1.100.0-alpine@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS build
RUN apk add --no-cache musl-dev curl
# cargo-about（第三者の許しの文の一覧を作る道具）の release の binary。digest を確かめてから置く。
# バージョンを上げる時は、バージョンと 2 つの digest（release の *.sha256 の字）を一緒に替える。
RUN set -eu; arch="$(uname -m)"; \
    case "$arch" in \
      aarch64) sum=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e ;; \
      x86_64) sum=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 ;; \
      *) echo "cargo-about の digest が無い arch: $arch" >&2; exit 1 ;; \
    esac; \
    name="cargo-about-0.9.3-$arch-unknown-linux-musl"; \
    curl -fsSL --retry 3 --retry-all-errors --retry-delay 5 --connect-timeout 20 -o /tmp/cargo-about.tar.gz \
      "https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/$name.tar.gz"; \
    echo "$sum  /tmp/cargo-about.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/cargo-about.tar.gz -C /usr/local/bin --strip-components=1 "$name/cargo-about"; \
    rm /tmp/cargo-about.tar.gz
WORKDIR /src
COPY . .
RUN cargo build --release --locked \
      -p actions-stopwatch-launcher -p actions-stopwatch-server -p actions-stopwatch-collector \
 && mkdir /data
# 許しの文: 第三者の crate の一覧（binary ごとに 1 つ。cargo-about。about.toml・about.hbs）・Rust の std とその依存
# （toolchain が持つ COPYRIGHT-library.html）・static に入る musl libc（licenses/musl-COPYRIGHT）・LICENSE も authors も
# 持たない crate の著作権の行（licenses/third-party-holders.txt）・actions-stopwatch 自身の LICENSE。
# --frozen（offline）にするため、先に cargo fetch で全ての target の crate を取る。
RUN set -eu; cargo fetch --locked; mkdir /licenses; \
    for name in launcher server collector; do \
      cargo about generate --frozen --fail -m "crates/$name/Cargo.toml" \
        -o "/licenses/actions-stopwatch-$name.third-party.txt" about.hbs; \
    done; \
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" /licenses/rust-std-COPYRIGHT.html; \
    cp licenses/musl-COPYRIGHT licenses/third-party-holders.txt /licenses/; \
    cp LICENSE /licenses/actions-stopwatch-LICENSE

FROM scratch
COPY --from=build \
  /src/target/release/actions-stopwatch-launcher \
  /src/target/release/actions-stopwatch-server \
  /src/target/release/actions-stopwatch-collector \
  /
# DB の置き場。動かす時に volume を付ける。
COPY --from=build /data /data
COPY --from=build /licenses /licenses
ENV ACTIONS_STOPWATCH_DB=/data/actions-stopwatch.db ACTIONS_STOPWATCH_LISTEN=0.0.0.0:8809
EXPOSE 8809
ENTRYPOINT ["/actions-stopwatch-launcher"]
