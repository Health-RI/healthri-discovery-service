# syntax=docker/dockerfile:1

# ---- build ----
FROM rust:1.90-slim-bookworm AS build
WORKDIR /src

# the dependencies first, so that a change of the code does not build them again
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
 && echo 'fn main() {}' > src/main.rs \
 && touch src/lib.rs \
 && cargo build --release --locked \
 && rm -rf src

COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# ---- run ----
FROM gcr.io/distroless/cc-debian12:nonroot

LABEL org.opencontainers.image.title="healthri-discovery-service" \
      org.opencontainers.image.description="Dataset discovery service of the Health-RI catalogue: reads CKAN and serves the discovery API" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/Health-RI/healthri-discovery-service"

COPY --from=build /src/target/release/healthri-discovery-service /usr/local/bin/healthri-discovery-service

ENV PORT=8080
EXPOSE 8080
USER 65532:65532

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["/usr/local/bin/healthri-discovery-service", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/healthri-discovery-service"]
