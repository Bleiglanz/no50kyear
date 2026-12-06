// SPDX-License-Identifier: MIT OR Apache-2.0

//! The AI module (plan 5.9) through the router, against PostgreSQL and a
//! fake language model: off until the instance has a model and a
//! workspace administrator switches it on, limited per hour, every request
//! in the workspace's log, which only its administrators read.
//!
//! The workspace (id 4) is created through the pages by Olga; Alice is
//! editor there, Carol no member.

mod common;

use axum::http::StatusCode;
use common::*;

const SETTINGS: &str = "/w/4/settings/ai";

pub async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr \
             WHERE email = 'alice@example.org'",
        )
        .await;
    olga
}

#[tokio::test]
async fn without_a_model_the_page_says_so_and_nothing_is_asked() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let page = olga.get(&site, SETTINGS).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("has no language model"), "{}", page.body);
    let asked = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(asked.status, StatusCode::FORBIDDEN, "{}", asked.body);
    assert!(asked.body.contains("no language model"), "{}", asked.body);
}

#[tokio::test]
async fn an_administrator_switches_it_on_asks_and_reads_the_log_within_the_limit() {
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 100).await;
    let mut olga = lab(&site).await;

    // Off until switched on.
    let page = olga.get(&site, SETTINGS).await;
    assert!(page.body.contains("“test-model”"), "{}", page.body);
    assert!(!page.body.contains("id=\"nx-ai-test\""), "{}", page.body);
    let asked = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(asked.status, StatusCode::FORBIDDEN, "{}", asked.body);
    assert!(asked.body.contains("switched off"), "{}", asked.body);
    assert!(model.asked().is_empty());

    // A limit that is not a number is refused in the form.
    let wrong = olga.patch(&site, SETTINGS, "on=1&per_hour=many").await;
    assert_eq!(
        wrong.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        wrong.body
    );
    let saved = olga.patch(&site, SETTINGS, "on=1&per_hour=2").await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'workspace.ai'")
            .await,
        1
    );

    // Asked: the prompt goes to the model, the answer comes back as text.
    model.answer("Hi <b>there</b>");
    let asked = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
    assert!(
        asked.body.contains(
            "<pre class=\"nx-ai-answer\" id=\"nx-ai-answer\">Hi &lt;b&gt;there&lt;/b&gt;</pre>"
        ),
        "{}",
        asked.body
    );
    let sent = &model.asked()[0];
    assert_eq!(sent["model"], "test-model");
    assert_eq!(sent["messages"][0]["content"], "Hello");

    // A failing model: no answer, a message, a failed entry in the log.
    model.answer("!500");
    let failed = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Again")
        .await;
    assert_eq!(failed.status, StatusCode::OK, "{}", failed.body);
    assert!(failed.body.contains("no usable answer"), "{}", failed.body);

    // The hour's two requests are made.
    let busy = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Third")
        .await;
    assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS, "{}", busy.body);
    assert!(busy.body.contains("made its 2 requests"), "{}", busy.body);
    assert_eq!(model.asked().len(), 2);

    let page = olga.get(&site, SETTINGS).await;
    assert!(page.body.contains("id=\"nx-ai-log\""), "{}", page.body);
    assert!(page.body.contains("data-state=\"failed\""), "{}", page.body);
    assert!(page.body.contains("data-state=\"done\""), "{}", page.body);
    assert!(page.body.contains("olga@example.org"), "{}", page.body);

    // Only administrators see the page and the log; a stranger finds nothing.
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    let theirs = alice.get(&site, SETTINGS).await;
    assert_eq!(theirs.status, StatusCode::FORBIDDEN, "{}", theirs.body);
    let tried = alice
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(tried.status, StatusCode::FORBIDDEN, "{}", tried.body);
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    let tried = carol
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(tried.status, StatusCode::NOT_FOUND, "{}", tried.body);
    assert_eq!(
        carol.get(&site, SETTINGS).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.ai_request WHERE workspace_id = 4")
            .await,
        2
    );
}

const PROPOSED: &str = r#"Here is the design:
```json
{"tables": [{"name": "Suppliers", "fields": [
    {"name": "Name", "type": "text", "required": true},
    {"name": "Rating", "type": "choice", "options": ["A", "B"]},
    {"name": "Mood", "type": "feelings"}]}],
 "fields": [{"table": "items", "name": "Supplier", "type": "link_one", "link": {"table": "Suppliers"}}]}
```"#;

/// Claude (Q165): the Messages API with its version, the key as
/// `x-api-key`, the system prompt apart, no sampling settings; a refusal is
/// no usable answer.
#[tokio::test]
async fn claude_is_asked_through_the_messages_api() {
    let model = fake_model().await;
    let site = site_with_language_model(no50kyear_core::config::Ai {
        provider: no50kyear_core::config::AiProvider::Anthropic,
        base_url: model.url.trim_end_matches("/v1").to_string(),
        model: "claude-opus-5-5".into(),
        api_key: Some(no50kyear_core::config::Secret::new("sk-ant-test")),
        timeout_s: 10,
        max_output_tokens: 16_000,
        reasoning_effort: Some("low".into()),
        per_hour: 100,
    })
    .await;
    let mut olga = lab(&site).await;
    olga.patch(&site, SETTINGS, "on=1").await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;

    model.answer("Hi there");
    let asked = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Hello")
        .await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
    assert!(asked.body.contains(">Hi there</pre>"), "{}", asked.body);
    let sent = &model.asked()[0];
    assert_eq!(sent["model"], "claude-opus-5-5");
    assert_eq!(
        sent["messages"][0],
        serde_json::json!({"role": "user", "content": "Hello"})
    );
    assert_eq!(sent["_headers"]["anthropic-version"], "2026-10-21");
    assert_eq!(sent["_headers"]["x-api-key"], "sk-ant-test");
    assert!(sent["_headers"]["authorization"].is_null());
    assert!(sent.get("temperature").is_none() && sent.get("response_format").is_none());
    assert_eq!(sent["output_config"]["effort"], "low");
    assert_eq!(sent["max_tokens"], 16_000);
    // Not Anthropic's own address: no fallbacks asked for.
    assert!(sent.get("fallbacks").is_none());

    // A request with instructions: they are `system`, not a message.
    model.answer("{\"tables\": [], \"fields\": []}");
    olga.post(&site, "/w/4/a/lab/ai/structure", "prompt=Suppliers")
        .await;
    let sent = &model.asked()[1];
    assert!(
        sent["system"].as_str().is_some_and(|s| !s.is_empty()),
        "{sent}"
    );
    assert!(
        sent["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["role"] != "system"),
        "{sent}"
    );

    model.answer("!refuse");
    let refused = olga
        .post(&site, &format!("{SETTINGS}/test"), "prompt=Again")
        .await;
    assert!(
        refused.body.contains("no usable answer"),
        "{}",
        refused.body
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.ai_request WHERE state = 'failed' AND error LIKE '%declined%'")
            .await,
        1
    );
}

#[tokio::test]
async fn a_proposal_is_checked_shown_and_only_what_is_picked_is_made() {
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    let structure = "/w/4/a/lab/ai/structure";

    // The app page offers it once the module is on.
    assert!(
        !olga
            .get(&site, "/w/4/a/lab")
            .await
            .body
            .contains("nx-ai-propose")
    );
    olga.patch(&site, SETTINGS, "on=1").await;
    assert!(
        olga.get(&site, "/w/4/a/lab")
            .await
            .body
            .contains("nx-ai-propose")
    );
    let page = olga.get(&site, structure).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);

    // An answer that is no JSON object is no usable answer; one that is
    // an object but no proposal is refused; nothing is made.
    model.answer("I cannot help with that.");
    let refused = olga.post(&site, structure, "prompt=Suppliers").await;
    assert_eq!(
        refused.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("no usable answer"),
        "{}",
        refused.body
    );
    model.answer(r#"{"tables": "many"}"#);
    let refused = olga.post(&site, structure, "prompt=Suppliers").await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("did not answer with tables"),
        "{}",
        refused.body
    );

    // A proposal: the model was told the tables there are, the page shows
    // every item, the one the engine refuses not picked, with its reason.
    model.answer(PROPOSED);
    let shown = olga
        .post(&site, structure, "prompt=Suppliers+with+a+rating")
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    let told = &model.asked()[2]["messages"][0]["content"];
    assert!(
        told.as_str()
            .unwrap()
            .contains("Items (internal name items) (this app)"),
        "{told}"
    );
    assert!(
        shown.body.contains("id=\"nx-ai-proposal\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("data-item=\"t0\" data-ok=\"true\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("data-item=\"t0.2\" data-ok=\"false\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("no field type “feelings”"),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("data-item=\"f0\" data-ok=\"true\""),
        "{}",
        shown.body
    );
    // The check made nothing.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'suppliers'")
            .await,
        0
    );

    // Applied with the refused item picked: nothing is made.
    let proposal = serde_json::to_string(
        &no50kyear_ddl::proposal::Proposal::parse(
            no50kyear_script::ai::json_object(PROPOSED)
                .as_deref()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let form = |picks: &[&str]| {
        let mut body = format!("proposal={}", urlencoding(&proposal));
        for p in picks {
            body.push_str(&format!("&pick={}", urlencoding(p)));
        }
        body
    };
    let apply = "/w/4/a/lab/ai/structure/apply";
    let wrong = olga.post(&site, apply, &form(&["t0", "t0.2"])).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST, "{}", wrong.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'suppliers'")
            .await,
        0
    );

    // Editors may not; a stranger finds nothing.
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    assert_eq!(
        alice.post(&site, apply, &form(&["t0"])).await.status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    assert_eq!(
        carol.post(&site, apply, &form(&["t0"])).await.status,
        StatusCode::NOT_FOUND
    );

    // What is picked is made, through the engine: the table, its name
    // field, and the link from items, with its other side.
    let made = olga.post(&site, apply, &form(&["t0", "t0.0", "f0"])).await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let fields = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT string_agg(t.internal_name::text || '.' || f.internal_name::text || ':' || f.type, ' ' ORDER BY 1) \
         FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id WHERE t.workspace_id = 4 AND f.state = 'active'",
    )
    .await;
    assert!(fields.contains("suppliers.name:text"), "{fields}");
    assert!(fields.contains("items.supplier:link_one"), "{fields}");
    assert!(!fields.contains("suppliers.rating"), "{fields}");
}

#[tokio::test]
async fn with_apply_without_review_a_proposal_the_engine_takes_is_made_at_once() {
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.patch(&site, SETTINGS, "on=1&auto_apply=1").await;
    model.answer(
        r#"{"tables": [{"name": "Suppliers", "fields": [{"name": "Name", "type": "text"}]}]}"#,
    );
    let made = olga
        .post(&site, "/w/4/a/lab/ai/structure", "prompt=Suppliers")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'suppliers'")
            .await,
        1
    );
}

fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The exit criterion of 5.9 by hand, against a real model:
/// `NO50KYEAR_TEST_AI_URL=http://127.0.0.1:11434/v1 NO50KYEAR_TEST_AI_MODEL=qwen3:4b
/// NO50KYEAR_TEST_AI_REASONING_EFFORT=none cargo test -p no50kyear-web --test ai -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn with_a_real_model_a_table_is_proposed_reviewed_and_made() {
    let (Ok(url), Ok(model)) = (
        std::env::var("NO50KYEAR_TEST_AI_URL"),
        std::env::var("NO50KYEAR_TEST_AI_MODEL"),
    ) else {
        eprintln!("NO50KYEAR_TEST_AI_URL and NO50KYEAR_TEST_AI_MODEL are not set");
        return;
    };
    let site = site_with_model(&url, &model, 300, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.patch(&site, SETTINGS, "on=1").await;
    let shown = olga
        .post(
            &site,
            "/w/4/a/lab/ai/structure",
            "prompt=Suppliers+with+name%2C+e-mail+and+a+rating+from+A+to+C%3B+each+item+has+a+supplier",
        )
        .await;
    eprintln!("{}", shown.body);
    assert_eq!(shown.status, StatusCode::OK);
    let start = shown.body.find("name=\"proposal\" value=\"").unwrap() + 23;
    let end = start + shown.body[start..].find('"').unwrap();
    let proposal = shown.body[start..end]
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    let mut body = format!("proposal={}", urlencoding(&proposal));
    for at in shown.body.match_indices("name=\"pick\" value=\"") {
        let rest = &shown.body[at.0 + 19..];
        let key = &rest[..rest.find('"').unwrap()];
        let checked = rest[..rest.find('>').unwrap()].contains("checked");
        if checked {
            body.push_str(&format!("&pick={key}"));
        }
    }
    let made = olga
        .post(&site, "/w/4/a/lab/ai/structure/apply", &body)
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let fields = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT string_agg(t.internal_name::text || '.' || f.internal_name::text || ':' || f.type, ' ') \
         FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id WHERE t.workspace_id = 4 AND f.state = 'active'",
    )
    .await;
    eprintln!("made: {fields}");
}

#[tokio::test]
async fn a_sentence_becomes_conditions_in_the_builder_not_yet_applied() {
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Price", "number"), ("Bought", "date")] {
        olga.post(
            &site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    let builder = "/w/4/a/lab/t/items/v/all/filter";
    let asked = format!("{builder}/ai");

    // The builder offers it once the module is on.
    assert!(!olga.get(&site, builder).await.body.contains("nx-ai-filter"));
    olga.patch(&site, SETTINGS, "on=1").await;
    assert!(
        olga.get(&site, builder)
            .await
            .body
            .contains("id=\"nx-ai-filter\"")
    );

    model.answer(
        r#"{"any": false, "items": [
            {"field": "price", "test": "lt", "value": 12.5},
            {"any": true, "items": [
                {"field": "name", "test": "contains", "value": "screw"},
                {"field": "bought", "test": "ge", "value": "2026-11-01"}]}]}"#,
    );
    let shown = olga
        .post(
            &site,
            &asked,
            "prompt=cheap+screws+or+bought+since+November&sort=name",
        )
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    // The model was told the fields, the tests and today; nothing of records.
    let told = model.asked()[0]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(told.contains("- price \"Price\" [number]"), "{told}");
    assert!(told.contains("Today is "), "{told}");
    // The builder, holding the conditions, not applied: the view's address
    // has no filter yet, and the sort came along.
    assert!(
        shown.body.contains("id=\"nx-filter-builder\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("name=\"r.0.v\" value=\"12.5\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("<option value=\"price\" selected>"),
        "{}",
        shown.body
    );
    assert!(shown.body.contains("name=\"r.1.m\""), "{}", shown.body);
    assert!(
        shown.body.contains("name=\"r.1.0.v\" value=\"screw\""),
        "{}",
        shown.body
    );
    assert!(
        shown.body.contains("name=\"sort\" value=\"name\""),
        "{}",
        shown.body
    );
    let date = shown
        .body
        .split("name=\"r.1.1.v\" value=\"")
        .nth(1)
        .unwrap();
    assert!(
        date.starts_with("2026-11-01")
            || date.starts_with("11/1/2026")
            || date.starts_with("01.11.2026"),
        "{date}"
    );

    // Applied as a person would: the builder makes the filter itself.
    let applied = olga
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.f=price&r.0.t=lt&r.0.v=12.5&do=apply"),
        )
        .await;
    assert!(
        applied.status.is_redirection() || applied.status == StatusCode::NO_CONTENT,
        "{}",
        applied.body
    );

    // A field the view does not have, a test there is not: refused.
    model.answer(r#"{"items": [{"field": "secret_cost", "test": "eq", "value": "1"}]}"#);
    let wrong = olga.post(&site, &asked, "prompt=x").await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST, "{}", wrong.body);
    assert!(wrong.body.contains("secret_cost"), "{}", wrong.body);
    model.answer(r#"{"field": "price", "test": "around", "value": "1"}"#);
    let wrong = olga.post(&site, &asked, "prompt=x").await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST, "{}", wrong.body);

    // A stranger finds nothing, and asks nothing.
    let before = model.asked().len();
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    assert_eq!(
        carol.post(&site, &asked, "prompt=x").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(model.asked().len(), before);
}

/// The other half of the exit criterion, against a real model (see above).
#[tokio::test]
#[ignore]
async fn with_a_real_model_a_sentence_becomes_a_visible_filter() {
    let (Ok(url), Ok(model)) = (
        std::env::var("NO50KYEAR_TEST_AI_URL"),
        std::env::var("NO50KYEAR_TEST_AI_MODEL"),
    ) else {
        eprintln!("NO50KYEAR_TEST_AI_URL and NO50KYEAR_TEST_AI_MODEL are not set");
        return;
    };
    let site = site_with_model(&url, &model, 300, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Price", "number"), ("Bought", "date")] {
        olga.post(
            &site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    olga.patch(&site, SETTINGS, "on=1").await;
    let shown = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/v/all/filter/ai",
            "prompt=screws+cheaper+than+5+bought+after+1+November+2026",
        )
        .await;
    let controls: Vec<&str> = shown
        .body
        .match_indices("name=\"r.")
        .map(|(at, _)| &shown.body[at..at + shown.body[at..].find('>').unwrap()])
        .collect();
    eprintln!("{}", controls.join("\n"));
    for (at, _) in shown.body.match_indices("selected>") {
        eprintln!(
            "selected: {}",
            &shown.body[at + 9..at + 9 + shown.body[at + 9..].find('<').unwrap()]
        );
    }
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert!(shown.body.contains("id=\"nx-filter-builder\""));
}

#[tokio::test]
async fn a_script_is_written_into_its_draft_and_not_published() {
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 100).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, "/w/4/a/lab/t/items/fields", "name=Stock&type=number")
        .await;
    olga.post(&site, "/w/4/a/lab/scripts", "name=Restock&kind=button")
        .await;
    let editor = "/w/4/a/lab/scripts/restock";
    assert!(!olga.get(&site, editor).await.body.contains("nx-ai-script"));
    olga.patch(&site, SETTINGS, "on=1").await;
    let page = olga.get(&site, editor).await;
    assert!(page.body.contains("id=\"nx-ai-script\""), "{}", page.body);
    let rev = page
        .body
        .split("name=\"rev\" value=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap()
        .to_string();

    model.answer("Sure:\n```js\nexport default async function (ctx) {\n  await nx.toast('restocked');\n}\n```\nThat is all.");
    let written = olga
        .post(
            &site,
            &format!("{editor}/ai"),
            &format!("prompt=Say+restocked&rev={rev}"),
        )
        .await;
    assert_eq!(written.status, StatusCode::NO_CONTENT, "{}", written.body);
    // The model was told what nx offers this app, and the draft so far.
    let sent = &model.asked()[0]["messages"];
    let system = sent[0]["content"].as_str().unwrap();
    assert!(
        system.contains("declare namespace nx") || system.contains("namespace nx"),
        "{system}"
    );
    assert!(system.contains("stock"), "{system}");
    assert!(
        sent[1]["content"]
            .as_str()
            .unwrap()
            .contains("@param {nx.ButtonContext} ctx")
    );
    // In the draft, not published.
    let page = olga.get(&site, editor).await;
    assert!(
        page.body.contains("await nx.toast(&#39;restocked&#39;);")
            || page.body.contains("await nx.toast('restocked');"),
        "{}",
        page.body
    );
    assert!(page.body.contains("not published"), "{}", page.body);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.js_version").await,
        0
    );

    // With a revision that is stale, nothing is overwritten.
    model.answer("```js\nwrong();\n```");
    let stale = olga
        .post(
            &site,
            &format!("{editor}/ai"),
            &format!("prompt=Again&rev={rev}"),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert!(!olga.get(&site, editor).await.body.contains("wrong();"));
    assert_eq!(model.asked().len(), 1, "a stale draft is not asked about");

    // Editors may not; a stranger finds nothing.
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    assert_eq!(
        alice
            .post(&site, &format!("{editor}/ai"), "prompt=x&rev=1")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    assert_eq!(
        carol
            .post(&site, &format!("{editor}/ai"), "prompt=x&rev=1")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn nx_ai_answers_a_page_script_as_text_or_as_an_object_that_fits() {
    use axum::http::Method;
    let model = fake_model().await;
    let site = site_with_ai(&model.url, 3).await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    let ai = "/_nx/w/4/a/lab/ai";
    // Alice is an editor: page scripts run as whoever opened the page.
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;

    // Off: refused, the model is not asked.
    let off = alice
        .json(&site, Method::POST, ai, r#"{"prompt": "Hi"}"#)
        .await;
    assert_eq!(off.status, StatusCode::FORBIDDEN, "{}", off.body);
    assert!(off.body.contains("\"code\":\"ai.off\""), "{}", off.body);
    olga.patch(&site, SETTINGS, "on=1").await;

    // Text: the system message and the prompt go to the model.
    model.answer("Bonjour");
    let said = alice
        .json(
            &site,
            Method::POST,
            ai,
            r#"{"prompt": "Hello", "system": "Translate to French."}"#,
        )
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let json: serde_json::Value = serde_json::from_str(&said.body).unwrap();
    assert_eq!(json["text"], "Bonjour");
    let sent = &model.asked()[0];
    assert_eq!(sent["messages"][0]["content"], "Translate to French.");
    assert_eq!(sent["messages"][1]["content"], "Hello");
    assert!(sent.get("response_format").is_none());

    // An object: asked for JSON with the schema; one that fits comes back.
    let schema =
        r#"{"type": "object", "required": ["city"], "properties": {"city": {"type": "string"}}}"#;
    model.answer(r#"{"city": "Graz"}"#);
    let said = alice
        .json(
            &site,
            Method::POST,
            ai,
            &format!(r#"{{"prompt": "Where?", "schema": {schema}}}"#),
        )
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let json: serde_json::Value = serde_json::from_str(&said.body).unwrap();
    assert_eq!(json["value"]["city"], "Graz");
    assert_eq!(model.asked()[1]["response_format"]["type"], "json_object");
    assert!(
        model.asked()[1]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("\"required\"")
    );

    // One that does not fit is a failure; it still counts.
    model.answer(r#"{"town": "Graz"}"#);
    let unfit = alice
        .json(
            &site,
            Method::POST,
            ai,
            &format!(r#"{{"prompt": "Where?", "schema": {schema}}}"#),
        )
        .await;
    assert_eq!(
        unfit.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        unfit.body
    );
    assert!(
        unfit.body.contains("ai.object_not_fitting"),
        "{}",
        unfit.body
    );

    // The workspace's hour (3 at the instance) is used up.
    let busy = alice
        .json(&site, Method::POST, ai, r#"{"prompt": "Again"}"#)
        .await;
    assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS, "{}", busy.body);
    assert_eq!(model.asked().len(), 3);
    // Logged as Alice's, read by administrators.
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.ai_request r JOIN meta.usr u ON u.id = r.created_by \
                    WHERE r.purpose = 'nx' AND u.email = 'alice@example.org'"
            )
            .await,
        3
    );

    // Without the CSRF token, without a session, as a stranger: nothing.
    let mut plain = Browser::of(&site, "alice").await;
    assert_eq!(
        plain
            .json(&site, Method::POST, ai, r#"{"prompt": "x"}"#)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    assert_eq!(
        carol
            .json(&site, Method::POST, ai, r#"{"prompt": "x"}"#)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(model.asked().len(), 3);
}
