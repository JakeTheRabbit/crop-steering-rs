# The Supervisor gives a build only this folder, so the rest of the source is fetched: the main
# branch, or whatever SOURCE_REF names (a branch, a tag or a commit).
ARG SOURCE_REF=main
FROM debian:bookworm-slim AS source
ARG SOURCE_REF
ARG SOURCE_URL=https://github.com/JakeTheRabbit/crop-steering-rs.git
# The version the Supervisor believes it installs. The fetched source must be that version.
ARG BUILD_VERSION=
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git
RUN git init -q /src && cd /src && git fetch -q --depth 1 "${SOURCE_URL}" "${SOURCE_REF}" \
    && git checkout -q FETCH_HEAD && git rev-parse HEAD > /src/COMMIT \
    && if [ -n "${BUILD_VERSION}" ] && ! grep -qxF "version: \"${BUILD_VERSION}\"" addon/config.yaml; then \
        echo "${SOURCE_REF} is not version ${BUILD_VERSION}. Reload the add-on store and try again." >&2; exit 1; fi

FROM node:24-bookworm-slim AS web
COPY --from=source /src/web /src/web
WORKDIR /src/web
RUN npm ci && npm run build

FROM rust:1.100.1-bookworm AS rust
COPY --from=source /src /src
COPY --from=web /src/web/dist /src/web/dist
WORKDIR /src
RUN cargo build --release --locked --bin crop-steering

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends jq && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home app
COPY --from=rust /src/target/release/crop-steering /usr/local/bin/
COPY --from=source /src/COMMIT /etc/crop-steering-commit
COPY run.sh /run.sh
RUN chmod 755 /run.sh
# Not 8420: that is the Python controller's.
ENV CROP_STEERING_HOST=0.0.0.0 CROP_STEERING_PORT=8421 CROP_STEERING_DB=/data/crop-steering.db
EXPOSE 8421
HEALTHCHECK --interval=30s --timeout=12s --start-period=20s CMD ["crop-steering", "healthcheck"]
CMD ["/run.sh"]
