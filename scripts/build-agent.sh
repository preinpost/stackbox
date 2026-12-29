#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
arch=${1:-$(uname -m)}
case "$arch" in
    arm64|aarch64) arch=aarch64 ;;
    amd64|x86_64) arch=x86_64 ;;
    macos-aarch64|windows-x86_64) ;;
    *) echo 'Usage: scripts/build-agent.sh [aarch64|x86_64|macos-aarch64|windows-x86_64]' >&2; exit 1 ;;
esac
# build.rs hashes the sources it compiles, so the artifact and the coordinator agree on a
# build id without passing a revision in here.
mkdir -p "dist/agent/$arch"
docker buildx build -f docker/agent.Dockerfile --build-arg "TARGET=$arch" \
    --target artifact --output "type=local,dest=dist/agent/$arch" .
