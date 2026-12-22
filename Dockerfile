# The dashboard
FROM node:24-bookworm-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

# The server. Same Debian release as the runtime image: a newer one links a glibc that is not there.
FROM rust:1.100.1-bookworm AS rust
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY ha-blueprint ./ha-blueprint
COPY --from=web /src/web/dist ./web/dist
RUN cargo build --release --locked --bin crop-steering --bin crop-steering-mcp

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --no-create-home app && mkdir /data && chown app /data
COPY --from=rust /src/target/release/crop-steering /src/target/release/crop-steering-mcp /usr/local/bin/
USER app
ENV CROP_STEERING_HOST=0.0.0.0 CROP_STEERING_PORT=8080 CROP_STEERING_DB=/data/crop-steering.db
EXPOSE 8080
VOLUME /data
HEALTHCHECK --interval=30s --timeout=12s --start-period=20s CMD ["crop-steering", "healthcheck"]
ENTRYPOINT ["crop-steering"]
