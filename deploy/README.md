# Chạy ERP bằng Docker

Cần Docker, Git Bash (hoặc bash trên Linux), và hai repo `erp-be`, `erp-web` nằm cạnh nhau.

```bash
bash deploy/init-env.sh
bash deploy/deploy.sh --build
```

`init-env.sh` tạo `deploy/.env` với mật khẩu ngẫu nhiên. Tài khoản quản trị đầu tiên là `SEED_ADMIN_EMAIL` / `SEED_ADMIN_PASSWORD` trong file đó. Không commit file này.

## Cập nhật bản mới

| Lệnh | Việc làm |
| --- | --- |
| `deploy.sh --pull` | Lấy image CI đã build từ GHCR rồi chạy |
| `deploy.sh --build` | Build image từ mã nguồn trên máy rồi chạy |
| `deploy.sh --if-changed` | Như `--pull` nhưng bỏ qua nếu không có gì mới, hợp để đặt lịch |
| `deploy.sh --no-pull` | Chạy lại với image đang có, dùng sau khi sửa `.env` |

Mỗi lần chạy, script sao lưu database vào `deploy/backups` (giữ 14 bản gần nhất), chạy migration, rồi chờ API trả lời.

Muốn quay về bản cũ, đặt `ERP_BE_TAG` và `ERP_WEB_TAG` bằng mã commit rồi chạy `deploy.sh --pull`. Migration không tự lùi; nếu bản cũ không chạy được với database mới, phục hồi từ bản sao lưu:

```bash
docker compose exec -T postgres pg_restore -U erp -d erp --clean --if-exists < backups/<file>.dump
```

## Địa chỉ công khai

`TUNNEL=quick` dùng địa chỉ tạm `*.trycloudflare.com`. Địa chỉ đổi mỗi khi container tunnel khởi động lại; chạy `deploy.sh --no-pull` để cập nhật `PUBLIC_URL`.

Loại tạm không truyền được luồng thông báo trực tiếp, nên số thông báo chỉ tự cập nhật mỗi phút.

`TUNNEL=named` dùng tên miền cố định và có thông báo trực tiếp:

1. Trong Cloudflare Zero Trust, tạo tunnel, thêm public hostname trỏ tới `http://web:8080`.
2. Đặt `TUNNEL=named`, `TUNNEL_TOKEN=...`, `PUBLIC_URL=https://ten-mien` trong `deploy/.env`.
3. Chạy `deploy.sh --no-pull`.

## Email

Mặc định email vào Mailpit, chỉ xem được trên máy này ở http://localhost:8026. Để gửi thật, đặt `SMTP_HOST`, `SMTP_PORT`, `SMTP_TLS`, `SMTP_AUTH=password`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `MAIL_FROM`.
