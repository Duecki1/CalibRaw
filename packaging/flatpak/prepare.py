#!/usr/bin/env python3
"""Prepare a local source snapshot or an unpublished Flathub submission directory."""

import argparse
import json
import os
import shutil
import subprocess
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PACKAGING = ROOT / "packaging/flatpak"
APP_ID = "io.github.Duecki1.CalibRaw"


def git(*args: str) -> bytes:
    return subprocess.check_output(["git", "-C", str(ROOT), *args], stderr=subprocess.PIPE)


def public_origin_url() -> str:
    """Return the repository origin as a public HTTPS URL for Flatpak sources."""
    try:
        url = git("remote", "get-url", "origin").decode().strip()
    except subprocess.CalledProcessError:
        raise SystemExit("Git remote 'origin' is not configured") from None

    if url.startswith("https://"):
        return url
    if url.startswith("git@github.com:"):
        return "https://github.com/" + url.removeprefix("git@github.com:")
    if url.startswith("ssh://git@github.com/"):
        return "https://github.com/" + url.removeprefix("ssh://git@github.com/")

    raise SystemExit(
        "The origin remote must be publicly fetchable over HTTPS, or be a GitHub SSH URL "
        "that can be converted to HTTPS"
    )


def validate_staged_manifest(manifest: dict) -> None:
    """Reject local-only source paths before writing a Flathub submission."""
    if "default-branch" in manifest:
        raise SystemExit("Staged Flathub manifest must not set default-branch")

    def walk(value: object) -> None:
        if isinstance(value, dict):
            if value.get("type") == "dir":
                raise SystemExit("Staged Flathub manifest contains a local type=dir source")
            if "path" in value and isinstance(value["path"], str):
                path = value["path"]
                if path.startswith(("/home/", "/Users/", "../", "./")):
                    raise SystemExit(f"Staged Flathub manifest contains a local path: {path}")
            for child in value.values():
                walk(child)
        elif isinstance(value, list):
            for child in value:
                walk(child)

    walk(manifest)


NIKON_HE_STUB = ROOT / "packaging/libraw/nikonhe-disabled.cpp"


def point_nikon_he_stub(manifest: dict, path: str) -> None:
    """Point the LibRaw module's Nikon HE stub source at `path`.

    Flathub builds leave out LibRaw's Nikon HE/HE* decoder (intoPIX TicoRAW, a
    patent-licensed codec): the manifest copies the stub over its source.
    """
    libraw = next(module for module in manifest["modules"] if isinstance(module, dict) and module.get("name") == "libraw")
    stubs = [source for source in libraw["sources"] if source.get("dest-filename") == "nikonhe.cpp"]
    if len(stubs) != 1:
        raise SystemExit("The libraw module must have exactly one nikonhe.cpp stub source")
    stubs[0]["path"] = path


def check_sources() -> None:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    sources = json.loads((PACKAGING / "cargo-sources.json").read_text())
    archives = {source.get("sha256") for source in sources if source["type"] == "archive"}
    commits = {source.get("commit") for source in sources if source["type"] == "git"}
    for package in lock["package"]:
        source = package.get("source", "")
        if source.startswith("registry+") and package["checksum"] not in archives:
            raise SystemExit("Cargo.lock changed; run scripts/flatpak.sh sources first")
        if source.startswith("git+") and source.rsplit("#", 1)[1] not in commits:
            raise SystemExit("Git dependency changed; run scripts/flatpak.sh sources first")


def snapshot(profile: str) -> None:
    check_sources()
    source = ROOT / ".flatpak/source"
    if source.exists():
        shutil.rmtree(source)
    source.mkdir(parents=True)
    root_files = {
        "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "README.md", "COPYING",
        "THIRD_PARTY_NOTICES.md", ".cargo/config.toml",
    }
    prefixes = ("vendor/", "crates/", "xtask/", "data/", "packaging/icons/", "packaging/linux/", "packaging/flatpak/")
    paths = git("ls-files", "-z", "--cached", "--others", "--exclude-standard").split(b"\0")
    for raw in paths:
        if not raw:
            continue
        relative = raw.decode()
        original = ROOT / relative
        if not original.is_file() or (relative not in root_files and not relative.startswith(prefixes)):
            continue
        destination = source / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(original, destination)
    manifest = json.loads((PACKAGING / f"{APP_ID}.json").read_text())
    # Keep the source paths valid after moving the prepared manifest to .flatpak.
    manifest["modules"][2] = "../packaging/flatpak/onnxruntime-module.json"
    point_nikon_he_stub(manifest, "../packaging/libraw/nikonhe-disabled.cpp")
    manifest["modules"][-1]["sources"] = [
        {"type": "dir", "path": "source"},
        "../packaging/flatpak/cargo-sources.json",
    ]
    environment = manifest["build-options"]["env"]
    environment["CALIBRAW_SOURCE_REVISION"] = git("rev-parse", "HEAD").decode().strip() + "-local"
    # Preserve compilation results when flatpak-builder replaces the app's
    # source directory after an edit. This mount exists only in local builds.
    target = ROOT / ".flatpak/cargo-target" / profile
    target.mkdir(parents=True, exist_ok=True)
    environment["CARGO_TARGET_DIR"] = str(target)
    environment["CARGO_BUILD_JOBS"] = os.environ.get("CALIBRAW_FLATPAK_JOBS", "4")
    manifest["build-options"]["build-args"] = [f"--filesystem={target}"]
    if profile == "dev":
        environment.update({
            "CARGO_PROFILE_RELEASE_DEBUG": "2",
            "CARGO_PROFILE_RELEASE_LTO": "false",
            "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16",
            "CARGO_PROFILE_RELEASE_OPT_LEVEL": "1",
            "CARGO_PROFILE_RELEASE_INCREMENTAL": "true",
        })
        manifest["build-options"]["strip"] = False
        manifest["build-options"]["no-debuginfo"] = True
    output = ROOT / f".flatpak/{APP_ID}.json"
    output.write_text(json.dumps(manifest, indent=4) + "\n")
    (ROOT / ".flatpak/profile").write_text(profile + "\n")
    print(f"Prepared {profile} build from current working tree: {output}")


def stage_release(revision: str) -> None:
    check_sources()
    try:
        commit = git("rev-parse", "--verify", revision + "^{commit}").decode().strip()
    except subprocess.CalledProcessError:
        raise SystemExit(f"Not a valid committed revision: {revision}") from None
    required = [
        "Cargo.toml", "Cargo.lock", "packaging/linux/io.github.Duecki1.CalibRaw.metainfo.xml",
        "packaging/flatpak/generate-licenses.py",
    ]
    for filename in required:
        try:
            committed = git("show", f"{commit}:{filename}")
        except subprocess.CalledProcessError:
            raise SystemExit(f"{filename} is absent from {commit}; commit the tested packaging first") from None
        if committed != (ROOT / filename).read_bytes():
            raise SystemExit(f"{filename} differs from {commit}; commit the tested packaging first")
    differences = git("diff", "--name-only", commit, "--", "Cargo.toml", "Cargo.lock", "vendor", "crates", "xtask", "data", "packaging/linux", "packaging/icons", "packaging/flatpak/generate-licenses.py")
    if differences.strip():
        raise SystemExit("Application files differ from the requested commit:\n" + differences.decode())
    # Do not silently overwrite a directory the developer might be reviewing.
    output = ROOT / "dist/flatpak/flathub" / commit
    output.mkdir(parents=True, exist_ok=False)
    manifest = json.loads((PACKAGING / f"{APP_ID}.json").read_text())
    manifest.pop("default-branch", None)
    manifest["build-options"]["env"]["CALIBRAW_SOURCE_REVISION"] = commit
    manifest["build-options"]["env"]["SOURCE_DATE_EPOCH"] = git("show", "-s", "--format=%ct", commit).decode().strip()
    manifest["modules"][-1]["sources"] = [
        {"type": "git", "url": public_origin_url(), "commit": commit},
        "cargo-sources.json",
    ]
    point_nikon_he_stub(manifest, NIKON_HE_STUB.name)
    validate_staged_manifest(manifest)
    (output / f"{APP_ID}.json").write_text(json.dumps(manifest, indent=4) + "\n")
    for filename in ("cargo-sources.json", "onnxruntime-module.json", "onnxruntime-sources.json", "generate-onnx-sources.py"):
        shutil.copy2(PACKAGING / filename, output / filename)
    shutil.copy2(NIKON_HE_STUB, output / NIKON_HE_STUB.name)
    print(f"Staged unpublished release files: {output}")
    print("The pinned commit must be publicly fetchable before anyone can build these files.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    local = sub.add_parser("snapshot")
    local.add_argument("profile", choices=["dev", "release"])
    release = sub.add_parser("stage-release")
    release.add_argument("revision")
    sub.add_parser("check-sources")
    args = parser.parse_args()
    if args.command == "snapshot":
        snapshot(args.profile)
    elif args.command == "stage-release":
        stage_release(args.revision)
    else:
        check_sources()


if __name__ == "__main__":
    main()
