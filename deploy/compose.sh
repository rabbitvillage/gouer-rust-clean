#!/usr/bin/env bash
set -euo pipefail
mode=standby
if [[ "${1:-}" == --mode ]]; then
    mode=${2:?expected operating mode required}
    shift 2
fi
compose_bin=${1:?verified Compose binary path required}
config_dir=${2:?private configuration directory required}
shift 2
script_dir=$(cd -- "$(dirname -- "$0")" && pwd)
python3 "$script_dir/validate.py" --config-dir "$config_dir" --mode "$mode" >/dev/null
# Explicit files, project name and local socket prevent ambient configuration
# from redirecting this project to another image, environment or Docker host.
unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_TLS
unset GOUER_IMAGE GOUER_CONFIG_DIR COMPOSE_ENV_FILES COMPOSE_FILE COMPOSE_PROFILES
export DOCKER_HOST=unix:///var/run/docker.sock
export COMPOSE_DISABLE_ENV_FILE=true
exec "$compose_bin" --project-name gouer-rust --env-file "$config_dir/deployment.env" \
  --file "$script_dir/compose.yaml" "$@"
