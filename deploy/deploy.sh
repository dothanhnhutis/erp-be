#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

mode="${1:---pull}"
case "$mode" in
    --build | --pull | --if-changed | --no-pull) ;;
    *)
        echo "Cách dùng: deploy.sh [--pull | --build | --if-changed | --no-pull]" >&2
        exit 2
        ;;
esac

[ -f .env ] || {
    echo "Chưa có deploy/.env, chạy init-env.sh trước." >&2
    exit 1
}

setting() { sed -n "s/^$1=//p" .env | tail -n 1 | tr -d '\r'; }
put_setting() {
    sed "s|^$1=.*|$1=$2|" .env > .env.tmp
    cat .env.tmp > .env
    rm -f .env.tmp
}

tunnel="$(setting TUNNEL)"
profiles=()
[ "$(setting SMTP_HOST)" = mailpit ] && profiles+=(--profile mailpit)
case "$tunnel" in
    quick) profiles+=(--profile quick-tunnel) ;;
    named)
        profiles+=(--profile tunnel)
        [ -n "$(setting TUNNEL_TOKEN)" ] || {
            echo "TUNNEL=named cần TUNNEL_TOKEN." >&2
            exit 1
        }
        ;;
    none | "") ;;
    *)
        echo "TUNNEL phải là quick, named hoặc none." >&2
        exit 1
        ;;
esac
dc() { docker compose ${profiles[@]+"${profiles[@]}"} "$@"; }

quick_url() {
    dc exec -T storage wget -qO- http://quick-tunnel:2000/quicktunnel 2>/dev/null |
        sed -n 's/.*"hostname":"\([^"]\{1,\}\)".*/https:\/\/\1/p'
}

images_changed() {
    local service container
    for service in api worker web; do
        container="$(dc ps -q "$service")"
        [ -n "$container" ] || return 0
        [ "$(docker inspect -f '{{.Image}}' "$container")" = \
            "$(docker image inspect -f '{{.Id}}' "$(docker inspect -f '{{.Config.Image}}' "$container")")" ] ||
            return 0
    done
    return 1
}

case "$mode" in
    --build) dc build postgres api web ;;
    --pull | --if-changed) dc pull --quiet api worker migrate web ;;
esac

if [ "$mode" = --if-changed ] && ! images_changed; then
    if [ "$tunnel" != quick ] || [ "$(quick_url)" = "$(setting PUBLIC_URL)" ]; then
        echo "Không có bản mới."
        exit 0
    fi
fi

base=(postgres redis rabbitmq storage)
if [ "$tunnel" = quick ]; then base+=(quick-tunnel); fi
dc up -d "${base[@]}"

if [ "$tunnel" = quick ]; then
    url=""
    for _ in $(seq 60); do
        url="$(quick_url || true)"
        [ -n "$url" ] && break
        sleep 2
    done
    [ -n "$url" ] || {
        echo "Cloudflare chưa cấp địa chỉ tạm." >&2
        dc logs --tail 30 quick-tunnel >&2
        exit 1
    }
    [ "$url" = "$(setting PUBLIC_URL)" ] || put_setting PUBLIC_URL "$url"
fi

for _ in $(seq 60); do
    dc exec -T postgres pg_isready -q -h 127.0.0.1 -U erp -d erp && break
    sleep 2
done
if [ "$(dc exec -T postgres psql -h 127.0.0.1 -U erp -d erp -tAc "SELECT to_regclass('public.users') IS NOT NULL" | tr -d '\r')" = t ]; then
    mkdir -p backups
    file="backups/erp_$(date +%Y%m%d_%H%M%S).dump"
    dc exec -T postgres pg_dump -U erp -Fc erp > "$file"
    echo "Đã sao lưu: deploy/$file"
    ls -1t backups/erp_*.dump | tail -n +15 | while read -r old; do rm -f "$old"; done
fi

if ! dc up -d; then
    dc logs --tail 60 migrate api worker >&2
    exit 1
fi

port="$(setting WEB_PORT)"
code=""
for _ in $(seq 30); do
    code="$(curl -s -o /dev/null -w '%{http_code}' -X POST \
        -H 'Content-Type: application/json' -d '{}' \
        "http://127.0.0.1:${port:-8088}/api/v1/auth/login" || true)"
    [ "$code" = 422 ] && break
    sleep 2
done
[ "$code" = 422 ] || {
    echo "API chưa trả lời đúng qua web (mã $code)." >&2
    dc ps >&2
    exit 1
}

if [ "$tunnel" = quick ] || [ "$tunnel" = named ]; then
    echo "Chờ địa chỉ công khai trả lời..."
    reachable=""
    for _ in $(seq 24); do
        if curl -fsS -m 10 -o /dev/null "$(setting PUBLIC_URL)/healthz" 2>/dev/null; then
            reachable=1
            break
        fi
        sleep 10
    done
    [ -n "$reachable" ] || echo "Chưa vào được $(setting PUBLIC_URL); thử lại sau vài phút hoặc xem log của tunnel." >&2
fi

dc ps --format 'table {{.Service}}\t{{.Status}}'
echo "Địa chỉ: $(setting PUBLIC_URL)"
