# syntax=docker/dockerfile:1
FROM node:24-trixie-slim AS web
WORKDIR /src/web
RUN npm install --global pnpm@10.6.5
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1.99-slim-trixie AS server
WORKDIR /src
RUN apt-get update && apt-get install --yes --no-install-recommends gcc libc6-dev
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY --from=web /src/web/build web/build
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --package shelfphonic-server \
    && cp target/release/shelfphonic /shelfphonic

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates ffmpeg poppler-utils poppler-data \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --user-group --no-create-home --shell /usr/sbin/nologin shelfphonic \
    && install --directory --owner=shelfphonic --group=shelfphonic /data /media
COPY --from=server /shelfphonic /usr/local/bin/shelfphonic
# The MALLOC settings make the C library return memory after a scan. See docs/performance.
ENV SHELFPHONIC_DATA_DIR=/data \
    SHELFPHONIC_LISTEN=0.0.0.0:8484 \
    MALLOC_ARENA_MAX=2 \
    MALLOC_TRIM_THRESHOLD_=131072 \
    MALLOC_MMAP_THRESHOLD_=131072
USER 1000:1000
VOLUME /data
EXPOSE 8484
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s CMD ["shelfphonic", "healthcheck"]
ENTRYPOINT ["shelfphonic"]
