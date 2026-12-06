#!/usr/bin/env python3
"""Package the clean committed deployment tree; never include local settings."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile

FILES = ["Cargo.toml", "Cargo.lock", "src", "migrations", "assets", "deploy", "Dockerfile",
         ".dockerignore", "LICENSE", "README.md"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    status = subprocess.check_output(["git", "status", "--short"], cwd=root)
    if status.strip():
        parser.error("Commit or resolve the worktree changes before packaging.")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    args.output_dir.mkdir(mode=0o700, exist_ok=True)
    if args.output_dir.is_symlink() or not args.output_dir.is_dir():
        parser.error("Output must be a real directory.")
    target = args.output_dir / f"gouer-{revision}.tar"
    # Git supplies only this allowlist from the committed tree. Docker's separate
    # context allowlist excludes documentation and operational tooling at build.
    archive = subprocess.check_output(["git", "archive", "--format=tar", "HEAD", *FILES], cwd=root)
    fd = os.open(target, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w+b") as output:
        output.write(archive)
        output.flush()
        output.seek(0)
        with tarfile.open(fileobj=output, mode="a") as package:
            data = (revision + "\n").encode("ascii")
            entry = tarfile.TarInfo("REVISION")
            entry.mode = 0o644
            entry.size = len(data)
            package.addfile(entry, io.BytesIO(data))
        output.flush()
        os.fsync(output.fileno())
    manifest = {"revision": revision, "file": target.name,
                "sha256": hashlib.sha256(target.read_bytes()).hexdigest(), "bytes": target.stat().st_size}
    with (target.with_suffix(".json")).open("x", encoding="utf-8") as output:
        json.dump(manifest, output, indent=2)
        output.write("\n")
    print(json.dumps(manifest))


if __name__ == "__main__":
    main()
