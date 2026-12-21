# Autokan's recipes: `just kanban` lists them (`just kanban run`, `just kanban css`, ...).
mod kanban 'crates/autokan/justfile'

# mage tasks. Run inside the dev shell (`nix-shell` / `nix develop`).
# `just` with no arguments lists the recipes.

set shell := ["bash", "-euo", "pipefail", "-c"]

version   := `sed -nE 's/^version = "([^"]+)".*/\1/p' Cargo.toml`
mock_addr := "127.0.0.1:8765"
prefix    := env_var_or_default("PREFIX", env_var("HOME") + "/.local")

default:
    @just --list

# --- run --------------------------------------------------------------------

# Open the window on a directory (default: here) with a debug build
dev dir="." *args:
    cargo run -- -C {{dir}} {{args}}

# Open the window with an optimised build
run dir="." *args:
    cargo build --release
    ./target/release/mage -C {{dir}} {{args}}

# One headless turn, as in CI: just headless "fix the tests" -m anthropic/claude-opus-5-5
headless prompt *args:
    cargo run --quiet -- run {{args}} "{{prompt}}"

# List providers and whether they're configured
providers:
    cargo run --quiet -- providers

# List usable models
models:
    cargo run --quiet -- models

# List the skills and instruction files mage finds for a directory
skills dir=".":
    cargo run --quiet -- -C {{dir}} skills

# --- try without an API key ---------------------------------------------------

# Start the scripted model server (OpenAI and Anthropic protocols)
mock:
    MOCK_ADDR={{mock_addr}} cargo run --example mock_provider

# Open the window against the mock server (start `just mock` first)
dev-mock dir="." *args:
    MAGE_BASE_URL=http://{{mock_addr}}/v1 cargo run -- -C {{dir}} -m custom/mock {{args}}

# Headless turn against the mock server; "run: <cmd>" makes it call bash
headless-mock prompt="run: ls" *args:
    MAGE_BASE_URL=http://{{mock_addr}}/v1 cargo run --quiet -- run -m custom/mock {{args}} "{{prompt}}"

# --- evals ------------------------------------------------------------------

# Run the coding evals against the scripted mock (checks the whole pipeline, free)
eval *args:
    cargo build --quiet --bin mage --example mock_provider
    evals/run.sh {{args}}

# Run the coding evals against a real model, stopping once BUDGET dollars are spent
eval-model model budget="2" *args:
    cargo build --quiet --bin mage
    evals/run.sh --model {{model}} --max-cost {{budget}} {{args}}

# --- check ------------------------------------------------------------------

# Run the unit tests
test *args:
    cargo test {{args}}

# Format, lint and test every build type: what CI should run
check:
    cargo fmt --check
    cargo clippy -p mage-core --all-targets -- -D warnings
    cargo clippy --all-targets -- -D warnings
    cargo clippy -p autokan --all-targets -- -D warnings
    cargo clippy -p autokan --no-default-features --all-targets -- -D warnings
    cargo test -p autokan --no-default-features
    cargo clippy --all-targets --no-default-features --features cloud -- -D warnings
    cargo clippy --all-targets --no-default-features -- -D warnings
    cargo clippy --all-targets --no-default-features --features kanban -- -D warnings
    cargo clippy --all-targets --no-default-features --features voice,visualizer -- -D warnings
    cargo clippy --all-targets --no-default-features --features cloud,china -- -D warnings
    cargo clippy --all-targets --no-default-features --features cloud,intl -- -D warnings
    cargo clippy --all-targets --features force-sandbox -- -D warnings
    cargo test
    cargo test --no-default-features

# On Linux both ignored tests selected here start their own X servers.
check-assist:
    cargo clippy --all-targets --features assist-audio,assist-ocr,assist-webm -- -D warnings
    cargo clippy --lib --bin mage --no-default-features --features assist -- -D warnings
    cargo test --lib --features assist-audio,assist-ocr,assist-webm assist
    cargo test --test assist --features assist-audio,assist-ocr,assist-webm
    cargo test --test assist --features assist-audio,assist-ocr,assist-webm screen_geometry_matches_legacy_descriptions -- --ignored
    cargo test --lib --features assist-audio,assist-ocr,assist-webm disposable_xvfb_form -- --ignored

# Format the code
fmt:
    cargo fmt

# --- build and install ------------------------------------------------------

# Build optimised binaries (all providers)
build:
    cargo build --release

# Build without the Chinese model clouds (Qwen, Kimi, Z.ai, MiniMax, DeepSeek)
build-no-china:
    cargo build --release --no-default-features --features cloud,intl,yolo,languages,kanban,local-voice,visualizer --target-dir target/no-china
    @echo "Binary: target/no-china/release/mage"

# Build for air-gapped networks: local and self-hosted servers only, no cloud code
# US services only: no Chinese clouds, nothing based outside the USA.
build-us:
    cargo build --release --no-default-features --features cloud,yolo,languages,kanban,local-voice,visualizer --target-dir target/us

build-airgap:
    cargo build --release --no-default-features --features yolo,languages,kanban,local-voice,visualizer --target-dir target/airgap
    @echo "Binary: target/airgap/release/mage"

# Build for companies that keep a human in the loop: no YOLO mode, sandbox always on
build-strict:
    cargo build --release --no-default-features --features cloud,china,intl,force-sandbox,languages,kanban,local-voice,visualizer --target-dir target/strict
    @echo "Binary: target/strict/release/mage"

# Write THIRD-PARTY-NOTICES: every dependency's license (needs cargo-about)
notices:
    cargo about generate about.hbs -o THIRD-PARTY-NOTICES
    @echo "Wrote THIRD-PARTY-NOTICES"

# Package a built flavor for release: dist/mage-<version>-<flavor>-<arch>-linux.tar.gz
archive flavor="default": notices
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{flavor}}" in
        default) bin=target/release/mage ;;
        no-china|us|airgap|strict) bin=target/{{flavor}}/release/mage ;;
        *) echo "unknown flavor {{flavor}} (default, no-china, us, airgap, strict)" >&2; exit 1 ;;
    esac
    name="mage-{{version}}-{{flavor}}-$(uname -m)-linux"
    rm -rf "dist/$name"
    mkdir -p "dist/$name"
    install -m755 "$bin" "dist/$name/mage"
    cp -r LICENSE README.md THIRD-PARTY-NOTICES docs "dist/$name/"
    install -Dm644 packaging/mage.desktop "dist/$name/share/applications/mage.desktop"
    install -Dm644 assets/logo.png "dist/$name/share/pixmaps/mage.png"
    # Air-gapped builds can't download Kokoro's voices later, so they come along.
    if [ "{{flavor}}" = airgap ]; then
        just voice-files "dist/$name/share/mage/voice"
    fi
    tar -C dist -czf "dist/$name.tar.gz" "$name"
    echo "dist/$name.tar.gz"

# Fetch Kokoro's pinned files (src/local_voice/files.txt) into `dir`, checking each one's
# SHA-256, with their licence and notice. Files already there and right are kept.
voice-files dir:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p "{{dir}}"
    cache="target/voice-files"
    mkdir -p "$cache"
    grep -v '^#' src/local_voice/files.txt | while read -r name sha url; do
        [ -n "$name" ] || continue
        if ! echo "$sha  $cache/$name" | sha256sum -c --status 2>/dev/null; then
            curl -fsSL --retry 5 --retry-all-errors -o "$cache/$name.part" "$url"
            echo "$sha  $cache/$name.part" | sha256sum -c --quiet
            mv "$cache/$name.part" "$cache/$name"
        fi
        cp "$cache/$name" "{{dir}}/$name"
    done
    cp packaging/voice/LICENSE packaging/voice/LICENSE-moonshine packaging/voice/NOTICE "{{dir}}/"

# The voices on their own, for unpacking beside mage or into ~/.local:
# dist/mage-voices-<version>.tar.gz holding share/mage/voice.
voices-archive:
    #!/usr/bin/env bash
    set -euo pipefail
    stage="target/voices-archive"
    rm -rf "$stage"
    just voice-files "$stage/share/mage/voice"
    mkdir -p dist
    tar -C "$stage" -czf "dist/mage-voices-{{version}}.tar.gz" share
    echo "dist/mage-voices-{{version}}.tar.gz"

# Build an AppImage of a built flavor: dist/mage-<version>-<flavor>-<arch>.AppImage.
# Downloads linuxdeploy on first use; runs without FUSE (extract-and-run).
appimage flavor="default":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{flavor}}" in
        default) bin=target/release/mage ;;
        no-china|us|airgap|strict) bin=target/{{flavor}}/release/mage ;;
        *) echo "unknown flavor {{flavor}} (default, no-china, us, airgap, strict)" >&2; exit 1 ;;
    esac
    arch=$(uname -m)
    tool="target/linuxdeploy-$arch.AppImage"
    if [ ! -x "$tool" ]; then
        curl -fsSL -o "$tool" "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-$arch.AppImage"
        chmod +x "$tool"
    fi
    appdir="target/AppDir-{{flavor}}"
    rm -rf "$appdir"
    # Air-gapped builds can't download Kokoro's voices later, so they come along.
    if [ "{{flavor}}" = airgap ]; then
        just voice-files "$appdir/usr/share/mage/voice"
    fi
    # The window opens these at run time rather than linking them, so name them.
    extra=()
    for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libwayland-cursor.so.0 libfontconfig.so.1 libfreetype.so.6; do
        path=$(ldconfig -p | awk -v l="$lib" '$1 == l && !found { print $NF; found = 1 }')
        [ -n "$path" ] && extra+=(--library "$path")
    done
    mkdir -p dist
    # Update information (and a .zsync next to the image), so AppImageUpdate and
    # AppImageLauncher can update it from GitHub Releases.
    update="gh-releases-zsync|LiveLaughLizard|mage|latest|mage-*-{{flavor}}-$arch.AppImage.zsync"
    APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$arch LDAI_OUTPUT="dist/mage-{{version}}-{{flavor}}-$arch.AppImage" \
        LDAI_UPDATE_INFORMATION="$update" UPDATE_INFORMATION="$update" \
        "$tool" --appdir "$appdir" --executable "$bin" \
        --desktop-file packaging/mage.desktop --icon-file assets/icon-512.png --icon-filename mage \
        "${extra[@]}" --output appimage
    # The .zsync lands in the current folder; it ships next to the image.
    mv -f "mage-{{version}}-{{flavor}}-$arch.AppImage.zsync" dist/ 2>/dev/null || true
    echo "dist/mage-{{version}}-{{flavor}}-$arch.AppImage"

# Build the Nix package (all providers); `just package airgap` for another flavor
package flavor="default":
    nix build .#{{flavor}}

# Install the binary into $PREFIX/bin (default ~/.local/bin)
install: build
    install -Dm755 target/release/mage {{prefix}}/bin/mage
    @echo "Installed mage {{version}} to {{prefix}}/bin/mage"

# Remove the installed binary
uninstall:
    rm -f {{prefix}}/bin/mage

# Print a shell completion script: just completion zsh > ~/.zfunc/_mage
completion shell="bash":
    @cargo run --quiet -- completion {{shell}}

# Print the version from Cargo.toml
version:
    @echo {{version}}

# Remove build outputs
clean:
    cargo clean
