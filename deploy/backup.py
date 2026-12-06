#!/usr/bin/env python3
"""Create an exclusive, private database backup and verify its archive format."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid
from validate import validate


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compose-bin", type=Path, required=True)
    parser.add_argument("--config-dir", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    # Backups also work while this restricted service is polling. They neither
    # start nor stop any service and never widen its admission lists.
    # Dump errors are private artifacts; they can contain schema or row details.
    try:
        validate(args.config_dir, require_standby=False)
        args.output_dir.mkdir(mode=0o700, exist_ok=True)
        if (args.output_dir.is_symlink() or not args.output_dir.is_dir()
                or args.output_dir.stat().st_uid != os.getuid()
                or args.output_dir.stat().st_mode & 0o777 != 0o700):
            raise ValueError("Private backup directory required.")
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:12]
        target = args.output_dir / (stamp + ".dump")
        error_file = args.output_dir / (stamp + ".stderr")
        base = ["bash", str(Path(__file__).resolve().parent / "compose.sh"), "--mode", "current",
                str(args.compose_bin.resolve()), str(args.config_dir.resolve()),
                "exec", "-T", "--user", "postgres", "db"]
        dump_fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        error_fd = os.open(error_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(dump_fd, "wb") as output, os.fdopen(error_fd, "wb") as errors:
            # Expand the existing container secret only inside that container;
            # the password never appears in the host process command line.
            result = subprocess.run(base + ["sh", "-c", 'export PGPASSWORD="$GOUER_DB_PASSWORD"; '
                                           'exec pg_dump -U gouer -d gouer --format=custom --no-owner --no-acl'],
                                    stdin=subprocess.DEVNULL, stdout=output, stderr=errors, timeout=600)
            output.flush()
            os.fsync(output.fileno())
            if result.returncode:
                raise ValueError("Dump failed.")
            with target.open("rb") as archive:
                result = subprocess.run(base + ["pg_restore", "--list"], stdin=archive,
                                        stdout=subprocess.DEVNULL, stderr=errors, timeout=60)
            if result.returncode:
                raise ValueError("Archive validation failed.")
        digest = hashlib.sha256()
        with target.open("rb") as archive:
            for chunk in iter(lambda: archive.read(1024 * 1024), b""):
                digest.update(chunk)
        manifest = {"file": target.name, "sha256": digest.hexdigest(), "bytes": target.stat().st_size,
                    "database": "gouer", "postgres_major": 16, "archive_verified": True,
                    "restore_verified": False, "contains_credentials_configuration": False}
        fd = os.open(target.with_suffix(".json"), os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            json.dump(manifest, output, indent=2)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
    except Exception:
        print("Backup was not confirmed complete. Existing files and private diagnostics were preserved.", file=sys.stderr)
        return 1
    print(json.dumps(manifest))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
