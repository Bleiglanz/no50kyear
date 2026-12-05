// SPDX-License-Identifier: MIT OR Apache-2.0

//! The structure API (plan 6.6) through the router: keys with the scope
//! `structure`, tables, fields and modules made and changed through the
//! DDL engine, destructive changes only with `confirm`, and the OpenAPI
//! document of such a key.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use serde_json::{Value, json};

const API: &str = "/api/v1/workspace/4";

async fn key(site: &Site, olga: &mut Browser, form: &str) -> Result<Browser, String> {
    let made = olga.post(site, "/w/4/settings/api-keys", form).await;
    if made.status != StatusCode::OK || !made.body.contains("id=\"nx-api-key\"") {
        return Err(made.body);
    }
    let at = made.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Ok(Browser::default().with("authorization", &format!("Bearer {secret}")))
}

async fn call(
    site: &Site,
    with: &Browser,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut sender = with.clone();
    let answer = match body {
        Some(body) => sender.json(site, method, path, &body.to_string()).await,
        None => sender.send_raw(site, method, path, None, false).await,
    };
    let read = if answer.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&answer.body).unwrap_or(Value::String(answer.body.clone()))
    };
    (answer.status, read)
}

#[tokio::test]
async fn a_key_with_the_structure_scope_builds_tables_and_fields_and_confirms_what_destroys() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, "/w/4/a/lab/t/items/fields", "name=Name&type=text")
        .await;

    // The scope is for administrator keys only.
    let refused = key(
        &site,
        &mut olga,
        "name=Half&base_role=editor&scope=structure",
    )
    .await
    .err()
    .expect("refused");
    assert!(
        refused.contains("Only a key with the role Administrator"),
        "{refused}"
    );
    let builder = key(
        &site,
        &mut olga,
        "name=Builder&base_role=admin&scope=structure",
    )
    .await
    .unwrap_or_else(|body| panic!("{body}"));
    let plain = key(&site, &mut olga, "name=Plain&base_role=admin")
        .await
        .unwrap_or_else(|body| panic!("{body}"));
    let keys = olga.get(&site, "/w/4/settings/api-keys").await;
    assert!(
        keys.body
            .contains("<span class=\"nx-tag\">structure</span>"),
        "{}",
        keys.body
    );

    // Without the scope: no.
    let tables = format!("{API}/modules/lab/tables");
    let (status, body) = call(
        &site,
        &plain,
        Method::POST,
        &tables,
        Some(json!({"name": "Orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api.scope_needed");

    // A table and its fields, each with its plan.
    let (status, body) = call(
        &site,
        &builder,
        Method::POST,
        &tables,
        Some(json!({"name": "Orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["table"], "orders");
    assert_eq!(body["plan"]["class"], "instant");
    let fields = format!("{API}/modules/lab/tables/orders/fields");
    for field in [
        json!({"name": "Total", "type": "number"}),
        json!({"name": "State", "type": "choice", "options": ["open", "done"]}),
        json!({"name": "Item", "type": "link_one", "link": {"table": "items", "reverse_name": "Orders"}}),
    ] {
        let (status, body) =
            call(&site, &builder, Method::POST, &fields, Some(field.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{field}: {body}");
    }
    let (status, body) = call(
        &site,
        &builder,
        Method::POST,
        &fields,
        Some(json!({"name": "X", "type": "nothing"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = call(
        &site,
        &builder,
        Method::POST,
        &fields,
        Some(json!({"name": "X"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    // The table works for records at once.
    let records = format!("{API}/modules/lab/tables/orders/records");
    let (status, body) = call(
        &site,
        &builder,
        Method::POST,
        &records,
        Some(json!({"fields": {"total": "5"}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Without the scope a change of what is there is refused before
    // anything is looked up; a table is found only under its own module.
    let total = format!("{fields}/total");
    let (status, body) = call(
        &site,
        &plain,
        Method::PATCH,
        &total,
        Some(json!({"name": "Sum"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(
        &site,
        &plain,
        Method::PATCH,
        &format!("{API}/modules/lab/tables/nothing"),
        Some(json!({"name": "X"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(
        &site,
        &builder,
        Method::PATCH,
        &format!("{API}/modules/elsewhere/tables/orders/fields/total"),
        Some(json!({"name": "Sum"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // A change names only what changes.
    let (status, body) = call(
        &site,
        &builder,
        Method::PATCH,
        &total,
        Some(json!({"name": "Sum"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT name || ' ' || type FROM meta.field WHERE internal_name = 'total'"
        )
        .await,
        "Sum number"
    );

    // Destructive: 409 with the plan, nothing done; then confirmed.
    let (status, body) = call(&site, &builder, Method::DELETE, &total, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["plan"]["class"], "destructive");
    assert_eq!(body["error"]["code"], "structure.confirmation_needed");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state FROM meta.field WHERE internal_name = 'total'"
        )
        .await,
        "active"
    );
    let (status, body) = call(
        &site,
        &builder,
        Method::DELETE,
        &format!("{total}?confirm=true"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(
        scalar_text(&site.t, "SELECT state FROM meta.field WHERE internal_name = 'total' OR name = 'Sum' ORDER BY id DESC LIMIT 1").await,
        "active"
    );

    // A table: renamed; to the trash only when confirmed (one with links
    // cannot go before its links are gone for good — the engine's rule).
    let orders = format!("{API}/modules/lab/tables/orders");
    let (status, body) = call(
        &site,
        &builder,
        Method::PATCH,
        &orders,
        Some(json!({"name": "Purchases"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &site,
        &builder,
        Method::DELETE,
        &format!("{orders}?confirm=true"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "table.has_links");
    let (status, _) = call(
        &site,
        &builder,
        Method::POST,
        &tables,
        Some(json!({"name": "Notes"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let notes = format!("{API}/modules/lab/tables/notes");
    let (status, body) = call(&site, &builder, Method::DELETE, &notes, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["plan"]["class"], "destructive");
    let (status, body) = call(
        &site,
        &builder,
        Method::DELETE,
        &format!("{notes}?confirm=true"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        scalar_text(&site.t, "SELECT string_agg(name || ' ' || state, ', ' ORDER BY id) FROM meta.tbl WHERE internal_name IN ('orders', 'notes')").await,
        "Purchases active, Notes trash"
    );

    // Modules and the workspace.
    let (status, body) = call(
        &site,
        &builder,
        Method::POST,
        &format!("{API}/modules"),
        Some(json!({"name": "Reports"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["module"], "reports");
    let (status, body) = call(
        &site,
        &builder,
        Method::PATCH,
        &format!("{API}/modules/reports"),
        Some(json!({"name": "Reporting"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(
        &site,
        &builder,
        Method::DELETE,
        &format!("{API}/modules/reports"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(
        &site,
        &builder,
        Method::PATCH,
        API,
        Some(json!({"name": "Lab two"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM meta.workspace WHERE id = 4").await,
        "Lab two"
    );

    // The document of each key says what it may do.
    let (_, document) = call(
        &site,
        &builder,
        Method::GET,
        &format!("{API}/openapi.json"),
        None,
    )
    .await;
    assert!(
        document["paths"][format!("{API}/modules/{{module}}/tables/{{table}}/fields")]["post"]
            .is_object(),
        "{document}"
    );
    let (_, document) = call(
        &site,
        &plain,
        Method::GET,
        &format!("{API}/openapi.json"),
        None,
    )
    .await;
    assert!(
        document["paths"][format!("{API}/modules/{{module}}/tables/{{table}}/fields")].is_null()
    );
}
