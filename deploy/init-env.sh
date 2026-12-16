#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

if [ -e .env ]; then
    echo "deploy/.env đã có, giữ nguyên."
    exit 0
fi

umask 077
secret() { openssl rand -hex "$1"; }

sed -e "s|^POSTGRES_PASSWORD=.*|POSTGRES_PASSWORD=$(secret 24)|" \
    -e "s|^REDIS_PASSWORD=.*|REDIS_PASSWORD=$(secret 24)|" \
    -e "s|^RABBITMQ_PASSWORD=.*|RABBITMQ_PASSWORD=$(secret 24)|" \
    -e "s|^JWT_SECRET=.*|JWT_SECRET=$(secret 48)|" \
    -e "s|^STORAGE_ACCESS_KEY_ID=.*|STORAGE_ACCESS_KEY_ID=erp$(secret 8)|" \
    -e "s|^STORAGE_SECRET_ACCESS_KEY=.*|STORAGE_SECRET_ACCESS_KEY=$(secret 24)|" \
    -e "s|^SEED_ADMIN_PASSWORD=.*|SEED_ADMIN_PASSWORD=Erp-$(secret 10)|" \
    .env.example > .env.tmp
mv .env.tmp .env

echo "Đã tạo deploy/.env với mật khẩu ngẫu nhiên."
echo "Tài khoản quản trị đầu tiên: xem SEED_ADMIN_EMAIL và SEED_ADMIN_PASSWORD trong file đó."
