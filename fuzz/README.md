# stackbox fuzz targets

Independent `cargo-fuzz` workspace for pure in-memory parsing and invariant checks against
`stackbox`. It has its own `[workspace]` and lockfile, so fuzzing does not touch the root
`Cargo.toml`, `Cargo.lock` or CI gates.

## Targets

| Target | Surface |
| --- | --- |
| `seal` | `stackbox::link::seal`: key/hello parsing, seal/open round trips, tamper, replay and direction checks, arbitrary ciphertext opens |
| `protocol` | `stackbox::remote::protocol`: JSON round trips for `Request`, `Operation`, `Frame`, `Reply`, `TerminalFrame`, `deliver` frame classification and `Share::validate` |
| `link_codec` | `stackbox::link`: raw `decode`/`decode_trunk`, structured `encode`/`encode_trunk` round trips, names, tokens, `Impair::validate`, `Config` parsing |
| `plan` | `stackbox::model`: PCI address/device normalization, id validation, `PlanRequest`/`GpuConfig` JSON and `plan`/`layout`/`resolve_components`/`GpuConfig::validate` invariants |

## Running

```bash
rustup toolchain install nightly
cargo install cargo-fuzz --locked
cargo +nightly fuzz list

# Keep seeds clean: write mutations to a scratch corpus, seed from fuzz/seeds/<target>.
cargo +nightly fuzz run seal fuzz/corpus/seal fuzz/seeds/seal -- \
  -max_total_time=60 -max_len=4096 -rss_limit_mb=2048

cargo +nightly fuzz run protocol fuzz/corpus/protocol fuzz/seeds/protocol -- \
  -max_total_time=60 -max_len=4096 -rss_limit_mb=2048

cargo +nightly fuzz run link_codec fuzz/corpus/link_codec fuzz/seeds/link_codec -- \
  -max_total_time=60 -max_len=4096 -rss_limit_mb=2048

cargo +nightly fuzz run plan fuzz/corpus/plan fuzz/seeds/plan -- \
  -max_total_time=60 -max_len=4096 -rss_limit_mb=2048
```

Crashes are written under `fuzz/artifacts/<target>/` (ignored by git). Reproduce one with:

```bash
cargo +nightly fuzz run <target> fuzz/artifacts/<target>/<artifact>
```

On platforms where the default address sanitizer is unavailable, compare with
`--sanitizer=none` before drawing conclusions.
