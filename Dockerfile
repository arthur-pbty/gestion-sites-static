# syntax=docker/dockerfile:1

# ---------- Compilation ----------
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY assets ./assets
# Caches BuildKit : les dépendances ne sont recompilées que si Cargo.lock change.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
 && cp target/release/gestion-sites /gestion-sites \
 && mkdir -p /data

# ---------- Image finale (sans shell, utilisateur non-root) ----------
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /gestion-sites /app/gestion-sites
COPY --from=build --chown=65532:65532 /data /data
ENV DATA_DIR=/data \
    BIND=0.0.0.0:8080
VOLUME ["/data"]
EXPOSE 8080
USER 65532:65532
ENTRYPOINT ["/app/gestion-sites"]
