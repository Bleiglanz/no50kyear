// SPDX-License-Identifier: MIT OR Apache-2.0

//! The read-only login to the database of a workspace, through the
//! router and then for real: the test connects to PostgreSQL as the login
//! that the page made, and tries what it may and may not do.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Carol no member.

mod common;

use axum::http::StatusCode;
use common::*;
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection, Executor};
use std::str::FromStr;

const PAGE: &str = "/w/4/settings/database";

/// The password a page shows.
fn password(body: &str) -> String {
    let at = body
        .find("id=\"nx-database-password\"")
        .unwrap_or_else(|| panic!("no password: {body}"));
    let rest = &body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    rest[from..from + rest[from..].find("</code>").unwrap()].to_string()
}

async fn login(site: &Site, role: &str, password: &str) -> Result<sqlx::PgConnection, sqlx::Error> {
    PgConnectOptions::from_str(&std::env::var("DATABASE_URL").unwrap())
        .unwrap()
        .username(role)
        .password(password)
        .database(&site.t.name)
        .connect()
        .await
}

async fn text(conn: &mut sqlx::PgConnection, sql: &'static str) -> Result<String, sqlx::Error> {
    sqlx::query_scalar(sql).fetch_one(conn).await
}

#[tokio::test]
async fn an_administrator_makes_a_login_that_reads_the_whole_workspace_and_nothing_else() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga_browser = Browser::of(&site, "olga").await;
    let mut olga = olga_browser.htmx(&site, None).await;
    for name in ["Lab", "Other"] {
        olga.post(
            &site,
            "/o/1/workspaces",
            &format!("name={name}&main_locale=en"),
        )
        .await;
    }
    for ws in [4, 5] {
        olga.post(&site, &format!("/w/{ws}/apps"), "name=Lab").await;
        olga.post(&site, &format!("/w/{ws}/a/lab/tables"), "name=Items")
            .await;
        olga.post(
            &site,
            &format!("/w/{ws}/a/lab/t/items/fields"),
            "name=Name&type=text",
        )
        .await;
        olga.post(
            &site,
            &format!("/w/{ws}/a/lab/t/items/records?view=all"),
            &format!("_form=1&back=&f.name=Bolt+of+{ws}"),
        )
        .await;
    }
    // In workspace 4 nobody but administrators reads the items.
    let rules = olga.put(&site, "/w/4/a/lab/t/items/rules", "").await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    let role = format!("{}_ro_4", site.t.name);

    // An installation whose owner role may not create roles says what is missing.
    site.t
        .superuser_sql("ALTER ROLE no50kyear_owner NOCREATEROLE")
        .await;
    let page = olga_browser.get(&site, PAGE).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("id=\"nx-database-warning\"")
            && page.body.contains("id=\"nx-database-not-possible\"")
            && page.body.contains("ALTER ROLE no50kyear_owner CREATEROLE;")
            && !page.body.contains("Make the login"),
        "{}",
        page.body
    );
    let refused = olga.post(&site, PAGE, "").await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    site.t
        .superuser_sql("ALTER ROLE no50kyear_owner CREATEROLE")
        .await;

    // Only administrators of the workspace come here.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(alice.get(&site, PAGE).await.status, StatusCode::FORBIDDEN);
    let mut as_alice = alice.htmx(&site, None).await;
    assert_eq!(
        as_alice.post(&site, PAGE, "").await.status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, PAGE).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM pg_roles WHERE rolname = '{role}'"
            ))
            .await,
        0
    );

    // Made: the page names the login and shows its password, once.
    let page = olga_browser.get(&site, PAGE).await;
    assert!(
        page.body.contains("Make the login") && page.body.contains("has no such login"),
        "{}",
        page.body
    );
    let made = olga.post(&site, PAGE, "").await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let first = password(&made.body);
    assert!(
        made.body.contains(&format!("<code>{role}</code>"))
            && made.body.contains("<code>ws_4_v</code>"),
        "{}",
        made.body
    );
    let again = olga_browser.get(&site, PAGE).await;
    assert!(
        !again.body.contains(&first) && again.body.contains("Give it a new password"),
        "{}",
        again.body
    );

    // The login reads every record of its workspace, past the rules …
    let mut conn = login(&site, &role, &first)
        .await
        .expect("the login connects");
    assert_eq!(
        text(&mut conn, "SELECT string_agg(name, ',') FROM ws_4_v.items")
            .await
            .unwrap(),
        "Bolt of 4"
    );
    // … and nothing else: not another workspace, not the catalog, not the people.
    for sql in [
        "SELECT string_agg(name, ',') FROM ws_5_v.items",
        "SELECT name FROM meta.workspace LIMIT 1",
        "SELECT email FROM meta.usr LIMIT 1",
        "SELECT token_hash::text FROM meta.session LIMIT 1",
    ] {
        assert!(text(&mut conn, sql).await.is_err(), "{sql}");
    }
    // It writes nothing — also when it says that it wants to.
    let table = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4",
    )
    .await;
    for sql in [
        format!("UPDATE ws_4.{table} SET rev = rev + 1"),
        format!("DELETE FROM ws_4.{table}"),
        "CREATE TABLE ws_4.mine (a int)".to_string(),
        "CREATE TABLE public.mine (a int)".to_string(),
    ] {
        assert!(
            conn.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())))
                .await
                .is_err(),
            "{sql}"
        );
        let insisting = format!("BEGIN READ WRITE; {sql}; COMMIT");
        assert!(
            conn.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(insisting)))
                .await
                .is_err(),
            "read write: {sql}"
        );
        conn.execute("ROLLBACK").await.ok();
    }
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 1);

    // What is made later is read as well: a new field makes the view anew.
    let field = olga
        .post(&site, "/w/4/a/lab/t/items/fields", "name=Stock&type=number")
        .await;
    assert!(field.status.is_success(), "{}", field.body);
    olga.post(&site, "/w/4/a/lab/tables", "name=Kinds").await;
    assert_eq!(
        text(
            &mut conn,
            "SELECT count(stock)::text || (SELECT count(*) FROM ws_4_v.kinds)::text FROM ws_4_v.items"
        )
        .await
        .unwrap(),
        "00"
    );
    conn.close().await.ok();

    // A new password: the old one is of no use any more.
    let renewed = olga.post(&site, PAGE, "").await;
    let second = password(&renewed.body);
    assert_ne!(first, second);
    assert!(login(&site, &role, &first).await.is_err());
    let mut conn = login(&site, &role, &second)
        .await
        .expect("the new password");
    assert_eq!(
        text(&mut conn, "SELECT current_user::text").await.unwrap(),
        role
    );
    conn.close().await.ok();

    // Removed: nobody connects with it.
    let removed = olga.delete(&site, PAGE).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert!(login(&site, &role, &second).await.is_err());
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM pg_roles WHERE rolname = '{role}'"
            ))
            .await,
        0
    );
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(action, ',' ORDER BY id) FROM meta.audit_log WHERE action LIKE 'workspace.database_login%'"
        )
        .await,
        "workspace.database_login_made,workspace.database_login_renewed,workspace.database_login_removed"
    );

    // A workspace that goes takes its login along.
    let made = olga.post(&site, PAGE, "").await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let session = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&session.token).await.unwrap().unwrap();
    no50kyear_ddl::structure::archive_workspace(&site.t.db, &who, 4, true)
        .await
        .unwrap();
    no50kyear_ddl::structure::delete_workspace(&site.t.db, &who, 4, "lab")
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM pg_roles WHERE rolname = '{role}'"
            ))
            .await,
        0
    );
}
