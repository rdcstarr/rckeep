# The image the built app's own window is driven in on Linux: the app compiled from this checkout the way a user's is
# (no test-trust feature), WebKitWebDriver, tauri-driver, Xvfb and a Node script that speaks WebDriver.
#
#   docker build -f app/scripts/e2e/window/Dockerfile -t rckeep-window app/
#
# What is pinned: the base image by digest; Node, rustup, Rust and tauri-driver by version, and all of them but Rust also by a
# SHA-256 written here (rustup checks the toolchain it installs); rclone by app/scripts/fetch-rclone.sh; the npm and cargo dependencies by package-lock.json and Cargo.lock (`--locked`). What is not: the
# Ubuntu packages, which are whatever the base's archive offers on the day of the build, and the app's own sources, which are the
# checkout this is built from.

# Ubuntu 24.04, the release GitHub's `ubuntu-latest` runs.
FROM ubuntu:24.04@sha256:562111b88caa79c71391c0c4d3c2114a7d5c35915c20561fd893cb1e07929e6b AS base

ENV DEBIAN_FRONTEND=noninteractive
# Where the packages come from, when Ubuntu's own archive is not answering: a mirror's address, such as http://de.archive.ubuntu.com/ubuntu.
ARG APT_MIRROR=
RUN if [ -n "$APT_MIRROR" ]; then sed -i "s|http://archive.ubuntu.com/ubuntu|$APT_MIRROR|g; s|http://security.ubuntu.com/ubuntu|$APT_MIRROR|g" /etc/apt/sources.list.d/ubuntu.sources; fi
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl xz-utils unzip \
    && rm -rf /var/lib/apt/lists/*

ARG NODE_VERSION=24.22.3
ARG NODE_SHA256=4f2b175a6d53a5c617a80dba2676238a0688cef28c6da4eba35c7d844e66fcfb
RUN curl -fsSL -o /tmp/node.tar.xz "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz" \
    && echo "${NODE_SHA256}  /tmp/node.tar.xz" | sha256sum -c - \
    && tar -xJf /tmp/node.tar.xz -C /usr/local --strip-components=1 --exclude='*.md' --exclude=LICENSE \
    && rm /tmp/node.tar.xz


# The toolchain and the libraries a Tauri build needs.
FROM base AS build

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential pkg-config libwebkit2gtk-4.1-dev libssl-dev libxdo-dev \
       libayatana-appindicator3-dev librsvg2-dev file \
    && rm -rf /var/lib/apt/lists/*

ARG RUSTUP_VERSION=1.28.2
ARG RUSTUP_SHA256=20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c
ARG RUST_VERSION=1.98.0
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -fsSL -o /tmp/rustup-init "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init" \
    && echo "${RUSTUP_SHA256}  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --profile minimal --default-toolchain "${RUST_VERSION}" \
    && rm /tmp/rustup-init


# tauri-driver, from the crate's own tarball whose SHA-256 is the one crates.io's index carries for that version.
FROM build AS driver

ARG TAURI_DRIVER_VERSION=2.2.0
ARG TAURI_DRIVER_SHA256=e30cb8c0fed79ad2b125538070ab988296d72dfb67db7acfb2c53a020b26ad31
RUN curl -fsSL -o /tmp/driver.crate "https://static.crates.io/crates/tauri-driver/tauri-driver-${TAURI_DRIVER_VERSION}.crate" \
    && echo "${TAURI_DRIVER_SHA256}  /tmp/driver.crate" | sha256sum -c - \
    && mkdir /tmp/driver && tar -xzf /tmp/driver.crate -C /tmp/driver --strip-components=1 \
    && cargo install --locked --path /tmp/driver --root /opt/driver


# The app as a release build, without the `test-trust` feature that only the crate's own tests switch on.
FROM build AS app

WORKDIR /src
COPY scripts/fetch-rclone.sh scripts/fetch-rclone.sh
RUN scripts/fetch-rclone.sh x86_64-unknown-linux-gnu
COPY package.json package-lock.json ./
RUN npm ci
COPY index.html components.json tsconfig.json tsconfig.node.json vite.config.ts ./
COPY src src
COPY src-tauri src-tauri
# The cache mounts keep the registry and the dependencies' build between builds on one machine. The app's own crate is cleaned
# first, so that a binary left there by another checkout is never the one that is driven.
RUN --mount=type=cache,target=/opt/cargo/registry \
    --mount=type=cache,target=/src/src-tauri/target \
    (cd src-tauri && cargo clean --package rckeep --release) \
    && npx tauri build --no-bundle -- --locked \
    && mkdir /out \
    && cp src-tauri/target/release/rckeep /out/rckeep \
    && cp src-tauri/binaries/rclone-x86_64-unknown-linux-gnu /out/rclone


# What the window is driven in: no compiler, no sources.
FROM base AS window

RUN apt-get update \
    && apt-get install -y --no-install-recommends libwebkit2gtk-4.1-0 libayatana-appindicator3-1 webkit2gtk-driver xvfb xauth \
       dbus-x11 dbus keyutils librsvg2-2 jq ca-certificates fonts-dejavu-core util-linux \
    && rm -rf /var/lib/apt/lists/*

COPY --from=driver /opt/driver/bin/tauri-driver /usr/local/bin/tauri-driver
COPY --from=app /out/rckeep /opt/rckeep/rckeep
# The sidecar is looked up next to the executable, as in a bundle.
COPY --from=app /out/rclone /opt/rckeep/rclone
COPY scripts/e2e/window/run.sh scripts/e2e/window/webdriver.mjs scripts/e2e/window/driver.mjs /opt/e2e/
# One user per profile: the Keychain item of the Linux backend (kernel keyutils) is kept per user. Their numbers are high, so
# that on the host's kernel, which keeps the keyrings, they are nobody's else.
RUN for n in 1 2 3 4; do useradd --uid "5900$n" --create-home --shell /usr/sbin/nologin "e2e$n"; done

ARG TAURI_DRIVER_VERSION=2.2.0
# The commit of the checkout this was built from, which results.json names.
ARG COMMIT=unknown
ENV RCKEEP_APP=/opt/rckeep/rckeep TAURI_DRIVER_VERSION=${TAURI_DRIVER_VERSION} RCKEEP_COMMIT=${COMMIT}
ENTRYPOINT ["/opt/e2e/run.sh"]
