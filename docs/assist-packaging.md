# Local Assist archive for Linux

Assist is not part of the default feature set or the standard release archives.
Use this separate path to test an **unsigned** archive on a native x86_64 or
aarch64 Linux host. It does not change the release workflow or publish anything.

Start in the repository root with the development shell, Python 3.9 or newer,
GNU tar and coreutils, gzip, cargo-about (tested with 0.9.0) and the locked
dependencies already cached. Supply a **trusted** GNU Linux binary from this
checkout built with default features plus `assist`. It may also include
any combination of `assist-audio`, `assist-ocr` and `assist-webm`. The script
does not build MAGE.

```sh
bash packaging/assist-linux.sh --assist target/release/mage
```

The script executes the staged binary's local `assist --json --diagnostics`.
It checks the reported OS and architecture against the host, checks the version
against Cargo and selects features from `audio_build`, `ocr_build` and
`webm_build` (absent on older binaries without WebM support). It does
not archive the diagnostics or profile state. Check the build log for the source
revision, GNU target and default features: diagnostics cannot verify those or
detect a different provider flavor.

The script runs `cargo tree` and `cargo about generate` offline with `--frozen`,
the native GNU target and the same features. It checks that the external crate
names and versions in `THIRD-PARTY-NOTICES` match the normal and build dependency
tree exactly, and checks the OpenSky credit. `sbom.cdx.json` is a flat CycloneDX
1.5 inventory of that tree, including first-party crates. Sorted components and
no timestamps make the inventory reproducible for the same resolution. It does
not describe system libraries, runtime models or the final linker output.

On 2026-12-20 the extracted x86_64 debug inventory passed strict CycloneDX 1.5
validation with `cyclonedx-python-lib==11.14.0` (768 components). The validator
rejected a copy with an invalid component type. This checks the schema, not
license coverage, binary provenance or a release signature.

The script compares the compressed archive with the staging tree and prints
the SHA-256 checksum of `dist/mage-assist-<arch>-linux.tar.gz`. It refuses to
overwrite an existing archive. Move the previous one aside before another run.
The checksum detects changes; it is not a signature.
The archive includes the desktop entry, icon, Bash completion and [setup
guide](assist.md). It neither enables desktop control nor installs permissions.

For a smoke test, extract the trusted archive into an empty directory:

```sh
dir=$(mktemp -d)
tar -xzf "dist/mage-assist-$(uname -m)-linux.tar.gz" -C "$dir"
cd "$dir/mage-assist-$(uname -m)-linux"
./mage assist --help
./mage assist --json --diagnostics
./mage assist --complete list
bash -n share/bash-completion/completions/mage
```

Before distribution, review cargo-about warnings and the actual license texts.
Offline fallback texts can omit attribution. `about.toml` skips private crates
(currently the first-party `mage` and `autokan`); update the script's exclusion
list if that changes. The OpenSky fixture notice in `about.hbs`
comes from the revision in [the port plan](opensky-port.md), not a Cargo crate.

This is not a signed release process. Test against a clean target system,
including the desktop portal, permission flows and any enabled audio, OCR and
WebM features. Windows and macOS need target-specific dependency notices,
permission checks and signed package tests; this archive verifies none of those.
