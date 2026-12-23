default: check
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
run *ARGS:
    cargo run -p nonius-cli -- {{ARGS}}
status:
    ./scripts/status.sh
deps:
    ./scripts/check_deps.sh
update:
    cargo update
    cargo test --workspace
platforms:
    ./scripts/check_platforms.sh
