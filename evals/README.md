# Nonius Live Evals

Suite regresi untuk model sungguhan (`crates/core/tests/live_evals.rs`):

- `eval_openai_discovery_and_tool_calling`: discovery `/models` + eksekusi tool `read`.
- `eval_compaction`: compaction riwayat (`Op::Compact`) dengan model nyata.
- `eval_fallback_to_live_model`: perpindahan dari provider gagal ke `fallback_models`.
- `eval_anthropic_proxy`: proxy `protocol = "anthropic"` (`custom-anthropic`).

## Menjalankan

```bash
export NONIUS_EVAL_ENDPOINT="http://127.0.0.1:20128/v1"
export NONIUS_EVAL_API_KEY="..."
export NONIUS_EVAL_MODEL="nous/upstage/solar-mini4:free"
./evals/run.sh
```
