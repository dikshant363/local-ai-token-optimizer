#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
TARGET="aarch64-apple-darwin"

cd "${ROOT_DIR}"

cargo build --release --target "${TARGET}" -p lato-cli -p lato-service

rm -rf "${DIST_DIR}"
mkdir -p "${DIST_DIR}/lato-${TARGET}"

cp "target/${TARGET}/release/lato" "${DIST_DIR}/lato-${TARGET}/"
cp "target/${TARGET}/release/lato-service" "${DIST_DIR}/lato-${TARGET}/"
cp README.md LICENSE SECURITY.md "${DIST_DIR}/lato-${TARGET}/"

tar -czf "${DIST_DIR}/lato-${TARGET}.tar.gz" -C "${DIST_DIR}" "lato-${TARGET}"
(cd "${DIST_DIR}" && shasum -a 256 "lato-${TARGET}.tar.gz" > SHA256SUMS.txt)

echo "Release artifacts written to ${DIST_DIR}:"
ls -lh "${DIST_DIR}/lato-${TARGET}.tar.gz" "${DIST_DIR}/SHA256SUMS.txt"
cat "${DIST_DIR}/SHA256SUMS.txt"
