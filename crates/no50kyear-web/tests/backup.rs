// SPDX-License-Identifier: MIT OR Apache-2.0

//! The backup of a workspace, against PostgreSQL: a workspace built
//! through the pages — tables, a link, a many-to-many relation, options,
//! records, history, files — is written into one archive.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use std::io::Read;

/// Builds workspace 4 and gives Olga's browser, sending like htmx.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Kinds").await;
    olga.post(site, "/w/4/a/lab/t/kinds/fields", "name=Name&type=text")
        .await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items&attachments=1")
        .await;
    for (name, more) in [
        ("Name", "type=text"),
        ("Stock", "type=number"),
        ("State", "type=choice"),
        ("Kind", "type=link_one&target=kinds"),
        (
            "Tags",
            "type=link_many&target=kinds&many_to_many=1&reverse_name=Tagged",
        ),
        ("Where", "type=location"),
    ] {
        let made = olga
            .post(
                site,
                "/w/4/a/lab/t/items/fields",
                &format!("name={name}&{more}"),
            )
            .await;
        assert!(
            made.status.is_success(),
            "{name}: {} {}",
            made.status,
            made.body
        );
    }
    let options = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/state",
            "name=State&internal_name=state&type=choice&o.0.label=New&o.1.label=Done",
        )
        .await;
    assert_eq!(options.status, StatusCode::NO_CONTENT, "{}", options.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    for kind in ["Screws", "Nuts"] {
        olga.post(
            site,
            "/w/4/a/lab/t/kinds/records?view=all",
            &format!("_form=1&back=&f.name={kind}"),
        )
        .await;
    }
    // A file of the workspace, held by a record; and one nothing holds.
    for (name, content) in [("plan.txt", "the plan"), ("loose.txt", "held by nothing")] {
        let made = olga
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
        assert_eq!(made.status, StatusCode::CREATED);
    }
    let made = olga
        .post(
            site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Hex+bolt%2C+%22M8%22&f.stock=12.50&f.state=Done&f.kind=%231&f.tags=&f.tags=%231&f.tags=%232&f.attachments=1&f.where=Hall+3%2C+%22north%22&f.where.lat=48.1&f.where.lon=-11.5",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    olga.post(
        site,
        "/w/4/a/lab/t/items/records?view=all",
        "_form=1&back=&f.name=Nut&f.stock=7&f.state=New",
    )
    .await;
    let changed = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/r/2",
            "_form=1&rev=1&f.name=Nut+M6&f.stock=7&f.state=New",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    olga
}

fn names(path: &std::path::Path) -> Vec<String> {
    zip::ZipArchive::new(std::fs::File::open(path).unwrap())
        .unwrap()
        .file_names()
        .map(|name| name.unwrap().to_string())
        .collect()
}

fn text(path: &std::path::Path, name: &str) -> String {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut entry = archive
        .by_name(name)
        .unwrap_or_else(|_| panic!("no {name}"));
    let mut text = String::new();
    entry.read_to_string(&mut text).unwrap();
    text
}

#[tokio::test]
async fn a_backup_has_the_catalog_the_rows_the_history_and_the_files_of_one_workspace() {
    let site = site().await;
    lab(&site).await;
    let dir = std::env::temp_dir().join(format!("no50kyear-backup-test-{}", site.t.name));
    let path = dir.join("ws_4.zip");
    let written = site.files.backup(&site.t.db, 4, &path).await.unwrap();
    assert_eq!((written.documents, written.files), (2, 2));
    assert_eq!(written.bytes, std::fs::metadata(&path).unwrap().len());
    assert!(!dir.join("ws_4.zip.partial").exists());

    let all = names(&path);
    for expected in [
        "manifest.json",
        "catalog.json",
        "data/history.csv",
        "files/1",
        "files/2",
    ] {
        assert!(all.iter().any(|n| n == expected), "{expected}: {all:?}");
    }
    assert_eq!(text(&path, "files/1"), "the plan");

    let manifest: serde_json::Value = serde_json::from_str(&text(&path, "manifest.json")).unwrap();
    assert_eq!(manifest["format"], 1);
    assert_eq!(manifest["migration"], 43);
    assert_eq!(manifest["workspace"]["internal_name"], "lab");
    assert_eq!(manifest["workspace"]["settings"]["main_locale"], "en");
    assert_eq!(manifest["documents"], 2);
    // Both tables with their rows, as the database writes them.
    let tables = manifest["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 2);
    let items = tables
        .iter()
        .find(|t| t["columns"].as_array().unwrap().len() > 8)
        .expect("the table of items");
    assert_eq!(items["columns"][0], "id");
    let rows = text(&path, items["file"].as_str().unwrap());
    assert_eq!(rows.lines().count(), 2);
    let first = rows.lines().next().unwrap();
    assert!(first.starts_with("1,"), "{first}");
    assert!(
        first.contains("\"Hex bolt, \"\"M8\"\"\"") && first.contains(",12.50,"),
        "{first}"
    );
    // The files of the record as an array, the link as the number of its record.
    assert!(first.contains("{1}"), "{first}");
    // The many-to-many relation: its pairs.
    let junctions = manifest["junctions"].as_array().unwrap();
    assert_eq!(junctions.len(), 1);
    assert_eq!(
        text(&path, junctions[0]["file"].as_str().unwrap()),
        "1,1\n1,2\n"
    );
    // The history: every creation and the one change, in their order.
    let history = text(&path, "data/history.csv");
    assert_eq!(
        history.lines().count() as i64,
        site.t.count("SELECT count(*) FROM ws_4.history").await
    );
    assert_eq!(
        history.lines().filter(|l| l.contains(",update,")).count(),
        1
    );
    assert!(history.lines().last().unwrap().contains("Nut M6"));

    // The catalog: the rows of this workspace as they are.
    let catalog: serde_json::Value = serde_json::from_str(&text(&path, "catalog.json")).unwrap();
    for part in [
        "apps",
        "tables",
        "fields",
        "relations",
        "options",
        "rules",
        "views",
        "forms",
        "translations",
        "roles",
        "documents",
        "users",
    ] {
        assert!(catalog[part].is_array(), "{part}");
    }
    let count = |part: &str| catalog[part].as_array().unwrap().len() as i64;
    assert_eq!(count("tables"), 2);
    assert_eq!(
        count("fields"),
        site.t
            .count("SELECT count(*) FROM meta.field WHERE workspace_id = 4")
            .await
    );
    assert_eq!(count("relations"), 2);
    assert_eq!(count("options"), 2);
    assert_eq!(count("views"), 2);
    assert!(count("rules") >= 8);
    for part in ["apps", "tables", "fields", "views", "rules"] {
        assert!(
            catalog[part]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["workspace_id"] == 4),
            "{part}"
        );
    }
    // The documents, without where the store keeps them.
    let documents = catalog["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 2);
    assert!(documents.iter().all(|d| d.get("storage_key").is_none()));
    assert_eq!(documents[0]["file_name"], "plan.txt");
    // Who is named, by address — and no secret of anyone.
    assert!(
        catalog["users"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["email"] == "olga@example.org" && u["base_role"] == "admin")
    );
    let whole = format!(
        "{}{}",
        text(&path, "catalog.json"),
        text(&path, "manifest.json")
    );
    // Only the people this workspace names: Olga, who made everything. Nobody
    // else of the instance — not the members of other workspaces.
    let listed: Vec<&str> = catalog["users"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|u| u["email"].as_str())
        .collect();
    assert_eq!(listed, ["olga@example.org"]);
    for secret in [
        "password",
        "token_hash",
        "argon2",
        "alice@example.org",
        "carol@example.org",
        "root@example.org",
    ] {
        assert!(!whole.contains(secret), "{secret}");
    }
    assert_eq!(
        scalar_text(&site.t, "SELECT count(*)::text FROM meta.workspace").await,
        "4",
        "a backup changes nothing"
    );

    // A workspace that is not there: no file is left behind.
    let nothing = dir.join("none.zip");
    let e = site
        .files
        .backup(&site.t.db, 99, &nothing)
        .await
        .unwrap_err();
    assert_eq!(e.code, "workspace.not_found");
    assert!(!nothing.exists() && !dir.join("none.zip.partial").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn names_in(body: &str) -> String {
    body.match_indices("<td data-f=\"name\" data-kind=\"text\"")
        .map(|(at, _)| {
            let rest = &body[at..];
            let from = rest.find('>').unwrap() + 1;
            rest[from..from + rest[from..].find('<').unwrap()].to_string()
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[tokio::test]
async fn a_backup_is_restored_as_a_new_workspace_that_works_like_the_old_one() {
    let site = site().await;
    let mut olga = lab(&site).await;
    // A saved view, a form layout, a rule with a condition and a required field: all of it must come back.
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/views",
            "from=all&name=By+stock&sort=-stock&group=&filter=",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let laid = olga
        .put(
            &site,
            "/w/4/a/lab/t/items/forms/default",
            "t.0.label=&t.0.s.0.columns=2&t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=Title&t.0.s.0.i.0.width=2\
             &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=stock&t.0.s.0.i.1.width=1",
        )
        .await;
    assert_eq!(laid.status, StatusCode::NO_CONTENT, "{}", laid.body);
    // A print layout, for editors only.
    let printed = olga
        .post(&site, "/w/4/a/lab/t/items/prints", "name=Sheet")
        .await;
    assert_eq!(printed.status, StatusCode::NO_CONTENT, "{}", printed.body);
    let printed = olga
        .put(
            &site,
            "/w/4/a/lab/t/items/prints/sheet",
            "name=Sheet&internal_name=sheet&rev=1&roles_limit=1&roles.editor=1&p.paper=a5&b.body.0.kind=text&b.body.0.text=Item+%7Bname%7D",
        )
        .await;
    assert_eq!(printed.status, StatusCode::NO_CONTENT, "{}", printed.body);
    let required = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/fields/name",
            "name=Name&internal_name=name&type=text&required=1&searchable=1&label_other=Bezeichnung",
        )
        .await;
    assert_eq!(required.status, StatusCode::NO_CONTENT, "{}", required.body);
    // Names in the other language, of a field (above) and of a view.
    site.t
        .owner_sql(
            "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
             SELECT 4, 'view', id, 'de', 'Nach Bestand' FROM meta.view WHERE internal_name = 'by_stock'",
        )
        .await;
    let rules = olga
        .put(
            &site,
            "/w/4/a/lab/t/items/rules",
            "roles.read.editor=1&roles.read.viewer=1&roles.create.editor=1&roles.edit.editor=1",
        )
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    // A comment on a record (plan 5.6).
    let said = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/r/1/comments",
            "body=Counted+twice",
        )
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    // A page with a container that holds a view (plan 5.4), for editors only.
    for (path, form) in [
        ("/w/4/a/lab/pages", "name=Dashboard"),
        ("/w/4/a/lab/pages/dashboard/components", "kind=container"),
        ("/w/4/a/lab/pages/dashboard/components", "kind=view"),
    ] {
        let made = olga.post(&site, path, form).await;
        assert!(made.status.is_success(), "{path}: {}", made.body);
    }
    let (container, view) = (
        site.t.count("SELECT min(id) FROM meta.component").await,
        site.t.count("SELECT max(id) FROM meta.component").await,
    );
    for (path, form) in [
        (
            format!("/w/4/a/lab/pages/dashboard/c/{view}"),
            "rev=1&width=6&title=Stock&source=items/by_stock&rows=3".to_string(),
        ),
        (
            "/w/4/a/lab/pages/dashboard".to_string(),
            "rev=1&name=Dashboard&internal_name=dashboard&hidden=1&roles_limit=1&roles.editor=1"
                .to_string(),
        ),
    ] {
        let saved = olga.put(&site, &path, &form).await;
        assert_eq!(
            saved.status,
            StatusCode::NO_CONTENT,
            "{path}: {}",
            saved.body
        );
    }
    let placed = olga
        .patch(
            &site,
            &format!("/w/4/a/lab/pages/dashboard/c/{view}/place"),
            &format!("parent={container}&slot=0&index=0"),
        )
        .await;
    assert_eq!(placed.status, StatusCode::OK, "{}", placed.body);

    // An automation of the table (plan 6.1), switched off, at its second
    // version; its definition names fields by internal name.
    site.t
        .owner_sql(
            "INSERT INTO meta.automation (workspace_id, tbl_id, name, internal_name, enabled, def, version) \
             SELECT 4, id, 'Low stock', 'low_stock', false, \
                    '{\"v\": 1, \"trigger\": {\"on\": \"record\", \"events\": [\"update\"], \"fields\": [\"stock\"]}, \
                      \"actions\": [{\"do\": \"refuse\", \"message\": \"No.\"}]}', 2 \
             FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'items'; \
             INSERT INTO meta.automation_version (automation_id, workspace_id, version, name, run_as, def) \
             SELECT a.id, 4, v, 'Low stock', 'writer', a.def FROM meta.automation a, generate_series(1, 2) v \
             WHERE a.workspace_id = 4",
        )
        .await;

    // A record that was moved on a board has a place of its own.
    site.t
        .owner_sql(
            "DO $$ BEGIN EXECUTE format('UPDATE ws_4.%I SET pos = ''{\"all\": 2.5}'' WHERE id = 1', \
             (SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'items')); END $$",
        )
        .await;

    let dir = std::env::temp_dir().join(format!("no50kyear-restore-test-{}", site.t.name));
    let path = dir.join("lab.zip");
    site.files.backup(&site.t.db, 4, &path).await.unwrap();

    // Olga administers organization 1: she restores it there, under another name.
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&login.token).await.unwrap().unwrap();
    let stored = site.files.keys().await.unwrap().len();
    let restored = site
        .files
        .restore(&site.t.db, &who, &path, 1, Some("Lab copy"))
        .await
        .unwrap();
    assert_eq!(restored.loaded.workspace, 5);
    assert_eq!(
        (
            restored.loaded.tables,
            restored.loaded.records,
            restored.files
        ),
        (2, 4, 2)
    );
    assert!(restored.notes.is_empty(), "{:?}", restored.notes);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(t.object_kind || ':' || t.label, ',' ORDER BY t.object_kind) FROM meta.translation t \
             WHERE t.workspace_id = 5 AND t.locale = 'de' AND t.object_kind IN ('field', 'view') \
             AND (EXISTS (SELECT FROM meta.field f WHERE f.id = t.object_id AND f.workspace_id = 5 AND f.internal_name = 'name') \
               OR EXISTS (SELECT FROM meta.view v WHERE v.id = t.object_id AND v.workspace_id = 5 AND v.internal_name = 'by_stock'))"
        )
        .await,
        "field:Bezeichnung,view:Nach Bestand",
        "names in the other language come back with what they name"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT p.name || ':' || p.roles::text || ':' || (p.def -> 'page' ->> 'paper') || ':' || (p.def -> 'body' -> 0 ->> 'text') \
             FROM meta.print_layout p JOIN meta.tbl t ON t.id = p.tbl_id WHERE p.workspace_id = 5 AND t.internal_name = 'items'"
        )
        .await,
        "Sheet:{editor}:a5:Item {name}",
        "print layouts come back with their roles"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s %s %s %s', a.name, a.enabled, a.version, a.def -> 'trigger' -> 'fields' ->> 0, \
                    (SELECT count(*) FROM meta.automation_version v WHERE v.automation_id = a.id)) \
             FROM meta.automation a JOIN meta.tbl t ON t.id = a.tbl_id WHERE a.workspace_id = 5 AND t.internal_name = 'items'"
        )
        .await,
        "Low stock f 2 stock 2",
        "automations come back with their versions"
    );
    assert_eq!(
        restored.loaded.history as i64,
        site.t.count("SELECT count(*) FROM ws_4.history").await
    );
    assert_eq!(site.files.keys().await.unwrap().len(), stored + 2);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (xpath('/row/pos/text()', query_to_xml(format('SELECT pos ->> ''all'' AS pos FROM ws_5.%I WHERE id = 1', \
             (SELECT physical_name FROM meta.tbl WHERE workspace_id = 5 AND internal_name = 'items')), \
             false, true, '')))[1]::text"
        )
        .await,
        "2.5",
        "the place of a card comes back"
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 5)
        .await
        .unwrap();

    // The new workspace through its pages: the same records under the same numbers.
    let mut plain = Browser::of(&site, "olga").await;
    let home = plain.get(&site, "/w/5").await;
    assert_eq!(home.status, StatusCode::OK, "{}", home.body);
    assert!(home.body.contains("Lab copy"));
    let view = plain.get(&site, "/w/5/a/lab/t/items/v/all").await;
    assert_eq!(view.status, StatusCode::OK, "{}", view.body);
    assert_eq!(
        names_in(&view.body),
        "Hex bolt, \"M8\"|Nut M6".replace('"', "&quot;")
    );
    // The option by its label, the linked record by its label, both tags, the file by its name.
    assert!(view.body.contains(">Done</span>"), "{}", view.body);
    assert!(
        view.body.contains("/w/5/a/lab/t/kinds/r/1\">Screws</a>"),
        "{}",
        view.body
    );
    assert!(view.body.contains(">plan.txt</a>"));
    assert!(view.body.contains("12.50"));
    // A location, address and point.
    assert!(
        view.body
            .contains("Hall 3, &quot;north&quot; (48.1, -11.5)"),
        "{}",
        view.body
    );
    // The file is a document of the new workspace, with its content.
    let link = view
        .body
        .split("href=\"/w/5/files/")
        .nth(1)
        .expect("a link to the file");
    let link = format!("/w/5/files/{}", &link[..link.find('"').unwrap()]);
    assert_eq!(plain.get(&site, &link).await.body, "the plan");
    // The saved view, in its order; the form in its layout; the record's own history.
    // The comment, on the same record, by the same author.
    let comments = plain.get(&site, "/w/5/a/lab/t/items/r/1/comments").await;
    assert!(
        comments.body.contains("Counted twice") && comments.body.contains("olga"),
        "{}",
        comments.body
    );
    // The page, hidden and for editors, with the view in its container.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s %s', name, hidden, roles) FROM meta.page WHERE workspace_id = 5"
        )
        .await,
        "Dashboard t {editor}"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s %s %s', c.width, c.def ->> 'view', c.def ->> 'title', p.kind) \
             FROM meta.component c JOIN meta.component p ON p.id = c.parent_id WHERE c.workspace_id = 5"
        )
        .await,
        "6 by_stock Stock container"
    );
    let dashboard = plain.get(&site, "/w/5/a/lab/pages/dashboard").await;
    assert_eq!(dashboard.status, StatusCode::OK, "{}", dashboard.body);
    let by_stock = plain.get(&site, "/w/5/a/lab/t/items/v/by_stock").await;
    assert_eq!(by_stock.status, StatusCode::OK);
    assert!(names_in(&by_stock.body).starts_with("Hex bolt"));
    let form = plain.get(&site, "/w/5/a/lab/t/items/r/1").await;
    assert!(
        form.body.contains("data-columns=\"2\"") && form.body.contains("Title"),
        "{}",
        form.body
    );
    let history = plain.get(&site, "/w/5/a/lab/t/items/r/2/history").await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(
        history.body.contains("Nut M6") && history.body.contains("olga"),
        "{}",
        history.body
    );
    // Restoring wrote no history of its own.
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_5.history").await,
        site.t.count("SELECT count(*) FROM ws_4.history").await
    );
    // The search finds, the rules hold, the required field is required.
    let found = plain.get(&site, "/w/5/a/lab/t/items/v/all?q=nut").await;
    assert_eq!(names_in(&found.body), "Nut M6");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(action || ':' || array_to_string(roles::text[], '+'), ' ' ORDER BY action) \
             FROM meta.permission_rule r JOIN meta.tbl t ON t.id = r.tbl_id WHERE t.workspace_id = 5 AND t.internal_name = 'items'"
        )
        .await,
        "create:editor edit:editor read:editor+viewer"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT f.required::text FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE t.workspace_id = 5 AND t.internal_name = 'items' AND f.internal_name = 'name'"
        )
        .await,
        "true"
    );
    // A new record continues behind the old numbers; the old workspace is untouched.
    let mut as_olga = plain.htmx(&site, None).await;
    let made = as_olga
        .post(
            &site,
            "/w/5/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=New+here",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM ws_5_v.items"
        )
        .await,
        "1,2,3"
    );
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 2);
    // The many-to-many pairs came along.
    let kinds = plain.get(&site, "/w/5/a/lab/t/kinds/r/2").await;
    assert!(kinds.body.contains("Hex bolt"), "{}", kinds.body);

    // Alice administers nothing: she restores nothing, and nothing is left behind.
    let login = auth
        .login("alice@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let alice = auth.authenticate(&login.token).await.unwrap().unwrap();
    let before = site.t.count("SELECT count(*) FROM meta.workspace").await;
    assert!(
        site.files
            .restore(&site.t.db, &alice, &path, 1, None)
            .await
            .is_err()
    );
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.workspace").await,
        before
    );
    // What is no backup is said.
    let broken = dir.join("broken.zip");
    std::fs::write(&broken, b"not an archive").unwrap();
    let e = site
        .files
        .restore(&site.t.db, &who, &broken, 1, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "restore.not_a_backup");
    let e = site
        .files
        .restore(&site.t.db, &who, &dir.join("nowhere.zip"), 1, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "restore.no_such_file");
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.workspace").await,
        before
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_nightly_backup_writes_every_workspace_and_keeps_the_newest() {
    let site = site().await;
    lab(&site).await;
    // The sample workspaces have a catalog and no tables: only the lab is real.
    site.t
        .owner_sql("UPDATE meta.workspace SET state = 'archived' WHERE id <> 4")
        .await;
    let dir = std::env::temp_dir().join(format!("no50kyear-nightly-test-{}", site.t.name));
    std::fs::create_dir_all(&dir).unwrap();
    // Older backups of the workspace, and files that are none of the job's business.
    for name in [
        "ws_4-20200101T000000Z.zip",
        "ws_4-20210101T000000Z.zip",
        "ws_4-20220101T000000Z.zip",
        "ws_4-by-hand.zip",
        "ws_44-20200101T000000Z.zip",
        "notes.txt",
    ] {
        std::fs::write(dir.join(name), b"old").unwrap();
    }
    let written = site.files.backup_all(&site.t.db, &dir, 2).await.unwrap();
    assert_eq!(written, 1);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left.len(), 5, "{left:?}");
    // The newest two of workspace 4: the one of 2022 and the one just written.
    assert!(left.contains(&"ws_4-20220101T000000Z.zip".to_string()));
    assert!(
        !left.contains(&"ws_4-20200101T000000Z.zip".to_string())
            && !left.contains(&"ws_4-20210101T000000Z.zip".to_string())
    );
    for kept in [
        "ws_4-by-hand.zip",
        "ws_44-20200101T000000Z.zip",
        "notes.txt",
    ] {
        assert!(left.contains(&kept.to_string()), "{kept}: {left:?}");
    }
    let new = left
        .iter()
        .find(|n| n.starts_with("ws_4-2") && !n.starts_with("ws_4-2022"))
        .expect("the backup of tonight");
    assert!(names(&dir.join(new)).contains(&"manifest.json".to_string()));

    // A workspace that cannot be backed up is said, and the others are written all the same.
    site.t
        .owner_sql("UPDATE meta.workspace SET state = 'active' WHERE id = 1")
        .await;
    let again = dir.join("again");
    assert!(site.files.backup_all(&site.t.db, &again, 2).await.is_err());
    let done: Vec<String> = std::fs::read_dir(&again)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(done.len(), 1, "{done:?}");
    assert!(done[0].starts_with("ws_4-"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_backup_replaces_what_a_workspace_holds_and_the_workspace_stays_itself() {
    let site = site().await;
    let mut olga = lab(&site).await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;
    let dir = std::env::temp_dir().join(format!("no50kyear-replace-test-{}", site.t.name));
    let path = dir.join("lab.zip");
    site.files.backup(&site.t.db, 4, &path).await.unwrap();
    let state = "SELECT (SELECT count(*) FROM meta.workspace)::text || ' ' || \
                 (SELECT string_agg(internal_name, ',' ORDER BY internal_name) FROM meta.tbl WHERE workspace_id = 4) || ' ' || \
                 (SELECT count(*) FROM meta.membership WHERE workspace_id = 4)::text";
    let before = scalar_text(&site.t, state).await;
    let history = site.t.count("SELECT count(*) FROM ws_4.history").await;

    // After the backup the workspace changes: a record goes, one is renamed, a table comes.
    let gone = olga.delete(&site, "/w/4/a/lab/t/items/r/2?rev=2").await;
    assert!(gone.status.is_success(), "{} {}", gone.status, gone.body);
    olga.patch(
        &site,
        "/w/4/a/lab/t/kinds/r/1",
        "_form=1&rev=1&f.name=Changed",
    )
    .await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Extra").await;
    assert_ne!(scalar_text(&site.t, state).await, before);

    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let auth = &auth;
    let principal = |email: &'static str| async move {
        let login = auth.login(email, PASSWORD, None, None).await.unwrap();
        auth.authenticate(&login.token).await.unwrap().unwrap()
    };

    // Who does not administer the workspace replaces nothing; nor does an archive that is none.
    let bob = principal("bob@example.org").await;
    let changed = scalar_text(&site.t, state).await;
    assert!(
        site.files
            .restore_over(&site.t.db, &bob, &path, 4)
            .await
            .is_err()
    );
    let who = principal("olga@example.org").await;
    let broken = dir.join("broken.zip");
    std::fs::write(&broken, b"not a zip").unwrap();
    assert_eq!(
        site.files
            .restore_over(&site.t.db, &who, &broken, 4)
            .await
            .unwrap_err()
            .code,
        "restore.not_a_backup"
    );
    assert_eq!(scalar_text(&site.t, state).await, changed);

    let restored = site
        .files
        .restore_over(&site.t.db, &who, &path, 4)
        .await
        .unwrap();
    assert_eq!(restored.loaded.workspace, 4);
    assert_eq!((restored.loaded.tables, restored.loaded.records), (2, 4));
    assert!(restored.notes.is_empty(), "{:?}", restored.notes);
    // The same workspace, the same members, the tables of the backup, its history.
    assert_eq!(scalar_text(&site.t, state).await, before);
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4.history").await,
        history
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    // Through its pages, under the addresses it had.
    let mut plain = Browser::of(&site, "olga").await;
    let items = plain.get(&site, "/w/4/a/lab/t/items/v/all").await;
    assert_eq!(items.status, StatusCode::OK);
    assert!(items.body.contains("Nut M6"), "{}", items.body);
    let kinds = plain.get(&site, "/w/4/a/lab/t/kinds/v/all").await;
    assert!(kinds.body.contains("Screws") && !kinds.body.contains("Changed"));
    assert_eq!(
        plain.get(&site, "/w/4/a/lab/t/extra/v/all").await.status,
        StatusCode::NOT_FOUND
    );
    // Bob is the viewer he was; and the workspace can be written to.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        bob.get(&site, "/w/4/a/lab/t/items/v/all").await.status,
        StatusCode::OK
    );
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/kinds/records?view=all",
            "_form=1&back=&f.name=Washers",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    // The files in the store are those of the documents there are: the old ones are gone.
    assert_eq!(
        site.files.keys().await.unwrap().len() as i64,
        site.t
            .count("SELECT count(*) FROM meta.document WHERE workspace_id = 4")
            .await
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_restore_brings_back_circles_of_links_the_trash_and_a_history_that_names_what_is_here() {
    let site = site().await;
    let mut olga = lab(&site).await;
    // Items link to kinds already; now kinds link to items too.
    let circle = olga
        .post(
            &site,
            "/w/4/a/lab/t/kinds/fields",
            "name=Main&type=link_one&target=items",
        )
        .await;
    assert!(circle.status.is_success(), "{}", circle.body);
    // A field and a link that go into the trash with their values, and a table.
    for more in [
        "name=Old&type=text",
        "name=Spare&type=link_one&target=kinds",
    ] {
        let made = olga.post(&site, "/w/4/a/lab/t/items/fields", more).await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    olga.post(&site, "/w/4/a/lab/tables", "name=Bin").await;
    olga.post(&site, "/w/4/a/lab/t/bin/fields", "name=Name&type=text")
        .await;
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let main = olga
        .patch(
            &site,
            "/w/4/a/lab/t/kinds/r/1",
            "_form=1&rev=1&f.name=Screws&f.main=%231",
        )
        .await;
    assert_eq!(main.status, StatusCode::NO_CONTENT, "{}", main.body);
    let old = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/r/2",
            "_form=1&rev=2&f.name=Nut+M6&f.stock=7&f.state=New&f.old=kept&f.spare=%232",
        )
        .await;
    assert_eq!(old.status, StatusCode::NO_CONTENT, "{}", old.body);
    let binned = olga
        .post(
            &site,
            "/w/4/a/lab/t/bin/records?view=all",
            "_form=1&back=&f.name=Thrown+away",
        )
        .await;
    assert_eq!(binned.status, StatusCode::NO_CONTENT, "{}", binned.body);
    for path in [
        "/w/4/a/lab/t/items/fields/old?confirm=1",
        "/w/4/a/lab/t/items/fields/spare?confirm=1",
        "/w/4/a/lab/t/bin?confirm=1",
    ] {
        let gone = olga.delete(&site, path).await;
        assert!(gone.status.is_success(), "{path}: {}", gone.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    let dir = std::env::temp_dir().join(format!("no50kyear-gaps-test-{}", site.t.name));
    let path = dir.join("lab.zip");
    site.files.backup(&site.t.db, 4, &path).await.unwrap();
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&login.token).await.unwrap().unwrap();
    let restored = site
        .files
        .restore(&site.t.db, &who, &path, 1, Some("Lab copy"))
        .await
        .unwrap();
    assert_eq!((restored.loaded.tables, restored.loaded.records), (3, 5));
    no50kyear_ddl::followup::run_pending(&site.t.db, 5)
        .await
        .unwrap();

    // The circle: each table shows its link to the other.
    let mut plain = Browser::of(&site, "olga").await;
    let kinds = plain.get(&site, "/w/5/a/lab/t/kinds/v/all").await;
    assert_eq!(kinds.status, StatusCode::OK, "{}", kinds.body);
    assert!(
        kinds.body.contains("/w/5/a/lab/t/items/r/1\">Hex bolt"),
        "{}",
        kinds.body
    );
    let items = plain.get(&site, "/w/5/a/lab/t/items/v/all").await;
    assert!(
        items.body.contains("/w/5/a/lab/t/kinds/r/1\">Screws</a>"),
        "{}",
        items.body
    );
    assert!(
        !items.body.contains("kept"),
        "a field in the trash is not shown"
    );

    // The trash: the field, the link and the table are in it, with what they held
    // and the day they went.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(f.internal_name, ',' ORDER BY f.internal_name) FROM meta.field f \
             WHERE f.workspace_id = 5 AND f.state = 'trash' AND f.internal_name IN ('old', 'spare') \
             AND f.trashed_at = (SELECT o.trashed_at FROM meta.field o JOIN meta.tbl t ON t.id = o.tbl_id \
                                 WHERE o.workspace_id = 4 AND o.internal_name = f.internal_name AND t.internal_name = 'items')"
        )
        .await,
        "old,spare"
    );
    for (field, value) in [("old", "kept"), ("spare", "2")] {
        let column = scalar_text(
            &site.t,
            &format!(
                "SELECT t.physical_name || '.' || f.physical_column FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
                 WHERE f.workspace_id = 5 AND f.internal_name = '{field}' AND t.internal_name = 'items'"
            ),
        )
        .await;
        let (table, column) = column.split_once('.').unwrap();
        assert!(column.starts_with("_trash_"), "{column}");
        assert_eq!(
            scalar_text(
                &site.t,
                &format!("SELECT {column}::text FROM ws_5.{table} WHERE id = 2")
            )
            .await,
            value
        );
    }
    let bin = scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 5 AND internal_name = 'bin' AND state = 'trash'",
    )
    .await;
    assert!(bin.starts_with("_trash_"), "{bin}");
    assert_eq!(
        site.t
            .count(&format!("SELECT count(*) FROM ws_5.{bin}"))
            .await,
        1
    );
    assert_eq!(
        plain.get(&site, "/w/5/a/lab/t/bin/v/all").await.status,
        StatusCode::NOT_FOUND
    );
    // The field comes out of the trash with its value.
    let mut as_olga = plain.htmx(&site, None).await;
    let back = as_olga
        .patch(&site, "/w/5/a/lab/t/items/fields/old", "state=active")
        .await;
    assert!(back.status.is_success(), "{}", back.body);
    let items = plain.get(&site, "/w/5/a/lab/t/items/v/all").await;
    assert!(items.body.contains("kept"), "{}", items.body);

    // The history: the entry that made record 1 names the option and the file
    // by the numbers they have in the new workspace.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT o.label || ' in ' || f.workspace_id FROM ws_5.history h \
             JOIN meta.field f ON f.tbl_id = h.tbl AND f.internal_name = 'state' \
             JOIN meta.choice_option o ON o.field_id = f.id AND o.id::text = h.diff ->> f.physical_column \
             WHERE h.rec_id = 1 AND h.op = 'insert'"
        )
        .await,
        "Done in 5"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT d.file_name || ' in ' || d.workspace_id FROM ws_5.history h \
             JOIN meta.field f ON f.tbl_id = h.tbl AND f.type = 'files' \
             JOIN meta.document d ON d.id = ((h.diff ->> f.physical_column)::jsonb ->> 0)::bigint \
             WHERE h.rec_id = 1 AND h.op = 'insert'"
        )
        .await,
        "plan.txt in 5"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
