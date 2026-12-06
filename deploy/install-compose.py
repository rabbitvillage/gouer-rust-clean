#!/usr/bin/env python3
"""Fetch the pinned, checksum-verified Compose tool into a project directory."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import stat
import sys
import urllib.request

VERSION = "v5.5.1"
ASSETS = {
    ("Linux", "x86_64"): ("linux-x86_64", "db1889184726840f75c4f9c001048430d4f25b3be3cb084d3ddd762bc0aed576"),
    ("Darwin", "arm64"): ("darwin-aarch64", "998735c9b6fe68a4f05895e6ea73d71ad06f9fc7046383ad89e47346781b6af5"),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args()
    try:
        asset, expected = ASSETS[(platform.system(), platform.machine())]
    except KeyError:
        parser.error("Only the verified Linux x86_64 and macOS arm64 builds are supported.")
    directory = args.directory
    directory.mkdir(mode=0o700, exist_ok=True)
    if directory.is_symlink() or not directory.is_dir() or directory.stat().st_uid != os.getuid():
        parser.error("Tool directory must be a real directory owned by this account.")
    target = directory / ("docker-compose-" + VERSION)
    try:
        if target.exists() or target.is_symlink():
            if target.is_symlink() or not target.is_file():
                raise ValueError("Tool path must be a regular file.")
            digest = hashlib.sha256(target.read_bytes()).hexdigest()
        else:
            url = f"https://github.com/docker/compose/releases/download/{VERSION}/docker-compose-{asset}"
            digest = hashlib.sha256()
            fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
            with os.fdopen(fd, "wb") as output, urllib.request.urlopen(url, timeout=30) as response:
                size = 0
                while chunk := response.read(1024 * 1024):
                    size += len(chunk)
                    if size > 64 * 1024 * 1024:
                        raise ValueError("Download exceeded the size limit.")
                    output.write(chunk)
                    digest.update(chunk)
                output.flush()
                os.fsync(output.fileno())
            digest = digest.hexdigest()
        if digest != expected:
            raise ValueError("Tool checksum mismatch; the file was preserved and will not be executed.")
        if target.stat().st_uid != os.getuid() or not stat.S_ISREG(target.stat().st_mode):
            raise ValueError("Tool must belong to this account.")
        target.chmod(0o700)
    except (OSError, ValueError):
        print("Tool installation failed. Existing or partial files were preserved; verify the path and checksum.", file=sys.stderr)
        return 1
    print(target.resolve())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
