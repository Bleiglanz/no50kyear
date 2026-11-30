// SPDX-License-Identifier: MIT OR Apache-2.0

//! Custom components (plan 7.3) through the router, against PostgreSQL: an
//! administrator writes one with its template, CSS and props, publishes
//! it, and puts it on a page and into a form; members get the parts of a
//! trusted one and the frame of a sandboxed one — each only its own way —
//! and a stranger nothing. A backup takes the parts along.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor; Carol is not a member.

mod common;

use axum::http::StatusCode;
use axum::http::header::CONTENT_SECURITY_POLICY;
use common::*;

const APP: &str = "/w/4/a/lab";
const TABLE: &str = "/w/4/a/lab/t/items";
const NX: &str = "/_nx/w/4/a/lab";
const PAGE: &str = "/w/4/a/lab/pages/board";

/// A form body's value.
fn enc(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(site, &format!("{TABLE}/fields"), "name=Name&type=text")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    olga.post(
        site,
        &format!("{TABLE}/records?view=all"),
        "_form=1&back=&f.name=Bolt",
    )
    .await;
    olga
}

const TEMPLATE: &str = "<b class=\"x\" data-out>hi</b>";
const STYLE: &str = ".x { color: red; }";
const SOURCE: &str = "export default async function (ctx) { ctx.root.querySelector('[data-out]').textContent = ctx.props.label; }";

async fn component(site: &Site, olga: &mut Browser, name: &str, sandboxed: bool) {
    let made = olga
        .post(
            site,
            &format!("{APP}/scripts"),
            &format!("name={name}&kind=component"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let internal = name.to_lowercase();
    let published = olga
        .post(
            site,
            &format!("{APP}/scripts/{internal}/publish"),
            &format!(
                "name={name}&internal_name={internal}&rev=1&source={}&template={}&style={}&props=label%0Atone{}",
                enc(SOURCE),
                enc(TEMPLATE),
                enc(STYLE),
                if sandboxed { "&sandboxed=1" } else { "" }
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

#[tokio::test]
async fn a_component_is_written_with_its_parts_and_shown_on_pages_and_in_forms() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;

    // A new component starts from its template, with its other parts.
    let made = olga
        .post(
            &site,
            &format!("{APP}/scripts"),
            "name=Badge&kind=component",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(made.header("hx-redirect"), "/w/4/a/lab/scripts/badge");
    let editor = plain.get(&site, &format!("{APP}/scripts/badge")).await;
    assert!(
        editor.body.contains("@param {nx.ComponentContext} ctx"),
        "{}",
        editor.body
    );
    assert!(editor.body.contains("name=\"template\""), "{}", editor.body);
    assert!(
        editor.body.contains("name=\"sandboxed\""),
        "{}",
        editor.body
    );
    assert!(
        editor.body.contains("&lt;p class=&quot;box&quot;&gt;"),
        "{}",
        editor.body
    );
    // Props are names, each once.
    for (props, says) in [
        ("Bad%20name", "cannot be the name of a prop"),
        ("a%0Aa", "each once"),
    ] {
        let refused = olga
            .put(
                &site,
                &format!("{APP}/scripts/badge"),
                &format!("name=Badge&rev=1&source=x&props={props}"),
            )
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{props}");
        assert!(refused.body.contains(says), "{props}: {}", refused.body);
    }

    // Nothing is shown before it is published.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(
        alice
            .get(&site, &format!("{NX}/components/badge.json"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let published = olga
        .post(
            &site,
            &format!("{APP}/scripts/badge/publish"),
            &format!(
                "name=Badge&internal_name=badge&rev=1&source={}&template={}&style={}&props=label%0Atone",
                enc(SOURCE),
                enc(TEMPLATE),
                enc(STYLE)
            ),
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
    let version = plain
        .get(&site, &format!("{APP}/scripts/badge/versions/1"))
        .await;
    assert!(version.body.contains("Template (HTML)"), "{}", version.body);
    assert!(version.body.contains("label, tone"), "{}", version.body);

    // A member gets the parts of the version that runs, and its module.
    let parts = alice
        .get(&site, &format!("{NX}/components/badge.json?v=1"))
        .await;
    assert_eq!(parts.status, StatusCode::OK, "{}", parts.body);
    let json: serde_json::Value = serde_json::from_str(&parts.body).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "module": "/_nx/w/4/a/lab/scripts/badge.js?v=1",
            "template": TEMPLATE,
            "style": STYLE,
        })
    );
    let module = alice
        .get(&site, &format!("{NX}/scripts/badge.js?v=1"))
        .await;
    assert_eq!(module.status, StatusCode::OK);
    assert_eq!(module.body, SOURCE);
    // A trusted component has no frame; a stranger gets nothing.
    assert_eq!(
        alice
            .get(&site, &format!("{NX}/components/badge/frame"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{NX}/components/badge.json"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // On a page: a component of the kind custom, with values of its props.
    olga.post(&site, &format!("{APP}/pages"), "name=Board")
        .await;
    let canvas = olga
        .post(&site, &format!("{PAGE}/components"), "kind=custom")
        .await;
    assert_eq!(canvas.status, StatusCode::OK, "{}", canvas.body);
    let id = site
        .t
        .count("SELECT max(id) FROM meta.component WHERE kind = 'custom'")
        .await;
    let settings = olga.get(&site, &format!("{PAGE}/c/{id}/settings")).await;
    assert!(
        settings
            .body
            .contains("<option value=\"badge\">Badge</option>"),
        "{}",
        settings.body
    );
    for (wrong, says) in [
        ("script=nothing", "Choose a custom component of this app."),
        ("script=badge&prop.Bad%20name=x", "Props have names"),
    ] {
        let refused = olga
            .put(&site, &format!("{PAGE}/c/{id}"), &format!("rev=1&{wrong}"))
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{wrong}");
        assert!(refused.body.contains(says), "{wrong}: {}", refused.body);
    }
    let saved = olga
        .put(
            &site,
            &format!("{PAGE}/c/{id}"),
            "rev=1&script=badge&prop.label=Hello&prop.tone=",
        )
        .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.component WHERE kind = 'custom' AND def @> '{\"script\": \"badge\", \"props\": {\"label\": \"Hello\"}}' AND NOT def->'props' ? 'tone'")
            .await,
        1
    );
    let settings = olga.get(&site, &format!("{PAGE}/c/{id}/settings")).await;
    assert!(
        settings.body.contains("name=\"prop.tone\""),
        "{}",
        settings.body
    );
    let page = alice.get(&site, PAGE).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(
            "<nx-component class=\"nx-custom\" data-src=\"/_nx/w/4/a/lab/components/badge.json?v=1\" data-props=\"{&quot;label&quot;:&quot;Hello&quot;}\""
        ),
        "{}",
        page.body
    );
    assert!(page.body.contains("js/components."), "{}", page.body);

    // In a form: across the section, with the table and the record.
    let layout = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=component&t.0.s.0.i.1.script=badge&t.0.s.0.i.1.p.label=In+the+form&t.0.s.0.i.1.p.tone=";
    let saved = olga
        .put(&site, &format!("{TABLE}/forms/default"), layout)
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let designer = plain.get(&site, &format!("{TABLE}/forms/default")).await;
    assert!(
        designer
            .body
            .contains("name=\"t.0.s.0.i.1.p.label\" value=\"In the form\""),
        "{}",
        designer.body
    );
    assert!(
        designer.body.contains("value=\"component:badge\""),
        "{}",
        designer.body
    );
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body.contains(
            "data-props=\"{&quot;label&quot;:&quot;In the form&quot;}\" data-table=\"items\" data-record=\"1\""
        ),
        "{}",
        form.body
    );
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/forms/default"),
            &layout.replace("i.1.script=badge", "i.1.script=Not+a+name"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("A custom component needs its name"),
        "{}",
        refused.body
    );

    // A component that is gone says so where it was.
    olga.delete(&site, &format!("{APP}/scripts/badge")).await;
    let page = alice.get(&site, PAGE).await;
    assert!(
        page.body
            .contains("This custom component is not there or not published."),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn a_sandboxed_component_runs_only_in_a_frame_of_its_own() {
    let site = site().await;
    let mut olga = lab(&site).await;
    component(&site, &mut olga, "Outside", true).await;
    olga.post(&site, &format!("{APP}/pages"), "name=Board")
        .await;
    olga.post(&site, &format!("{PAGE}/components"), "kind=custom")
        .await;
    let id = site
        .t
        .count("SELECT max(id) FROM meta.component WHERE kind = 'custom'")
        .await;
    let saved = olga
        .put(
            &site,
            &format!("{PAGE}/c/{id}"),
            "rev=1&script=outside&prop.label=Hi",
        )
        .await;
    assert!(saved.status.is_success(), "{}", saved.body);

    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, PAGE).await;
    assert!(
        page.body.contains(
            "<iframe class=\"nx-custom-frame\" sandbox=\"allow-scripts\" title=\"Outside\" src=\"/_nx/w/4/a/lab/components/outside/frame?v=1\" data-props=\"{&quot;label&quot;:&quot;Hi&quot;}\">"
        ),
        "{}",
        page.body
    );
    // Its frame: an origin of its own without the network, the component's
    // parts, its module as text for the bridge.
    let frame = alice
        .get(&site, &format!("{NX}/components/outside/frame?v=1"))
        .await;
    assert_eq!(frame.status, StatusCode::OK, "{}", frame.body);
    let policy = frame.header(CONTENT_SECURITY_POLICY).to_string();
    assert!(policy.starts_with("sandbox allow-scripts;"), "{policy}");
    assert!(policy.contains("connect-src 'none'"), "{policy}");
    assert!(!policy.contains("allow-same-origin"), "{policy}");
    assert_eq!(frame.header("referrer-policy"), "no-referrer");
    assert!(frame.body.contains(TEMPLATE), "{}", frame.body);
    assert!(
        frame.body.contains("<style>.x { color: red; }</style>"),
        "{}",
        frame.body
    );
    assert!(frame.body.contains("js/sandbox."), "{}", frame.body);
    assert!(
        frame.body.contains("data-source=\"export default async function (ctx) { ctx.root.querySelector('[data-out]').textContent = ctx.props.label; }\""),
        "{}",
        frame.body
    );
    // Never in the page: neither its parts nor its module.
    for path in ["components/outside.json?v=1", "scripts/outside.js?v=1"] {
        assert_eq!(
            alice.get(&site, &format!("{NX}/{path}")).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{NX}/components/outside/frame"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A backup takes the parts along, and the restore runs the same.
    let dir = std::env::temp_dir().join(format!("no50kyear-components-{}", site.t.name));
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
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(restored.loaded.workspace, 5);
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.js_version v JOIN meta.js_draft d USING (module_id) \
                 WHERE v.workspace_id = 5 AND v.sandboxed AND d.sandboxed AND v.props = '{{label,tone}}' \
                 AND v.template = '{}' AND d.style = '{}'",
                TEMPLATE.replace('\'', "''"),
                STYLE
            ))
            .await,
        1
    );
    let page = olga.get(&site, "/w/5/a/lab/pages/board").await;
    assert!(
        page.body
            .contains("/_nx/w/5/a/lab/components/outside/frame?v=1"),
        "{}",
        page.body
    );
}
