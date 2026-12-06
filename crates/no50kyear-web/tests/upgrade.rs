// SPDX-License-Identifier: MIT OR Apache-2.0

//! An upgrade (plan 2.15, PROGRESS Q110 d): a workspace as an installation
//! before 2026-11-23 had it — the database at migration 6 — is migrated,
//! and works as one that was made today.
//!
//! The old state is made from a new one: the workspace is built through
//! the pages, and then everything migrations 7 to 10 add is taken away
//! again, with their rows in `meta.schema_migration`.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::migrate::{self, MIGRATIONS};
use no50kyear_catalog::testing::scalar_text;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";

#[tokio::test]
async fn a_database_at_migration_6_is_migrated_and_works_like_a_new_one() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga_browser = Browser::of(&site, "olga").await;
    let mut olga = olga_browser.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Kinds").await;
    olga.post(&site, "/w/4/a/lab/t/kinds/fields", "name=Name&type=text")
        .await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    for more in [
        "name=Name&type=text",
        "name=Mail&type=email",
        "name=State&type=choice",
        "name=Owner&type=user",
        "name=Kind&type=link_one&target=kinds",
    ] {
        let made = olga.post(&site, "/w/4/a/lab/t/items/fields", more).await;
        assert!(made.status.is_success(), "{more}: {}", made.body);
    }
    for settings in [
        (
            "state",
            "name=State&internal_name=state&type=choice&o.0.label=New&o.1.label=Done",
        ),
        (
            "kind",
            "name=Kind&internal_name=kind&type=link_one&on_delete=cascade",
        ),
    ] {
        let changed = olga
            .patch(
                &site,
                &format!("/w/4/a/lab/t/items/fields/{}", settings.0),
                settings.1,
            )
            .await;
        assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    olga.post(
        &site,
        "/w/4/a/lab/t/kinds/records?view=all",
        "_form=1&back=&f.name=Screws",
    )
    .await;
    for form in [
        "f.name=Hex+bolt&f.mail=ada%40example.org&f.state=Done&f.kind=%231",
        "f.name=Washer&f.state=New",
    ] {
        let made = olga
            .post(
                &site,
                "/w/4/a/lab/t/items/records?view=all",
                &format!("_form=1&back=&{form}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }

    // Back to the state of migration 6: no second search column, no
    // constraints on the columns, no table of import rows, no result of a
    // job, no count of linking records.
    let tables = scalar_text(
        &site.t,
        "SELECT string_agg(physical_name, ',') FROM meta.tbl WHERE workspace_id = 4",
    )
    .await;
    for table in tables.split(',') {
        let constraints = scalar_text(
            &site.t,
            &format!(
                "SELECT coalesce(string_agg(conname, ','), '') FROM pg_constraint \
                 WHERE conrelid = 'ws_4.{table}'::regclass AND conname ~ '_(ck|ref)$'"
            ),
        )
        .await;
        for constraint in constraints.split(',').filter(|c| !c.is_empty()) {
            site.t
                .owner_sql(&format!(
                    "ALTER TABLE ws_4.{table} DROP CONSTRAINT {constraint}"
                ))
                .await;
        }
        site.t
            .owner_sql(&format!(
                "ALTER TABLE ws_4.{table} DROP COLUMN search_text, DROP COLUMN pos"
            ))
            .await;
    }
    site.t
        .owner_sql(
            "DROP FUNCTION meta.ctx_memberships(); DROP FUNCTION meta.search_ids(bigint, text, text[], integer); DROP TABLE meta.usr_identity, meta.oidc_login, meta.sso_group; ALTER TABLE meta.membership DROP COLUMN by_group; \
             DROP TABLE meta.sync_record, meta.sync_run, meta.sync; DROP FUNCTION meta.sync_schedule(); \
             DROP FUNCTION meta.connection_used(bigint, boolean, text), meta.connection_secret(bigint), meta.connection_may_call(bigint); \
             DROP TABLE meta.connection_call, meta.connection; \
             ALTER TABLE meta.organization DROP COLUMN branding, DROP COLUMN logo, DROP COLUMN logo_type; \
             DROP FUNCTION meta.shared_document(bytea); \
             DROP TABLE meta.file_share; \
             ALTER TABLE meta.document DROP COLUMN folder_id, DROP COLUMN text_content; \
             DROP TABLE meta.folder; \
             DROP TABLE meta.import_row; \
             DROP POLICY own_result ON meta.job; \
             ALTER TABLE meta.job DROP COLUMN result; \
             DROP FUNCTION meta.linking_count(bigint, bigint); \
             DROP TABLE meta.print_layout; \
             DROP TRIGGER automation_schedule ON meta.automation; \
             DROP FUNCTION meta.automation_schedule(), meta.member_addresses(bigint), meta.automation_session(bigint), meta.automation_session_end(); \
             ALTER TABLE meta.session DROP COLUMN scopes; \
             DROP POLICY auth_read ON meta.app; \
             DROP TABLE meta.inbound_call, meta.inbound_hook, meta.webhook_delivery, meta.webhook, meta.automation_run, meta.automation_principal, meta.automation_version, meta.automation, meta.public_link, meta.notification, meta.bookmark, ws_4.comment, meta.component, meta.page, meta.js_version, meta.js_draft, meta.js_module; \
             DROP TYPE meta.location; \
             DROP TABLE meta.second_factor, meta.recovery_code, meta.login_challenge; \
             ALTER TABLE meta.session DROP COLUMN user_agent, DROP COLUMN address; \
             DELETE FROM meta.schema_migration WHERE version > 6",
        )
        .await;
    // Written past the pages meanwhile, as an old installation allowed it.
    let items = scalar_text(
        &site.t,
        "SELECT t.physical_name || ' ' || f.physical_column FROM meta.tbl t JOIN meta.field f ON f.tbl_id = t.id \
         WHERE t.workspace_id = 4 AND t.internal_name = 'items' AND f.internal_name = 'mail'",
    )
    .await;
    let (items, mail) = items.split_once(' ').unwrap();
    site.t
        .owner_sql(&format!(
            "ALTER TABLE ws_4.{items} DISABLE TRIGGER USER; \
             UPDATE ws_4.{items} SET {mail} = 'no address' WHERE id = 2; \
             ALTER TABLE ws_4.{items} ENABLE TRIGGER USER"
        ))
        .await;
    let mut conn = site.t.db.owner().acquire().await.unwrap();
    let before = migrate::status(&mut conn, MIGRATIONS).await.unwrap();
    drop(conn);
    assert_eq!(
        before.pending,
        [
            7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
            29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47
        ]
    );

    // `migrate` writes a backup first, with this program, of the old database.
    let archive =
        std::env::temp_dir().join(format!("no50kyear-upgrade-{}.zip", std::process::id()));
    let written = site.files.backup(&site.t.db, 4, &archive).await;
    let _ = std::fs::remove_file(&archive);
    assert!(written.is_ok(), "{written:?}");

    // The upgrade.
    let applied = migrate::run(site.t.db.owner(), MIGRATIONS).await.unwrap();
    assert_eq!(
        applied,
        [
            7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
            29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47
        ]
    );

    // The records are there and are found, also inside a word.
    let mut reader = Browser::of(&site, "olga").await;
    let page = reader.get(&site, &format!("{VIEW}?q=olt")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(">Hex bolt<") && !page.body.contains(">Washer<"),
        "{}",
        page.body
    );
    // The columns are held to their types; the one with a value that does
    // not fit is held for what is written from now on.
    assert_eq!(
        scalar_text(
            &site.t,
            &format!(
                "SELECT string_agg(right(conname, 3) || CASE WHEN convalidated THEN '' ELSE '?' END, ' ' ORDER BY conname) \
                 FROM pg_constraint WHERE conrelid = 'ws_4.{items}'::regclass AND conname ~ '_(ck|ref)$'"
            )
        )
        .await,
        "_ck? ref ref"
    );
    let refused = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Nut&f.mail=nobody",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // Everything of today works: a new record, a sort by a label, the page
    // of an import, and a deletion that takes the linking records along.
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Nut&f.mail=nut%40example.org&f.state=New&f.kind=%231",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    for address in [
        format!("{VIEW}?sort=state"),
        format!("{VIEW}?sort=kind"),
        "/w/4/a/lab/t/items/import".to_string(),
        "/w/4/settings/database".to_string(),
    ] {
        let page = reader.get(&site, &address).await;
        assert_eq!(page.status, StatusCode::OK, "{address}: {}", page.body);
    }
    // Comments on the tables that were there (migration 20 made their policies).
    let said = olga
        .post(
            &site,
            "/w/4/a/lab/t/kinds/r/1/comments",
            "body=Before+it+goes",
        )
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let read = reader.get(&site, "/w/4/a/lab/t/kinds/r/1/comments").await;
    assert!(read.body.contains("Before it goes"), "{}", read.body);
    let gone = olga.delete(&site, "/w/4/a/lab/t/kinds/r/1?rev=1").await;
    assert!(gone.status.is_success(), "{} {}", gone.status, gone.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name, ',' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Washer"
    );
    let mut conn = site.t.db.owner().acquire().await.unwrap();
    assert!(
        migrate::status(&mut conn, MIGRATIONS)
            .await
            .unwrap()
            .up_to_date()
    );
}
