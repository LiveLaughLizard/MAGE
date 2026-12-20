# Installing and building

## Install

**Release downloads.** Each [release](https://github.com/LiveLaughLizard/mage/releases)
has a Linux archive for every build type (see [Build types](#build-types)) on x86_64 and
aarch64:

```
mage-<version>-<build>-<arch>-linux.tar.gz
```

Linux binaries and AppImages are built on Ubuntu 24.04. The bundled voice runtime
requires newer system libraries than Ubuntu 22.04 provides. On older distributions,
use the Nix package or build from source without `local-voice`.

Each archive holds the `mage` binary, `LICENSE`, `README.md` and `docs/`, `THIRD-PARTY-NOTICES`, a
desktop entry and the icon. `SHA256SUMS` lists the checksums. Unpack it and put `mage`
on your PATH. To get a launcher entry, copy `share/` into `~/.local/share/`.

**Voice.** MAGE hears you with Moonshine and reads answers aloud with Kokoro, which
download their models (about 200 MB together) the first time they're used. To have them from the start, or on a machine without
internet, unpack `mage-voices-<version>.tar.gz` from the release into `~/.local` (or
beside `mage`). The air-gapped archives and AppImages, and the Nix package, include them.

There is also an AppImage per build type (`mage-<version>-<build>-<arch>.AppImage`):
`chmod +x` it and run it. It carries its own copies of the window libraries but uses
your system's graphics driver.
AppImageUpdate and AppImageLauncher can update it in place (it carries its update
information), and so can `mage update`.

There are also macOS (Apple Silicon) `.tar.gz` and Windows `.zip` downloads of the
default build. They're built and tested in CI but not yet on real machines. For macOS
there's also `…-app.zip`, a `MAGE.app` with the icon for the Dock and Applications
(`mage update` updates the plain binary from the `.tar.gz`, not the app). On macOS,
shell commands run under `sandbox-exec`. On Windows they run in Git Bash when it's
installed, else PowerShell. Windows has no working sandbox yet: commands outside the safe
list ask first unless your rules allow them (see [Permissions and the sandbox](permissions.md)).
On Windows `mage.exe` is a windowed program, so it opens no console window. Commands
such as `mage run` still print to the terminal you start them from, but cmd and
PowerShell don't wait for them to finish: use `start /wait mage run ...` in cmd, or pipe
the output (`mage run ... | Out-Default`) in PowerShell.

The binary needs the usual desktop libraries: Wayland or X11 (`libxkbcommon`), Vulkan
(`libvulkan1`), fontconfig and freetype.

**Nix:**

```sh
nix run github:LiveLaughLizard/mage
nix profile install github:LiveLaughLizard/mage
```

`nix run` tries MAGE without installing it; `nix profile install` installs it. From a
clone, `nix build .#airgap` (or `.#no-china`, `.#us`, `.#strict`) builds one of the restricted
builds described under [Build types](#build-types).

The package includes the desktop entry and icon. Its PATH also has git, ripgrep and
bubblewrap.

### Updating

`mage update check` says whether a newer release is out; `mage update` downloads it,
checks that `SHA256SUMS` is signed with MAGE's release key and that the download
matches, then replaces the binary (keeping the old one as `mage.old`) or the AppImage.
Nix installs update through Nix.

When the window opens, MAGE asks GitHub whether a newer release is out (reusing the
answer for an hour). If one is, an **Update available** button with a download arrow
appears in the title bar beside the window buttons. Nothing is downloaded until you
click it: then a Linux binary or AppImage updates itself the same way as `mage update`
(**Updating…**, then **Restart to update**, which reopens MAGE with the same project),
and other installs (Nix, macOS, Windows, a development build) open the release page
instead. Turn the check off in Settings (Appearance), or with `update_check = false`.
Air-gapped builds never check.

## Build

```sh
nix-shell          # or: nix develop
cargo build --release
./target/release/mage
```

The shell provides rustup (pinned by `rust-toolchain.toml`) and the libraries GPUI
needs on Linux (Wayland, X11, Vulkan, fontconfig).

Without Nix, install Rust with [rustup](https://rustup.rs), then the development
libraries. On Debian or Ubuntu:

```sh
sudo apt install pkg-config cmake clang libfontconfig-dev libfreetype-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libvulkan1 \
  libasound2-dev libclang-dev libpipewire-0.3-dev
```

**More recipes:**
- `just install`: build and copy the binary to `~/.local/bin`.
- `just check`: what CI runs (format, lint every build type, tests).
- `just notices`: write the third-party license notices (needs `cargo-about`).
- `just archive <build>`: package a built binary the way releases are packaged.
- `just package`: run `nix build`.

Pushing a `v*` tag runs the release workflow, which builds everything and publishes the
GitHub release.

## Build types

Which services the binary can reach is fixed at compile time. Left-out services are
compiled out entirely: no code, endpoints or hostnames for them are in the binary.

| Build | Command | Contains |
|---|---|---|
| Full (default) | `cargo build --release` or `just build` | All providers |
| No Chinese services | `cargo build --release --no-default-features --features cloud,intl,yolo,languages,kanban,local-voice,visualizer` or `just build-no-china` | Everything except Qwen, Kimi, Z.ai (models and web search), MiniMax and DeepSeek |
| US services only | `cargo build --release --no-default-features --features cloud,yolo,languages,kanban,local-voice,visualizer` or `just build-us` | As above, and without services based elsewhere (Mistral) |
| Air-gapped | `cargo build --release --no-default-features --features yolo,languages,kanban,local-voice,visualizer` or `just build-airgap` | Only Ollama, LM Studio and self-hosted OpenAI- or Anthropic-compatible servers you configure; no `webfetch` tool |
| Strict | `just build-strict` | All providers, no YOLO mode, sandbox always on |

The features are `cloud` (hosted providers and `webfetch`), `china` (the Chinese
model clouds and Z.ai's web search; it requires `cloud`), `intl` (services based outside
the USA and China: Mistral; it requires `cloud`), `yolo` (YOLO mode), `force-sandbox`,
`languages` (the tree-sitter grammars), `kanban`, `web-ui`, `voice`, `local-voice` and
`visualizer`. `mage providers` and the home screen show which
build is running. An air-gapped build never reaches out on its own: no web tools,
browser, update check, or plugin and extension downloads (install those from a local
copy). It still uses whatever you configure (a provider's `base_url`, an MCP server's
`url`, an HTTP hook), so point those only at servers inside your network.

**Leaving out the voice or the visualizer.** Each build type above can drop them by
leaving their features off the list:

- `voice`: talking to MAGE (`ctrl-x v`, `/voice`, reading answers aloud) and Settings →
  Voice. Without it the build has no voice at all, and `[voice]` in the config is
  ignored.
- `local-voice`: Kokoro and Moonshine built in (it includes `voice`). With `voice` but
  without this, MAGE speaks and listens only through programs and services you set up
  (whisper.cpp, Piper, OpenAI and so on), and ONNX Runtime and the audio library aren't
  compiled in.
- `visualizer`: the scenery under the title bar (`ctrl-x g`, `/visualizer`, Settings →
  Visualizer).

For example, the full build without either:
`cargo build --release --no-default-features --features cloud,china,intl,yolo,languages,web-ui,kanban`.

The Chinese providers switch region (international or China mainland, plus Z.ai's
Coding Plan) with buttons in the Providers dialog. A key only works in the region
that issued it.
