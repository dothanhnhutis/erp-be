use std::sync::{Arc, Mutex};

use domain::mail::{EmailMessage, MailError, Mailer};
use infrastructure::mail::smtp::SmtpMailer;
use shared::config::{OAuth2Config, SmtpAuth, SmtpConfig, SmtpTls};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

#[derive(Default)]
struct Seen {
    token_forms: Vec<String>,
    auths: Vec<String>,
    delivered: usize,
}

type Shared = Arc<Mutex<Seen>>;

async fn token_server(seen: Shared, status: &'static str, expires_in: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut length = 0;
            loop {
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            let n = {
                let mut seen = seen.lock().unwrap();
                seen.token_forms.push(String::from_utf8(body).unwrap());
                seen.token_forms.len()
            };
            let body = if status.starts_with("200") {
                format!(r#"{{"access_token":"token-{n}","expires_in":{expires_in}}}"#)
            } else {
                r#"{"error":"invalid_grant","error_description":"revoked"}"#.to_owned()
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    url
}

async fn smtp_server(seen: Shared, accepts: fn(usize) -> bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut socket = BufReader::new(socket);
                socket.write_all(b"220 fake ESMTP\r\n").await.unwrap();
                let mut in_data = false;
                loop {
                    let mut line = String::new();
                    if socket.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    let reply = if in_data {
                        if line != "." {
                            continue;
                        }
                        in_data = false;
                        seen.lock().unwrap().delivered += 1;
                        "250 queued\r\n"
                    } else if line.starts_with("EHLO") {
                        "250-fake\r\n250 AUTH XOAUTH2 PLAIN\r\n"
                    } else if let Some(value) = line.strip_prefix("AUTH XOAUTH2 ") {
                        let n = {
                            let mut seen = seen.lock().unwrap();
                            seen.auths.push(value.to_owned());
                            seen.auths.len()
                        };
                        if accepts(n) {
                            "235 ok\r\n"
                        } else {
                            "334 eyJzdGF0dXMiOiI0MDAifQ==\r\n"
                        }
                    } else if line == "DATA" {
                        in_data = true;
                        "354 go\r\n"
                    } else if line == "QUIT" {
                        let _ = socket.write_all(b"221 bye\r\n").await;
                        return;
                    } else {
                        "250 ok\r\n"
                    };
                    if socket.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

fn mailer(port: u16, token_url: String) -> SmtpMailer {
    SmtpMailer::new(
        "ERP <no-reply@erp.local>",
        &SmtpConfig {
            host: "127.0.0.1".into(),
            port,
            tls: SmtpTls::None,
            auth: SmtpAuth::XOAuth2(OAuth2Config {
                username: "no-reply@erp.local".into(),
                client_id: "client".into(),
                client_secret: "secret".into(),
                refresh_token: "refresh".into(),
                token_url,
                scope: None,
            }),
        },
    )
    .unwrap()
}

fn message() -> EmailMessage {
    EmailMessage {
        to: "user@erp.local".into(),
        subject: "Chào".into(),
        html: "<p>Chào</p>".into(),
        text: "Chào".into(),
    }
}

const FIRST_TOKEN_AUTH: &str = "dXNlcj1uby1yZXBseUBlcnAubG9jYWwBYXV0aD1CZWFyZXIgdG9rZW4tMQEB";

#[tokio::test]
async fn logs_in_with_the_access_token_and_reuses_it() {
    let seen = Shared::default();
    let url = token_server(seen.clone(), "200 OK", 3600).await;
    let mailer = mailer(smtp_server(seen.clone(), |_| true).await, url);
    mailer.send(&message()).await.unwrap();
    mailer.send(&message()).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.delivered, 2);
    assert_eq!(
        seen.token_forms,
        ["grant_type=refresh_token&client_id=client&client_secret=secret&refresh_token=refresh"]
    );
    assert!(
        seen.auths.iter().all(|a| a == FIRST_TOKEN_AUTH),
        "{:?}",
        seen.auths
    );
}

#[tokio::test]
async fn fetches_a_new_token_when_the_old_one_is_about_to_expire() {
    let seen = Shared::default();
    let url = token_server(seen.clone(), "200 OK", 30).await;
    let mailer = mailer(smtp_server(seen.clone(), |_| true).await, url);
    mailer.send(&message()).await.unwrap();
    mailer.send(&message()).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!((seen.delivered, seen.token_forms.len()), (2, 2));
}

#[tokio::test]
async fn retries_once_with_a_new_token_when_login_is_rejected() {
    let seen = Shared::default();
    let url = token_server(seen.clone(), "200 OK", 3600).await;
    let mailer = mailer(smtp_server(seen.clone(), |n| n > 1).await, url);
    mailer.send(&message()).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!((seen.delivered, seen.token_forms.len()), (1, 2));
    assert_ne!(seen.auths[0], seen.auths[1]);
}

#[tokio::test]
async fn gives_up_when_login_keeps_being_rejected() {
    let seen = Shared::default();
    let url = token_server(seen.clone(), "200 OK", 3600).await;
    let mailer = mailer(smtp_server(seen.clone(), |_| false).await, url);
    let err = mailer.send(&message()).await.unwrap_err();
    assert!(matches!(err, MailError::Permanent(_)), "{err}");
    assert_eq!(seen.lock().unwrap().delivered, 0);
}

#[tokio::test]
async fn token_endpoint_errors_are_permanent_only_when_refused() {
    for (status, permanent) in [
        ("400 Bad Request", true),
        ("429 Too Many Requests", false),
        ("503 Service Unavailable", false),
    ] {
        let seen = Shared::default();
        let url = token_server(seen.clone(), status, 0).await;
        let mailer = mailer(smtp_server(seen.clone(), |_| true).await, url);
        let err = mailer.send(&message()).await.unwrap_err();
        assert_eq!(matches!(err, MailError::Permanent(_)), permanent, "{err}");
        assert!(err.to_string().contains("invalid_grant"), "{err}");
        assert!(!err.to_string().contains("secret"), "{err}");
        assert!(seen.lock().unwrap().auths.is_empty());
    }
}
