#!/bin/sh
# Cargo runner for the RP2350 (see .cargo/config.toml).
#
# Test binaries (from `cargo test`, built into .../deps/) get a time limit, so a
# test that hangs fails instead of stalling the suite. Set MUOS_TEST_TIMEOUT to
# change it (seconds; raise it for long MUOS_SOAK_SECS runs). `cargo run`
# binaries run as long as they like.

case "$1" in
  */deps/*)
    exec timeout -k 10 "${MUOS_TEST_TIMEOUT:-300}" probe-rs run --chip RP235x "$@"
    ;;
  *)
    exec probe-rs run --chip RP235x "$@"
    ;;
esac
