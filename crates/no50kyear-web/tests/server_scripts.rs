// SPDX-License-Identifier: MIT OR Apache-2.0

//! Server scripts (plan 6.3b) through the router: a published script of
//! the kind `server` run by an automation in the write (nx on its
//! transaction, the app's global functions imported, a refusal refusing
//! the write, a mail put in the queue), and by an inbound webhook as the
//! automation of the workspace; a script that does not stop is stopped.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_script::server::{Limits, Pool};

const APP: &str = "/w/4/a/lab";

/// A text as a form sends it.
fn form(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn script(site: &Site, olga: &mut Browser, name: &str, kind: &str, source: &str) {
    let made = olga
        .post(
            site,
            &format!("{APP}/scripts"),
            &format!("name={name}&kind={kind}"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    // The global functions have a fixed name.
    let internal = if kind == "globals" {
        "globals".to_string()
    } else {
        name.to_lowercase()
    };
    let published = olga
        .post(
            site,
            &format!("{APP}/scripts/{internal}/publish"),
            &format!(
                "name={name}&internal_name={internal}&rev=1&source={}",
                form(source)
            ),
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
}

const RESTOCK: &str = "import { total } from './globals.js';
export default async function (input) {
  const move = input.record.fields;
  if (!move.item) return;
  const item = await nx.record('items', move.item);
  const stock = total(item.fields.stock ?? 0, move.qty ?? 0);
  if (stock < 0) throw new Error('Not enough in stock.');
  await item.update({ stock: String(stock) });
  const all = await nx.table('movements').where({ item: move.item }).all();
  if (all.length === 3) {
    await nx.mail.send({ to: 'store@example.org', subject: 'Third movement', text: item.fields.name });
  }
}";

#[tokio::test]
async fn a_server_script_works_in_the_write_and_for_a_webhook() {
    no50kyear_records::scripts::configure(Arc::new(
        Pool::new(
            2,
            Limits {
                cpu: std::time::Duration::from_millis(300),
                ..Limits::default()
            },
        )
        .await
        .unwrap(),
    ));
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    for (table, fields) in [
        (
            "Items",
            vec!["name=Name&type=text", "name=Stock&type=number"],
        ),
        (
            "Movements",
            vec![
                "name=Qty&type=number",
                "name=Item&type=link_one&target=items&reverse_name=Movements",
            ],
        ),
    ] {
        olga.post(&site, &format!("{APP}/tables"), &format!("name={table}"))
            .await;
        for field in fields {
            let made = olga
                .post(
                    &site,
                    &format!("{APP}/t/{}/fields", table.to_lowercase()),
                    field,
                )
                .await;
            assert!(made.status.is_success(), "{field}: {}", made.body);
        }
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    script(
        &site,
        &mut olga,
        "Shared",
        "globals",
        "export const total = (a, b) => Number(a) + Number(b);",
    )
    .await;
    script(&site, &mut olga, "Restock", "server", RESTOCK).await;
    script(
        &site,
        &mut olga,
        "Intake",
        "server",
        "export default async function (input) { await nx.table('items').create({ name: input.body.name, stock: String(input.body.stock) }); }",
    )
    .await;
    script(
        &site,
        &mut olga,
        "Spin",
        "server",
        "export default async function () { for (;;) {} }",
    )
    .await;

    // An automation runs it on every new movement.
    let unknown = olga
        .post(
            &site,
            &format!("{APP}/t/movements/automations"),
            "name=X&ev.create=1&a.0.do=run_script&a.0.script=nothing",
        )
        .await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    let saved = olga
        .post(
            &site,
            &format!("{APP}/t/movements/automations"),
            "name=Restock&ev.create=1&a.0.do=run_script&a.0.script=restock",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let made = olga
        .post(
            &site,
            &format!("{APP}/t/items/records?view=all"),
            "_form=1&f.name=Bolt&f.stock=10",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let stock = || {
        scalar_text(
            &site.t,
            "SELECT stock::text FROM ws_4_v.items WHERE name = 'Bolt'",
        )
    };
    for qty in ["5", "-3"] {
        let moved = olga
            .post(
                &site,
                &format!("{APP}/t/movements/records?view=all"),
                &format!("_form=1&f.qty={qty}&f.item=%231"),
            )
            .await;
        assert!(moved.status.is_success(), "{}", moved.body);
    }
    assert_eq!(stock().await, "12");
    // What the script throws refuses the write, with its words.
    let refused = olga
        .post(
            &site,
            &format!("{APP}/t/movements/records?view=all"),
            "_form=1&f.qty=-100&f.item=%231",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("Not enough in stock."),
        "{}",
        refused.body
    );
    assert_eq!(stock().await, "12");
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.movements").await,
        2
    );
    // The third movement: a mail in the queue, only with the write.
    let third = olga
        .post(
            &site,
            &format!("{APP}/t/movements/records?view=all"),
            "_form=1&f.qty=1&f.item=%231",
        )
        .await;
    assert!(third.status.is_success(), "{}", third.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT (payload->>'to') || ' ' || (payload->>'text') FROM meta.job WHERE kind = 'mail.send'").await,
        "store@example.org Bolt"
    );

    // An inbound webhook hands its calls to a script, as the automation.
    let role = olga
        .patch(&site, "/w/4/settings/automation-role", "base_role=editor")
        .await;
    assert!(role.status.is_success(), "{}", role.body);
    let mut secrets = Vec::new();
    for (name, script) in [("Intake", "intake"), ("Spin", "spin")] {
        let made = olga
            .post(
                &site,
                &format!("{APP}/t/items/inbound"),
                &format!("name={name}&mode=script&script={script}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        let at = made
            .body
            .find("id=\"nx-inbound-secret\"")
            .expect("the secret");
        let rest = &made.body[at..];
        let from = rest.find("<code>").unwrap() + 6;
        secrets.push(rest[from..from + rest[from..].find('<').unwrap()].to_string());
    }
    let mut caller = Browser::default().with("authorization", &format!("Bearer {}", secrets[0]));
    let ran = caller
        .json(
            &site,
            Method::POST,
            "/hooks/4/lab/intake",
            r#"{"name": "Nut", "stock": 7}"#,
        )
        .await;
    assert_eq!(ran.status, StatusCode::OK, "{}", ran.body);
    assert!(ran.body.contains("\"ran\""), "{}", ran.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT i.stock || ' ' || u.display_name FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.created_by WHERE i.name = 'Nut'"
        )
        .await,
        "7 Automation"
    );
    // One that does not stop is stopped, and nothing stays.
    let mut caller = Browser::default().with("authorization", &format!("Bearer {}", secrets[1]));
    let spun = caller
        .json(&site, Method::POST, "/hooks/4/lab/spin", "{}")
        .await;
    assert_eq!(
        spun.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        spun.body
    );
    assert!(spun.body.contains("script.server_limit"), "{}", spun.body);
}
