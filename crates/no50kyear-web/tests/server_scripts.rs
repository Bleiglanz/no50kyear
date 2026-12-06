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

    // Through the API (release 1.3): scripts are listed and read, a server
    // script runs as the key — what a viewer's key may not write, it may
    // not write through a script either.
    let key = |olga: &mut Browser, name: &'static str, role: &'static str| {
        let site = &site;
        let mut olga = olga.clone();
        async move {
            let made = olga
                .post(
                    site,
                    "/w/4/settings/api-keys",
                    &format!("name={name}&base_role={role}"),
                )
                .await;
            assert_eq!(made.status, StatusCode::OK, "{}", made.body);
            let at = made
                .body
                .find("id=\"nx-api-key\"")
                .expect("the key is shown");
            let rest = &made.body[at..];
            let from = rest.find("<code>").unwrap() + 6;
            let secret = rest[from..from + rest[from..].find('<').unwrap()].to_string();
            Browser::default().with("authorization", &format!("Bearer {secret}"))
        }
    };
    let mut editor = key(&mut olga, "Writer", "editor").await;
    let mut viewer = key(&mut olga, "Reader", "viewer").await;
    const API: &str = "/api/v1/workspace/4/modules/lab";
    let listed = viewer
        .send_raw(&site, Method::GET, &format!("{API}/scripts"), None, false)
        .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    for name in ["\"restock\"", "\"intake\"", "\"globals\""] {
        assert!(listed.body.contains(name), "{name}: {}", listed.body);
    }
    let one = viewer
        .send_raw(
            &site,
            Method::GET,
            &format!("{API}/scripts/globals"),
            None,
            false,
        )
        .await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.body);
    assert!(one.body.contains("export const total"), "{}", one.body);
    let run = |name: &str| format!("{API}/scripts/{name}/run");
    let ran = editor
        .json(
            &site,
            Method::POST,
            &run("intake"),
            r#"{"body": {"name": "Washer", "stock": 3}}"#,
        )
        .await;
    assert_eq!(ran.status, StatusCode::OK, "{}", ran.body);
    assert!(ran.body.contains("\"result\""), "{}", ran.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT i.stock || ' ' || u.display_name FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.created_by WHERE i.name = 'Washer'"
        )
        .await,
        "3 Writer"
    );
    let refused = viewer
        .json(
            &site,
            Method::POST,
            &run("intake"),
            r#"{"body": {"name": "Spring", "stock": 1}}"#,
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM ws_4_v.items WHERE name = 'Spring'")
            .await,
        0
    );
    let spun = editor.json(&site, Method::POST, &run("spin"), "{}").await;
    assert_eq!(
        spun.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        spun.body
    );
    // Only published server scripts run; nothing else is found.
    for name in ["globals", "nothing"] {
        let missing = editor.json(&site, Method::POST, &run(name), "{}").await;
        assert_eq!(
            missing.status,
            StatusCode::NOT_FOUND,
            "{name}: {}",
            missing.body
        );
    }

    // Pages: those the key may open, one with its components.
    let made = olga
        .post(&site, &format!("{APP}/pages"), "name=Stock")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let added = olga
        .post(&site, &format!("{APP}/pages/stock/components"), "kind=text")
        .await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    let page = viewer
        .send_raw(
            &site,
            Method::GET,
            &format!("{API}/pages/stock"),
            None,
            false,
        )
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("\"kind\":\"text\""), "{}", page.body);
    let rev = site
        .t
        .count("SELECT rev FROM meta.page WHERE internal_name = 'stock'")
        .await;
    let limited = olga
        .put(
            &site,
            &format!("{APP}/pages/stock"),
            &format!("rev={rev}&name=Stock&internal_name=stock&roles_limit=1"),
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    let pages = viewer
        .send_raw(&site, Method::GET, &format!("{API}/pages"), None, false)
        .await;
    assert!(!pages.body.contains("stock"), "{}", pages.body);
    let page = viewer
        .send_raw(
            &site,
            Method::GET,
            &format!("{API}/pages/stock"),
            None,
            false,
        )
        .await;
    assert_eq!(page.status, StatusCode::NOT_FOUND, "{}", page.body);
}

/// A scheduled automation hands each record its condition finds to a
/// server script (plan 6.3, found untested by the parity audit of 8.8):
/// the script runs as the automation of the workspace, in the job.
#[tokio::test]
async fn a_scheduled_automation_runs_a_server_script_on_each_record_it_finds() {
    no50kyear_records::scripts::configure(Arc::new(Pool::new(2, Limits::default()).await.unwrap()));
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, &format!("{APP}/tables"), "name=Items")
        .await;
    for field in ["name=Name&type=text", "name=Stock&type=number"] {
        let made = olga
            .post(&site, &format!("{APP}/t/items/fields"), field)
            .await;
        assert!(made.status.is_success(), "{field}: {}", made.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    for (name, stock) in [("Bolt", "2"), ("Nut", "50"), ("Washer", "1")] {
        let made = olga
            .post(
                &site,
                &format!("{APP}/t/items/records?view=all"),
                &format!("_form=1&f.name={name}&f.stock={stock}"),
            )
            .await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    script(
        &site,
        &mut olga,
        "Refill",
        "server",
        "export default async function (input) {
  const item = await nx.record('items', input.record.id);
  await item.update({ stock: String(Number(item.fields.stock) + 100) });
  nx.log('refilled', item.fields.name, { by: 100 });
  try {
    await nx.record('items', 999999);
    throw new Error('a record that is not there was found');
  } catch (e) {
    if (!(e instanceof nx.Failure) || e.code !== 'record.not_found' || e.status !== 0) throw e;
  }
}",
    )
    .await;
    // The editor of a server script checks it against the server's `nx`.
    let server = olga.get(&site, "/_nx/w/4/a/lab/nx.d.ts?kind=server").await;
    assert!(
        server.body.contains("declare const nx: nx.ServerApi;"),
        "{}",
        server.body
    );
    let page = olga.get(&site, "/_nx/w/4/a/lab/nx.d.ts").await;
    assert!(
        page.body.contains("declare const nx: nx.Api;"),
        "{}",
        page.body
    );
    let editor = olga.get(&site, &format!("{APP}/scripts/refill")).await;
    assert!(
        editor.body.contains("/nx.d.ts?kind=server"),
        "{}",
        editor.body
    );
    let role = olga
        .patch(&site, "/w/4/settings/automation-role", "base_role=editor")
        .await;
    assert!(role.status.is_success(), "{}", role.body);
    let saved = olga
        .post(
            &site,
            &format!("{APP}/t/items/automations"),
            "name=Refill&on=schedule&cron=0+6+*+*+*&tz=Europe%2FBerlin\
             &c.0.f=stock&c.0.op=lt&c.0.v.k=number&c.0.v.v=5\
             &a.0.do=run_script&a.0.script=refill",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    // Its time comes, and a worker runs it.
    site.t
        .owner_sql("UPDATE meta.job_schedule SET next_run_at = now() - interval '1 minute' WHERE workspace_id = 4")
        .await;
    assert_eq!(
        no50kyear_jobs::schedule::tick(site.t.db.owner())
            .await
            .unwrap(),
        1
    );
    {
        use no50kyear_jobs::{Options, Registry, Worker};
        let worker = Worker::new(
            site.t.db.clone(),
            Registry::new().register(
                no50kyear_records::hooks::SCHEDULED_JOB,
                no50kyear_web::scheduled_job(no50kyear_catalog::CatalogCache::new()),
            ),
            Options {
                poll: std::time::Duration::from_millis(20),
                ..Options::default()
            },
        );
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(worker.run(stopped));
        for _ in 0..500 {
            if site
                .t
                .count("SELECT count(*) FROM meta.job WHERE kind = 'automations.scheduled' AND state IN ('done', 'failed', 'dead')")
                .await
                > 0
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        stop.send(true).unwrap();
        running.await.unwrap().unwrap();
    }
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || coalesce(last_error, '') FROM meta.job WHERE kind = 'automations.scheduled'"
        )
        .await,
        "done "
    );
    // The two low on stock, and only they, written as the automation.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name || ' ' || stock, ', ' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Bolt 102, Nut 50, Washer 101"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT u.display_name FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.updated_by WHERE i.name = 'Bolt'"
        )
        .await,
        "Automation"
    );
}
