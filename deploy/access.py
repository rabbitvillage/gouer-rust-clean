#!/usr/bin/env python3
"""Enable administrator-managed group onboarding without changing credentials.

Only the access profile and its two admission lists are changed. The operator
must install a compatible application and restart it separately.
"""
import argparse
from datetime import datetime, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import uuid
from mode import digest, private_write
from prepare import InvalidConfiguration, read_env, require
from validate import validate


def enable_managed(directory, revision, expected_sha256):
    require(re.fullmatch(r"[a-f0-9]{40}", revision), "A full image revision is required.")
    require(re.fullmatch(r"[a-f0-9]{64}", expected_sha256), "A current configuration digest is required.")
    validate(directory, require_standby=False)
    fd = os.open(directory / ".mode.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "r+b") as lock:
        info = os.fstat(lock.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600, "Private configuration lock required.")
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise InvalidConfiguration("Another configuration change is in progress.") from None
        state = validate(directory, require_standby=False)
        require(read_env(directory / "deployment.env", raw=True)["GOUER_IMAGE"] == "gouer-rust:" + revision,
                "Application image changed; inspect it before retrying.")
        original = (directory / "app.env").read_bytes()
        require(hashlib.sha256(original).hexdigest() == expected_sha256,
                "Private configuration changed; inspect it before retrying.")
        if state["access"] == "managed":
            return state | {"changed": False}
        changes = {"GOUER_ACCESS": "managed", "GOUER_ALLOWED_CHATS": "", "GOUER_ALLOWED_USERS": ""}
        before = read_env(directory / "app.env", raw=True)
        lines = original.splitlines(keepends=True)
        for key, value in changes.items():
            prefix = (key + "=").encode("ascii")
            matches = [i for i, line in enumerate(lines) if line.startswith(prefix)]
            require(len(matches) == 1, "An unambiguous access configuration is required.")
            index = matches[0]
            end = lines[index][len(lines[index].rstrip(b"\r\n")):]
            lines[index] = prefix + value.encode("ascii") + end
        updated = b"".join(lines)
        protected = {name: digest(directory / name) for name in ("postgres.env", "deployment.env")}
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:12]
        backup = directory / ("access-" + stamp + "-app.env")
        candidate = directory / ("access-" + stamp + "-next.env")
        private_write(backup, original)
        private_write(candidate, updated)
        require(read_env(candidate, raw=True) == before | changes,
                "Unexpected private configuration change.")
        require((directory / "app.env").read_bytes() == original
                and all(digest(directory / name) == value for name, value in protected.items()),
                "Private configuration changed during this operation.")
        os.replace(candidate, directory / "app.env")
        directory_fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory_fd)
        finally:
            os.close(directory_fd)
        state = validate(directory, require_standby=False)
        require(state["access"] == "managed", "Access replacement was not verified.")
        return state | {"changed": True, "previous_access": before["GOUER_ACCESS"],
                        "previous_file": backup.name, "previous_sha256": expected_sha256,
                        "current_sha256": hashlib.sha256(updated).hexdigest(),
                        "container_restart_required": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config-dir", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--expected-sha256", required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(enable_managed(args.config_dir, args.revision, args.expected_sha256)))
    except InvalidConfiguration as error:
        print(str(error), file=sys.stderr)
        return 1
    except (OSError, ValueError, UnicodeError):
        print("Access change was not confirmed. Inspect the current profile; prior files were preserved."
              " No credential values have been printed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
