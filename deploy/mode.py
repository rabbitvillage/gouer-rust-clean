#!/usr/bin/env python3
"""Change only the restricted service mode, preserving the exact prior private file.

This does not start containers or call Telegram. The runbook performs those steps
separately after checking the current host, bot, pending events and backup.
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
from prepare import InvalidConfiguration, read_env, require
from validate import validate


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def private_write(path, content):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as output:
        output.write(content)
        output.flush()
        os.fsync(output.fileno())


def change_mode(directory, expected, target, revision):
    require(expected in ("standby", "polling") and target in ("standby", "polling"),
            "Invalid operating mode.")
    require(re.fullmatch(r"[a-f0-9]{40}", revision), "A full image revision is required.")
    validate(directory, require_standby=False)
    lock_fd = os.open(directory / ".mode.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(lock_fd, "r+b") as lock:
        info = os.fstat(lock.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600, "Private mode lock required.")
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise InvalidConfiguration("Another mode change is in progress.") from None
        state = validate(directory, require_standby=False)
        require(state["mode"] == expected, "Operating mode changed; inspect it before retrying.")
        deployment = read_env(directory / "deployment.env", raw=True)
        require(deployment["GOUER_IMAGE"] == "gouer-rust:" + revision,
                "Application image changed; inspect it before retrying.")
        if expected == target:
            return state | {"changed": False}
        original = (directory / "app.env").read_bytes()
        # All other bytes, including comments, ordering and literal secret values,
        # are retained. Parsed validation rejects duplicate/quoted mode lines.
        lines = original.splitlines(keepends=True)
        matches = [index for index, line in enumerate(lines)
                   if line.rstrip(b"\r\n") == ("GOUER_MODE=" + expected).encode("ascii")]
        require(len(matches) == 1, "An unambiguous mode line is required.")
        index = matches[0]
        lines[index] = lines[index].replace(expected.encode("ascii"), target.encode("ascii"), 1)
        updated = b"".join(lines)
        protected = {name: digest(directory / name) for name in ("postgres.env", "deployment.env")}
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:12]
        backup = directory / ("mode-" + stamp + "-app.env")
        candidate = directory / ("mode-" + stamp + "-next.env")
        private_write(backup, original)
        private_write(candidate, updated)
        parsed_before = read_env(directory / "app.env", raw=True)
        parsed_after = read_env(candidate, raw=True)
        require(parsed_after == parsed_before | {"GOUER_MODE": target},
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
        require(state["mode"] == target, "Mode replacement was not verified.")
        return state | {"changed": True, "previous_mode": expected,
                        "previous_file": backup.name, "previous_sha256": hashlib.sha256(original).hexdigest(),
                        "current_sha256": hashlib.sha256(updated).hexdigest(),
                        "container_restart_required": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config-dir", type=Path, required=True)
    parser.add_argument("--expected-mode", choices=("standby", "polling"), required=True)
    parser.add_argument("--to", choices=("standby", "polling"), required=True)
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(change_mode(args.config_dir, args.expected_mode, args.to, args.revision)))
    except InvalidConfiguration as error:
        print(str(error), file=sys.stderr)
        return 1
    except (OSError, ValueError, UnicodeError):
        print("Mode change was not confirmed; inspect the current mode. Prior files were preserved."
              " No credential values have been printed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
