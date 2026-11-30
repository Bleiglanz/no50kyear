// SPDX-License-Identifier: MIT OR Apache-2.0

//! The automation pages of a table (plan 6.1b) through the router, against
//! PostgreSQL: the list, the editor that holds nothing and comes back after
//! every change of its controls, saving as versions, on / off, order,
//! delete — for administrators only.
//!
//! The workspace (id 4) is made through the pages by Olga: Items (name,
//! stock) and Movements (quantity, the item it moves). Bob is a viewer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const MOVES: &str = "/w/4/a/lab/t/movements";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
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
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
        for field in fields {
            let made = olga
                .post(
                    site,
                    &format!("/w/4/a/lab/t/{}/fields", table.to_lowercase()),
                    field,
                )
                .await;
            assert!(made.status.is_success(), "{field}: {}", made.body);
        }
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;
    olga
}

/// The stock of the item moves by the quantity, less what it was before.
const STOCK: &str = "name=Stock+follows&ev.create=1&ev.update=1&watch=qty\
    &c.0.f=qty&c.0.op=ne&c.0.v.k=number&c.0.v.v=0\
    &a.0.do=update_linked&a.0.link=item&a.0.s.0.f=stock&a.0.s.0.m=add\
    &a.0.s.0.v.k=sub&a.0.s.0.v.0.k=field&a.0.s.0.v.0.v=qty&a.0.s.0.v.1.k=coalesce\
    &a.0.s.0.v.1.0.k=field&a.0.s.0.v.1.0.v=old%3Aqty&a.0.s.0.v.1.1.k=number&a.0.s.0.v.1.1.v=0\
    &run_as=writer";

async fn def(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT def::text FROM meta.automation WHERE workspace_id = 4 ORDER BY id LIMIT 1",
    )
    .await
}

#[tokio::test]
async fn automations_are_put_together_by_pointing_and_kept_as_versions() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Nobody but administrators.
    let mut bob = Browser::of(&site, "bob").await;
    for path in [
        format!("{MOVES}/automations"),
        format!("{MOVES}/automations?new=1"),
    ] {
        let seen = bob.get(&site, &path).await;
        assert_eq!(seen.status, StatusCode::FORBIDDEN, "{path}");
    }
    let mut bob = bob.htmx(&site, None).await;
    let made = bob
        .post(&site, &format!("{MOVES}/automations"), STOCK)
        .await;
    assert_eq!(made.status, StatusCode::FORBIDDEN);

    // The fields page leads there; the list is empty, the editor new.
    let fields = olga.get(&site, &format!("{MOVES}/fields")).await;
    assert!(
        fields.body.contains("nx-automations-link"),
        "{}",
        fields.body
    );
    let list = olga.get(&site, &format!("{MOVES}/automations")).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("no automations yet"), "{}", list.body);
    let new = olga.get(&site, &format!("{MOVES}/automations?new=1")).await;
    assert!(new.body.contains("id=\"nx-automation\""), "{}", new.body);

    // The editor comes back as its controls say, with what a button asked.
    let more = olga
        .post(
            &site,
            &format!("{MOVES}/automation-form"),
            "ev.create=1&a.0.do=update_linked&a.0.link=item&do=set_more.0",
        )
        .await;
    assert_eq!(more.status, StatusCode::OK);
    assert!(more.body.contains("name=\"a.0.s.0.f\""), "{}", more.body);
    // The stock of the items is among the fields to set; and the value
    // before the change is among the parts of a value.
    assert!(more.body.contains("value=\"stock\""), "{}", more.body);
    let step = olga
        .post(
            &site,
            &format!("{MOVES}/automation-form"),
            "ev.update=1&a.0.do=refuse&a.0.msg=No&do=step_more",
        )
        .await;
    assert!(step.body.contains("name=\"a.1.do\""), "{}", step.body);
    assert!(
        step.body.contains("name=\"watch\""),
        "fields to watch on a change"
    );

    // What does not fit comes back with the message, nothing saved.
    let text_into_number = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Wrong&ev.create=1&a.0.do=set_field&a.0.s.0.f=qty&a.0.s.0.v.k=text&a.0.s.0.v.v=x",
        )
        .await;
    assert_eq!(text_into_number.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        text_into_number.body.contains("does not fit the field"),
        "{}",
        text_into_number.body
    );
    let incomplete = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Wrong&ev.create=1&a.0.do=set_field&a.0.s.0.f=qty",
        )
        .await;
    assert_eq!(incomplete.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        incomplete.body.contains("not complete"),
        "{}",
        incomplete.body
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.automation WHERE workspace_id = 4")
            .await,
        0
    );

    // Saved: the parts became the value, the field before the change `old`.
    let made = olga
        .post(&site, &format!("{MOVES}/automations"), STOCK)
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let saved = def(&site).await;
    for part in [
        r#""events": ["create", "update"]"#,
        r#""fields": ["qty"]"#,
        r#""mode": "add""#,
        r#"{"op": "old", "name": "qty"}"#,
        r#""condition": {"op": "ne", "left": {"op": "field", "name": "qty"}"#,
    ] {
        assert!(saved.contains(part), "{part} in {saved}");
    }

    // The editor shows it as saved: the test, the parts, version 1.
    let editor = olga
        .get(&site, &format!("{MOVES}/automations/stock_follows"))
        .await;
    assert_eq!(editor.status, StatusCode::OK, "{}", editor.body);
    for shown in [
        "name=\"c.0.f\"",
        "value=\"old:qty\" selected",
        "Version 1, “Stock follows”",
    ] {
        assert!(editor.body.contains(shown), "{shown}: {}", editor.body);
    }

    // Saved again: version 2; with the old revision: refused.
    let again = format!("{STOCK}&rev=1").replace("Stock+follows", "Stock");
    let saved = olga
        .put(&site, &format!("{MOVES}/automations/stock_follows"), &again)
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let stale = olga
        .put(&site, &format!("{MOVES}/automations/stock_follows"), &again)
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s %s', name, version, (SELECT count(*) FROM meta.automation_version)) FROM meta.automation"
        )
        .await,
        "Stock 2 2"
    );

    // Off and on again; the order of two.
    let off = olga
        .patch(
            &site,
            &format!("{MOVES}/automations/stock_follows/enabled"),
            "rev=2&enabled=0",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    let list = olga.get(&site, &format!("{MOVES}/automations")).await;
    assert!(list.body.contains("Switch on"), "{}", list.body);
    let second = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Never+zero&ev.create=1&c.0.f=qty&c.0.op=empty&a.0.do=refuse&a.0.msg=Give+a+quantity&a.0.msg_other=Bitte+eine+Menge",
        )
        .await;
    assert_eq!(second.status, StatusCode::NO_CONTENT, "{}", second.body);
    let ordered = olga
        .post(
            &site,
            &format!("{MOVES}/automations/order"),
            "order=never_zero&order=stock_follows",
        )
        .await;
    assert_eq!(ordered.status, StatusCode::NO_CONTENT, "{}", ordered.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(internal_name, ',' ORDER BY position) FROM meta.automation"
        )
        .await,
        "never_zero,stock_follows"
    );
    assert!(
        scalar_text(
            &site.t,
            "SELECT def::text FROM meta.automation WHERE internal_name = 'never_zero'"
        )
        .await
        .contains(r#""other": {"de": "Bitte eine Menge"}"#)
    );

    // Deleted.
    let gone = olga
        .delete(&site, &format!("{MOVES}/automations/never_zero"))
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    let missing = olga
        .get(&site, &format!("{MOVES}/automations/never_zero"))
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

/// The stock of item 1, as a number.
async fn stock(site: &Site) -> f64 {
    scalar_text(
        &site.t,
        "SELECT coalesce(stock::text, '0') FROM ws_4_v.items WHERE id = 1",
    )
    .await
    .parse()
    .unwrap()
}

/// Uploads a file as the page's script does and gives its document.
async fn upload(site: &Site, as_htmx: &Browser, name: &str, content: &str) -> String {
    let made = as_htmx
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            site,
            Method::POST,
            &format!("/w/4/files?name={name}"),
            Some(content),
            false,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let at = made.body.find("data-doc=\"").unwrap() + 10;
    made.body[at..at + made.body[at..].find('"').unwrap()].to_string()
}

const TOO_MUCH: &str = "name=Too+much&ev.create=1&ev.update=1\
    &c.0.f=qty&c.0.op=gt&c.0.v.k=number&c.0.v.v=100\
    &a.0.do=refuse&a.0.msg=Too+much&a.0.msg_other=Zu+viel";

#[tokio::test]
async fn an_automation_runs_the_same_on_every_way_records_are_written() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&f.name=Bolt&f.stock=0",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    for automation in [STOCK, TOO_MUCH] {
        let saved = olga
            .post(&site, &format!("{MOVES}/automations"), automation)
            .await;
        assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    }

    // The record form.
    let made = olga
        .post(
            &site,
            &format!("{MOVES}/records?view=all"),
            "_form=1&f.qty=1&f.item=%231",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(stock(&site).await, 1.0);
    let refused = olga
        .post(
            &site,
            &format!("{MOVES}/records?view=all"),
            "_form=1&f.qty=500&f.item=%231",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("Too much"), "{}", refused.body);

    // The grid: a cell changed, the stock follows by the difference.
    let batch = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{MOVES}/records?view=all"),
            r#"{"rows":[{"id":1,"rev":1,"set":{"qty":"3"}}]}"#,
        )
        .await;
    assert!(batch.status.is_success(), "{}", batch.body);
    assert_eq!(stock(&site).await, 3.0);
    let batch = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{MOVES}/records?view=all"),
            r#"{"rows":[{"id":1,"rev":2,"set":{"qty":"300"}}]}"#,
        )
        .await;
    assert!(!batch.status.is_success());
    assert!(batch.body.contains("Too much"), "{}", batch.body);
    assert_eq!(stock(&site).await, 3.0);

    // The REST API, with a key.
    let key = olga
        .post(
            &site,
            "/w/4/settings/api-keys",
            "name=Robot&base_role=editor",
        )
        .await;
    assert_eq!(key.status, StatusCode::OK, "{}", key.body);
    let at = key.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &key.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = rest[from..from + rest[from..].find('<').unwrap()].to_string();
    let mut robot = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let api = "/api/v1/workspace/4/modules/lab/tables/movements/records";
    let made = robot
        .json(
            &site,
            Method::POST,
            api,
            r#"{"fields":{"qty":"4","item":1}}"#,
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(stock(&site).await, 7.0);
    let refused = robot
        .json(
            &site,
            Method::POST,
            api,
            r#"{"fields":{"qty":"400","item":1}}"#,
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(refused.body.contains("Too much"), "{}", refused.body);

    // A page script through nx: the browser session.
    let nx = "/_nx/w/4/a/lab/t/movements/records";
    let made = olga
        .json(
            &site,
            Method::POST,
            nx,
            r#"{"fields":{"qty":"5","item":1}}"#,
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(stock(&site).await, 12.0);
    let refused = olga
        .json(
            &site,
            Method::POST,
            nx,
            r#"{"fields":{"qty":"501","item":1}}"#,
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );

    // An import: a refused row is said about the row; the others run it.
    let doc = upload(&site, &olga, "moves.csv", "Qty,Item\n6,Bolt\n600,Bolt\n").await;
    let import = format!("{MOVES}/import");
    let checked = olga
        .get(
            &site,
            &format!("{import}?doc={doc}&map.0=qty&map.1=item&mode=append&run=dry"),
        )
        .await;
    assert!(checked.body.contains("Too much"), "{}", checked.body);
    assert!(
        checked.body.contains("without_automations"),
        "an administrator may"
    );
    let applied = olga
        .post(
            &site,
            &import,
            &format!("doc={doc}&map.0=qty&map.1=item&mode=append&skip=1"),
        )
        .await;
    assert!(applied.status.is_success(), "{}", applied.body);
    assert_eq!(stock(&site).await, 18.0);

    // Without the automations: the rows are written, the stock stays, and
    // the audit log says who did it.
    let applied = olga
        .post(
            &site,
            &import,
            &format!("doc={doc}&map.0=qty&map.1=item&mode=append&skip=1&without_automations=1"),
        )
        .await;
    assert!(applied.status.is_success(), "{}", applied.body);
    assert_eq!(stock(&site).await, 18.0);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s', detail->>'table', detail->>'rows') FROM meta.audit_log \
             WHERE action = 'records.imported_without_automations'",
        )
        .await,
        "movements 2"
    );

    // Bulk edit: every movement to 2, each one through the automation —
    // also the two imported without it (the 600 nothing refused then):
    // 18 − 1 − 2 − 3 − 4 − 4 − 598.
    let bulk = olga
        .post(&site, &format!("{MOVES}/v/all/bulk"), "field=qty&value=2")
        .await;
    assert!(bulk.status.is_success(), "{}", bulk.body);
    assert_eq!(stock(&site).await, -594.0);
    // A bulk change the automation refuses changes nothing.
    let bulk = olga
        .post(&site, &format!("{MOVES}/v/all/bulk"), "field=qty&value=200")
        .await;
    assert!(!bulk.status.is_success());
    assert!(bulk.body.contains("Too much"), "{}", bulk.body);
    assert_eq!(stock(&site).await, -594.0);

    // An editor sees no such box, and is refused if they send it anyway.
    site.t
        .owner_sql("UPDATE meta.membership SET base_role = 'editor' WHERE workspace_id = 4 AND user_id = (SELECT id FROM meta.usr WHERE email = 'bob@example.org')")
        .await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let doc = upload(&site, &bob, "bob.csv", "Qty,Item\n1,Bolt\n").await;
    let checked = bob
        .get(
            &site,
            &format!("{import}?doc={doc}&map.0=qty&map.1=item&mode=append&run=dry"),
        )
        .await;
    assert!(
        !checked.body.contains("without_automations"),
        "{}",
        checked.body
    );
    let refused = bob
        .post(
            &site,
            &import,
            &format!("doc={doc}&map.0=qty&map.1=item&mode=append&without_automations=1"),
        )
        .await;
    assert!(
        refused
            .body
            .contains("Only an administrator may import without"),
        "{}",
        refused.body
    );
    assert_eq!(stock(&site).await, -594.0);

    // The log (plan 6.1c): every run that was done, in its write; the
    // refusals afterwards, on a connection of their own — a moment later.
    let mut refusals = 0;
    for _ in 0..100 {
        refusals = site
            .t
            .count("SELECT count(*) FROM meta.automation_run WHERE outcome = 'refused' AND code = 'automation.refused'")
            .await;
        if refusals >= 6 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // Form, grid, REST, nx, bulk, and the import's refused row.
    assert!(refusals >= 6, "{refusals} refusals logged");
    assert!(
        site.t
            .count("SELECT count(*) FROM meta.automation_run r JOIN meta.automation a ON a.id = r.automation_id WHERE a.internal_name = 'stock_follows' AND r.outcome = 'done'")
            .await
            >= 10
    );
    let editor = olga
        .get(&site, &format!("{MOVES}/automations/too_much"))
        .await;
    assert!(
        editor.body.contains("nx-automation-runs"),
        "{}",
        editor.body
    );
    assert!(
        editor.body.contains("data-outcome=\"refused\""),
        "{}",
        editor.body
    );
    assert!(
        editor.body.contains("Too much"),
        "the message of the refusal"
    );
    // Not for Bob, an editor now.
    let theirs = bob
        .get(&site, &format!("{MOVES}/automations/too_much"))
        .await;
    assert_eq!(theirs.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_role_automations_act_with_is_given_on_the_members_page() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let page = olga.get(&site, "/w/4/settings/members").await;
    assert!(page.body.contains("have no role yet"), "{}", page.body);
    let set = olga
        .patch(&site, "/w/4/settings/automation-role", "base_role=editor")
        .await;
    assert!(set.status.is_success(), "{}", set.body);
    let page = olga.get(&site, "/w/4/settings/members").await;
    assert!(page.body.contains("act with this role"), "{}", page.body);
    // It is not listed among the members.
    assert!(!page.body.contains(">Automation<"), "{}", page.body);
    // Bob, a viewer, may not.
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let refused = bob
        .patch(&site, "/w/4/settings/automation-role", "base_role=admin")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
}

#[tokio::test]
async fn an_automation_keeps_a_pdf_and_mails_it_once_its_write_is_saved() {
    use no50kyear_jobs::{Options, Registry, Worker};
    let sink = smtp_sink().await;
    let site = site_mailing(sink.port).await;
    let mut olga = lab(&site).await;
    let items = "/w/4/a/lab/t/items";
    let made = olga
        .post(
            &site,
            &format!("{items}/fields"),
            "name=Sheet+PDF&type=file",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let sheet = olga
        .post(&site, &format!("{items}/prints"), "name=Sheet")
        .await;
    assert_eq!(sheet.status, StatusCode::NO_CONTENT, "{}", sheet.body);
    let made = olga
        .post(
            &site,
            &format!("{items}/records?view=all"),
            "_form=1&f.name=Bolt&f.stock=10",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);

    // Put together in the editor: on any change, keep a PDF, and mail one.
    let editor = olga
        .post(
            &site,
            &format!("{items}/automation-form"),
            "ev.update=1&a.0.do=send_mail&a.0.r.0.k=address&a.0.r.0.v=&do=to_more.0",
        )
        .await;
    assert!(
        editor.body.contains("name=\"a.0.r.1.k\""),
        "{}",
        editor.body
    );
    assert!(
        editor.body.contains("{stock}"),
        "the placeholders are offered"
    );
    let saved = olga
        .post(
            &site,
            &format!("{items}/automations"),
            "name=Paper&ev.update=1\
             &a.0.do=attach_pdf&a.0.print=sheet&a.0.field=sheet_pdf\
             &a.1.do=send_mail&a.1.r.0.k=address&a.1.r.0.v=store%40example.org\
             &a.1.subj=Stock+of+%7Bname%7D&a.1.text=%7Bname%7D%3A+%7Bstock%7D&a.1.print=sheet\
             &run_as=writer",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let def = scalar_text(
        &site.t,
        "SELECT def::text FROM meta.automation WHERE internal_name = 'paper'",
    )
    .await;
    assert!(def.contains(r#""attach": "sheet""#), "{def}");
    assert!(def.contains(r#""subject": "Stock of {name}""#), "{def}");

    // A change in the grid: nothing is printed or sent in the write itself.
    let batch = olga
        .json(
            &site,
            axum::http::Method::PATCH,
            &format!("{items}/records?view=all"),
            r#"{"rows":[{"id":1,"rev":1,"set":{"stock":"3"}}]}"#,
        )
        .await;
    assert!(batch.status.is_success(), "{}", batch.body);
    assert_eq!(sink.mails().len(), 0);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'automations.after_commit'")
            .await,
        2
    );

    // The worker does them.
    let config = no50kyear_core::config::Mail {
        host: "127.0.0.1".into(),
        port: sink.port,
        security: no50kyear_core::config::MailSecurity::Off,
        login: None,
        from: "no-reply@example.org".into(),
        per_hour: 500,
    };
    let mailer = no50kyear_auth::Mailer::new(&config, "https://data.example.org").unwrap();
    let cache = no50kyear_catalog::CatalogCache::new();
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new()
            .register(
                no50kyear_records::hooks::AFTER_COMMIT_JOB,
                no50kyear_web::view::print::automation_job(site.files.clone(), cache),
            )
            .register(
                no50kyear_jobs::mail::MAIL_JOB,
                no50kyear_jobs::mail::job(Some(std::sync::Arc::new(mailer)), 500),
            ),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    let kept = || {
        site.t
            .count("SELECT count(*) FROM ws_4_v.items WHERE sheet_pdf IS NOT NULL")
    };
    for _ in 0..1000 {
        if sink.mails().len() == 1 && kept().await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    let failed = scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(kind || ': ' || last_error, '; '), '') FROM meta.job WHERE last_error IS NOT NULL",
    )
    .await;
    assert_eq!(failed, "");
    assert_eq!(kept().await, 1, "the PDF is kept in the field");
    let mails = sink.mails();
    assert_eq!(mails.len(), 1);
    assert!(mails[0].contains("To: <store@example.org>"), "{}", mails[0]);
    assert!(
        mails[0].contains("Content-Type: application/pdf"),
        "{}",
        mails[0]
    );
    assert!(
        mails[0].contains("filename=\"Sheet Bolt.pdf\""),
        "{}",
        mails[0]
    );
    // The change of the field by the PDF set the automation going no more.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'automations.after_commit'")
            .await,
        2
    );
}

#[tokio::test]
async fn a_scheduled_automation_runs_at_its_times_on_the_records_its_condition_finds() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let items = "/w/4/a/lab/t/items";
    for (name, stock) in [("Bolt", "2"), ("Nut", "50"), ("Washer", "1")] {
        let made = olga
            .post(
                &site,
                &format!("{items}/records?view=all"),
                &format!("_form=1&f.name={name}&f.stock={stock}"),
            )
            .await;
        assert!(made.status.is_success(), "{}", made.body);
    }

    // The editor: on a schedule, the times and a zone instead of events;
    // no refusal, and it acts as the automation of the workspace.
    let editor = olga
        .post(
            &site,
            &format!("{items}/automation-form"),
            "on=schedule&a.0.do=set_field",
        )
        .await;
    assert!(editor.body.contains("name=\"cron\""), "{}", editor.body);
    assert!(
        !editor.body.contains("name=\"ev.create\""),
        "{}",
        editor.body
    );
    let refusing = olga
        .post(
            &site,
            &format!("{items}/automations"),
            "name=No&on=schedule&cron=0+6+*+*+*&tz=Europe%2FBerlin&a.0.do=refuse&a.0.msg=No",
        )
        .await;
    assert_eq!(refusing.status, StatusCode::UNPROCESSABLE_ENTITY);
    let wrong_times = olga
        .post(
            &site,
            &format!("{items}/automations"),
            "name=Restock&on=schedule&cron=every+day&tz=Europe%2FBerlin\
             &a.0.do=set_field&a.0.s.0.f=stock&a.0.s.0.v.k=number&a.0.s.0.v.v=20",
        )
        .await;
    assert_eq!(wrong_times.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong_times.body.contains("not a cron expression"),
        "{}",
        wrong_times.body
    );
    let saved = olga
        .post(
            &site,
            &format!("{items}/automations"),
            "name=Restock&on=schedule&cron=0+6+*+*+*&tz=Europe%2FBerlin\
             &c.0.f=stock&c.0.op=lt&c.0.v.k=number&c.0.v.v=5\
             &a.0.do=set_field&a.0.s.0.f=stock&a.0.s.0.v.k=number&a.0.s.0.v.v=20",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT kind || ' ' || run_as FROM meta.automation").await,
        "schedule automation"
    );
    // Its schedule, in the name of whoever saved it.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT s.kind || ' ' || s.cron || ' ' || s.time_zone || ' ' || u.display_name \
             FROM meta.job_schedule s JOIN meta.usr u ON u.id = s.created_by WHERE s.workspace_id = 4"
        )
        .await,
        "automations.scheduled 0 6 * * * Europe/Berlin olga"
    );
    let list = olga.get(&site, &format!("{items}/automations")).await;
    assert!(
        list.body
            .contains("on a schedule: 0 6 * * * (Europe/Berlin)"),
        "{}",
        list.body
    );

    // Its time comes: without a role for the automation it cannot run.
    due(&site, 1).await;
    run_scheduled(&site, "SELECT count(*) FROM meta.job WHERE kind = 'automations.scheduled' AND state IN ('failed', 'done')").await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || last_error FROM meta.job WHERE kind = 'automations.scheduled'"
        )
        .await,
        "failed automation.no_principal"
    );

    // With one: the two items low on stock, and only they.
    let role = olga
        .patch(&site, "/w/4/settings/automation-role", "base_role=editor")
        .await;
    assert!(role.status.is_success(), "{}", role.body);
    due(&site, 2).await;
    run_scheduled(
        &site,
        "SELECT count(*) FROM meta.job WHERE kind = 'automations.scheduled' AND state = 'done'",
    )
    .await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name || ' ' || stock, ', ' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Bolt 20, Nut 50, Washer 20"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.automation_run WHERE event = 'schedule' AND outcome = 'done'")
            .await,
        2
    );
    let history = scalar_text(
        &site.t,
        "SELECT u.display_name FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.updated_by WHERE i.name = 'Bolt'",
    )
    .await;
    assert_eq!(history, "Automation");

    // Switched off, its schedule goes; on again, it is back; deleted, gone.
    let off = olga
        .patch(
            &site,
            &format!("{items}/automations/restock/enabled"),
            "rev=1&enabled=0",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    let schedules = || {
        site.t
            .count("SELECT count(*) FROM meta.job_schedule WHERE workspace_id = 4")
    };
    assert_eq!(schedules().await, 0);
    let on = olga
        .patch(
            &site,
            &format!("{items}/automations/restock/enabled"),
            "rev=2&enabled=1",
        )
        .await;
    assert_eq!(on.status, StatusCode::NO_CONTENT, "{}", on.body);
    assert_eq!(schedules().await, 1);
    let gone = olga
        .delete(&site, &format!("{items}/automations/restock"))
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(schedules().await, 0);
}

/// Makes the schedules of workspace 4 due `minutes` ago, and the scheduler
/// enqueue them (a planned time is enqueued once: each call its own).
async fn due(site: &Site, minutes: i64) {
    site.t
        .owner_sql(&format!(
            "UPDATE meta.job_schedule SET next_run_at = now() - interval '{minutes} minutes' WHERE workspace_id = 4"
        ))
        .await;
    let made = no50kyear_jobs::schedule::tick(site.t.db.owner())
        .await
        .unwrap();
    assert_eq!(
        made,
        1,
        "{}",
        scalar_text(
            &site.t,
            "SELECT coalesce(string_agg(format('%s %s %s', enabled, next_run_at, payload), '; '), 'none') FROM meta.job_schedule WHERE workspace_id = 4"
        )
        .await
    );
}

/// Runs a worker for scheduled automations until `until` counts something.
async fn run_scheduled(site: &Site, until: &str) {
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
        if site.t.count(until).await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

/// Exit criterion of 0.5: with server scripts off (this test binary never
/// makes their runtimes), the instance works with rules only — an
/// automation that runs a script refuses its write and says why, the others
/// run.
#[tokio::test]
async fn without_server_scripts_an_automation_that_runs_one_refuses_and_the_rest_work() {
    let site = site().await;
    let mut olga = lab(&site).await;
    assert!(no50kyear_records::scripts::pool().is_none());
    let made = olga
        .post(&site, "/w/4/a/lab/scripts", "name=Check&kind=server")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let published = olga
        .post(
            &site,
            "/w/4/a/lab/scripts/check/publish",
            "name=Check&internal_name=check&rev=1&source=export+default+async+function+%28%29+%7B%7D",
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
    for automation in [
        "name=Check&ev.create=1&a.0.do=run_script&a.0.script=check",
        STOCK,
    ] {
        let saved = olga
            .post(&site, &format!("{MOVES}/automations"), automation)
            .await;
        assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    }
    let item = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&f.name=Bolt&f.stock=1",
        )
        .await;
    assert!(item.status.is_success(), "{}", item.body);
    let refused = olga
        .post(
            &site,
            &format!("{MOVES}/records?view=all"),
            "_form=1&f.qty=1&f.item=%231",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .body
            .contains("Scripts do not run on the server of this installation"),
        "{}",
        refused.body
    );
    // Switched off, the rules alone run.
    let off = olga
        .patch(
            &site,
            &format!("{MOVES}/automations/check/enabled"),
            "rev=1&enabled=0",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    let moved = olga
        .post(
            &site,
            &format!("{MOVES}/records?view=all"),
            "_form=1&f.qty=4&f.item=%231",
        )
        .await;
    assert!(moved.status.is_success(), "{}", moved.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT stock::text FROM ws_4_v.items WHERE id = 1").await,
        "5"
    );
}
