#!/usr/bin/env bash
set -euo pipefail

cargo test -p loom-core --test live_evals -- --ignored --nocapture
