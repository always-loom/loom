#!/usr/bin/env bash
set -euo pipefail

cargo test -p nonius-core --test live_evals -- --ignored --nocapture
