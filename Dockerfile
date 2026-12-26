### FRONT BUILD START ###
FROM --platform=$BUILDPLATFORM docker.io/library/node:20-alpine AS front

WORKDIR /app

ARG REACT_APP_SERVER_HOST='.'
ARG REACT_APP_TMDB_API_KEY=''
ARG PUBLIC_URL=''

ENV REACT_APP_SERVER_HOST=$REACT_APP_SERVER_HOST
ENV REACT_APP_TMDB_API_KEY=$REACT_APP_TMDB_API_KEY
ENV PUBLIC_URL=$PUBLIC_URL
ENV NODE_OPTIONS=--openssl-legacy-provider

COPY ./web/package.json ./web/yarn.lock ./
RUN --mount=type=cache,target=/usr/local/share/.cache/yarn \
    yarn install --frozen-lockfile --network-timeout 600000

# Build front once upon multiarch build
COPY ./web .
RUN yarn run build
### FRONT BUILD END ###


### BUILD TORRSERVER MULTIARCH START ###
FROM --platform=$BUILDPLATFORM docker.io/tonistiigi/xx AS xx

FROM --platform=$BUILDPLATFORM docker.io/library/rust:1-alpine AS builder

COPY --from=xx / /
# `file` is for xx-verify, which would load it after the long build
RUN apk add --no-cache clang file lld

WORKDIR /opt/src

# Crates get their own layer: it is reused until the lists of crates change
COPY ./Cargo.toml ./Cargo.lock ./
COPY ./vendor ./vendor
RUN cargo fetch --locked

COPY ./build.rs ./
COPY ./src ./src
COPY --from=front /app/build ./web/build

ARG TARGETPLATFORM
ARG VERSION=MatriX.Docker
# Extra parts of the server. Not `gst`: a static program cannot load the libraries of GStreamer
ARG FEATURES=

# The compiler always runs natively on the build platform; only the output is for the target
# platform. It is linked statically
RUN xx-apk add --no-cache musl-dev gcc
RUN --mount=type=cache,target=/opt/target,id=torrserver-$TARGETPLATFORM \
    TS_VERSION=$VERSION xx-cargo build --release --locked --features "$FEATURES" --target-dir /opt/target \
    && cp "/opt/target/$(xx-cargo --print-target-triple)/release/torrserver" /opt/torrserver \
    && xx-verify --static /opt/torrserver
### BUILD TORRSERVER MULTIARCH END ###


### BUILD MAIN IMAGE START ###
FROM docker.io/library/alpine

LABEL org.opencontainers.image.title="TorrServer-RS"
LABEL org.opencontainers.image.licenses="GPL-3.0-only"

ENV TS_CONF_PATH="/opt/ts/config"
ENV TS_LOG_PATH="/opt/ts/log"
ENV TS_TORR_DIR="/opt/ts/torrents"
ENV TS_PORT=8090

# Rarely changing layers first: an image update then only ships the new binary
RUN apk add --no-cache --update ffmpeg

COPY ./docker-entrypoint.sh /docker-entrypoint.sh
COPY --from=builder /opt/torrserver /usr/bin/torrserver

CMD /docker-entrypoint.sh
### BUILD MAIN IMAGE end ###
