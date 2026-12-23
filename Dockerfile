# Rust services. `docker build --target edge .` or `--target historian`.
FROM rust:1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends protobuf-compiler pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY uns ./uns
COPY edge ./edge
COPY historian ./historian
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -j 2 -p edge -p historian && cp target/release/edge target/release/historian /usr/local/bin/

FROM debian:bookworm-slim AS edge
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/edge /usr/local/bin/edge
ENTRYPOINT ["/usr/local/bin/edge"]

FROM debian:bookworm-slim AS historian
COPY --from=build /usr/local/bin/historian /usr/local/bin/historian
ENTRYPOINT ["/usr/local/bin/historian"]
