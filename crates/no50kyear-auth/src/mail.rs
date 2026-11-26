// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sending mail through the configured SMTP server.
//!
//! Used for invitations only so far, and sent while the request waits: the
//! link of an invitation is a secret that is not stored, so it cannot wait
//! in the job queue. Mail from rules and scripts (step 6) goes through the
//! queue and will get its own service.
//!
//! The message is written here, not by lettre's builder: that feature
//! brings a crate whose licence is not on the list of ADR 10, and a
//! plain-text mail is a handful of headers and a base64 body.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use no50kyear_core::config::{Mail, MailSecurity};

/// What a send may take, connection and answer together.
const PATIENCE: Duration = Duration::from_secs(15);

/// The mail server and what a mail needs besides its text.
pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Address,
    public_url: String,
}

impl Mailer {
    /// `public_url` is the address of this instance without a slash at the
    /// end. The error is for the operator, in English.
    pub fn new(mail: &Mail, public_url: &str) -> Result<Mailer, String> {
        let builder = match mail.security {
            MailSecurity::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&mail.host),
            MailSecurity::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&mail.host)
            }
            MailSecurity::Off => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
                &mail.host,
            )),
        }
        .map_err(|e| format!("mail.host: {e}"))?
        .port(mail.port)
        .timeout(Some(PATIENCE));
        let builder = match &mail.login {
            Some((user, password)) => builder.credentials(Credentials::new(
                user.clone(),
                password.expose().to_string(),
            )),
            None => builder,
        };
        Ok(Mailer {
            transport: builder.build(),
            from: mail.from.parse().map_err(|e| format!("mail.from: {e}"))?,
            public_url: public_url.to_string(),
        })
    }

    /// The absolute address of a path of this instance.
    pub fn link(&self, path: &str) -> String {
        format!("{}{path}", self.public_url)
    }

    /// Sends a plain-text mail. The error says what the server or the
    /// network said; it holds nothing of the text.
    pub async fn send(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        // A parsed address has no line break: nothing of it can become a header.
        let to: Address = to.parse().map_err(|e| format!("recipient: {e}"))?;
        let envelope =
            Envelope::new(Some(self.from.clone()), vec![to.clone()]).map_err(|e| e.to_string())?;
        let message = message(&self.from, &to, subject, text);
        match tokio::time::timeout(
            PATIENCE,
            self.transport.send_raw(&envelope, message.as_bytes()),
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("the mail server did not answer in time".to_string()),
        }
    }
}

/// A mail as it goes over the wire (RFC 5322): the subject as encoded
/// words (RFC 2047), the text as base64 in lines of 76 characters.
fn message(from: &Address, to: &Address, subject: &str, text: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("From: <{from}>\r\n"));
    out.push_str(&format!("To: <{to}>\r\n"));
    out.push_str(&format!("Subject: {}\r\n", encoded_words(subject)));
    out.push_str(&format!("Date: {}\r\n", chrono::Utc::now().to_rfc2822()));
    out.push_str(&format!(
        "Message-ID: <{}@{}>\r\n",
        crate::token::new_token(),
        from.domain()
    ));
    out.push_str("MIME-Version: 1.0\r\n");
    out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    out.push_str("Content-Transfer-Encoding: base64\r\n");
    out.push_str("\r\n");
    let packed = STANDARD.encode(text.replace("\r\n", "\n").replace('\n', "\r\n"));
    for line in packed.as_bytes().chunks(76) {
        // Base64 is ASCII.
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push_str("\r\n");
    }
    out
}

/// A header value of any text: encoded words of at most 75 characters,
/// each a whole number of characters, on lines of their own.
fn encoded_words(text: &str) -> String {
    /// Bytes of text one word holds: 75 less the frame, three quarters of it.
    const BYTES: usize = 45;
    let mut words = Vec::new();
    let mut word = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if word.len() + c.len_utf8() > BYTES {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    words.push(word);
    words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w)))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_has_its_headers_and_packs_text_and_subject() {
        let from: Address = "no-reply@example.org".parse().unwrap();
        let to: Address = "gina@example.org".parse().unwrap();
        let subject = "Einladung zu „Lager“\r\nBcc: someone@example.org ".repeat(3);
        let text = "Grüße\nhttps://data.example.org/invite/abc\n".repeat(4);
        let mail = message(&from, &to, &subject, &text);
        let (head, body) = mail.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("From: <no-reply@example.org>\r\nTo: <gina@example.org>\r\n"));
        // Nothing of the subject becomes a header of its own.
        assert!(!head.contains("Bcc"));
        assert!(head.contains("@example.org>\r\nMIME-Version: 1.0\r\n"));
        let words: Vec<&str> = head
            .split("\r\n")
            .skip_while(|line| !line.starts_with("Subject: "))
            .take_while(|line| line.starts_with("Subject: ") || line.starts_with(' '))
            .map(|line| line.trim_start_matches("Subject: ").trim())
            .collect();
        assert!(words.len() > 1 && words.iter().all(|w| w.len() <= 75));
        let read: String = words
            .iter()
            .map(|w| {
                let packed = w.trim_start_matches("=?UTF-8?B?").trim_end_matches("?=");
                String::from_utf8(STANDARD.decode(packed).unwrap()).unwrap()
            })
            .collect();
        assert_eq!(read, subject.replace(['\r', '\n'], ""));
        assert!(body.split("\r\n").all(|line| line.len() <= 76));
        let unpacked = STANDARD.decode(body.replace("\r\n", "")).unwrap();
        assert_eq!(
            String::from_utf8(unpacked).unwrap(),
            text.replace('\n', "\r\n")
        );
    }
}
