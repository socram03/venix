"""Build a channel's release and assemble both channels for one Pages deployment."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import zlib


LOADERS = ("libphoenix-macos-arm64.dylib", "phoenix-windows-x86_64.dll")
LAUNCHERS = ("sunbird-macos.sh", "sunbird-windows-x86_64.exe")


def build_release(version, release):
    release.mkdir()
    for name in LOADERS + LAUNCHERS:
        if name.endswith(".sh"):
            src = Path("scripts") / name
        else:
            platform = "macos-arm64" if name.endswith(".dylib") else "windows-x86_64"
            src = Path("artifacts") / platform / name
        shutil.copy2(src, release / name)
    shutil.copy2("web/discord.json", release / "discord.json")

    def crcs(names):
        return {name: zlib.crc32((release / name).read_bytes()) for name in names}

    manifest = {
        "loader": version,
        "loader_crcs": crcs(LOADERS),
        "launcher_crcs": crcs(LAUNCHERS),
        "plugins": {},
        "wasm_plugins": {},
        "plugin_versions": {},
    }
    (release / "version.json").write_text(json.dumps(manifest, indent=2) + "\n")


def stage(release, version, site):
    """Only copy a complete release whose binaries agree with its own manifest."""
    manifest = json.loads((release / "version.json").read_bytes())
    if manifest["loader"] != version:
        raise ValueError(f"Unexpected loader for {version}")
    pins = json.loads((release / "discord.json").read_bytes())
    for platform in ("windows-x86_64", "macos-aarch64"):
        if not pins["distros"][platform]["version"]:
            raise ValueError(f"Missing Discord version for {platform}")

    root = site / "prerelease" if "-pre." in version else site
    plugins = root / "plugins"
    plugins.mkdir(parents=True)
    for name in LOADERS + LAUNCHERS:
        data = (release / name).read_bytes()
        if name in LOADERS and f"phoenix-version:{version};".encode() not in data:
            raise ValueError(f"Missing version marker in {name}")
        key = "loader_crcs" if name in LOADERS else "launcher_crcs"
        if zlib.crc32(data) != manifest[key][name]:
            raise ValueError(f"CRC mismatch for {name}")
        shutil.copy2(release / name, plugins / name)
    for name in ("version.json", "discord.json"):
        shutil.copy2(release / name, root / name)


def other_channel(prerelease, site):
    # Pages replaces the entire tree. Keep the opposite channel from its
    # release assets, never from a rebuild of the current branch.
    if prerelease:
        tag = subprocess.check_output(
            ["gh", "release", "view", "--json", "tagName", "--jq", ".tagName"], text=True
        ).strip()
    else:
        tags = subprocess.check_output([
            "gh", "api", "--paginate", "repos/{owner}/{repo}/releases?per_page=100",
            "--jq", '.[] | select(.prerelease and (.draft | not)) | .tag_name',
        ], text=True)
        tag = next((t for t in tags.splitlines() if t.startswith("v20") and "-pre." in t), None)
        if not tag:
            return  # No prerelease published yet.
    if not tag.startswith("v20") or ("-pre." in tag) == prerelease:
        raise ValueError(f"Unexpected opposite channel tag {tag}")
    other = Path("other-release")
    subprocess.run(["gh", "release", "download", tag, "--dir", str(other)], check=True)
    if prerelease and not (other / "discord.json").exists():
        # Stable releases before channel support only kept pins in Git.
        pins = subprocess.check_output([
            "gh", "api", "-H", "Accept: application/vnd.github.raw+json",
            f"repos/{{owner}}/{{repo}}/contents/web/discord.json?ref={tag}",
        ])
        (other / "discord.json").write_bytes(pins)
    stage(other, tag[1:], site)


if __name__ == "__main__":
    version = os.environ["VERSION"]
    release = Path("release-assets")
    site = Path("site")
    build_release(version, release)
    stage(release, version, site)
    other_channel("-pre." in version, site)
    (site / ".nojekyll").touch()
