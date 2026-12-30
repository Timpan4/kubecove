# syntax=docker/dockerfile:1
FROM oven/bun:1.4.4-slim@sha256:1846adf22496bd711036aae8be147e57bdebbaea2e5264e3e0b5af1db187d9a4 AS frontend
WORKDIR /source
COPY package.json bun.lock ./
RUN bun install --frozen-lockfile
COPY . .
RUN KUBECOVE_PUBLIC_RUNTIME=web bun run build

# Go cross-compiles, so this stage always runs on the build machine's own platform.
FROM --platform=$BUILDPLATFORM golang:1.27.5-trixie@sha256:9e90ede802d84ae4c908cea5ebd9751386bd5c925d94e51c45b38844341e4e50 AS helm-engine
ARG TARGETARCH
WORKDIR /source/tools/helm-engine
COPY tools/helm-engine/ ./
COPY rust/bin/helm-engine.sha256 /
# The flags of scripts/helm-engine.mjs, whose digests this output must match.
RUN case "$TARGETARCH" in \
      amd64) target=x86_64-unknown-linux-gnu ;; \
      arm64) target=aarch64-unknown-linux-gnu ;; \
      *) exit 1 ;; \
    esac \
    && CGO_ENABLED=0 GOOS=linux GOARCH="$TARGETARCH" go build -mod=readonly -trimpath -buildvcs=false \
      -ldflags="-s -w -buildid=" -o "/helm-engine-$target" . \
    && cd / && grep " helm-engine-$target\$" helm-engine.sha256 | sha256sum --check - \
    && mv "/helm-engine-$target" /helm-engine

FROM rust:1.99.1-slim-trixie@sha256:b8e062b1c3a80183df83d9ba187cadd2b5ab84bc78d453dbfeb2fccd5f982247 AS backend
ARG TARGETARCH
WORKDIR /source
COPY rust/ rust/
RUN case "$TARGETARCH" in \
      amd64) target=x86_64-unknown-linux-gnu ;; \
      arm64) target=aarch64-unknown-linux-gnu ;; \
      *) exit 1 ;; \
    esac \
    && strip -o /kubeconform "rust/bin/kubeconform-$target" \
    && install -d -m 0700 /runtime-data/kubecove
ENV CARGO_PROFILE_RELEASE_STRIP=debuginfo
COPY scripts/train-release-pgo.sh scripts/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/source/target,sharing=locked \
    rustup component add llvm-tools-preview \
    && target="$(rustc -vV | sed -n 's/^host: //p')" \
    && bash scripts/train-release-pgo.sh "$target" server \
    && profile="target/release-pgo/$target/server/backend.profdata" \
    && cp "$profile" "/backend-$(sha256sum "$profile" | cut -d' ' -f1).profdata"
# Include the profile digest in Cargo's flags so a cached build cannot silently
# reuse code optimized with a previous training run.

FROM backend AS backend-slim
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=kubecove-server-${TARGETARCH},target=/source/rust/server/target,sharing=locked \
    target="$(rustc -vV | sed -n 's/^host: //p')" \
    && RUSTFLAGS="-Cprofile-use=$(echo /backend-*.profdata)" \
       cargo build --release --locked --target "$target" --no-default-features --manifest-path rust/server/Cargo.toml \
    && cp "rust/server/target/$target/release/kubecove-server" /kubecove-server

FROM backend AS backend-full
COPY --from=frontend /source/dist/ dist/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=kubecove-server-${TARGETARCH},target=/source/rust/server/target,sharing=locked \
    target="$(rustc -vV | sed -n 's/^host: //p')" \
    && RUSTFLAGS="-Cprofile-use=$(echo /backend-*.profdata)" \
       cargo build --release --locked --target "$target" --manifest-path rust/server/Cargo.toml \
    && cp "rust/server/target/$target/release/kubecove-server" /kubecove-server

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:e792ab3d241a468a4fd7519ddbbebe66b49b5f365771716ea688ad40b6c6f1c2 AS runtime
ARG VERSION
ARG REVISION
LABEL org.opencontainers.image.source="https://github.com/Timpan4/kubecove" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$REVISION" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
COPY --from=backend --chown=65534:65534 /runtime-data/ /data/
COPY --from=backend --chmod=0755 /kubeconform /usr/local/bin/kubeconform
COPY --from=helm-engine --chmod=0755 /helm-engine /usr/local/bin/helm-engine
COPY LICENSE /usr/share/doc/kubecove/LICENSE
# Preserve the deployed volume ownership contract across runtime changes.
USER 65534:65534
ENV HOME=/data XDG_CACHE_HOME=/tmp
EXPOSE 8080
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/kubecove-server"]
CMD ["--quiet", "--listen", "127.0.0.1:8080", "--data-dir", "/data/kubecove"]

FROM runtime AS slim
COPY --from=backend-slim --chmod=0755 /kubecove-server /usr/local/bin/kubecove-server

# Keep the browser UI image as the default build target.
FROM runtime AS full
COPY --from=backend-full --chmod=0755 /kubecove-server /usr/local/bin/kubecove-server
