# scripts

## Overview
Shell clients for the `worldview` example's HTTP server (`examples/worldview.rs`, see [../examples/README.md](../examples/README.md)). `census.sh` needs that server already running; it doesn't build or start it.

## Interface
- `census.sh [first] [last] [port]`: calls `http://127.0.0.1:<port>/summary?seed=N` for seeds `first..last` (defaults 1, 64, 8777) and prints CSV on stdout, with a header row built from the key names of the first response.

## Invariants
- The default port 8777 in `census.sh` matches `examples/worldview.rs:main`.
- `census.sh` relies on `/summary` returning `key: value` lines (`examples/worldview.rs:handle`, `/summary`). It strips spaces and splits on the first colon.
- `census.sh` exits 1 if `curl` fails.

## Side Effects
- HTTP GETs to the viewer, which generates a world map per new seed and holds one in memory (`examples/worldview.rs:Server::world`). `census.sh` writes only to stdout.

## Verification
- No tests. Start the server with `cargo run --release --example worldview -- 1 8777`, then run `scripts/census.sh 1 2 8777`.

## ARM64 pins
`arm64-pins.sh [tool-dir]` cross-builds the pinned map and chunk hash tests (`portable_maths`, `determinism`, `ochre-base` noise) for `aarch64-unknown-linux-musl` and runs them under `qemu-aarch64-static`. It needs no sudo: it fetches `ziglang` (the linker) and unpacks the `qemu-user-static` .deb under `tool-dir` (default `/tmp/ochre-arm64`). Slow: about 10 minutes under emulation. Stubs the `alsa` and `libudev` pkg-config files, which bevy's sys crates ask for at build time and the tests never call.
