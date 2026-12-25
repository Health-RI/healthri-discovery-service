# syntax=docker/dockerfile:1

# ---- build ----
# A static binary (musl) so that the image needs no operating system: TLS is rustls with compiled-in roots,
# and nothing reads time zone data.
FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
SHELL ["/bin/bash", "-o", "pipefail", "-c"]

# musl-gcc compiles the C of `ring`. The target is the one of the machine that builds: amd64 in CI, arm64 on a Mac.
# hadolint ignore=DL3008
RUN apt-get update \
 && apt-get install -y --no-install-recommends musl-tools \
 && rm -rf /var/lib/apt/lists/* \
 && TARGET="$(uname -m)-unknown-linux-musl" \
 && rustup target add "$TARGET" \
 && echo "$TARGET" > /target

# the dependencies first, so that a change of the code does not build them again
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
 && echo 'fn main() {}' > src/main.rs \
 && touch src/lib.rs \
 && TARGET="$(cat /target)" \
 && export "CC_$(echo "$TARGET" | tr - _)=musl-gcc" \
 && cargo build --release --locked --target "$TARGET" \
 && rm -rf src

COPY src ./src
RUN touch src/main.rs src/lib.rs \
 && TARGET="$(cat /target)" \
 && export "CC_$(echo "$TARGET" | tr - _)=musl-gcc" \
 && cargo build --release --locked --target "$TARGET" \
 && mkdir /out \
 && cp "target/$TARGET/release/healthri-discovery-service" /out/ \
 && ! ldd /out/healthri-discovery-service 2>/dev/null | grep -q '=>'

# ---- run ----
# Nothing but the binary: no packages for a scanner to find, no shell.
FROM scratch

LABEL org.opencontainers.image.title="healthri-discovery-service" \
      org.opencontainers.image.description="Dataset discovery service of the Health-RI catalogue: reads CKAN and serves the discovery API" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/Health-RI/healthri-discovery-service"

COPY --from=build /out/healthri-discovery-service /usr/local/bin/healthri-discovery-service

ENV PORT=8080
EXPOSE 8080
USER 65532:65532

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["/usr/local/bin/healthri-discovery-service", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/healthri-discovery-service"]
