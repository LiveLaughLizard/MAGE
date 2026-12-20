#!/usr/bin/env bash
# Package a trusted, native default + assist binary without building or publishing.
set -euo pipefail

if [[ $# != 2 || $1 != --assist ]]; then
    echo "Usage: bash packaging/assist-linux.sh --assist PATH_TO_MAGE" >&2
    exit 2
fi
case "$(uname -sm)" in
    "Linux x86_64"|"Linux aarch64") ;;
    *) echo "Only native Linux x86_64 and aarch64 are supported." >&2; exit 1 ;;
esac

bin=$(realpath "$2")
cd "$(dirname "$0")/.."
name="mage-assist-$(uname -m)-linux"
mkdir -p dist
archive="dist/$name.tar.gz"
if [[ -e $archive || -L $archive ]]; then
    echo "Refusing to overwrite $archive." >&2
    exit 1
fi
tmp=$(mktemp -d dist/.assist.XXXXXXXX)
trap 'rm -r -- "$tmp"' EXIT
root="$tmp/$name"
install -Dm755 "$bin" "$root/mage"
python3 - "$root" "$(uname -m)" <<'PY'
import json
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import quote

root, arch = Path(sys.argv[1]), sys.argv[2]
output = subprocess.check_output([root / "mage", "assist", "--json", "--diagnostics"])
events = [json.loads(line) for line in output.splitlines()]
if [event.get("type") for event in events] != ["diagnostics", "done"]:
    sys.exit("Expected a MAGE binary with Assist diagnostics.")
report = events[0]["report"]
if report.get("os") != "linux" or report.get("arch") != arch:
    sys.exit(f"Expected a native Linux {arch} binary.")

features = ["assist"]
for option in ("audio", "ocr", "webm"):
    # Older binaries predate optional WebM recording.
    if option == "webm" and "webm_build" not in report:
        continue
    enabled = report.get(option + "_build")
    if not isinstance(enabled, bool):
        sys.exit(f"Missing or invalid {option} build flag.")
    if enabled:
        features.append("assist-" + option)

target = arch + "-unknown-linux-gnu"
print(f"Packaging {target} with defaults and {', '.join(features)}.", flush=True)
args = ["--frozen", "--target", target, "--features", " ".join(features)]
tree = subprocess.check_output(
    ["cargo", "tree", *args, "--edges", "normal,build", "--prefix", "none"], text=True
)
packages = set()
for line in tree.splitlines():
    name, version, *_ = line.split()
    packages.add((name, version.removeprefix("v")))
if ("mage", report.get("version")) not in packages:
    sys.exit("Binary version does not match this checkout.")

notices = root / "THIRD-PARTY-NOTICES"
subprocess.run(["cargo", "about", "generate", *args, "--fail", "about.hbs", "-o", notices],
               check=True)
# about.hbs lists one crate and version per line in each Used by block.
listed = set()
for block in notices.read_text().split("\nUsed by:\n")[1:]:
    listed.update(re.findall(r"^- (\S+) (\S+)", block.split("\n\n", 1)[0], re.M))
external = {pair for pair in packages if pair[0] not in {"mage", "autokan"}}
if listed != external:
    sys.exit(f"Notice mismatch. Missing: {sorted(external - listed)}. "
             f"Unexpected: {sorted(listed - external)}.")

# This is a flat inventory, not a claim about which crates survived linking.
inventory = {
    "bomFormat": "CycloneDX",
    "specVersion": "1.5",
    "version": 1,
    "components": [
        {"type": "application" if name == "mage" else "library",
         "name": name, "version": version,
         "purl": f"pkg:cargo/{name}@{quote(version, safe='')}"}
        for name, version in sorted(packages)
    ],
}
(root / "sbom.cdx.json").write_text(json.dumps(inventory, indent=2) + "\n")
PY
cp -r LICENSE README.md docs "$root/"
install -Dm644 packaging/mage.desktop "$root/share/applications/mage.desktop"
install -Dm644 assets/logo.png "$root/share/pixmaps/mage.png"
install -Dm644 completions/mage.bash "$root/share/bash-completion/completions/mage"
grep -Fq 'Copyright (c) 2026 Saad Kamal and Opensky contributors' "$root/THIRD-PARTY-NOTICES"
tar -C "$tmp" -cf - "$name" | gzip -1 >"$tmp/$name.tar.gz"
tar -C "$tmp" --compare -zf "$tmp/$name.tar.gz"
ln -T "$tmp/$name.tar.gz" "$archive"
sha256sum "$archive"
