# Miau

Package manager of [Michi Linux](https://michilinux.com). A single Rust binary that builds, installs, upgrades and removes `.pur` packages.

Status: early development. The design lives in the `michilinux-docs` repository (Spanish).

## Development

```
cargo test
MIAU_PACKAGES=/path/to/michilinux-packages cargo test --test packages -- --nocapture
```

The second command parses every recipe of a `michilinux-packages` checkout.
