//! Nội dung email. Dựng sẵn HTML + text trong code (chưa cần template engine).

use chrono::{DateTime, FixedOffset, Utc};
use domain::mail::EmailMessage;

/// Giờ Việt Nam (UTC+7, không có giờ mùa hè) để hiển thị thời điểm trong email.
const VN_OFFSET_SECS: i32 = 7 * 3600;

/// Link trang kích hoạt của frontend: `{web_app_url}/activate?token=...`.
/// Token là base64url nên không cần percent-encode.
pub fn activation_url(web_app_url: &str, raw_token: &str) -> String {
    format!(
        "{}/activate?token={}",
        web_app_url.trim_end_matches('/'),
        raw_token
    )
}

pub fn activation_email(to: &str, url: &str, ttl_hours: i64) -> EmailMessage {
    let subject = "Kích hoạt tài khoản ERP".to_owned();

    let text = format!(
        "Xin chào,\n\n\
         Tài khoản ERP của bạn ({to}) đã được tạo.\n\
         Mở liên kết sau để đặt mật khẩu và kích hoạt tài khoản:\n\n\
         {url}\n\n\
         Liên kết có hiệu lực trong {ttl_hours} giờ và chỉ dùng được một lần.\n\
         Nếu bạn không mong đợi email này, hãy bỏ qua nó.\n"
    );

    let (to_h, url_h) = (escape_html(to), escape_html(url));
    let html = format!(
        r#"<!doctype html>
<html lang="vi">
<body style="font-family:Arial,Helvetica,sans-serif;color:#1f2937;line-height:1.5">
  <p>Xin chào,</p>
  <p>Tài khoản ERP của bạn (<strong>{to_h}</strong>) đã được tạo.</p>
  <p>Bấm nút bên dưới để đặt mật khẩu và kích hoạt tài khoản:</p>
  <p><a href="{url_h}" style="display:inline-block;padding:10px 18px;background:#2563eb;color:#ffffff;text-decoration:none;border-radius:6px">Kích hoạt tài khoản</a></p>
  <p>Hoặc mở liên kết: <a href="{url_h}">{url_h}</a></p>
  <p style="color:#6b7280;font-size:13px">Liên kết có hiệu lực trong {ttl_hours} giờ và chỉ dùng được một lần. Nếu bạn không mong đợi email này, hãy bỏ qua nó.</p>
</body>
</html>"#
    );

    EmailMessage {
        to: to.to_owned(),
        subject,
        html,
        text,
    }
}

/// Link trang đặt lại mật khẩu của frontend: `{web_app_url}/reset-password?token=...`.
pub fn password_reset_url(web_app_url: &str, raw_token: &str) -> String {
    format!(
        "{}/reset-password?token={}",
        web_app_url.trim_end_matches('/'),
        raw_token
    )
}

pub fn password_reset_email(to: &str, url: &str, ttl_minutes: i64) -> EmailMessage {
    let subject = "Đặt lại mật khẩu ERP".to_owned();

    let text = format!(
        "Xin chào,\n\n\
         Chúng tôi nhận được yêu cầu đặt lại mật khẩu cho tài khoản ERP ({to}).\n\
         Mở liên kết sau để đặt mật khẩu mới:\n\n\
         {url}\n\n\
         Liên kết có hiệu lực trong {ttl_minutes} phút và chỉ dùng được một lần.\n\
         Nếu bạn không yêu cầu, hãy bỏ qua email này: mật khẩu hiện tại vẫn giữ nguyên.\n"
    );

    let (to_h, url_h) = (escape_html(to), escape_html(url));
    let html = format!(
        r#"<!doctype html>
<html lang="vi">
<body style="font-family:Arial,Helvetica,sans-serif;color:#1f2937;line-height:1.5">
  <p>Xin chào,</p>
  <p>Chúng tôi nhận được yêu cầu đặt lại mật khẩu cho tài khoản ERP <strong>{to_h}</strong>.</p>
  <p>Bấm nút bên dưới để đặt mật khẩu mới:</p>
  <p><a href="{url_h}" style="display:inline-block;padding:10px 18px;background:#2563eb;color:#ffffff;text-decoration:none;border-radius:6px">Đặt lại mật khẩu</a></p>
  <p>Hoặc mở liên kết: <a href="{url_h}">{url_h}</a></p>
  <p style="color:#6b7280;font-size:13px">Liên kết có hiệu lực trong {ttl_minutes} phút và chỉ dùng được một lần. Nếu bạn không yêu cầu, hãy bỏ qua email này: mật khẩu hiện tại vẫn giữ nguyên.</p>
</body>
</html>"#
    );

    EmailMessage {
        to: to.to_owned(),
        subject,
        html,
        text,
    }
}

/// "HH:MM dd/mm/yyyy" theo giờ Việt Nam.
fn vn_time(at: DateTime<Utc>) -> String {
    let vn = FixedOffset::east_opt(VN_OFFSET_SECS).expect("UTC+7 hợp lệ");
    at.with_timezone(&vn).format("%H:%M %d/%m/%Y").to_string()
}

pub fn password_changed_email(to: &str, changed_at: DateTime<Utc>) -> EmailMessage {
    let subject = "Mật khẩu ERP của bạn đã được thay đổi".to_owned();
    let when = vn_time(changed_at);

    let text = format!(
        "Xin chào,\n\n\
         Mật khẩu tài khoản ERP ({to}) đã được thay đổi lúc {when} (giờ Việt Nam).\n\
         Mọi thiết bị đang đăng nhập đã bị đăng xuất.\n\n\
         Nếu không phải bạn thực hiện, hãy liên hệ quản trị viên ngay.\n"
    );

    let to_h = escape_html(to);
    let html = format!(
        r#"<!doctype html>
<html lang="vi">
<body style="font-family:Arial,Helvetica,sans-serif;color:#1f2937;line-height:1.5">
  <p>Xin chào,</p>
  <p>Mật khẩu tài khoản ERP <strong>{to_h}</strong> đã được thay đổi lúc <strong>{when}</strong> (giờ Việt Nam).</p>
  <p>Mọi thiết bị đang đăng nhập đã bị đăng xuất.</p>
  <p style="color:#b91c1c">Nếu không phải bạn thực hiện, hãy liên hệ quản trị viên ngay.</p>
</body>
</html>"#
    );

    EmailMessage {
        to: to.to_owned(),
        subject,
        html,
        text,
    }
}

/// Link mở trang chứng từ của thông báo trên erp-web: `{web_app_url}{path}`.
pub fn notification_url(web_app_url: &str, path: &str) -> String {
    format!("{}{path}", web_app_url.trim_end_matches('/'))
}

/// Email cho một thông báo trong app: tiêu đề = tiêu đề thông báo, nút mở chứng từ (nếu có).
pub fn notification_email(
    to: &str,
    username: Option<&str>,
    title: &str,
    body: &str,
    url: Option<&str>,
) -> EmailMessage {
    let greeting = match username {
        Some(name) if !name.trim().is_empty() => format!("Xin chào {},", name.trim()),
        _ => "Xin chào,".to_owned(),
    };
    let link_text = url
        .map(|u| format!("Mở chứng từ: {u}\n\n"))
        .unwrap_or_default();
    let text = format!(
        "{greeting}\n\n\
         {title}\n\n\
         {body}\n\n\
         {link_text}\
         Bạn nhận email này vì đang bật email cho loại thông báo này. \
         Tắt trong phần Tuỳ chọn thông báo của ERP.\n"
    );

    let (greeting_h, title_h, body_h) = (
        escape_html(&greeting),
        escape_html(title),
        escape_html(body),
    );
    let button = url
        .map(|u| {
            let u = escape_html(u);
            format!(
                r#"<p><a href="{u}" style="display:inline-block;padding:10px 18px;background:#2563eb;color:#ffffff;text-decoration:none;border-radius:6px">Mở chứng từ</a></p>
  <p>Hoặc mở liên kết: <a href="{u}">{u}</a></p>"#
            )
        })
        .unwrap_or_default();
    let html = format!(
        r#"<!doctype html>
<html lang="vi">
<body style="font-family:Arial,Helvetica,sans-serif;color:#1f2937;line-height:1.5">
  <p>{greeting_h}</p>
  <p><strong>{title_h}</strong></p>
  <p style="white-space:pre-line">{body_h}</p>
  {button}
  <p style="color:#6b7280;font-size:13px">Bạn nhận email này vì đang bật email cho loại thông báo này. Tắt trong phần Tuỳ chọn thông báo của ERP.</p>
</body>
</html>"#
    );

    EmailMessage {
        to: to.to_owned(),
        subject: title.to_owned(),
        html,
        text,
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_joins_without_double_slash() {
        assert_eq!(
            activation_url("http://localhost:3000/", "abc_-123"),
            "http://localhost:3000/activate?token=abc_-123"
        );
    }

    #[test]
    fn email_contains_link_and_escapes_html() {
        let url = activation_url("https://erp.vn", "tok");
        let msg = activation_email("a<b>@erp.vn", &url, 72);
        assert_eq!(msg.to, "a<b>@erp.vn");
        assert!(msg.text.contains("https://erp.vn/activate?token=tok"));
        assert!(
            msg.html
                .contains(r#"href="https://erp.vn/activate?token=tok""#)
        );
        assert!(msg.html.contains("a&lt;b&gt;@erp.vn"));
        assert!(msg.text.contains("72 giờ"));
    }

    #[test]
    fn reset_url_and_email() {
        let url = password_reset_url("https://erp.vn/", "tok_-1");
        assert_eq!(url, "https://erp.vn/reset-password?token=tok_-1");
        let msg = password_reset_email("a<b>@erp.vn", &url, 30);
        assert!(msg.text.contains(&url));
        assert!(msg.html.contains(&format!(r#"href="{url}""#)));
        assert!(msg.html.contains("a&lt;b&gt;@erp.vn"));
        assert!(msg.text.contains("30 phút"));
    }

    #[test]
    fn notification_email_links_document_and_escapes_html() {
        let url = notification_url("https://erp.vn/", "/goods-receipts/abc");
        assert_eq!(url, "https://erp.vn/goods-receipts/abc");
        let msg = notification_email(
            "qc@erp.vn",
            Some("Lan"),
            "2 lô chờ kiểm nghiệm – phiếu nhập GR2611-0001",
            "LOT2611-0001 <GLY>",
            Some(&url),
        );
        assert_eq!(msg.subject, "2 lô chờ kiểm nghiệm – phiếu nhập GR2611-0001");
        assert!(msg.text.starts_with("Xin chào Lan,"));
        assert!(msg.text.contains(&url));
        assert!(msg.html.contains(&format!(r#"href="{url}""#)));
        assert!(msg.html.contains("LOT2611-0001 &lt;GLY&gt;"));

        let plain = notification_email("qc@erp.vn", None, "T", "B", None);
        assert!(plain.text.starts_with("Xin chào,"));
        assert!(!plain.html.contains("href="));
    }

    #[test]
    fn changed_email_shows_vietnam_time() {
        // 2026-11-15 17:05 UTC = 00:05 ngày 16/11 giờ VN.
        let at = DateTime::parse_from_rfc3339("2026-11-15T17:05:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let msg = password_changed_email("a@erp.vn", at);
        assert!(msg.text.contains("00:05 16/11/2026"), "{}", msg.text);
        assert!(msg.html.contains("00:05 16/11/2026"));
    }
}
