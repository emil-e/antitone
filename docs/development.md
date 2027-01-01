# Making and checking a change

See [build and run](build-and-run.md) for setup and [architecture](architecture.md) for design principles.

## Documentation

Write for people. Preserve knowledge the implementation cannot adequately convey. Update it when that knowledge changes. Implementation changes alone are not a reason to write documentation.

Explain a local constraint beside the code. Keep training evidence, measurements and derivations with the [studies](../studies/README.md) or source materials. In a guide, answer a contributor’s question in one place. Read the guide in full before editing and run `python3 scripts/check-docs.py` to check local links.

## Source formatting

Run `python3 scripts/check-format.py` before handoff. Use `--write` to apply the formatters. [Setup](build-and-run.md#end-to-end-local-delivery-on-macos) supplies the pinned tools. To reuse a compatible installation, set `RUFF`, `CLANG_FORMAT` and `WGSLFMT` to the corresponding executables.

## Choosing checks

Run these from the repository root. The [authored RAW fixtures](../tests/fixtures/raw/README.md) let you test decoding and processing without private photographs.

```sh
cargo test --locked --no-default-features           # Numerical core, no native setup or GPU
cargo test --locked -p antitone-evaluation          # GPU evaluator
cargo test --locked -p antitone-editor --lib        # Editor and composed workflows
cargo xtask check                                  # Full local macOS checks
```

Build the production editor separately from all-feature tests so reference dependencies cannot hide a missing runtime dependency. [Hosted CI](build-and-delivery.md#continuous-integration) covers only part of the suite. Run device-dependent checks locally before delivery; report missing hardware as a verification gap.

### Framework UI regressions

Run affected cases in debug and release:

```sh
cargo test --locked -p antitone-editor --lib editor::kittest_tests
cargo test --locked --release -p antitone-editor --lib editor::kittest_tests
```

For visible changes, [regenerate and inspect the affected screenshots](../assets/docs/README.md).

## Session logs and latency

On macOS, quit Antitone to flush pending events, then open `~/Library/Logs/Antitone` in Finder. In the newest session folder, `current.jsonl` holds the latest events; `1.jsonl` and `2.jsonl` hold older ones. Review paths and usernames before sharing.

To choose a log directory and trace a slow interaction:

```sh
ANTITONE_LOG_DIR="$PWD/.cache/logs" ANTITONE_LOG=debug ANTITONE_LATENCY_TRACE=1 cargo app
```

`ANTITONE_LOG=debug` includes decode and preview timings. With latency tracing enabled, match `latency_frame` and `latency_completion` events by ID. They measure from input delivery through notification of GPU completion, not the moment the monitor displays the result.
