# The mage package: `nix build` (see flake.nix for the build types).
{ lib
, rustPlatform
, pkg-config
, makeWrapper
, cmake
, perl
, freetype
, fontconfig
, libxcb
, libxkbcommon
, wayland
, vulkan-loader
, libx11
, libxcursor
, libxi
, libxrandr
, git
, ripgrep
, bubblewrap
, ffmpeg
, alsa-lib
, onnxruntime
, aws-lc
, sqlite
, openssl
  # Cargo features; the default build has every provider and language.
, features ? [ ]
, noDefaultFeatures ? false
, flavor ? "default"
}:

let
  # Libraries gpui links against or opens by name at runtime (as in shell.nix).
  runtimeLibs = [
    freetype
    fontconfig
    libxcb
    libxkbcommon
    wayland
    vulkan-loader
    libx11
    libxcursor
    libxi
    libxrandr
    # Kokoro speech plays through ALSA.
    alsa-lib
  ];
  cargoToml = lib.importTOML ../Cargo.toml;
in
rustPlatform.buildRustPackage {
  pname = "mage" + lib.optionalString (flavor != "default") "-${flavor}";
  version = cargoToml.package.version;

  src = lib.cleanSourceWith {
    src = ./..;
    # Only what the build needs: no build output, worktrees or private notes.
    filter = path: type:
      !(builtins.elem (baseNameOf path) [ "target" "result" ".claude" ".git" ".github" "PLAN.md" ]);
  };

  cargoLock.lockFile = ../Cargo.lock;

  buildNoDefaultFeatures = noDefaultFeatures;
  buildFeatures = features;

  nativeBuildInputs = [ pkg-config makeWrapper cmake perl ];
  # nixpkgs' Rust builds use system copies of what crates would otherwise build
  # from vendored source (AWS-LC for TLS, SQLite even when `bundled`, OpenSSL), so
  # they have to be here.
  buildInputs = runtimeLibs ++ [ aws-lc sqlite openssl onnxruntime ];
  # Kokoro speech: link nixpkgs' ONNX Runtime (the build can't download one).
  ORT_LIB_PATH = "${onnxruntime}/lib";
  ORT_PREFER_DYNAMIC_LINK = "1";
  ORT_SKIP_DOWNLOAD = "1";

  # The tests need git, jq and a writable home; `just check` runs them.
  doCheck = false;

  postInstall = ''
    install -Dm644 packaging/mage.desktop $out/share/applications/mage.desktop
    install -Dm644 assets/icon-512.png $out/share/icons/hicolor/512x512/apps/mage.png
    install -Dm644 assets/icon-64.png $out/share/icons/hicolor/64x64/apps/mage.png
    install -Dm644 assets/icon-512.png $out/share/pixmaps/mage.png
    install -Dm644 LICENSE $out/share/licenses/mage/LICENSE
  '';

  # Libraries opened by name at runtime must be findable; shell commands get git,
  # ripgrep, bubblewrap (the sandbox fallback on kernels without Landlock) and ffmpeg
  # (playing generated videos).
  postFixup = ''
    wrapProgram $out/bin/mage \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath runtimeLibs} \
      --suffix PATH : ${lib.makeBinPath [ git ripgrep bubblewrap ffmpeg ]}
  '';

  meta = {
    description = cargoToml.package.description;
    homepage = cargoToml.package.repository;
    license = lib.licenses.mit;
    mainProgram = "mage";
    platforms = lib.platforms.linux;
  };
}
