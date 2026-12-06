// SPDX-License-Identifier: MIT OR Apache-2.0

//! The MCP server of a workspace (plan 5.9 f) through the router, against
//! PostgreSQL: JSON-RPC with an API key that has the scope `mcp`, acting as
//! the key's member — what a role may not read or do, its tools do not
//! either; deleting needs `confirm`; every tool call is in the security
//! event log, without values.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const KEYS: &str = "/w/4/settings/api-keys";
const MCP: &str = "/api/v1/workspace/4/mcp";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Stock", "number"), ("Secret", "text")] {
        olga.post(
            site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    let changed = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/secret",
            "name=Secret&internal_name=secret&type=text&read_limit=1&read.editor=1",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    olga
}

async fn key(site: &Site, olga: &mut Browser, name: &str, role: &str, scopes: &str) -> Browser {
    let made = olga
        .post(site, KEYS, &format!("name={name}&base_role={role}{scopes}"))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let at = made
        .body
        .find("id=\"nx-api-key\"")
        .expect("the key is shown");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Browser::default().with("authorization", &format!("Bearer {secret}"))
}

async fn rpc(site: &Site, with: &Browser, body: Value) -> (StatusCode, Value) {
    let mut sender = with.clone();
    let answer = sender
        .json(site, Method::POST, MCP, &body.to_string())
        .await;
    let read = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    (answer.status, read)
}

async fn tool(site: &Site, with: &Browser, name: &str, arguments: Value) -> Value {
    let (status, answer) = rpc(
        site,
        with,
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["result"].clone()
}

#[tokio::test]
async fn an_assistant_works_with_the_records_of_its_key_and_every_call_is_logged() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let plain = key(&site, &mut olga, "Plain", "editor", "").await;
    let editor = key(&site, &mut olga, "Assistant", "editor", "&scope=mcp").await;
    let viewer = key(&site, &mut olga, "Reader", "viewer", "&scope=mcp").await;

    // Without the scope, without a key: nothing.
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                      "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                                 "clientInfo": {"name": "test", "version": "1"}}});
    let (status, answer) = rpc(&site, &plain, init.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "api.scope_needed");
    let (status, _) = rpc(&site, &Browser::default(), init.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The protocol: the version asked for, tools, notifications, no stream.
    let (status, answer) = rpc(&site, &editor, init).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["id"], 1);
    assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answer["result"]["serverInfo"]["name"], "no50kyear");
    let (status, _) = rpc(
        &site,
        &editor,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mut getter = editor.clone();
    assert_eq!(
        getter
            .send_raw(&site, Method::GET, MCP, None, false)
            .await
            .status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let (_, listed) = rpc(
        &site,
        &editor,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_tables",
            "describe_table",
            "search_records",
            "get_record",
            "create_record",
            "update_record",
            "delete_record"
        ]
    );
    let (_, unknown) = rpc(
        &site,
        &editor,
        json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32601);

    // The key's API description names the endpoint; another key's does not.
    let mut reader = editor.clone();
    let described = reader
        .send_raw(
            &site,
            Method::GET,
            "/api/v1/workspace/4/openapi.json",
            None,
            false,
        )
        .await;
    assert!(
        described.body.contains("/api/v1/workspace/4/mcp"),
        "{}",
        described.body
    );
    let mut reader = plain.clone();
    let described = reader
        .send_raw(
            &site,
            Method::GET,
            "/api/v1/workspace/4/openapi.json",
            None,
            false,
        )
        .await;
    assert!(!described.body.contains("/mcp"), "{}", described.body);

    // Schema discovery as the key reads it.
    let tables = tool(&site, &editor, "list_tables", json!({})).await;
    assert_eq!(tables["isError"], false, "{tables}");
    assert_eq!(
        tables["structuredContent"]["apps"][0]["tables"][0]["table"],
        "items"
    );
    let described = tool(
        &site,
        &editor,
        "describe_table",
        json!({"app": "lab", "table": "items"}),
    )
    .await;
    let fields = described["structuredContent"]["fields"].to_string();
    assert!(
        fields.contains("\"stock\"") && fields.contains("\"secret\""),
        "{fields}"
    );
    let described = tool(
        &site,
        &viewer,
        "describe_table",
        json!({"app": "lab", "table": "items"}),
    )
    .await;
    assert!(
        !described["structuredContent"]["fields"]
            .to_string()
            .contains("\"secret\""),
        "{described}"
    );
    let nowhere = tool(
        &site,
        &editor,
        "describe_table",
        json!({"app": "lab", "table": "nothing"}),
    )
    .await;
    assert_eq!(nowhere["isError"], true);

    // Create, read, search, change.
    let made = tool(
        &site,
        &editor,
        "create_record",
        json!({"app": "lab", "table": "items", "fields": {"name": "Screw", "stock": "12", "secret": "cost 3"}}),
    )
    .await;
    assert_eq!(made["isError"], false, "{made}");
    let id = made["structuredContent"]["id"].as_i64().unwrap();
    let rev = made["structuredContent"]["rev"].as_i64().unwrap();
    let found = tool(
        &site,
        &editor,
        "search_records",
        json!({"app": "lab", "table": "items", "where": {"name": "Screw"}}),
    )
    .await;
    assert_eq!(
        found["structuredContent"]["records"][0]["id"], id,
        "{found}"
    );
    let seen = tool(
        &site,
        &viewer,
        "get_record",
        json!({"app": "lab", "table": "items", "id": id}),
    )
    .await;
    assert_eq!(seen["isError"], false, "{seen}");
    assert!(
        seen["structuredContent"]["fields"].get("secret").is_none(),
        "{seen}"
    );
    let changed = tool(
        &site,
        &editor,
        "update_record",
        json!({"app": "lab", "table": "items", "id": id, "rev": rev, "fields": {"stock": "11"}}),
    )
    .await;
    assert_eq!(changed["isError"], false, "{changed}");
    // A revision that is stale is refused, with the reason as text.
    let stale = tool(
        &site,
        &editor,
        "update_record",
        json!({"app": "lab", "table": "items", "id": id, "rev": rev, "fields": {"stock": "1"}}),
    )
    .await;
    assert_eq!(stale["isError"], true, "{stale}");

    // A viewer may not write; nothing of it reaches the table.
    let refused = tool(
        &site,
        &viewer,
        "create_record",
        json!({"app": "lab", "table": "items", "fields": {"name": "Nail"}}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_1").await, 1);

    // Deleting needs confirm.
    let asked = tool(
        &site,
        &editor,
        "delete_record",
        json!({"app": "lab", "table": "items", "id": id}),
    )
    .await;
    assert_eq!(asked["isError"], true);
    assert!(
        asked["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("mcp.confirm_needed"),
        "{asked}"
    );
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_1").await, 1);
    let gone = tool(
        &site,
        &editor,
        "delete_record",
        json!({"app": "lab", "table": "items", "id": id, "confirm": true}),
    )
    .await;
    assert_eq!(gone["isError"], false, "{gone}");
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_1").await, 0);

    // Every tool call is in the security event log, done or refused, with
    // tool, table and record — no values.
    let logged = site
        .t
        .count("SELECT count(*) FROM meta.audit_log WHERE action = 'mcp.call' AND workspace_id = 4")
        .await;
    assert_eq!(logged, 12);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'mcp.call' AND detail->>'done' = 'false'")
            .await,
        4
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'mcp.call' AND (detail::text LIKE '%Screw%' OR detail::text LIKE '%cost%')")
            .await,
        0
    );
}
