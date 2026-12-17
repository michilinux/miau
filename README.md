# Miau

Package manager of [Michi Linux](https://michilinux.com). A single Rust binary that builds, installs, upgrades and removes `.pur` packages.

- Miau: Michi Installer and Updater.
- PUR: Package Unit Representation, the package format.

Status: early development. The design lives in the `michilinux-docs` repository (Spanish).

## Implemented

- `miau build RECIPE [--skip-check] [--output DIR] [--jobs N]`: runs `prepare`, `build`, `check` and `install` in a temporary directory, post-processes the package directory (removes `.la` files and `info/dir`, strips executables and shared libraries, warns about build-directory leaks), and writes `NAME-VERSION-REV-ARCH.pur`.

Not yet: the `makedepends` check and the `depends` check against `NEEDED` entries (both need the local package database), `MIAU_TEST_USER`, and every other command.

## Development

```
cargo test
MIAU_PACKAGES=/path/to/michilinux-packages cargo test --test packages -- --nocapture
```

The second command parses every recipe of a `michilinux-packages` checkout. Downloaded sources are cached in `$MIAU_CACHE`, else `/var/cache/miau`, else `~/.cache/miau`.

## License

MIT
