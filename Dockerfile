# Stage 1: Build shadcn/ui frontend
FROM node:22-slim AS web-builder
WORKDIR /app/web
COPY web/package.json web/package-lock.json* ./
RUN npm ci
COPY web/ ./
RUN npm run build

# Stage 2: Build Rust server & MCP binaries
FROM rust:1-slim AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --bin crop-steering --bin crop-steering-mcp

# Stage 3: Minimal runtime image
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /app/target/release/crop-steering /usr/local/bin/crop-steering
COPY --from=rust-builder /app/target/release/crop-steering-mcp /usr/local/bin/crop-steering-mcp
EXPOSE 8080
ENV CROP_STEERING_HOST=0.0.0.0
ENV CROP_STEERING_PORT=8080
ENV CROP_STEERING_DB=/data/crop-steering.db
VOLUME ["/data"]
CMD ["crop-steering"]
