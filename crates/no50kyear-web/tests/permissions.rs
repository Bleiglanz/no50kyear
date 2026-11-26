// SPDX-License-Identifier: MIT OR Apache-2.0

//! Permissions through the router, against PostgreSQL: the rules of a table
//! made on their page with the builder, who may read and write a field,
//! who sees an app — and then every way a record can be reached, tried as
//! viewer, editor and administrator.
//!
//! The workspace (id 4, app `lab`, table `tasks`) is created through the
//! pages by Olga, its administrator. Alice is editor, Bob viewer.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/tasks";
const VIEW: &str = "/w/4/a/lab/t/tasks/v/all";
const RULES: &str = "/w/4/a/lab/t/tasks/rules";
const RECORDS: &str = "/w/4/a/lab/t/tasks/records?view=all";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

async fn user(site: &Site, who: &str) -> String {
    scalar_text(
        &site.t,
        &format!("SELECT id::text FROM meta.usr WHERE email = '{who}@example.org'"),
    )
    .await
}

/// Olga's browser, sending like htmx. Tasks: title, owner (a user), secret.
/// Two tasks of Alice, two of Bob.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    like_htmx
        .post(site, "/w/4/a/lab/tables", "name=Tasks")
        .await;
    for (name, ty) in [("Title", "text"), ("Owner", "user"), ("Secret", "text")] {
        like_htmx
            .post(
                site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&type={ty}"),
            )
            .await;
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    for (title, owner) in [
        ("a-1", "alice"),
        ("a-2", "alice"),
        ("b-1", "bob"),
        ("b-2", "bob"),
    ] {
        let owner = user(site, owner).await;
        let made = like_htmx
            .post(
                site,
                RECORDS,
                &format!("_form=1&back=&f.title={title}&f.owner={owner}&f.secret=s-{title}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    like_htmx
}

fn titles(body: &str) -> String {
    body.match_indices("<td data-f=\"title\" data-kind=\"text\"")
        .map(|(at, _)| {
            let rest = &body[at..];
            let from = rest.find('>').unwrap() + 1;
            rest[from..from + rest[from..].find('<').unwrap()].to_string()
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn set(id: i64, rev: i64, field: &str, value: &str) -> String {
    serde_json::json!({ "rows": [{ "id": id, "rev": rev, "set": { field: value } }] }).to_string()
}

#[tokio::test]
async fn rules_fields_and_apps_decide_what_each_role_reaches_by_every_way() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;

    // ---- The page of the rules: the baseline, and the policies the database holds.
    let page = plain.get(&site, &format!("{TABLE}/fields")).await;
    assert!(
        page.body.contains(
            "<a class=\"nx-rules-link\" href=\"/w/4/a/lab/t/tasks/rules\">Permissions</a>"
        )
    );
    let page = plain.get(&site, RULES).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<h1>Permissions of “Tasks”</h1>"));
    assert!(
        page.body
            .contains("<input type=\"checkbox\" name=\"roles.read.viewer\" value=\"1\" checked>")
    );
    assert!(
        page.body
            .contains("<input type=\"checkbox\" name=\"roles.edit.viewer\" value=\"1\">")
    );
    assert!(page.body.contains("<code>nx_read</code>"));
    assert!(page.body.contains("No condition: every record."));

    // ---- A condition made in the builder: the owner is the current user, or the user is an editor.
    let builder = format!(
        "{VIEW}/filter?to=rules&as=read&carry=&r.m=any&r.0.f=owner&r.0.t=is_me&r.0.v=&r.1.f=%40role&r.1.t=in&r.1.v=editor"
    );
    let form = olga.get(&site, &builder).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("<h2>Condition</h2>"), "{}", form.body);
    assert!(
        form.body
            .contains("<option value=\"is_me\" selected>is the current user</option>")
    );
    assert!(
        form.body
            .contains("<option value=\"@role\" selected>(the user's roles)</option>")
    );
    // The role is shown by its name.
    assert!(
        form.body.contains("name=\"r.1.v\" value=\"Editor\""),
        "{}",
        form.body
    );
    let applied = olga.get(&site, &format!("{builder}&do=apply")).await;
    assert_eq!(applied.status, StatusCode::NO_CONTENT, "{}", applied.body);
    let to = hx_redirect(&applied).to_string();
    assert!(to.starts_with("/w/4/a/lab/t/tasks/rules?read="), "{to}");
    let read = to.split("read=").nth(1).unwrap().to_string();
    assert_eq!(
        String::from_utf8(URL_SAFE_NO_PAD.decode(&read).unwrap()).unwrap(),
        "{\"args\":[{\"left\":{\"name\":\"owner\",\"op\":\"field\"},\"op\":\"eq\",\"right\":{\"op\":\"current_user\"}},{\"op\":\"has_role\",\"roles\":[\"editor\"]}],\"op\":\"or\"}"
    );
    // The page shows it, not saved yet; the builder opens with it again.
    let page = plain.get(&site, &to).await;
    assert!(page.body.contains(&format!(
        "<input type=\"hidden\" name=\"cond.read\" value=\"{read}\">"
    )));
    assert!(page.body.contains("data-slot=\"read\" data-set"));
    assert_eq!(
        scalar_text(&site.t, "SELECT count(*)::text FROM meta.permission_rule WHERE workspace_id = 4 AND condition IS NOT NULL").await,
        "0"
    );
    let again = olga
        .get(
            &site,
            &format!("{VIEW}/filter?to=rules&as=read&carry=&filter={read}"),
        )
        .await;
    assert!(again.body.contains("<option value=\"any\" selected>"));
    assert!(again.body.contains("<option value=\"is_me\" selected>"));
    // A condition for creating, carried through the builder beside the first.
    let second = olga
        .get(
            &site,
            &format!("{VIEW}/filter?to=rules&as=create&carry=read%3D{read}&r.m=all&r.0.f=owner&r.0.t=is_me&r.0.v=&do=apply"),
        )
        .await;
    let both = hx_redirect(&second).to_string();
    assert!(both.contains(&format!("read={read}&create=")), "{both}");
    let create = both.split("create=").nth(1).unwrap().to_string();

    // ---- Saved: what the page shows.
    let rules = format!(
        "roles.read.editor=1&roles.read.viewer=1&cond.read={read}&roles.create.editor=1&cond.create={create}\
         &roles.edit.editor=1&cond.edit=&cond.after=&roles.delete.editor=1&cond.delete="
    );
    let saved = olga.put(&site, RULES, &rules).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(hx_redirect(&saved), RULES);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(action || ':' || array_to_string(roles::text[], '+') || ':' || (condition IS NOT NULL), ' ' ORDER BY action) \
             FROM meta.permission_rule WHERE workspace_id = 4"
        )
        .await,
        "create:editor:true delete:editor:false edit:editor:false read:editor+viewer:true"
    );
    let page = plain.get(&site, RULES).await;
    assert!(
        page.body.contains("meta.ctx_user()"),
        "the policy is shown: {}",
        page.body
    );
    assert!(page.body.contains("data-slot=\"read\" data-set"));
    // What does not hold together is said in the form.
    let refused = olga.put(&site, RULES, "roles.read.boss=1").await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("One of the roles does not exist."),
        "{}",
        refused.body
    );
    let broken = URL_SAFE_NO_PAD
        .encode("{\"op\":\"is_empty\",\"arg\":{\"op\":\"field\",\"name\":\"nothing\"}}");
    let refused = olga
        .put(
            &site,
            RULES,
            &format!("roles.read.viewer=1&cond.read={broken}"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("is not valid for its fields"),
        "{}",
        refused.body
    );

    // ---- A field only editors see, and only administrators change.
    let field = format!("{TABLE}/fields/secret");
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &field).await;
    assert!(
        form.body
            .contains("<input type=\"checkbox\" name=\"read_limit\" value=\"1\">"),
        "{}",
        form.body
    );
    assert!(form.body.contains("name=\"read.viewer\""));
    let saved = olga
        .patch(
            &site,
            &field,
            "name=Secret&internal_name=secret&type=text&searchable=1&read_limit=1&read.editor=1&write_limit=1",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT readable_roles::text || writable_roles::text FROM meta.field WHERE workspace_id = 4 AND internal_name = 'secret'"
        )
        .await,
        "{editor}{}"
    );
    let form = panel.get(&site, &field).await;
    assert!(
        form.body
            .contains("<input type=\"checkbox\" name=\"read.editor\" value=\"1\" checked>")
    );
    assert!(
        form.body
            .contains("<input type=\"checkbox\" name=\"write_limit\" value=\"1\" checked>")
    );

    // ---- Bob, a viewer: his own tasks, without the secret, by every way.
    let mut bob = Browser::of(&site, "bob").await;
    let mut as_bob = bob.htmx(&site, None).await;
    let page = bob.get(&site, VIEW).await;
    assert_eq!(titles(&page.body), "b-1,b-2");
    assert!(!page.body.contains("data-f=\"secret\"") && !page.body.contains("s-b-1"));
    assert_eq!(
        titles(&as_bob.get(&site, &format!("{VIEW}/rows")).await.body),
        "b-1,b-2"
    );
    // One of his records, and one that is not his.
    let own = bob.get(&site, &format!("{TABLE}/r/3")).await;
    assert_eq!(own.status, StatusCode::OK);
    assert!(
        own.body.contains("b-1") && !own.body.contains("s-b-1") && !own.body.contains("f.secret")
    );
    for path in [
        format!("{TABLE}/r/1"),
        format!("{VIEW}/r/1"),
        format!("{TABLE}/r/1/history"),
        format!("{TABLE}/r/1/f/title"),
    ] {
        let answer = bob.get(&site, &path).await;
        assert!(
            matches!(answer.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
            "{path}: {}",
            answer.status
        );
        assert!(!answer.body.contains("a-1"), "{path}");
    }
    // The secret cannot be asked about either: filtered, sorted or grouped by.
    let by_secret = URL_SAFE_NO_PAD.encode(
        "{\"op\":\"starts_with\",\"left\":{\"op\":\"field\",\"name\":\"secret\"},\"right\":{\"op\":\"lit\",\"type\":\"text\",\"value\":\"s-b\"}}",
    );
    for query in [
        format!("filter={by_secret}"),
        "sort=secret".to_string(),
        "group=secret".to_string(),
        "field=secret&test=contains&value=s".to_string(),
    ] {
        let path = if query.starts_with("field=") {
            format!("{VIEW}/filter?{query}")
        } else {
            format!("{VIEW}?{query}")
        };
        let answer = bob.get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{path}");
        assert!(!answer.body.contains("s-b-1"));
    }
    // His history has no entry of the secret; he writes nothing.
    let history = bob.get(&site, &format!("{TABLE}/r/3/history")).await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(
        !history.body.contains("s-b-1") && !history.body.contains("Secret"),
        "{}",
        history.body
    );
    for (method, path, body) in [
        (
            Method::PATCH,
            RECORDS.to_string(),
            set(3, 1, "title", "his"),
        ),
        (
            Method::PATCH,
            RECORDS.to_string(),
            set(1, 1, "title", "not his"),
        ),
    ] {
        let answer = as_bob.json(&site, method, &path, &body).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
    }
    let made = as_bob
        .post(&site, RECORDS, "_form=1&back=&f.title=his")
        .await;
    assert_eq!(made.status, StatusCode::FORBIDDEN);
    let deleted = as_bob.delete(&site, &format!("{TABLE}/r/3?rev=1")).await;
    assert_eq!(deleted.status, StatusCode::FORBIDDEN);
    // Rules and settings are not his to see.
    assert_eq!(bob.get(&site, RULES).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        as_bob.put(&site, RULES, "roles.read.viewer=1").await.status,
        StatusCode::FORBIDDEN
    );

    // ---- Alice, an editor: every task, with the secret; she writes, but not the secret.
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let page = alice.get(&site, VIEW).await;
    assert_eq!(titles(&page.body), "a-1,a-2,b-1,b-2");
    assert!(
        page.body
            .contains("<td data-f=\"secret\" data-kind=\"text\" data-ro>s-b-1</td>"),
        "{}",
        page.body
    );
    let found = alice
        .get(&site, &format!("{VIEW}?filter={by_secret}"))
        .await;
    assert_eq!(titles(&found.body), "b-1,b-2");
    let typed = as_alice
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &set(3, 1, "title", "b-1 (seen)"),
        )
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    let secret = as_alice
        .json(&site, Method::PATCH, RECORDS, &set(3, 2, "secret", "hers"))
        .await;
    assert_eq!(secret.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        secret
            .body
            .contains("You are not allowed to change this field."),
        "{}",
        secret.body
    );
    // The form shows the secret as text, without a control.
    let form = alice.get(&site, &format!("{TABLE}/r/3")).await;
    assert!(
        form.body
            .contains("<span class=\"nx-field-value\" data-f=\"secret\">s-b-1</span>")
    );
    // She creates tasks of her own only: the create condition says so.
    let bob_id = user(&site, "bob").await;
    let for_bob = as_alice
        .post(
            &site,
            RECORDS,
            &format!("_form=1&back=&f.title=x&f.owner={bob_id}"),
        )
        .await;
    assert_eq!(for_bob.status, StatusCode::FORBIDDEN);
    assert!(
        for_bob.body.contains("would break a rule of the table"),
        "{}",
        for_bob.body
    );
    let alice_id = user(&site, "alice").await;
    let own = as_alice
        .post(
            &site,
            RECORDS,
            &format!("_form=1&back=&f.title=a-3&f.owner={alice_id}"),
        )
        .await;
    assert_eq!(own.status, StatusCode::NO_CONTENT, "{}", own.body);

    // ---- Olga, the administrator: everything, the secret too.
    let typed = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &set(1, 1, "secret", "changed"),
        )
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    assert_eq!(
        titles(&plain.get(&site, VIEW).await.body),
        "a-1,a-2,b-1 (seen),b-2,a-3"
    );

    // ---- The app is for editors only: for Bob it is not there.
    let saved = olga
        .patch(
            &site,
            "/w/4/a/lab",
            "name=Lab&internal_name=lab&access_limit=1&access.editor=1",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT access_roles::text FROM meta.app WHERE workspace_id = 4"
        )
        .await,
        "{editor}"
    );
    for path in ["/w/4/a/lab", VIEW, &format!("{TABLE}/r/3")] {
        assert_eq!(
            bob.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let home = bob.get(&site, "/w/4").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(!home.body.contains("/w/4/a/lab"));
    assert_eq!(alice.get(&site, VIEW).await.status, StatusCode::OK);
    let form = panel.get(&site, "/w/4/a/lab/settings").await;
    assert!(
        form.body
            .contains("<input type=\"checkbox\" name=\"access.editor\" value=\"1\" checked>"),
        "{}",
        form.body
    );

    // ---- A read condition without an index on a large table: the page says so.
    olga.put(
        &site,
        RULES,
        &format!("roles.read.editor=1&roles.read.viewer=1&cond.read={create}&roles.edit.editor=1"),
    )
    .await;
    let (physical, owner_column) = (
        scalar_text(&site.t, "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4").await,
        scalar_text(&site.t, "SELECT physical_column FROM meta.field WHERE workspace_id = 4 AND internal_name = 'owner'").await,
    );
    site.t
        .owner_sql(&format!(
            "WITH people AS (INSERT INTO meta.usr (kind, email, display_name, state) \
               SELECT 'person', 'p' || g || '@example.net', 'Person ' || g, 'disabled' FROM generate_series(1, 200) g RETURNING id) \
             INSERT INTO ws_4.{physical} (created_by, {owner_column}) \
             SELECT '{alice_id}', id FROM people, generate_series(1, 100); \
             ANALYZE ws_4.{physical}"
        ))
        .await;
    let page = plain.get(&site, RULES).await;
    assert!(page.body.contains("id=\"nx-rule-scan\""), "{}", page.body);
    // With an index on the field the condition compares, it does not.
    let indexed = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/owner"),
            "name=Owner&internal_name=owner&type=user&indexed=1",
        )
        .await;
    assert_eq!(indexed.status, StatusCode::NO_CONTENT, "{}", indexed.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t.owner_sql(&format!("ANALYZE ws_4.{physical}")).await;
    let page = plain.get(&site, RULES).await;
    assert!(!page.body.contains("id=\"nx-rule-scan\""), "{}", page.body);
}
