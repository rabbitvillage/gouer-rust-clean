#!/usr/bin/env python3
"""Check private deployment settings without printing their values."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import stat
import sys
from urllib.parse import urlsplit
from prepare import InvalidConfiguration, access_settings, read_env, require


def validate(directory, require_standby=True):
    require(not directory.is_symlink() and directory.is_dir(), "Configuration directory must be a real directory.")
    info = directory.stat()
    require(info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700,
            "Configuration directory must belong to this account and have mode 0700.")
    app, postgres, deployment = (read_env(directory / name, raw=True)
                                  for name in ("app.env", "postgres.env", "deployment.env"))
    require(app.get("GOUER_MODE") in ("standby", "polling"), "Invalid operating mode.")
    require(not require_standby or app["GOUER_MODE"] == "standby", "This start procedure requires standby mode.")
    access, chats, users = access_settings(app)
    require(re.fullmatch(r"[1-9][0-9]*:[A-Za-z0-9_-]{20,}", app.get("BOT_TOKEN", "")),
            "Invalid bot credential.")
    require(app.get("TELEGRAM_API_BASE") == "https://api.telegram.org", "Invalid platform endpoint.")
    require(app.get("HEALTH_BIND") == "127.0.0.1:18787", "Health endpoint must remain host-local.")
    require(postgres.get("POSTGRES_USER") == "postgres" and postgres.get("POSTGRES_DB") == "postgres",
            "Invalid database initialization user or database.")
    passwords = [postgres.get(k, "") for k in ("POSTGRES_PASSWORD", "GOUER_DB_PASSWORD")]
    require(all(re.fullmatch(r"[a-f0-9]{64}", p) for p in passwords) and passwords[0] != passwords[1],
            "Separate generated database passwords are required.")
    require(postgres.get("POSTGRES_INITDB_ARGS") == "--auth-host=scram-sha-256 --auth-local=scram-sha-256",
            "Password authentication is required, including the private socket.")
    connection = urlsplit(app.get("DATABASE_URL", ""))
    require(connection.scheme == "postgres" and connection.username == "gouer"
            and connection.password == passwords[1] and connection.hostname == "localhost"
            and connection.port is None and connection.path == "/gouer"
            and connection.query == "host=/run/postgresql" and not connection.fragment,
            "Application database connection must use its private authenticated socket.")
    require(len(base64.b64decode(app.get("ENCRYPTION_KEY", ""), validate=True)) == 32, "Invalid encryption key.")
    # 入群驗證 WebApp (optional): a public HTTPS page served host-local,
    # never on the health endpoint's port; its path (the page's route) of
    # plain segments only.
    webapp_url, webapp_bind = app.get("WEBAPP_URL", ""), app.get("WEBAPP_BIND", "")
    if webapp_url:
        require(re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[A-Za-z0-9._~-]+)*/?", webapp_url),
                "WebApp address must be a plain HTTPS address.")
        require(webapp_bind, "WebApp address requires its host-local listener.")
    if webapp_bind:
        match = re.fullmatch(r"127\.0\.0\.1:([1-9][0-9]{0,4})", webapp_bind)
        require(match and int(match.group(1)) <= 65535 and match.group(1) != "18787",
                "WebApp listener must be host-local and apart from the health endpoint.")
    if app.get("WEBAPP_SHORT_NAME"):
        require(re.fullmatch(r"[A-Za-z0-9_]{3,30}", app["WEBAPP_SHORT_NAME"]), "Invalid WebApp short name.")
    # 網頁後台 (optional, 10-20): a public HTTPS host served host-local, on a
    # port of its own (not the health endpoint's, not the WebApp's).
    dashboard_url, dashboard_bind = app.get("DASHBOARD_URL", ""), app.get("DASHBOARD_BIND", "")
    if dashboard_url:
        require(re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?/?", dashboard_url),
                "Dashboard address must be a plain HTTPS host.")
        require(dashboard_bind, "Dashboard address requires its host-local listener.")
    if dashboard_bind:
        match = re.fullmatch(r"127\.0\.0\.1:([1-9][0-9]{0,4})", dashboard_bind)
        require(match and int(match.group(1)) <= 65535 and match.group(1) != "18787"
                and dashboard_bind != webapp_bind,
                "Dashboard listener must be host-local and apart from the health endpoint and the WebApp.")
    if app.get("DASHBOARD_LOGIN_WIDGET"):
        require(app["DASHBOARD_LOGIN_WIDGET"] in ("on", "off"), "Dashboard login widget must be on or off.")
    if app.get("DASHBOARD_SESSION_DAYS"):
        require(re.fullmatch(r"[1-9][0-9]?", app["DASHBOARD_SESSION_DAYS"])
                and int(app["DASHBOARD_SESSION_DAYS"]) <= 30, "Dashboard session days must be 1 to 30.")
    require(re.fullmatch(r"gouer-rust:[a-f0-9]{40}", deployment.get("GOUER_IMAGE", "")), "Invalid versioned image.")
    require(deployment.get("GOUER_CONFIG_DIR") == str(directory.resolve()),
            "Deployment directory must match its target path; validate after placing the configuration there.")
    return {"valid": True, "mode": app["GOUER_MODE"], "access": access,
            "chat_count": len(chats.split(",")) if chats else 0,
            "private_user_count": len(users.split(",")) if users else 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config-dir", type=Path, required=True)
    parser.add_argument("--mode", choices=("standby", "polling", "current"), default="standby",
                        help="Expected mode; current permits either validated operating mode.")
    args = parser.parse_args()
    try:
        result = validate(args.config_dir, require_standby=args.mode == "standby")
        require(args.mode == "current" or result["mode"] == args.mode,
                "Configured mode does not match the requested operation.")
        print(json.dumps(result))
    except InvalidConfiguration as error:
        print(str(error), file=sys.stderr)
        return 1
    except (OSError, ValueError, UnicodeError):
        print("Invalid private configuration; values have not been printed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
