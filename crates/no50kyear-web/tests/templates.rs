// SPDX-License-Identifier: MIT OR Apache-2.0

//! Templates (plan 7.5) through the router, against PostgreSQL: the
//! starter templates that come with the binary installed with and without
//! their records, an app published as a template of the organization and
//! installed in another workspace, who sees the gallery and who removes a
//! template.
//!
//! The starter templates (`assets/templates/*.zip`) are bundles made by
//! the ignored test `make_the_starter_templates`: Inventory is the app of
//! the sample, Tasks is built here.
//!
//! Olga administers organization 1 and makes the workspaces (4, 5, …);
//! Alice administers a workspace without administering the organization;
//! Bob is an editor.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

async fn ok(answer: Answer, what: &str) -> Answer {
    assert!(
        answer.status.is_success(),
        "{what}: {} {}",
        answer.status,
        answer.body
    );
    answer
}

/// Builds the app "Tasks" in workspace `ws` through the pages, as `olga`.
async fn build_tasks(site: &Site, olga: &mut Browser, ws: i64) {
    let app = format!("/w/{ws}/a/tasks");
    ok(
        olga.post(site, &format!("/w/{ws}/apps"), "name=Tasks")
            .await,
        "app",
    )
    .await;
    ok(
        olga.patch(
            site,
            &app,
            "name=Tasks&internal_name=tasks&label_other=Aufgaben&icon=%E2%9C%85&color=blue",
        )
        .await,
        "app look",
    )
    .await;
    for (table, fields) in [
        (
            "Projects",
            &[("Name", "type=text", ""), ("Due", "type=date", "")][..],
        ),
        (
            "Tasks",
            &[
                ("Title", "type=text", ""),
                (
                    "Project",
                    "type=link_one&target=projects&reverse_name=Tasks",
                    "",
                ),
                (
                    "State",
                    "type=choice",
                    "o.0.label=To+do&o.1.label=Doing&o.2.label=Done",
                ),
                ("Due", "type=date", ""),
                ("Assignee", "type=user", ""),
                ("Notes", "type=text", ""),
            ][..],
        ),
    ] {
        let internal = table.to_lowercase();
        ok(
            olga.post(site, &format!("{app}/tables"), &format!("name={table}"))
                .await,
            table,
        )
        .await;
        for (name, new, settings) in fields {
            let path = format!("{app}/t/{internal}/fields");
            ok(
                olga.post(site, &path, &format!("name={name}&{new}")).await,
                name,
            )
            .await;
            if !settings.is_empty() {
                let field = name.to_lowercase();
                let ty = new.split('&').next().unwrap();
                ok(
                    olga.patch(
                        site,
                        &format!("{path}/{field}"),
                        &format!("name={name}&internal_name={field}&{ty}&{settings}"),
                    )
                    .await,
                    "settings",
                )
                .await;
            }
        }
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, ws)
        .await
        .unwrap();
    for (table, rows) in [
        (
            "projects",
            &[
                "f.name=Move+the+office&f.due=2026-06-30",
                "f.name=New+website&f.due=2026-09-15",
            ][..],
        ),
        (
            "tasks",
            &[
                "f.title=Find+a+moving+company&f.project=%231&f.state=Done&f.due=2026-05-04&f.notes=",
                "f.title=Pack+the+archive&f.project=%231&f.state=Doing&f.due=2026-06-20&f.notes=Boxes+in+the+basement",
                "f.title=Order+desks&f.project=%231&f.state=To+do&f.due=2026-06-10&f.notes=",
                "f.title=Write+the+texts&f.project=%232&f.state=To+do&f.due=2026-08-01&f.notes=",
            ][..],
        ),
    ] {
        for row in rows {
            ok(
                olga.post(
                    site,
                    &format!("{app}/t/{table}/records?view=all"),
                    &format!("_form=1&back=&{row}"),
                )
                .await,
                row,
            )
            .await;
        }
    }
    for (name, internal, settings) in [
        ("Board", "board", "board_by=state"),
        (
            "Calendar",
            "calendar",
            "calendar_start=due&calendar_color=state",
        ),
    ] {
        ok(
            olga.post(
                site,
                &format!("{app}/t/tasks/views"),
                &format!("from=all&name={name}"),
            )
            .await,
            name,
        )
        .await;
        ok(
            olga.put(
                site,
                &format!("{app}/t/tasks/v/{internal}"),
                &format!(
                    "name={name}&internal_name={internal}&rev=1&c.title.on=1&c.project.on=1&c.due.on=1&no_filter=1&{settings}"
                ),
            )
            .await,
            internal,
        )
        .await;
    }
}

fn template_file(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/templates/{name}.zip"))
}

#[tokio::test]
#[ignore = "writes assets/templates/*.zip; run it when the starter templates have to be made anew"]
async fn make_the_starter_templates() {
    let site = site().await;
    with_administrators(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut olga = plain.htmx(&site, None).await;
    ok(
        olga.post(&site, "/o/1/samples/inventory", "").await,
        "sample",
    )
    .await;
    let inventory = plain.get(&site, "/w/4/a/inventory/bundle?data=1").await;
    assert_eq!(inventory.status, StatusCode::OK);
    ok(
        olga.post(&site, "/o/1/workspaces", "name=Tasks&main_locale=en")
            .await,
        "workspace",
    )
    .await;
    build_tasks(&site, &mut olga, 5).await;
    let tasks = plain.get(&site, "/w/5/a/tasks/bundle?data=1").await;
    assert_eq!(tasks.status, StatusCode::OK);
    std::fs::create_dir_all(template_file("x").parent().unwrap()).unwrap();
    std::fs::write(template_file("inventory"), &inventory.bytes).unwrap();
    std::fs::write(template_file("tasks"), &tasks.bytes).unwrap();
}

async fn tables(site: &Site, ws: i64) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT coalesce(string_agg(internal_name, ',' ORDER BY internal_name), '') FROM meta.tbl WHERE workspace_id = {ws}"
        ),
    )
    .await
}

#[tokio::test]
async fn apps_are_installed_from_starter_templates_and_from_those_an_organization_publishes() {
    let site = site().await;
    with_administrators(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut olga = plain.htmx(&site, None).await;
    for name in ["One", "Two"] {
        ok(
            olga.post(
                &site,
                "/o/1/workspaces",
                &format!("name={name}&main_locale=en"),
            )
            .await,
            name,
        )
        .await;
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 5, id, CASE email WHEN 'alice@example.org' THEN 'admin' ELSE 'editor' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org'); \
             INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;

    // The workspace's page leads to the gallery; it shows both starters.
    let home = plain.get(&site, "/w/4").await;
    assert!(
        home.body.contains("href=\"/w/4/templates\""),
        "{}",
        home.body
    );
    let gallery = plain.get(&site, "/w/4/templates").await;
    assert_eq!(gallery.status, StatusCode::OK, "{}", gallery.body);
    assert!(
        gallery.body.contains("data-starter=\"inventory\"")
            && gallery.body.contains("data-starter=\"tasks\""),
        "{}",
        gallery.body
    );
    assert!(gallery.body.contains("None yet."));

    // Inventory without its records, Tasks with them.
    let installed = olga
        .post(&site, "/w/4/templates/install", "starter=inventory")
        .await;
    assert_eq!(
        installed.header("hx-redirect"),
        "/w/4/a/inventory",
        "{}",
        installed.body
    );
    let installed = olga
        .post(&site, "/w/4/templates/install", "starter=tasks&records=1")
        .await;
    assert_eq!(
        installed.header("hx-redirect"),
        "/w/4/a/tasks",
        "{}",
        installed.body
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        tables(&site, 4).await,
        "categories,items,order_lines,projects,purchase_orders,stock_movements,storage_locations,suppliers,tasks"
    );
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 0);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.tasks").await, 4);
    let board = plain.get(&site, "/w/4/a/tasks/t/tasks/v/board").await;
    assert_eq!(board.status, StatusCode::OK, "{}", board.body);
    assert!(board.body.contains("id=\"nx-board\""), "{}", board.body);
    // A second time: its tables are there.
    let again = olga
        .post(&site, "/w/4/templates/install", "starter=tasks&records=1")
        .await;
    assert!(again.body.contains("already has tables"), "{}", again.body);

    // Tasks published as a template of the organization, with its records…
    let app = plain.get(&site, "/w/4/a/tasks").await;
    assert!(
        app.body.contains("action=\"/w/4/a/tasks/template\""),
        "{}",
        app.body
    );
    let refused = olga
        .post(&site, "/w/4/a/tasks/template", "name=&description=")
        .await;
    assert!(
        refused.body.contains("Give the template a name"),
        "{}",
        refused.body
    );
    let published = olga
        .post(
            &site,
            "/w/4/a/tasks/template",
            "name=Team+tasks&description=How+we+plan&data=1",
        )
        .await;
    assert_eq!(
        published.header("hx-redirect"),
        "/w/4/templates",
        "{}",
        published.body
    );
    let taken = olga
        .post(&site, "/w/4/a/tasks/template", "name=team+TASKS")
        .await;
    assert!(
        taken.body.contains("already has a template of this name"),
        "{}",
        taken.body
    );
    let id = site.t.count("SELECT id FROM meta.template").await;
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'template.published'")
            .await,
        1
    );

    // …is in the gallery of the other workspace, where Alice installs it.
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice_htmx = alice.htmx(&site, None).await;
    let theirs = alice.get(&site, "/w/5/templates").await;
    assert!(
        theirs.body.contains("Team tasks")
            && theirs.body.contains("How we plan")
            && theirs.body.contains("published by olga"),
        "{}",
        theirs.body
    );
    // Not hers to remove: she does not administer the organization.
    assert!(
        !theirs
            .body
            .contains(&format!("hx-delete=\"/w/5/templates/{id}\""))
    );
    let installed = alice_htmx
        .post(
            &site,
            "/w/5/templates/install",
            &format!("template={id}&records=1"),
        )
        .await;
    assert_eq!(
        installed.header("hx-redirect"),
        "/w/5/a/tasks",
        "{}",
        installed.body
    );
    assert_eq!(site.t.count("SELECT count(*) FROM ws_5_v.tasks").await, 4);
    let forbidden = alice_htmx
        .delete(&site, &format!("/w/5/templates/{id}"))
        .await;
    assert_eq!(
        forbidden.status,
        StatusCode::FORBIDDEN,
        "{}",
        forbidden.body
    );

    // An editor has no gallery, and installs nothing.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        bob.get(&site, "/w/4/templates").await.status,
        StatusCode::FORBIDDEN
    );
    let mut bob_htmx = bob.htmx(&site, None).await;
    assert_eq!(
        bob_htmx
            .post(&site, "/w/4/templates/install", "starter=inventory")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    // Nobody reaches a template through a workspace of another organization.
    site.t
        .owner_sql("INSERT INTO meta.organization (name) VALUES ('Other')")
        .await;
    let other_org = site.t.count("SELECT max(id) FROM meta.organization").await;
    site.t
        .owner_sql(&format!(
            "INSERT INTO meta.organization_member SELECT {other_org}, id, true FROM meta.usr WHERE email = 'olga@example.org'"
        ))
        .await;
    ok(
        olga.post(
            &site,
            &format!("/o/{other_org}/workspaces"),
            "name=Elsewhere&main_locale=en",
        )
        .await,
        "elsewhere",
    )
    .await;
    let elsewhere = site.t.count("SELECT max(id) FROM meta.workspace").await;
    let outside = olga
        .post(
            &site,
            &format!("/w/{elsewhere}/templates/install"),
            &format!("template={id}"),
        )
        .await;
    assert!(
        outside.body.contains("There is no such template."),
        "{}",
        outside.body
    );

    // Olga administers the organization: she removes it.
    let removed = olga.delete(&site, &format!("/w/5/templates/{id}")).await;
    assert_eq!(
        removed.header("hx-redirect"),
        "/w/5/templates",
        "{}",
        removed.body
    );
    assert_eq!(site.t.count("SELECT count(*) FROM meta.template").await, 0);
    // What was installed from it stays.
    assert_eq!(site.t.count("SELECT count(*) FROM ws_5_v.tasks").await, 4);
}
