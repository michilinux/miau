# Miau

Package manager of [Michi Linux](https://michilinux.com). A single Rust binary that builds, installs, upgrades and removes `.pur` packages.

- Miau: Michi Installer and Updater.
- PUR: Package Unit Representation, the package format.

Status: early development. The design lives in the `michilinux-docs` repository (Spanish).

## Implemented

- `miau build RECIPE [--skip-check] [--output DIR] [--jobs N]`: runs `prepare`, `build`, `check` and `install` in a temporary directory, post-processes the package directory (removes `.la` files and `info/dir`, strips executables and shared libraries, warns about build-directory leaks), and writes `NAME-VERSION-REV-ARCH.pur`.

- `miau install [--root DIR] [-y] [--dry-run] FILE.pur...` and `miau remove [--root DIR] [-y] [--dry-run] NAME...`: local packages only. Checks dependencies, file conflicts and the content of every archive against its `.FILES` before touching the tree, then extracts atomically, keeps the local database under `var/lib/miau`, runs the global triggers once at the end (exit code 8 if one fails) and handles configuration files (`.pur-new`, `.pur-save`).

- `miau list [--explicit]`, `miau info NAME|FILE.pur [--files]`, `miau owns /PATH...` and `miau verify [NAME...]`: read the local database under `--root`. `verify` checks existence, type, mode, size, SHA-256, link targets and shared inodes of hard links, ignores configuration files, and exits with 6 when it finds differences.

Not yet: repositories (installing by name), `upgrade`, `switch`, `autoremove`, `search`, `refresh`, snapshots, the `miau-recover` service for a pending journal, the `makedepends` check and the `depends` check against `NEEDED` entries (both need the local package database), `MIAU_TEST_USER`, and every other command.

## Development

```
cargo test
MIAU_PACKAGES=/path/to/michilinux-packages cargo test --test packages -- --nocapture
```

The second command parses every recipe of a `michilinux-packages` checkout. Downloaded sources are cached in `$MIAU_CACHE`, else `/var/cache/miau`, else `~/.cache/miau`.

## License

MIT
