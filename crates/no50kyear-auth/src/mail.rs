// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sending mail through the configured SMTP server.
//!
//! Invitations are sent while the request waits: the link of an
//! invitation is a secret that is not stored, so it cannot wait in the job
//! queue. Every other mail (automations, scripts — plan 6.5) goes through
//! the queue (`no50kyear_jobs::mail`) and is sent here by its job.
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
    /// The server, for the operator's test page: host, port, protection
    /// and sender — never the login.
    server: String,
}

/// A mail to one recipient, as it waits in the queue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub to: String,
    pub subject: String,
    pub text: String,
    /// An HTML part beside the text, cleaned already.
    pub html: Option<String>,
    /// The name shown with the instance's address (a workspace's sender
    /// name, step6-goal.md Q10); the address itself is always the instance's.
    pub sender_name: Option<String>,
    pub reply_to: Option<String>,
    /// Files that go with it (a PDF of a record, plan 6.5b).
    pub attachments: Vec<Attachment>,
}

/// A file a mail carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Its name; quotes and line breaks are left out when it is written.
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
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
        let protection = match mail.security {
            MailSecurity::Tls => "TLS",
            MailSecurity::StartTls => "STARTTLS",
            MailSecurity::Off => "no TLS",
        };
        Ok(Mailer {
            transport: builder.build(),
            from: mail.from.parse().map_err(|e| format!("mail.from: {e}"))?,
            public_url: public_url.to_string(),
            server: format!(
                "{}:{} ({protection}), from {}",
                mail.host, mail.port, mail.from
            ),
        })
    }

    /// The absolute address of a path of this instance.
    pub fn link(&self, path: &str) -> String {
        format!("{}{path}", self.public_url)
    }

    /// The server mails go to, for the operator: host, port, protection
    /// and sender.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// Sends a plain-text mail. The error says what the server or the
    /// network said; it holds nothing of the text.
    pub async fn send(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        self.send_mail(&Outgoing {
            to: to.to_string(),
            subject: subject.to_string(),
            text: text.to_string(),
            ..Outgoing::default()
        })
        .await
    }

    /// Sends a mail. The error says what the server or the network said;
    /// it holds nothing of the text.
    pub async fn send_mail(&self, mail: &Outgoing) -> Result<(), String> {
        // A parsed address has no line break: nothing of it can become a header.
        let to: Address = mail.to.parse().map_err(|e| format!("recipient: {e}"))?;
        let reply_to: Option<Address> = match mail.reply_to.as_deref() {
            Some(address) => Some(address.parse().map_err(|e| format!("reply-to: {e}"))?),
            None => None,
        };
        let envelope =
            Envelope::new(Some(self.from.clone()), vec![to.clone()]).map_err(|e| e.to_string())?;
        let message = message(&self.from, &to, reply_to.as_ref(), mail);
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

/// A mail as it goes over the wire (RFC 5322): the subject and the
/// sender's name as encoded words (RFC 2047), each text as base64 in lines
/// of 76 characters; with an HTML part, both as `multipart/alternative`.
fn message(from: &Address, to: &Address, reply_to: Option<&Address>, mail: &Outgoing) -> String {
    let mut out = String::new();
    match mail.sender_name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            out.push_str(&format!("From: {} <{from}>\r\n", encoded_words(name)));
        }
        _ => out.push_str(&format!("From: <{from}>\r\n")),
    }
    out.push_str(&format!("To: <{to}>\r\n"));
    if let Some(reply_to) = reply_to {
        out.push_str(&format!("Reply-To: <{reply_to}>\r\n"));
    }
    out.push_str(&format!("Subject: {}\r\n", encoded_words(&mail.subject)));
    out.push_str(&format!("Date: {}\r\n", chrono::Utc::now().to_rfc2822()));
    out.push_str(&format!(
        "Message-ID: <{}@{}>\r\n",
        crate::token::new_token(),
        from.domain()
    ));
    out.push_str("MIME-Version: 1.0\r\n");
    if mail.attachments.is_empty() {
        texts(&mut out, mail);
        return out;
    }
    // Base64 parts never hold a boundary: it has a character base64 has not.
    let boundary = format!("=_{}", crate::token::new_token());
    out.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
    ));
    out.push_str(&format!("--{boundary}\r\n"));
    texts(&mut out, mail);
    for file in &mail.attachments {
        let name: String = file
            .name
            .chars()
            .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
            .collect();
        let kind: String = file
            .content_type
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "/.+-".contains(*c))
            .collect();
        out.push_str(&format!("--{boundary}\r\n"));
        out.push_str(&format!("Content-Type: {kind}\r\n"));
        out.push_str("Content-Transfer-Encoding: base64\r\n");
        let shown = if name.is_ascii() {
            name
        } else {
            encoded_words(&name).replace("\r\n ", "")
        };
        out.push_str(&format!(
            "Content-Disposition: attachment; filename=\"{shown}\"\r\n\r\n"
        ));
        packed(&mut out, &file.bytes);
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

/// The text of a mail, with its HTML part as an alternative if it has one.
fn texts(out: &mut String, mail: &Outgoing) {
    match mail.html.as_deref() {
        None => part(out, "text/plain", &mail.text),
        Some(html) => {
            let boundary = format!("=_{}", crate::token::new_token());
            out.push_str(&format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
            ));
            out.push_str(&format!("--{boundary}\r\n"));
            part(out, "text/plain", &mail.text);
            out.push_str(&format!("--{boundary}\r\n"));
            part(out, "text/html", html);
            out.push_str(&format!("--{boundary}--\r\n"));
        }
    }
}

/// Bytes as base64 in lines of 76 characters.
fn packed(out: &mut String, bytes: &[u8]) {
    let packed = STANDARD.encode(bytes);
    for line in packed.as_bytes().chunks(76) {
        // Base64 is ASCII.
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push_str("\r\n");
    }
}

/// One text part: its headers, then the text as base64.
fn part(out: &mut String, kind: &str, text: &str) {
    out.push_str(&format!("Content-Type: {kind}; charset=utf-8\r\n"));
    out.push_str("Content-Transfer-Encoding: base64\r\n");
    out.push_str("\r\n");
    packed(
        out,
        text.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes(),
    );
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
        let mail = message(
            &from,
            &to,
            None,
            &Outgoing {
                subject: subject.clone(),
                text: text.clone(),
                ..Outgoing::default()
            },
        );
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

    #[test]
    fn a_mail_with_html_has_both_parts_and_the_senders_name() {
        let from: Address = "no-reply@example.org".parse().unwrap();
        let to: Address = "gina@example.org".parse().unwrap();
        let reply: Address = "lager@example.org".parse().unwrap();
        let mail = message(
            &from,
            &to,
            Some(&reply),
            &Outgoing {
                subject: "Bestand".into(),
                text: "Wenig".into(),
                html: Some("<p>Wenig</p>".into()),
                sender_name: Some("Lager \"Süd\"\r\nBcc: x@example.org".into()),
                ..Outgoing::default()
            },
        );
        let (head, body) = mail.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("From: =?UTF-8?B?"), "{head}");
        assert!(head.contains(" <no-reply@example.org>\r\nTo: <gina@example.org>\r\nReply-To: <lager@example.org>\r\n"), "{head}");
        assert!(!head.contains("\r\nBcc"), "{head}");
        let boundary = head
            .split("boundary=\"")
            .nth(1)
            .unwrap()
            .trim_end_matches('"');
        let parts: Vec<&str> = body.split(&format!("--{boundary}")).collect();
        assert_eq!(parts.len(), 4, "{body}");
        assert!(parts[1].contains("text/plain") && parts[2].contains("text/html"));
        assert_eq!(parts[3], "--\r\n");
        let html = parts[2]
            .split("\r\n\r\n")
            .nth(1)
            .unwrap()
            .replace("\r\n", "");
        assert_eq!(
            String::from_utf8(STANDARD.decode(html).unwrap()).unwrap(),
            "<p>Wenig</p>"
        );
    }

    #[test]
    fn a_mail_carries_its_attachments_after_the_text() {
        let from: Address = "no-reply@example.org".parse().unwrap();
        let to: Address = "gina@example.org".parse().unwrap();
        let mail = message(
            &from,
            &to,
            None,
            &Outgoing {
                subject: "Order".into(),
                text: "Attached.".into(),
                attachments: vec![Attachment {
                    name: "Order \"7\"\r\n.pdf".into(),
                    content_type: "application/pdf\r\nX: y".into(),
                    bytes: b"%PDF-1.7".to_vec(),
                }],
                ..Outgoing::default()
            },
        );
        let (head, body) = mail.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("multipart/mixed"), "{head}");
        assert!(body.contains("Content-Type: text/plain"), "{body}");
        assert!(
            body.contains("Content-Type: application/pdfXy\r\n"),
            "{body}"
        );
        assert!(body.contains("filename=\"Order 7.pdf\""), "{body}");
        assert!(body.contains(&STANDARD.encode(b"%PDF-1.7")), "{body}");
    }
}
