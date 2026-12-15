use std::time::Duration;

use domain::mail::{EmailMessage, MailError, Mailer};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart},
    transport::smtp::{
        AsyncSmtpTransportBuilder,
        authentication::{Credentials, Mechanism},
    },
};
use shared::config::{SmtpAuth, SmtpConfig, SmtpTls};
use tokio::sync::Mutex;

use super::{
    MailSetupError,
    oauth2::{AccessToken, TokenClient},
};

const SMTP_TIMEOUT: Duration = Duration::from_secs(15);
const AUTH_REJECTED: u16 = 535;

type Transport = AsyncSmtpTransport<Tokio1Executor>;

pub struct SmtpMailer {
    from: Mailbox,
    sender: Sender,
}

enum Sender {
    Fixed(Transport),
    OAuth2(Box<OAuth2Sender>),
}

struct OAuth2Sender {
    config: SmtpConfig,
    tokens: TokenClient,
    session: Mutex<Option<(AccessToken, Transport)>>,
}

impl SmtpMailer {
    pub fn new(from: &str, config: &SmtpConfig) -> Result<Self, MailSetupError> {
        let from: Mailbox = from
            .parse()
            .map_err(|e| MailSetupError::InvalidFrom(format!("{from}: {e}")))?;

        let builder = transport_builder(config)?;
        let sender = match &config.auth {
            SmtpAuth::None => Sender::Fixed(builder.build()),
            SmtpAuth::Password { username, password } => {
                if config.tls == SmtpTls::None {
                    tracing::warn!(
                        "SMTP_AUTH=password nhưng SMTP_TLS=none: mật khẩu SMTP gửi dạng rõ"
                    );
                }
                Sender::Fixed(
                    builder
                        .credentials(Credentials::new(username.clone(), password.clone()))
                        .build(),
                )
            }
            SmtpAuth::XOAuth2(oauth) => {
                if config.tls == SmtpTls::None {
                    tracing::warn!(
                        "SMTP_AUTH=xoauth2 nhưng SMTP_TLS=none: access token gửi dạng rõ"
                    );
                }
                Sender::OAuth2(Box::new(OAuth2Sender {
                    config: config.clone(),
                    tokens: TokenClient::new(oauth.clone())
                        .map_err(|e| MailSetupError::Smtp(e.to_string()))?,
                    session: Mutex::new(None),
                }))
            }
        };

        Ok(Self { from, sender })
    }
}

fn transport_builder(config: &SmtpConfig) -> Result<AsyncSmtpTransportBuilder, MailSetupError> {
    let setup = |e: lettre::transport::smtp::Error| MailSetupError::Smtp(e.to_string());
    let builder = match config.tls {
        SmtpTls::None => Transport::builder_dangerous(&config.host),
        SmtpTls::StartTls => Transport::starttls_relay(&config.host).map_err(setup)?,
        SmtpTls::Tls => Transport::relay(&config.host).map_err(setup)?,
    };
    Ok(builder.port(config.port).timeout(Some(SMTP_TIMEOUT)))
}

impl OAuth2Sender {
    async fn transport(&self) -> Result<(String, Transport), MailError> {
        let mut session = self.session.lock().await;
        if let Some((token, transport)) = session.as_ref()
            && token.is_fresh()
        {
            return Ok((token.value.clone(), transport.clone()));
        }
        let token = self.tokens.refresh().await?;
        let transport = transport_builder(&self.config)
            .map_err(|e| MailError::Permanent(e.to_string()))?
            .authentication(vec![Mechanism::Xoauth2])
            .credentials(Credentials::new(
                self.tokens.username().to_owned(),
                token.value.clone(),
            ))
            .build();
        let value = token.value.clone();
        *session = Some((token, transport.clone()));
        Ok((value, transport))
    }

    async fn forget(&self, rejected: &str) {
        let mut session = self.session.lock().await;
        if session.as_ref().is_some_and(|(t, _)| t.value == rejected) {
            *session = None;
        }
    }

    async fn send(&self, email: Message) -> Result<(), MailError> {
        let (token, transport) = self.transport().await?;
        match transport.send(email.clone()).await {
            Ok(_) => return Ok(()),
            Err(e) if auth_rejected(&e) => {
                tracing::warn!("máy chủ SMTP từ chối access token, lấy token mới: {e}");
                self.forget(&token).await;
            }
            Err(e) => return Err(classify(&e)),
        }
        let (token, transport) = self.transport().await?;
        match transport.send(email).await {
            Ok(_) => Ok(()),
            Err(e) if auth_rejected(&e) => {
                self.forget(&token).await;
                Err(MailError::Permanent(format!(
                    "máy chủ SMTP từ chối đăng nhập OAuth2: {e}"
                )))
            }
            Err(e) => Err(classify(&e)),
        }
    }
}

impl Mailer for SmtpMailer {
    async fn send(&self, message: &EmailMessage) -> Result<(), MailError> {
        let to: Mailbox = message.to.parse().map_err(|e| {
            MailError::Permanent(format!("địa chỉ nhận không hợp lệ {}: {e}", message.to))
        })?;

        let email = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(message.subject.as_str())
            .multipart(MultiPart::alternative_plain_html(
                message.text.clone(),
                message.html.clone(),
            ))
            .map_err(|e| MailError::Permanent(format!("dựng email lỗi: {e}")))?;

        match &self.sender {
            Sender::Fixed(transport) => transport
                .send(email)
                .await
                .map(|_| ())
                .map_err(|e| classify(&e)),
            Sender::OAuth2(sender) => sender.send(email).await,
        }
    }
}

fn auth_rejected(e: &lettre::transport::smtp::Error) -> bool {
    e.is_client()
        || e.status()
            .is_some_and(|code| u16::from(code) == AUTH_REJECTED)
}

fn classify(e: &lettre::transport::smtp::Error) -> MailError {
    if e.is_permanent() {
        MailError::Permanent(e.to_string())
    } else {
        MailError::Transient(e.to_string())
    }
}
