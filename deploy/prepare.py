#!/usr/bin/env python3
"""Generate a new private standby configuration without overwriting any file."""
import argparse
import base64
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import stat
import sys
from urllib.parse import urlsplit


class InvalidConfiguration(Exception):
    pass


def require(condition, message):
    if not condition:
        raise InvalidConfiguration(message)


def read_env(path, raw=False):
    # Never source a credential file as shell code, interpolate values, or include
    # invalid lines in exceptions. Only single-line dotenv values are supported.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, encoding="utf-8") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode), "Source must be a regular file.")
        require(info.st_uid == os.getuid(), "Source must belong to this account.")
        require(stat.S_IMODE(info.st_mode) == 0o600, "Source must have mode 0600.")
        require(info.st_size <= 65536, "Source configuration is too large.")
        content = source.read(65537)
    values = {}
    for line in content.splitlines():
        line = line if raw else line.strip()
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        key, sep, value = line.partition("=")
        require(sep and re.fullmatch(r"[A-Z][A-Z0-9_]*", key), "Invalid configuration key.")
        require(key not in values, "Duplicate configuration key.")
        value = value if raw else value.strip()
        if not raw and value.startswith('"'):
            try:
                value = json.loads(value)
            except ValueError:
                raise InvalidConfiguration("Invalid quoted configuration value.") from None
        elif not raw and value.startswith("'"):
            require(value.endswith("'") and len(value) >= 2, "Invalid quoted configuration value.")
            value = value[1:-1]
        require(isinstance(value, str) and not any(ord(c) < 32 or ord(c) == 127 for c in value),
                "Configuration values must be single-line text.")
        require(value == value.strip(), "Configuration values must not have boundary whitespace.")
        values[key] = value
    return values


def ids(value, negative):
    parts = value.split(",")
    require(all(re.fullmatch(r"-?[0-9]+", part.strip()) for part in parts),
            "Both restricted admission lists must contain numeric identifiers.")
    numbers = [int(part.strip()) for part in parts]
    require(len(numbers) == len(set(numbers)) and len(numbers) <= 100,
            "Admission list contains duplicates or too many entries.")
    require(all(-(2**63) < n < 2**63 and (n < 0 if negative else n > 0) for n in numbers),
            "Admission identifiers have an invalid sign or range.")
    return ",".join(map(str, numbers))


def access_settings(values):
    access = values.get("GOUER_ACCESS")
    require(access in ("restricted", "managed"), "Invalid deployment access profile.")
    chats = values.get("GOUER_ALLOWED_CHATS", "")
    users = values.get("GOUER_ALLOWED_USERS", "")
    if access == "managed":
        require(chats == "" and users == "", "Managed access cannot retain admission lists.")
        return access, "", ""
    return access, ids(chats, True), ids(users, False)


def write_private(path, values):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as output:
        for key, value in values.items():
            output.write(f"{key}={value}\n")
        output.flush()
        os.fsync(output.fileno())


def prepare(source, output, remote_root, revision):
    values = read_env(source)
    require(values.get("GOUER_MODE") == "standby", "Only standby configuration can be prepared.")
    access, chats, users = access_settings(values)
    require(re.fullmatch(r"[1-9][0-9]*:[A-Za-z0-9_-]{20,}", values.get("BOT_TOKEN", "")),
            "Bot credential is missing or malformed.")
    require(values.get("TELEGRAM_API_BASE", "https://api.telegram.org") == "https://api.telegram.org",
            "Production deployment requires the official platform endpoint.")
    tenant = values.get("TENANT_ID", "main")
    require(re.fullmatch(r"[A-Za-z0-9_-]{1,48}", tenant), "Invalid tenant name.")
    require(re.fullmatch(r"[a-f0-9]{40}", revision), "A full commit identifier is required.")
    require(re.fullmatch(r"/[A-Za-z0-9_./-]+", remote_root)
            and ".." not in PurePosixPath(remote_root).parts
            and str(PurePosixPath(remote_root)) == remote_root
            and remote_root not in ("/", "/home", "/root"), "Invalid deployment root.")
    identity = values.get("IDENTITY_API_BASE", "")
    identity_token = values.get("IDENTITY_API_TOKEN", "")
    require(identity or not identity_token, "Identity credential requires a service endpoint.")
    if identity:
        try:
            endpoint = urlsplit(identity)
            valid = (endpoint.scheme == "https" and bool(endpoint.hostname)
                     and not endpoint.username and endpoint.password is None
                     and endpoint.path in ("", "/") and not endpoint.query and not endpoint.fragment)
            _ = endpoint.port
        except ValueError:
            valid = False
        require(valid, "Deployment identity service must use a bare HTTPS origin.")
    key = values.get("ENCRYPTION_KEY", "")
    if key:
        try:
            key_bytes = base64.b64decode(key, validate=True)
        except ValueError:
            raise InvalidConfiguration("Invalid encryption key.") from None
        require(len(key_bytes) == 32, "Encryption key must encode 32 bytes.")
    else:
        key = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
    app_password = secrets.token_hex(32)
    postgres_password = secrets.token_hex(32)
    app = {
        "GOUER_MODE": "standby", "GOUER_ACCESS": access,
        "GOUER_ALLOWED_CHATS": chats, "GOUER_ALLOWED_USERS": users,
        "BOT_TOKEN": values["BOT_TOKEN"], "TENANT_ID": tenant,
        "DATABASE_URL": f"postgres://gouer:{app_password}@localhost/gouer?host=/run/postgresql",
        "HEALTH_BIND": "127.0.0.1:18787", "TELEGRAM_API_BASE": "https://api.telegram.org",
        "IDENTITY_API_BASE": identity, "IDENTITY_API_TOKEN": identity_token,
        "ENCRYPTION_KEY": key, "RUST_LOG": "gouer=info",
    }
    postgres = {"POSTGRES_USER": "postgres", "POSTGRES_DB": "postgres",
                "POSTGRES_PASSWORD": postgres_password, "GOUER_DB_PASSWORD": app_password,
                "POSTGRES_INITDB_ARGS": "--auth-host=scram-sha-256 --auth-local=scram-sha-256"}
    deployment = {"GOUER_CONFIG_DIR": remote_root + "/config", "GOUER_IMAGE": "gouer-rust:" + revision}
    # mkdir without exist_ok rejects existing directories, symlinks and partial
    # attempts. Nothing is removed on failure; inspect and use a new destination.
    output = Path(output)
    require(output.parent.is_dir(), "Output parent directory must already exist.")
    output.mkdir(mode=0o700)
    os.chmod(output, 0o700)
    for name, data in (("app.env", app), ("postgres.env", postgres), ("deployment.env", deployment)):
        write_private(output / name, data)
    return {"mode": "standby", "access": access, "chat_count": len(chats.split(",")) if chats else 0,
            "private_user_count": len(users.split(",")) if users else 0, "files_created": 3}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-env", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--remote-root", default="/srv/gouer")
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    try:
        result = prepare(args.source_env, args.output_dir, args.remote_root, args.revision)
    except InvalidConfiguration as error:
        print(str(error), file=sys.stderr)
        return 1
    except (OSError, UnicodeError):
        print("Configuration not written completely; existing files were preserved. Check paths and permissions.",
              file=sys.stderr)
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
