#!/usr/bin/env bash
# Sourced by the official PostgreSQL entrypoint only for an empty data directory.
set -euo pipefail
if [[ ! ${GOUER_DB_PASSWORD:-} =~ ^[a-f0-9]{64}$ ]]; then
  echo 'Application database password is missing or malformed.' >&2
  exit 1
fi
# The generated password is hex only. Keep SQL and credentials off command lines
# and disable statement/error-statement logging for this initialization session.
PGOPTIONS='-c log_statement=none -c log_min_error_statement=panic' \
  psql --no-psqlrc --set=ON_ERROR_STOP=1 --username=postgres --dbname=postgres >/dev/null <<SQL
CREATE ROLE gouer WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE PASSWORD '${GOUER_DB_PASSWORD}';
CREATE DATABASE gouer OWNER gouer;
REVOKE CONNECT ON DATABASE postgres FROM PUBLIC;
\connect gouer
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE, CREATE ON SCHEMA public TO gouer;
SQL
