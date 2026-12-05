#!/usr/bin/env python3
"""Plan, assemble and publish native packages without replacing released archives."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request


PLATFORMS = (
    ("windows", "x86_64", "windows-latest", "x86_64-pc-windows-msvc"),
    ("windows", "arm64", "windows-11-arm", "aarch64-pc-windows-msvc"),
    ("linux", "x86_64", "ubuntu-24.04", "x86_64-unknown-linux-gnu"),
    ("linux", "arm64", "ubuntu-24.04-arm", "aarch64-unknown-linux-gnu"),
)


def api(path, data=None, *, missing=False, method=None):
    request = urllib.request.Request(
        f"https://api.github.com/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        data=None if data is None else json.dumps(data).encode(),
        method=method,
        headers={
            "Authorization": f"Bearer {os.environ['GH_TOKEN']}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "FileMindMap-release",
            "Content-Type": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return None if response.status == 204 else json.load(response)
    except urllib.error.HTTPError as error:
        if missing and error.code == 404:
            return None
        raise


def tag_commit(tag):
    target = api(f"git/ref/tags/{urllib.parse.quote(tag, safe='')}")["object"]
    while target["type"] == "tag":
        target = api(f"git/tags/{target['sha']}")["object"]
    if target["type"] != "commit":
        raise ValueError("Release tag must resolve to a commit")
    return target["sha"]


def release(tag, *, drafts=False):
    published = api(f"releases/tags/{urllib.parse.quote(tag, safe='')}", missing=True)
    if published is not None or not drafts:
        return published
    # The tag endpoint omits drafts, including an interrupted publication's staged assets.
    page = 1
    while True:
        releases = api(f"releases?per_page=100&page={page}")
        for candidate in releases:
            if candidate["tag_name"] == tag:
                return candidate
        if len(releases) < 100:
            return None
        page += 1


def uploaded_assets(existing_release):
    return {asset["name"]: asset for asset in existing_release["assets"]
            if asset["state"] == "uploaded"}


def archive_names(version):
    prefix = f"FileMindMap-{version}-"
    return {
        prefix + "macOS-universal.zip",
        prefix + "macOS-universal.dmg",
        prefix + "windows-x86_64.zip",
        prefix + "windows-arm64.zip",
        prefix + "linux-x86_64.tar.gz",
        prefix + "linux-arm64.tar.gz",
    }


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def download(asset, path):
    # gh handles authenticated draft assets and drops credentials on CDN redirects.
    with path.open("wb") as destination:
        subprocess.run(["gh", "api", "-H", "Accept: application/octet-stream", asset["url"]],
                       stdout=destination, check=True)
    actual = sha256(path)
    digest = asset.get("digest")
    if digest and digest != "sha256:" + actual:
        raise ValueError(f"Downloaded asset digest mismatch: {path.name}")
    return actual


def source_toml(source, name):
    contents = api(f"contents/{name}?ref={source}")
    return tomllib.loads(base64.b64decode(contents["content"]).decode())


def prepare():
    publishing = os.environ["GITHUB_EVENT_NAME"] != "pull_request"
    if publishing:
        tag = os.environ["REQUESTED_TAG"]
        if not re.fullmatch(r"v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)", tag):
            raise ValueError("Select an existing vMAJOR.MINOR.PATCH tag")
        source = tag_commit(tag)
        manifest = source_toml(source, "Cargo.toml")
        lock = source_toml(source, "Cargo.lock")
    else:
        source = os.environ["GITHUB_SHA"]
        manifest = tomllib.loads(Path("Cargo.toml").read_text())
        lock = tomllib.loads(Path("Cargo.lock").read_text())
        tag = "v" + manifest["package"]["version"]
    version = manifest["package"]["version"]
    root_packages = [item for item in lock["package"] if item["name"] == "filemindmap"]
    if tag != "v" + version or len(root_packages) != 1 or root_packages[0]["version"] != version:
        raise ValueError("Tag, source manifest and root lockfile version must agree")
    previous = release(tag) if publishing else None
    existing = set(uploaded_assets(previous)) if previous else set()
    mac = {name for name in archive_names(version) if "-macOS-" in name}
    matrix = []
    for platform, arch, runner, target in PLATFORMS:
        extension = ".zip" if platform == "windows" else ".tar.gz"
        if f"FileMindMap-{version}-{platform}-{arch}{extension}" not in existing:
            matrix.append({"os": platform, "arch": arch, "runner": runner, "target": target})
    outputs = {
        "tag": tag,
        "version": version,
        "source": source,
        "publish": str(publishing).lower(),
        "macos": str(not mac <= existing).lower(),
        "macos_missing": json.dumps(sorted(mac - existing), separators=(",", ":")),
        "has_builds": str(bool(matrix)).lower(),
        "matrix": json.dumps({"include": matrix}, separators=(",", ":")),
    }
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as destination:
        for key, value in outputs.items():
            destination.write(f"{key}={value}\n")
    print(json.dumps(outputs, indent=2))


def collect(directory, tag, publishing, *, draft_source=None):
    version = tag.removeprefix("v")
    expected = archive_names(version)
    directory.mkdir(parents=True, exist_ok=True)
    previous = release(tag, drafts=draft_source is not None) if publishing else None
    if previous and previous["draft"] and previous["target_commitish"] != draft_source:
        raise ValueError("Draft checkpoint belongs to a different source commit")
    if previous:
        assets = uploaded_assets(previous)
        with tempfile.TemporaryDirectory(prefix=".resume-", dir=directory) as temporary:
            recorded = {}
            if "SHA256SUMS.txt" in assets:
                checksum_file = Path(temporary) / "SHA256SUMS.txt"
                download(assets["SHA256SUMS.txt"], checksum_file)
                for line in checksum_file.read_text(encoding="utf-8").splitlines():
                    match = re.fullmatch(r"([0-9a-fA-F]{64}) [ *](.+)", line)
                    if not match or match[2] not in expected or match[2] in recorded:
                        raise ValueError("Existing release has an invalid checksum manifest")
                    recorded[match[2]] = match[1].lower()
            if not recorded.keys() <= assets.keys():
                raise ValueError("Existing checksums reference missing release assets")
            for name in sorted(expected & assets.keys()):
                candidate = directory / name
                digest = assets[name].get("digest")
                local_digest = sha256(candidate) if candidate.exists() else None
                replacement = None
                if local_digest is not None and digest == "sha256:" + local_digest:
                    actual = local_digest
                else:
                    if local_digest is not None and digest and not previous["draft"]:
                        raise ValueError(f"Refusing to replace released archive: {name}")
                    replacement = Path(temporary) / name
                    actual = download(assets[name], replacement)
                    if local_digest is not None and local_digest != actual and not previous["draft"]:
                        raise ValueError(f"Refusing to replace released archive: {name}")
                if name in recorded and recorded[name] != actual:
                    raise ValueError(f"Existing release checksum mismatch: {name}")
                if name not in recorded and not digest:
                    raise ValueError(f"Unverified existing archive: {name}")
                if replacement is not None and actual != local_digest:
                    # Only the write-authorized stage can reuse a draft's immutable originals.
                    os.replace(replacement, candidate)
    subprocess.run(
        [sys.executable, str(Path(__file__).with_name("release.py")), "checksums",
         "--version", version, "--directory", str(directory)], check=True,
    )
    return previous


def publish(directory, tag, source):
    if tag_commit(tag) != source:
        raise ValueError("Release tag moved after source validation; refusing publication")
    expected = archive_names(tag.removeprefix("v"))
    original_checksums = (directory / "SHA256SUMS.txt").read_bytes()
    collect(directory, tag, False)
    if (directory / "SHA256SUMS.txt").read_bytes() != original_checksums:
        raise ValueError("Assembled release changed before publication")
    previous = collect(directory, tag, True, draft_source=source)
    if previous is None:
        previous = api("releases", {
            "tag_name": tag, "target_commitish": source, "name": f"FileMindMap {tag}",
            "draft": True, "generate_release_notes": True,
        })
    for asset in previous["assets"]:
        if asset["name"] in expected | {"SHA256SUMS.txt"} and asset["state"] != "uploaded":
            if asset["state"] != "starter" or asset["size"] != 0:
                raise ValueError(f"Upload still in progress; refusing replacement: {asset['name']}")
            # GitHub documents these empty failed-upload placeholders as safe to remove.
            api(f"releases/assets/{asset['id']}", method="DELETE")
    existing = uploaded_assets(previous)
    for name in sorted(expected):
        path = directory / name
        if name in existing:
            digest = existing[name].get("digest")
            if digest and digest != "sha256:" + sha256(path):
                raise ValueError(f"Refusing to overwrite released archive: {name}")
            continue
        subprocess.run(["gh", "release", "upload", tag, str(path), "--repo",
                        os.environ["GITHUB_REPOSITORY"]], check=True)
    checksum_file = directory / "SHA256SUMS.txt"
    checksum_asset = existing.get("SHA256SUMS.txt")
    if not checksum_asset or checksum_asset.get("digest") != "sha256:" + sha256(checksum_file):
        subprocess.run(["gh", "release", "upload", tag, str(checksum_file),
                        "--repo", os.environ["GITHUB_REPOSITORY"], "--clobber"], check=True)
    body = previous.get("body") or ""
    marker = "## 多平台发行包"
    if marker not in body:
        body += "\n\n" + marker + "\n\n" + (
            "- macOS：通用 ZIP / DMG（Apple Silicon + Intel），临时签名、未公证。\n"
            "- Windows：x86_64 / ARM64 便携 ZIP；解压运行 FileMindMap.exe，未代码签名。\n"
            "- Linux：x86_64 / ARM64 tar.gz；解压运行 ./filemindmap，需 glibc 2.39+ "
            "及桌面运行库，详见 README。\n"
            "- 六个档案统一校验见 SHA256SUMS.txt。原生 runner 已验证架构及解包后的 "
            "FMM_DUMP 启动导出；不等价于物理 GUI、输入法或跨屏验证。\n"
        )
    if previous["draft"] or body != previous.get("body"):
        api(f"releases/{previous['id']}", {"body": body, "draft": False}, method="PATCH")
    print(f"Published {tag}: six immutable archives and unified SHA256SUMS.txt")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    subcommands.add_parser("prepare")
    for command in ("collect", "publish"):
        subparser = subcommands.add_parser(command)
        subparser.add_argument("--directory", type=Path, required=True)
        subparser.add_argument("--tag", required=True)
        if command == "collect":
            subparser.add_argument("--existing", action="store_true")
            subparser.add_argument("--draft-source", help="Resume a draft using push-authorized credentials and this exact source SHA")
        else:
            subparser.add_argument("--source", required=True)
    arguments = parser.parse_args()
    if arguments.command == "prepare":
        prepare()
    elif arguments.command == "collect":
        if arguments.draft_source is not None and not arguments.existing:
            parser.error("--draft-source requires --existing")
        collect(arguments.directory, arguments.tag, arguments.existing,
                draft_source=arguments.draft_source)
    else:
        publish(arguments.directory, arguments.tag, arguments.source)


if __name__ == "__main__":
    main()
