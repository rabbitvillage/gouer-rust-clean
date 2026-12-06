#!/usr/bin/env bash
set -euo pipefail
release_dir=$(cd -- "$(dirname -- "$0")/.." && pwd)
revision=$(cat "$release_dir/REVISION")
if [[ ! $revision =~ ^[a-f0-9]{40}$ ]]; then
  echo 'A packaged release with a full commit identifier is required.' >&2
  exit 1
fi
# Always use this host's daemon; do not inherit a remote Docker context.
export DOCKER_HOST=unix:///var/run/docker.sock
unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_TLS
architecture=$(docker info --format '{{.Architecture}}')
if [[ $architecture != x86_64 && $architecture != amd64 ]]; then
  echo 'This deployment is prepared for a Linux amd64 host.' >&2
  exit 1
fi
if docker image inspect "gouer-rust:$revision" >/dev/null 2>&1; then
  echo 'This versioned image already exists; it was preserved. Inspect it before reusing.' >&2
  exit 1
fi
# No memory or CPU cap on the build either (09-29): the 09-28 decision is no
# preset limits, and with the 09-29 batch the release link (thin LTO, one
# codegen unit) outgrew the old 2 GiB cap and was killed. The build takes what
# the host offers for those minutes; the running containers are unaffected.
DOCKER_BUILDKIT=0 docker build --network=host \
  --label "org.opencontainers.image.revision=$revision" \
  --tag "gouer-rust:$revision" --file "$release_dir/Dockerfile" "$release_dir"
