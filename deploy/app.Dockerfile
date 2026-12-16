FROM rust:1.96.0-slim-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p erp-api -p erp-worker -p erp-seeder \
    && mkdir /out \
    && cp target/release/erp-api target/release/erp-worker target/release/erp-seeder /out/

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libssl3t64 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home erp
COPY --from=build /out/ /usr/local/bin/
USER erp
EXPOSE 4000
CMD ["erp-api"]
