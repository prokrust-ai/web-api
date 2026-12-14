# syntax=docker/dockerfile:1.7

FROM --platform=$BUILDPLATFORM docker.io/library/node@sha256:0e0ff40c39bc087845bfb27465a0df4ea419520094bc35842ff83dd8cbe6f9b6 AS ui
WORKDIR /build/ui
RUN npm install --global pnpm@12.18.0
COPY ui/package.json ui/pnpm-lock.yaml ui/pnpm-workspace.yaml ui/.npmrc ./
RUN pnpm install --frozen-lockfile
COPY ui/ ./
# Keep a mount point for the capabilities ConfigMap when serving the UI from a read-only image volume.
RUN pnpm build && mkdir -p dist/config

FROM --platform=$TARGETPLATFORM docker.io/clux/muslrust@sha256:e05165ef545e95372db6a7681574010667c8832c535db5501d8f865e216f1133 AS tools
SHELL ["/bin/sh", "-c"]
ARG TARGETARCH
ARG CARGO_BUILD_JOBS=2
ENV CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} \
    RUSTUP_TOOLCHAIN=stable \
    SOURCE_DATE_EPOCH=0 \
    TZ=UTC \
    LC_ALL=C.UTF-8 \
    RUSTFLAGS="--remap-path-prefix=/build/prokrust=prokrust -C debuginfo=1 -C force-frame-pointers=yes -C force-unwind-tables=yes -C link-arg=-Wl,--build-id=sha1"
COPY build-tools/install.sh /opt/prokrust-build/install.sh
RUN apt-get update \
    && apt-get install --yes --no-install-recommends jq time cmake \
    && rm -rf /var/lib/apt/lists/* \
    && test "$(dpkg --print-architecture)" = "$TARGETARCH" \
    && test "$(rustc --version)" = "rustc 1.97.1 (8bab26f4f 2026-07-14)" \
    && sh /opt/prokrust-build/install.sh "$TARGETARCH"
WORKDIR /build/prokrust

# Keep all workspace manifests, excluding application sources and the promoted version.
FROM tools AS recipe
RUN --mount=type=bind,target=/source \
    cd /source && cp --parents Cargo.toml Cargo.lock rust-toolchain.toml crates/*/Cargo.toml /build/prokrust/ && \
    cd /build/prokrust && \
    sed -i '/^\[workspace.package\]$/,/^\[/ s/^version = .*/version = "0.0.0"/' Cargo.toml && \
    sed -i '/^name = "prokrust-web-api"$/ { n; s/.*/version = "0.0.0"/; }' Cargo.lock

FROM tools AS dependencies
COPY --from=recipe /build/prokrust/ ./
RUN for crate in crates/*; do mkdir "$crate/src" && touch "$crate/src/lib.rs"; done && \
    cargo build --locked --release --target "$CARGO_BUILD_TARGET" --package prokrust-web-api --lib && \
    cargo metadata --locked --no-deps --format-version=1 | jq -r '.packages[].name' | \
      xargs -n1 cargo clean --locked --release --target "$CARGO_BUILD_TARGET" -p

FROM dependencies AS build
COPY build-tools/with-cache.sh /opt/prokrust-build/with-cache.sh
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY crates crates
ARG PROKRUST_BUILD_VERSION=1.0.0-dev
ENV PROKRUST_BUILD_VERSION=${PROKRUST_BUILD_VERSION}
RUN --mount=type=cache,id=web-api-${TARGETARCH}-rust-1.97.1,sharing=locked,target=/var/cache/prokrust-sccache \
    test -n "$PROKRUST_BUILD_VERSION" && \
    sh /opt/prokrust-build/with-cache.sh application cargo build --locked --release --timings \
      --target "$CARGO_BUILD_TARGET" --package prokrust-web-api --bin prokrust-web-api
COPY build-tools/finalize-binary.sh /opt/prokrust-build/finalize-binary.sh
RUN sh /opt/prokrust-build/finalize-binary.sh "target/$CARGO_BUILD_TARGET/release/prokrust-web-api" /prokrust-web-api static

COPY build-tools/check-runtime-startup.sh /opt/prokrust-build/check-runtime-startup.sh
RUN --network=none sh /opt/prokrust-build/check-runtime-startup.sh /prokrust-web-api

COPY --from=ui /build/ui/dist /build/ui/dist

FROM scratch AS build-output
COPY --from=build /prokrust-web-api /prokrust-web-api
COPY --from=build /build-symbols/ /build-symbols/
COPY --from=build /build-metrics/ /build-metrics/
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /build/ui/dist /build/ui/dist

FROM scratch AS debug-symbols
COPY --from=build /build-symbols/ /

FROM scratch AS build-metrics
COPY --from=build /build-metrics/ /

FROM scratch AS web-api

ARG PROKRUST_BUILD_VERSION=1.0.0-dev
LABEL org.opencontainers.image.version="${PROKRUST_BUILD_VERSION}" \
      org.opencontainers.image.licenses="Apache-2.0" \
      ai.prokrust.role="web-api" \
      ai.prokrust.contract="prokrust.api.v1alpha1"

COPY LICENSE NOTICE /usr/share/licenses/web-api/
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /prokrust-web-api /usr/local/bin/prokrust-web-api
COPY --from=build /build/ui/dist /usr/local/share/prokrust/ui

ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
ENV PROKRUST_UI_DIR=/usr/local/share/prokrust/ui
USER 65532:65532
WORKDIR /work
ENTRYPOINT ["/usr/local/bin/prokrust-web-api"]
CMD []
