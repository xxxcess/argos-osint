# syntax=mirror.gcr.io/docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

ARG NODE_IMAGE=mirror.gcr.io/library/node:24.22.1-bookworm-slim@sha256:be8204d4bd327363357f532187b752ff62759c31bedf98e9e18fc08c9cbd605c

# The upstream runtime has no shell. Add only the static applet binary used
# to load the root credential file before exec'ing SurrealDB.
FROM mirror.gcr.io/library/busybox:1.37.0-uclibc@sha256:7aa3d3c53cc1ed823c6a5967ebaac87700a5b0766af45ff599dbca3506c8b072 AS secret_tools
FROM mirror.gcr.io/surrealdb/surrealdb:v3.3.4@sha256:649a60a3b9c0177d9923c938e1c2563e48cde2a9d06ac2c0519714be719b02af AS surrealdb
COPY --from=secret_tools /bin/busybox /busybox
COPY --chmod=0555 deploy/start-surreal.sh /usr/local/bin/start-surreal
ENTRYPOINT ["/busybox", "sh", "/usr/local/bin/start-surreal"]

FROM ${NODE_IMAGE} AS web_source
RUN npm install --global pnpm@12.15.0
WORKDIR /opt/fleetworks-web
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.json ./
COPY patches ./patches
COPY apps/web-desktop ./apps/web-desktop
COPY packages ./packages

FROM web_source AS web_deps
ARG TARGETARCH
ENV NEXT_TELEMETRY_DISABLED=1
RUN --mount=type=cache,id=fleetworks-pnpm-${TARGETARCH},target=/pnpm/store,sharing=locked \
    pnpm install --frozen-lockfile --store-dir /pnpm/store

FROM web_deps AS web_build
RUN pnpm --dir apps/web-desktop build \
    && rm -rf apps/web-desktop/.next/cache \
    && mkdir apps/web-desktop/.next/cache

FROM web_deps AS web_dev
ARG FLEETWORKS_UID
ARG FLEETWORKS_GID
# Next updates its TypeScript setup and writes generated files in the app directory.
RUN mkdir -p apps/web-desktop/.next/cache \
    && chown "${FLEETWORKS_UID}:${FLEETWORKS_GID}" \
       apps/web-desktop apps/web-desktop/.next \
       apps/web-desktop/tsconfig.json apps/web-desktop/AGENTS.md
COPY deploy/check-web.mjs /usr/local/lib/fleetworks/check-web.mjs
WORKDIR /opt/fleetworks-web/apps/web-desktop
USER node
ENTRYPOINT ["node", "server.mjs", "--dev"]

FROM web_source AS web_prod_deps
ARG TARGETARCH
RUN --mount=type=cache,id=fleetworks-pnpm-${TARGETARCH},target=/pnpm/store,sharing=locked \
    pnpm install --prod --frozen-lockfile --store-dir /pnpm/store

FROM ${NODE_IMAGE} AS web
ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1
COPY --from=web_prod_deps /opt/fleetworks-web /opt/fleetworks-web
COPY --from=web_build /opt/fleetworks-web/apps/web-desktop/.next /opt/fleetworks-web/apps/web-desktop/.next
COPY deploy/check-web.mjs /usr/local/lib/fleetworks/check-web.mjs
WORKDIR /opt/fleetworks-web/apps/web-desktop
USER node
ENTRYPOINT ["node", "server.mjs"]

FROM mirror.gcr.io/library/rust:1.95.0-bookworm@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1 AS build
ARG TARGETARCH
ARG CARGO_BUILD_JOBS=1
ARG FLEETWORKS_CORE_CODEGEN_UNITS=256
ARG FLEETWORKS_CORE_OPT_LEVEL=3
ENV CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_NET_GIT_FETCH_WITH_CLI=true
RUN apt-get update \
    && apt-get install -y --no-install-recommends libclang-dev git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY patches/surrealdb-kvs-any ./patches/surrealdb-kvs-any
COPY crates/argos-osint-core ./crates/argos-osint-core
COPY crates/argos-osint-api ./crates/argos-osint-api
COPY crates/fleetworks-bbk-contracts ./crates/fleetworks-bbk-contracts
COPY crates/fleetworks-bbk-engine ./crates/fleetworks-bbk-engine
COPY crates/fleetworks-contracts ./crates/fleetworks-contracts
COPY crates/fleetworks-jobs ./crates/fleetworks-jobs
COPY services/api-host ./services/api-host
# Preserve locked workspace resolution. Reject any build that selects one
# of these members in the Distributed runtime graph.
COPY apps/fleetworks-bbk/Cargo.toml ./apps/fleetworks-bbk/Cargo.toml
COPY apps/fleetworks-vigil/Cargo.toml ./apps/fleetworks-vigil/Cargo.toml
COPY crates/fleetworks-launch/Cargo.toml ./crates/fleetworks-launch/Cargo.toml
COPY crates/fleetworks-ui/Cargo.toml ./crates/fleetworks-ui/Cargo.toml
COPY crates/fleetworks-updater/Cargo.toml ./crates/fleetworks-updater/Cargo.toml
COPY crates/fleetworks-migration ./crates/fleetworks-migration
COPY crates/fleetworks-vigil-runtime ./crates/fleetworks-vigil-runtime
RUN for member in apps/fleetworks-bbk apps/fleetworks-vigil; do mkdir -p "$member/src"; echo 'compile_error!("Native package outside server graph");' > "$member/src/main.rs"; done
RUN for member in crates/fleetworks-launch crates/fleetworks-ui crates/fleetworks-updater; do mkdir -p "$member/src"; echo 'compile_error!("Native package outside server graph");' > "$member/src/lib.rs"; done
COPY apps/fleetworks-desktop/Cargo.toml ./apps/fleetworks-desktop/Cargo.toml
COPY crates/fleetworks-broker/Cargo.toml ./crates/fleetworks-broker/Cargo.toml
COPY crates/fleetworks-workstation/Cargo.toml ./crates/fleetworks-workstation/Cargo.toml
COPY services/search-index/Cargo.toml ./services/search-index/Cargo.toml
COPY tools/bbk-trainer/Cargo.toml ./tools/bbk-trainer/Cargo.toml
RUN set -eu; \
    for member in crates/fleetworks-broker crates/fleetworks-workstation services/search-index; do \
      mkdir -p "${member}/src"; \
      printf 'compile_error!("Crate is outside the Distributed runtime graph");\n' > "${member}/src/lib.rs"; \
    done; \
    mkdir -p apps/fleetworks-desktop/src tools/bbk-trainer/src; \
    printf 'compile_error!("Desktop is outside the Distributed runtime graph");\n' > apps/fleetworks-desktop/src/main.rs; \
    printf 'compile_error!("BBK trainer is outside the Distributed runtime graph");\n' > tools/bbk-trainer/src/main.rs
RUN --mount=type=cache,id=fleetworks-registry-${TARGETARCH},target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=fleetworks-git-${TARGETARCH},target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=fleetworks-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release --locked -p argos-api-host --no-default-features --features server,nlp,classifier \
        --config "profile.release.package.argos-osint-core.codegen-units=${FLEETWORKS_CORE_CODEGEN_UNITS}" \
        --config "profile.release.package.argos-osint-core.opt-level=${FLEETWORKS_CORE_OPT_LEVEL}" \
    && install -D target/release/argos-api-host /out/argos-api-host

FROM mirror.gcr.io/library/debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libgcc-s1 libstdc++6 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/argos-api-host /usr/local/bin/argos-api-host
COPY --chmod=0555 deploy/check-api.sh /usr/local/bin/check-fleetworks-api
WORKDIR /workspace
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/argos-api-host"]

# Independent Linux search graph: load every workspace manifest but only the
# contracts/search source. Native views and inference/core source do
# not invalidate this compile or enter its selected dependency graph.
FROM mirror.gcr.io/library/rust:1.95.0-bookworm@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1 AS search_build
ARG TARGETARCH
ARG CARGO_BUILD_JOBS=1
ENV CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_NET_GIT_FETCH_WITH_CLI=true
RUN apt-get update \
    && apt-get install -y --no-install-recommends git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY patches/surrealdb-kvs-any ./patches/surrealdb-kvs-any
COPY crates/argos-osint-core/Cargo.toml ./crates/argos-osint-core/Cargo.toml
COPY crates/argos-osint-api/Cargo.toml ./crates/argos-osint-api/Cargo.toml
COPY crates/fleetworks-workstation/Cargo.toml ./crates/fleetworks-workstation/Cargo.toml
COPY crates/fleetworks-broker/Cargo.toml ./crates/fleetworks-broker/Cargo.toml
COPY crates/fleetworks-jobs/Cargo.toml ./crates/fleetworks-jobs/Cargo.toml
COPY apps/fleetworks-bbk/Cargo.toml ./apps/fleetworks-bbk/Cargo.toml
COPY apps/fleetworks-vigil/Cargo.toml ./apps/fleetworks-vigil/Cargo.toml
COPY crates/fleetworks-launch/Cargo.toml ./crates/fleetworks-launch/Cargo.toml
COPY crates/fleetworks-ui/Cargo.toml ./crates/fleetworks-ui/Cargo.toml
COPY crates/fleetworks-updater/Cargo.toml ./crates/fleetworks-updater/Cargo.toml
COPY crates/fleetworks-migration ./crates/fleetworks-migration
COPY crates/fleetworks-vigil-runtime ./crates/fleetworks-vigil-runtime
RUN for member in apps/fleetworks-bbk apps/fleetworks-vigil; do mkdir -p "$member/src"; echo 'compile_error!("Native package outside server graph");' > "$member/src/main.rs"; done
RUN for member in crates/fleetworks-launch crates/fleetworks-ui crates/fleetworks-updater; do mkdir -p "$member/src"; echo 'compile_error!("Native package outside server graph");' > "$member/src/lib.rs"; done
COPY apps/fleetworks-desktop/Cargo.toml ./apps/fleetworks-desktop/Cargo.toml
COPY services/api-host/Cargo.toml ./services/api-host/Cargo.toml
COPY tools/bbk-trainer/Cargo.toml ./tools/bbk-trainer/Cargo.toml
RUN for member in crates/argos-osint-core crates/argos-osint-api \
        crates/fleetworks-workstation crates/fleetworks-broker crates/fleetworks-jobs \
        apps/fleetworks-desktop services/api-host; do \
      mkdir -p "${member}/src"; \
      printf '\n' > "${member}/src/lib.rs"; \
      printf 'fn main() {}\n' > "${member}/src/main.rs"; \
    done; \
    mkdir -p tools/bbk-trainer/src; \
    printf 'compile_error!("BBK trainer is outside the search-index graph");\n' > tools/bbk-trainer/src/main.rs
COPY crates/fleetworks-bbk-contracts ./crates/fleetworks-bbk-contracts
COPY crates/fleetworks-bbk-engine ./crates/fleetworks-bbk-engine
COPY crates/fleetworks-contracts ./crates/fleetworks-contracts
COPY services/search-index ./services/search-index
RUN --mount=type=cache,id=fleetworks-registry-${TARGETARCH},target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=fleetworks-git-${TARGETARCH},target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=fleetworks-search-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release --locked --no-default-features -p fleetworks-search-index \
    && install -D target/release/fleetworks-search-index /out/fleetworks-search-index

FROM mirror.gcr.io/library/debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS search-index
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libgcc-s1 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=search_build /out/fleetworks-search-index /usr/local/bin/fleetworks-search-index
COPY --chmod=0555 deploy/start-search-index.sh /usr/local/bin/start-fleetworks-search-index
COPY --chmod=0555 deploy/check-search.sh /usr/local/bin/check-fleetworks-search
WORKDIR /var/lib/fleetworks-search
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/start-fleetworks-search-index"]
