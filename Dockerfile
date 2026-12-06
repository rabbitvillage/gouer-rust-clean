FROM rust:1.93.0-bookworm@sha256:d0a4aa3ca2e1088ac0c81690914a0d810f2eee188197034edf366ed010a2b382 AS dependencies
WORKDIR /build
ENV CARGO_BUILD_JOBS=1
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && printf 'fn main() {}\n' > src/main.rs && printf '\n' > src/lib.rs
RUN cargo build --release --locked --bin gouer

FROM dependencies AS build
COPY src ./src
COPY migrations ./migrations
COPY assets ./assets
# Force rebuilding the real crate even when archived source timestamps predate
# the dependency cache. Dependency artifacts remain reusable between releases.
RUN touch src/main.rs src/lib.rs && cargo build --release --locked --offline --bin gouer

FROM debian:bookworm-slim@sha256:3783cc01769c7b2b1b83a5c5ad96c815348e28ed7da68e2e3687004faa906251
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && groupadd --gid 10001 gouer && useradd --uid 10001 --gid 10001 --no-create-home gouer
COPY --from=build /build/target/release/gouer /usr/local/bin/gouer
USER 10001:10001
WORKDIR /tmp
# For running without deploy/compose.yaml (which sets its own); a restart
# still needs --restart unless-stopped.
HEALTHCHECK --interval=15s --timeout=5s --start-period=120s --retries=4 CMD ["/usr/local/bin/gouer", "probe"]
ENTRYPOINT ["/usr/local/bin/gouer"]
CMD ["serve"]
