#!/usr/bin/env bash
# =============================================================================
# HiveBear Coordinator — Automatic Free HTTPS via sslip.io + Caddy (Let's Encrypt)
# Run on the Google Cloud VM (34.63.209.220):
#   curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/enable-https-sslip.sh | sudo bash
# =============================================================================
set -euo pipefail

DOMAIN="${1:-34-63-209-220.sslip.io}"
LEDGER_DIR="/var/lib/hivebear-coordinator"
IMAGE="hivebear-coordinator:prebuilt"
TARBALL_URL="https://github.com/kuromi04/HiveBear/releases/latest/download/hivebear-coordinator-x86_64-unknown-linux-gnu.tar.gz"

echo "==> [1/4] Preparing persistent Karma ledger directory at ${LEDGER_DIR}..."
mkdir -p "${LEDGER_DIR}"

echo "==> [2/4] Building/updating prebuilt hivebear-coordinator Docker image (v0.2.43)..."
TMP_BUILD_DIR="$(mktemp -d)"
cat >"${TMP_BUILD_DIR}/Dockerfile" <<EOF
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y ca-certificates curl && rm -rf /var/lib/apt/lists/*
RUN curl -fSL "${TARBALL_URL}" | tar -xz -C /usr/local/bin/ && chmod +x /usr/local/bin/hivebear-coordinator
RUN mkdir -p /data
VOLUME ["/data"]
EXPOSE 7879
ENTRYPOINT ["hivebear-coordinator", "--bind", "0.0.0.0", "--port", "7879", "--data-dir", "/data"]
EOF

docker build --no-cache -t "${IMAGE}" "${TMP_BUILD_DIR}"
rm -rf "${TMP_BUILD_DIR}"

echo "==> [3/4] Starting hivebear-coordinator container on 127.0.0.1:7879..."
docker rm -f hivebear-coordinator >/dev/null 2>&1 || true
docker run -d \
    --name hivebear-coordinator \
    --restart unless-stopped \
    -p 127.0.0.1:7879:7879 \
    -v "${LEDGER_DIR}:/data" \
    -e HIVEBEAR_LEDGER_PATH=/data/karma_ledger.json \
    "${IMAGE}"

echo "==> [4/4] Installing Caddy & configuring HTTPS for https://${DOMAIN}..."
export DEBIAN_FRONTEND=noninteractive
apt-get update -y
apt-get install -y debian-keyring debian-archive-keyring apt-transport-https curl
if ! command -v caddy >/dev/null 2>&1; then
    apt-get install -y caddy
fi

cat >/etc/caddy/Caddyfile <<EOF
${DOMAIN} {
    reverse_proxy 127.0.0.1:7879
}

http://${DOMAIN}, http://34.63.209.220, :80 {
    reverse_proxy 127.0.0.1:7879
}
EOF

systemctl enable caddy
systemctl restart caddy

sleep 3
echo ""
echo "====================================================================="
echo " HiveBear Coordinator is LIVE on:"
echo "   HTTPS (SSL): https://${DOMAIN}/dashboard"
echo "   HTTP (DNS):  http://${DOMAIN}/dashboard"
echo "   HTTP (IP):   http://34.63.209.220/dashboard"
echo "====================================================================="
curl -fsS "http://127.0.0.1:7879/health" && echo ""
