// SPDX-License-Identifier: MIT OR Apache-2.0

//! The mails of an automation (plan 6.5b, step6-goal.md Q11, Q12): whom a
//! "send mail" action reaches, and its template made into one mail for each
//! of them, in their language, from the record as the caller reads it — a
//! field the caller may not read is empty in the mail.

use std::collections::HashMap;

use chrono_tz::Tz;
use no50kyear_auth::Outgoing;
use no50kyear_core::automation::Recipient;
use no50kyear_core::error::Error;
use no50kyear_core::i18n::Locale;
use no50kyear_core::mail::Template;
use no50kyear_core::value::{Value, is_email};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Records, internal};

/// A member who can be mailed: (user, address, language, roles).
type Member = (Uuid, String, String, Vec<String>);

impl Records<'_> {
    /// One mail for each recipient of `to`, from template `mail` and record
    /// `id`. A recipient whose address is missing or no address is left
    /// out, and an address is mailed once.
    pub async fn automation_mails(
        &self,
        conn: &mut PgConnection,
        to: &[Recipient],
        mail: &Template,
        id: i64,
    ) -> Result<Vec<Outgoing>, Error> {
        let record = self.get(conn, id).await?;
        let main = self.catalog.workspace.settings.main_locale.clone();
        let needs_members = to
            .iter()
            .any(|r| matches!(r, Recipient::User { .. } | Recipient::Role { .. }));
        let members: Vec<Member> = if needs_members {
            sqlx::query_as(
                "SELECT user_id, email, locale, roles FROM meta.member_addresses($1) ORDER BY email",
            )
            .bind(self.catalog.workspace.id)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?
        } else {
            Vec::new()
        };
        let readable = self.readable();
        let value_of = |name: &str| {
            readable
                .iter()
                .find(|f| f.internal_name == name)
                .map(|f| record.value(f.id))
        };
        // (address, language), each address once.
        let mut reached: Vec<(String, String)> = Vec::new();
        let mut reach = |address: &str, locale: &str| {
            let address = address.trim();
            if is_email(address) && !reached.iter().any(|(a, _)| a.eq_ignore_ascii_case(address)) {
                reached.push((address.to_string(), locale.to_string()));
            }
        };
        for recipient in to {
            match recipient {
                Recipient::Field { field } => {
                    if let Some(Value::Text(address)) = value_of(field) {
                        reach(address, &main);
                    }
                }
                Recipient::User { field } => {
                    if let Some(Value::User(user)) = value_of(field)
                        && let Some((_, address, locale, _)) =
                            members.iter().find(|(id, ..)| id == user)
                    {
                        reach(address, locale);
                    }
                }
                Recipient::Role { role } => {
                    for (_, address, locale, roles) in &members {
                        if roles.contains(role) {
                            reach(address, locale);
                        }
                    }
                }
                Recipient::Address { address } => reach(address, &main),
            }
        }
        if reached.is_empty() {
            return Ok(Vec::new());
        }
        // The texts of the fields the template names, in each language once.
        let zone: Option<String> = sqlx::query_scalar("SELECT meta.ctx_time_zone()")
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        let zone: Tz = zone.and_then(|z| z.parse().ok()).unwrap_or(Tz::UTC);
        let names = mail.placeholders();
        let named: Vec<_> = readable
            .iter()
            .copied()
            .filter(|f| names.contains(&f.internal_name))
            .collect();
        let mut texts: HashMap<String, HashMap<String, String>> = HashMap::new();
        for (_, locale) in &reached {
            if texts.contains_key(locale) {
                continue;
            }
            let shown = self
                .texts(
                    conn,
                    std::slice::from_ref(&record),
                    &named,
                    Locale::from_code(locale).unwrap_or(Locale::En),
                    zone,
                )
                .await?
                .into_iter()
                .next()
                .unwrap_or_default();
            texts.insert(locale.clone(), shown);
        }
        Ok(reached
            .into_iter()
            .map(|(address, locale)| {
                let shown = &texts[&locale];
                let made =
                    mail.render(&locale, |name| shown.get(name).cloned().unwrap_or_default());
                Outgoing {
                    to: address,
                    subject: made.subject,
                    text: made.text,
                    html: made.html,
                    ..Outgoing::default()
                }
            })
            .collect())
    }
}
