# Build image for checking the desktop player on Linux and cross-checking Windows (x86_64-pc-windows-gnu).
# Every system library lives in the image, never on the build host.
FROM rust:1.97.1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends \
      pkg-config libasound2-dev libdbus-1-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
      libxrandr-dev libxi-dev libgl1-mesa-dev mingw-w64 xz-utils \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-pc-windows-gnu \
    && rustup component add clippy
