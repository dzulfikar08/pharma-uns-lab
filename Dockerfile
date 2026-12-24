# Rust services. `docker build --target edge .`, `--target bridge` or `--target historian`.
FROM rust:1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends protobuf-compiler pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY uns ./uns
COPY edge ./edge
COPY historian ./historian
COPY bridge ./bridge
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    # The target cache is shared between checkouts (part1 tag, main): make our sources newer than
    # any cached artefact so cargo never reuses one built from other code.
    find uns edge historian bridge -type f -exec touch {} + && \
    CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -j 2 -p edge -p historian -p bridge && cp target/release/edge target/release/historian target/release/bridge /usr/local/bin/

FROM debian:bookworm-slim AS edge
# The commit the image was built from: the qualification run (tools/oq.py) checks it (IQ-01).
ARG GIT_COMMIT=unknown
LABEL org.opencontainers.image.revision=$GIT_COMMIT
# libfaketime: the clock-offset test shifts the edge's clock with LD_PRELOAD and FAKETIME.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libfaketime && rm -rf /var/lib/apt/lists/* \
 && ln -s "$(find /usr/lib -name libfaketime.so.1 | head -1)" /usr/local/lib/libfaketime.so.1
COPY --from=build /usr/local/bin/edge /usr/local/bin/edge
VOLUME /data
ENTRYPOINT ["/usr/local/bin/edge"]

FROM debian:bookworm-slim AS historian
ARG GIT_COMMIT=unknown
LABEL org.opencontainers.image.revision=$GIT_COMMIT
COPY --from=build /usr/local/bin/historian /usr/local/bin/historian
ENTRYPOINT ["/usr/local/bin/historian"]

FROM debian:bookworm-slim AS bridge
ARG GIT_COMMIT=unknown
LABEL org.opencontainers.image.revision=$GIT_COMMIT
COPY --from=build /usr/local/bin/bridge /usr/local/bin/bridge
ENTRYPOINT ["/usr/local/bin/bridge"]
