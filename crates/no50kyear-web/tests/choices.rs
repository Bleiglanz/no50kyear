// SPDX-License-Identifier: MIT OR Apache-2.0

//! Choice fields with their options, e-mail, phone and web addresses, and
//! user fields through the router, against PostgreSQL: the option editor in
//! the settings of a field, the cells of the grid, the cell editors, the
//! record form, the filter and the history.
//!
//! The workspace (id 4, app `lab`, table `items`) is created through the
//! pages by Olga, its administrator. Alice is editor and reads German, Bob
//! is viewer, Carol not a member.

mod common;

use axum::http::header::LOCATION;
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const TABLE: &str = "/w/4/a/lab/t/items";
const RECORDS: &str = "/w/4/a/lab/t/items/records?view=all";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Olga's browser, sending like htmx. The table has the one field `name`.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    like_htmx
        .post(site, "/w/4/a/lab/tables", "name=Items")
        .await;
    like_htmx
        .post(site, &format!("{TABLE}/fields"), "name=Name&type=text")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org'); \
             UPDATE meta.usr SET locale = 'de' WHERE email = 'alice@example.org'",
        )
        .await;
    like_htmx
}

/// The options of a field: `label[colour]`, `~` before an archived one, in their order.
async fn options(site: &Site, field: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT coalesce(string_agg(CASE WHEN o.archived THEN '~' ELSE '' END || o.label \
               || coalesce('[' || o.color || ']', ''), ',' ORDER BY o.position), '') \
             FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id \
             WHERE f.workspace_id = 4 AND f.internal_name = '{field}'"
        ),
    )
    .await
}

async fn option(site: &Site, label: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT id::text FROM meta.choice_option WHERE workspace_id = 4 AND label = '{label}'"
        ),
    )
    .await
}

async fn user(site: &Site, who: &str) -> String {
    scalar_text(
        &site.t,
        &format!("SELECT id::text FROM meta.usr WHERE email = '{who}@example.org'"),
    )
    .await
}

/// The records as the readable view shows them.
async fn stored(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(concat_ws('|', id, rev, name, status, tags::text, mail, phone, site, \
           (SELECT u.display_name FROM meta.usr u WHERE u.id = owner)), ' / ' ORDER BY id), '') FROM ws_4_v.items",
    )
    .await
}

/// Adds the fields of the second test: status with Open, Done and Old,
/// tags with Red, Green and Blue, mail, phone, site and owner.
async fn more_fields(site: &Site, olga: &mut Browser) {
    for (name, ty) in [
        ("Status", "choice"),
        ("Tags", "multi_choice"),
        ("Mail", "email"),
        ("Phone", "phone"),
        ("Site", "url"),
        ("Owner", "user"),
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&type={ty}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}: {}", made.body);
    }
    let saved = olga
        .patch(
            site,
            &format!("{TABLE}/fields/status"),
            "name=Status&internal_name=status&type=choice&o.0.label=Open&o.0.color=blue\
             &o.1.label=Done&o.1.color=green&o.1.t.de=Erledigt&o.2.label=Old",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let saved = olga
        .patch(
            site,
            &format!("{TABLE}/fields/tags"),
            "name=Tags&internal_name=tags&type=multi_choice&o.0.label=Red&o.1.label=Green&o.2.label=Blue",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
}

#[tokio::test]
async fn a_choice_gets_its_options_in_the_settings_of_the_field() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let settings = format!("{TABLE}/fields/status");

    // A new choice leads to its settings: it is of no use without options.
    let made = olga
        .post(&site, &format!("{TABLE}/fields"), "name=Status&type=choice")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&made), settings);
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/fields"),
            "name=Mail&type=email&back=%2Fw%2F4%2Fa%2Flab%2Ft%2Fitems%2Fv%2Fall",
        )
        .await;
    assert_eq!(hx_redirect(&made), VIEW);
    // Every type of this release can be chosen.
    let page = olga.get(&site, &format!("{TABLE}/fields?new=1")).await;
    for ty in ["choice", "multi_choice", "email", "phone", "url", "user"] {
        assert!(
            page.body.contains(&format!("<option value=\"{ty}\"")),
            "{ty}"
        );
    }
    assert!(page.body.contains(">Multiple choice</option>"));

    // The editor: no options yet, three empty rows, a column for the other language.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &settings).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("<legend>Options</legend>"));
    assert!(form.body.contains("<th>Label (Deutsch)</th>"));
    assert_eq!(
        form.body.matches("name=\"o.").count() / 6,
        3,
        "{}",
        form.body
    );
    assert!(form.body.contains("name=\"o.2.t.de\""));
    assert!(!form.body.contains("name=\"o.3.label\""));
    assert!(!form.body.contains("name=\"o.0.archived\""));

    // Two options; the numbers give the order, the second has a colour and a German label.
    let saved = olga
        .patch(
            &site,
            &settings,
            "name=Status&internal_name=status&type=choice&o.0.id=&o.0.pos=2&o.0.label=Open&o.0.t.de=&o.0.color=\
             &o.1.id=&o.1.pos=1&o.1.label=+Done+&o.1.t.de=Erledigt&o.1.color=green&o.2.id=&o.2.pos=&o.2.label=&o.2.color=",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(options(&site, "status").await, "Done[green],Open");
    let (done, open) = (option(&site, "Done").await, option(&site, "Open").await);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(locale || ':' || label, ',') FROM meta.translation WHERE object_kind = 'choice_option' AND workspace_id = 4"
        )
        .await,
        "de:Erledigt"
    );

    // The settings show them, with boxes to archive and delete, and offer them as the default.
    let form = panel.get(&site, &settings).await;
    assert!(form.body.contains(&format!(
        "<input type=\"hidden\" name=\"o.0.id\" value=\"{done}\">"
    )));
    assert!(form.body.contains("name=\"o.0.label\" value=\"Done\""));
    assert!(form.body.contains("name=\"o.0.t.de\" value=\"Erledigt\""));
    assert!(
        form.body
            .contains("<option value=\"green\" selected>Green</option>")
    );
    assert!(form.body.contains("name=\"o.1.label\" value=\"Open\""));
    assert!(form.body.contains("name=\"o.1.archived\""));
    assert!(form.body.contains("name=\"o.1.delete\""));
    assert!(form.body.contains("name=\"o.4.label\" value=\"\""));
    assert!(!form.body.contains("name=\"o.5.label\""));
    assert!(form.body.contains(&format!(
        "<select name=\"default\"><option value=\"\" selected>No default</option><option value=\"{done}\">Done</option><option value=\"{open}\">Open</option></select>"
    )), "{}", form.body);

    // A default, an archived option, a new one; the archived one is no default any more.
    let keep = |archived: &str, default: &str| {
        format!(
            "name=Status&internal_name=status&type=choice&default={default}\
             &o.0.id={done}&o.0.pos=1&o.0.label=Done&o.0.color=green&o.0.t.de=Erledigt\
             &o.1.id={open}&o.1.pos=2&o.1.label=Open{archived}&o.2.id=&o.2.label=Waiting&o.2.pos="
        )
    };
    let saved = olga.patch(&site, &settings, &keep("", &open)).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(options(&site, "status").await, "Done[green],Open,Waiting");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT default_value::text FROM meta.field WHERE workspace_id = 4 AND internal_name = 'status'"
        )
        .await,
        open
    );
    let form = panel.get(&site, &settings).await;
    assert!(
        form.body
            .contains(&format!("<option value=\"{open}\" selected>Open</option>"))
    );
    let waiting = option(&site, "Waiting").await;
    let with_waiting = |rest: &str| {
        format!(
            "{rest}&o.2.id={waiting}&o.2.label=Waiting",
            rest = rest.replace("&o.2.id=&o.2.label=Waiting&o.2.pos=", "")
        )
    };
    let refused = olga
        .patch(
            &site,
            &settings,
            &with_waiting(&keep("&o.1.archived=1", &open)),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("This is not a value of the field"));
    // What was typed is still in the form.
    assert!(
        refused
            .body
            .contains("name=\"o.1.archived\" value=\"1\" checked")
    );
    assert_eq!(options(&site, "status").await, "Done[green],Open,Waiting");

    // Two options of the same name, a label with the sign that separates options.
    for (label, message) in [
        ("done", "Two options have the same label."),
        ("A%3B+B", "An option needs a label"),
    ] {
        let refused = olga
            .patch(
                &site,
                &settings,
                &format!("{}&o.3.id=&o.3.label={label}", with_waiting(&keep("", ""))),
            )
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{label}");
        assert!(refused.body.contains(message), "{}", refused.body);
    }
    // An option that does not belong to the field.
    let refused = olga
        .patch(
            &site,
            &settings,
            "name=Status&internal_name=status&type=choice&o.0.id=999999&o.0.label=X",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("does not exist any more"));

    // Deleting: ticked rows go; an option a record holds stays, with a message.
    olga.post(&site, RECORDS, "").await;
    let record_holds = scalar_text(&site.t, "SELECT status::text FROM ws_4_v.items").await;
    assert_eq!(record_holds, open, "the default of the field");
    let delete = |which: usize| {
        format!(
            "name=Status&internal_name=status&type=choice&default={open}\
             &o.0.id={done}&o.0.label=Done&o.1.id={open}&o.1.label=Open&o.2.id={waiting}&o.2.label=Waiting&o.{which}.delete=1"
        )
    };
    let refused = olga.patch(&site, &settings, &delete(1)).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("Archive it instead."),
        "{}",
        refused.body
    );
    let saved = olga.patch(&site, &settings, &delete(2)).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(options(&site, "status").await, "Done,Open");

    // A multiple choice ticks its defaults.
    let tags = format!("{TABLE}/fields/tags");
    olga.post(
        &site,
        &format!("{TABLE}/fields"),
        "name=Tags&type=multi_choice",
    )
    .await;
    olga.patch(
        &site,
        &tags,
        "name=Tags&internal_name=tags&type=multi_choice&indexed=1&o.0.label=Red&o.1.label=Green&o.2.label=Blue",
    )
    .await;
    let (red, blue) = (option(&site, "Red").await, option(&site, "Blue").await);
    let green = option(&site, "Green").await;
    let rows = format!(
        "name=Tags&internal_name=tags&type=multi_choice&indexed=1\
         &o.0.id={red}&o.0.label=Red&o.1.id={green}&o.1.label=Green&o.2.id={blue}&o.2.label=Blue"
    );
    let saved = olga
        .patch(
            &site,
            &tags,
            &format!("{rows}&default={blue}&default={red}"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let form = panel.get(&site, &tags).await;
    assert!(form.body.contains(&format!(
        "<input type=\"checkbox\" name=\"default\" value=\"{red}\" checked>"
    )));
    assert!(form.body.contains(&format!(
        "<input type=\"checkbox\" name=\"default\" value=\"{green}\">"
    )));
    olga.post(&site, RECORDS, "").await;
    assert_eq!(
        scalar_text(&site.t, "SELECT tags::text FROM ws_4_v.items WHERE id = 2").await,
        format!("{{{red},{blue}}}")
    );
    // Unique is not for a multiple choice, search not for a user.
    let refused = olga.patch(&site, &tags, &format!("{rows}&unique=1")).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("cannot be unique"));
    olga.post(&site, &format!("{TABLE}/fields"), "name=Owner&type=user")
        .await;
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/owner"),
            "name=Owner&internal_name=owner&type=user&searchable=1",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("can be searched"));
    // A user field has no default to type.
    let form = panel.get(&site, &format!("{TABLE}/fields/owner")).await;
    assert!(!form.body.contains("name=\"default\""));
}

#[tokio::test]
async fn options_addresses_and_users_are_shown_and_edited_in_grid_and_form() {
    let site = site().await;
    let mut olga = lab(&site).await;
    more_fields(&site, &mut olga).await;
    let (alice, bob) = (user(&site, "alice").await, user(&site, "bob").await);
    let carol = user(&site, "carol").await;
    let mut panel = olga.clone().with("hx-target", "nx-panel");

    // The form: a select of the options, boxes for several, a select of the members.
    let form = panel.get(&site, &format!("{VIEW}/r/new")).await;
    assert!(form.body.contains(
        "<select name=\"f.status\"><option value=\"\" selected></option><option value=\"Open\">Open</option><option value=\"Done\">Done</option><option value=\"Old\">Old</option></select>"
    ), "{}", form.body);
    assert!(form.body.contains(
        "<input type=\"hidden\" name=\"f.tags\" value=\"\"><label class=\"nx-check\"><input type=\"checkbox\" name=\"f.tags\" value=\"Red\"><span>Red</span></label>"
    ), "{}", form.body);
    assert!(
        form.body
            .contains("<input type=\"email\" name=\"f.mail\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<input type=\"tel\" name=\"f.phone\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<input type=\"text\" name=\"f.site\" value=\"\">")
    );
    assert!(
        form.body
            .contains(&format!("<option value=\"{alice}\">Alice</option>"))
    );
    assert!(!form.body.contains(&carol), "a stranger is not offered");

    // Saving it: labels, ticked boxes, addresses as typed, a member by id.
    let full = format!(
        "_form=1&back=&f.name=Bolt&f.status=Done&f.tags=&f.tags=Blue&f.tags=Red\
         &f.mail=ada%40example.org&f.phone=%2B49+30++1234&f.site=example.org%2Fa&f.owner={alice}"
    );
    let saved = olga.post(&site, RECORDS, &full).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let (done, old) = (option(&site, "Done").await, option(&site, "Old").await);
    let (red, green, blue) = (
        option(&site, "Red").await,
        option(&site, "Green").await,
        option(&site, "Blue").await,
    );
    assert_eq!(
        stored(&site).await,
        format!(
            "1|1|Bolt|{done}|{{{red},{blue}}}|ada@example.org|+49 30 1234|https://example.org/a|Alice"
        )
    );

    // What is not valid is said next to its field, and what was typed stays.
    let bad = format!(
        "_form=1&back=&f.name=Nut&f.status=Nope&f.tags=Red&f.tags=Nope&f.mail=nobody&f.phone=call&f.site=ftp%3A%2F%2Fx.org&f.owner={carol}"
    );
    let refused = olga.post(&site, RECORDS, &bad).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    for message in [
        "This is not one of the field's options.",
        "This is not an e-mail address.",
        "This is not a phone number.",
        "This is not a web address.",
    ] {
        assert!(
            refused.body.contains(message),
            "{message}: {}",
            refused.body
        );
    }
    assert!(refused.body.contains("name=\"f.mail\" value=\"nobody\""));
    assert!(
        refused
            .body
            .contains("name=\"f.tags\" value=\"Red\" checked")
    );
    // Everything else right, the stranger is refused by the service.
    let refused = olga
        .post(
            &site,
            RECORDS,
            &format!("_form=1&back=&f.name=Nut&f.owner={carol}"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .body
            .contains("This is not a member of the workspace.")
    );
    assert_eq!(stored(&site).await.matches(" / ").count(), 0);

    // The grid: coloured options, links, the member by name; where the cell does
    // not read as what is typed, the raw value is in an attribute.
    let page = olga.clone().get(&site, VIEW).await;
    assert!(page.body.contains(
        "<td data-f=\"status\" data-kind=\"other\"><span class=\"nx-option\" data-color=\"green\">Done</span></td>"
    ), "{}", page.body);
    assert!(page.body.contains(
        "<td data-f=\"tags\" data-kind=\"other\" data-raw=\"Red; Blue\"><span class=\"nx-option\">Red</span><span class=\"nx-sep\">; </span><span class=\"nx-option\">Blue</span></td>"
    ), "{}", page.body);
    assert!(page.body.contains(
        "<td data-f=\"mail\" data-kind=\"text\"><a href=\"mailto:ada@example.org\">ada@example.org</a></td>"
    ));
    assert!(page.body.contains(
        "<td data-f=\"phone\" data-kind=\"text\"><a href=\"tel:+49301234\">+49 30 1234</a></td>"
    ));
    assert!(page.body.contains(
        "<td data-f=\"site\" data-kind=\"text\"><a href=\"https://example.org/a\" target=\"_blank\" rel=\"noopener noreferrer\">https://example.org/a</a></td>"
    ));
    assert!(page.body.contains(&format!(
        "<td data-f=\"owner\" data-kind=\"other\" data-raw=\"{alice}\">Alice</td>"
    )));
    // A choice is ordered by the place of its option and a user by name:
    // those columns have a sort link. Several options have no order.
    assert!(page.body.contains("?sort=status\">Status</a>"));
    assert!(page.body.contains("?sort=owner\">Owner</a>"));
    assert!(page.body.contains("<span class=\"nx-sort\">Tags</span>"));
    assert!(page.body.contains("?sort=mail\">Mail</a>"));
    for (by, status) in [
        ("status", StatusCode::OK),
        ("-owner", StatusCode::OK),
        ("tags", StatusCode::BAD_REQUEST),
    ] {
        let sorted = olga.clone().get(&site, &format!("{VIEW}?sort={by}")).await;
        assert_eq!(sorted.status, status, "{by}");
    }

    // The editors of the cells.
    let editor = olga.get(&site, &format!("{TABLE}/r/1/f/status")).await;
    assert_eq!(
        editor.body,
        "<select name=\"value\" aria-label=\"Status\"><option value=\"\"></option><option value=\"Open\">Open</option><option value=\"Done\" selected>Done</option><option value=\"Old\">Old</option></select>"
    );
    let editor = olga.get(&site, &format!("{TABLE}/r/1/f/tags")).await;
    assert_eq!(
        editor.body,
        "<select name=\"value\" multiple size=\"8\" data-sep=\"; \" aria-label=\"Tags\"><option value=\"Red\" selected>Red</option><option value=\"Green\">Green</option><option value=\"Blue\" selected>Blue</option></select>"
    );
    let editor = olga.get(&site, &format!("{TABLE}/r/1/f/owner")).await;
    assert!(
        editor.body.starts_with(
            "<select name=\"value\" aria-label=\"Owner\"><option value=\"\"></option>"
        )
    );
    assert!(editor.body.contains(&format!(
        "<option value=\"{alice}\" selected>Alice</option>"
    )));
    assert!(
        editor
            .body
            .contains(&format!("<option value=\"{bob}\">Bob</option>"))
    );

    // Cells as the script sends them: labels in any case, several with the sign
    // between them, a member by address, an address without its scheme.
    let batch = |set: &[(&str, &str)], rev: i64| {
        let set: serde_json::Map<String, serde_json::Value> = set
            .iter()
            .map(|(f, v)| (f.to_string(), serde_json::json!(v)))
            .collect();
        serde_json::json!({ "rows": [{ "id": 1, "rev": rev, "set": set }] }).to_string()
    };
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(
                &[
                    ("status", "old"),
                    ("tags", "Green; blue"),
                    ("owner", "BOB@example.org"),
                    ("site", "example.com"),
                ],
                1,
            ),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        stored(&site).await,
        format!(
            "1|2|Bolt|{old}|{{{green},{blue}}}|ada@example.org|+49 30 1234|https://example.com|Bob"
        )
    );
    // Emptied cells are empty fields.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("tags", ""), ("owner", ""), ("phone", "")], 2),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        stored(&site).await,
        format!("1|3|Bolt|{old}|ada@example.org|https://example.com")
    );
    // A refused cell keeps what was typed and says why; nothing is written.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("status", "Nope"), ("name", "Bolt M8")], 3),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains(
        "<td data-f=\"status\" data-kind=\"other\" class=\"nx-cell-error\" title=\"This is not one of the field's options.\">Nope</td>"
    ), "{}", answer.body);
    assert!(stored(&site).await.starts_with("1|3|Bolt|"));
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("owner", "carol@example.org")], 3),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("title=\"This is not a member of the workspace.\"")
    );

    // An archived option stays in the record and its form, and is not offered elsewhere.
    let archived = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/status"),
            &format!(
                "name=Status&internal_name=status&type=choice&o.0.id={}&o.0.label=Open&o.0.color=blue\
                 &o.1.id={done}&o.1.label=Done&o.1.color=green&o.1.t.de=Erledigt&o.2.id={old}&o.2.label=Old&o.2.archived=1",
                option(&site, "Open").await
            ),
        )
        .await;
    assert_eq!(archived.status, StatusCode::NO_CONTENT, "{}", archived.body);
    let page = olga.clone().get(&site, VIEW).await;
    assert!(
        page.body
            .contains("<span class=\"nx-option\" data-archived>Old</span>")
    );
    let form = panel.get(&site, &format!("{VIEW}/r/1")).await;
    assert!(
        form.body
            .contains("<option value=\"Old\" selected>Old</option>")
    );
    let form = panel.get(&site, &format!("{VIEW}/r/new")).await;
    assert!(!form.body.contains("<option value=\"Old\""));
    // Saving the form as it is keeps the archived option; choosing it anew is refused.
    let same = "_form=1&back=&rev=3&f.name=Bolt+M8&f.status=Old&f.tags=&f.mail=ada%40example.org&f.phone=&f.site=https%3A%2F%2Fexample.com&f.owner=";
    let saved = olga.patch(&site, &format!("{TABLE}/r/1"), same).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert!(
        stored(&site)
            .await
            .starts_with(&format!("1|4|Bolt M8|{old}|"))
    );
    let refused = olga
        .post(&site, RECORDS, "_form=1&back=&f.name=Nut&f.status=Old")
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.body.contains("This option is archived"));

    // Alice reads German: the option by its German label, typed and shown.
    let mut alice_browser = Browser::of(&site, "alice").await;
    let mut as_alice = alice_browser.htmx(&site, None).await;
    let answer = as_alice
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("status", "erledigt"), ("tags", "Red")], 4),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert!(
        answer
            .body
            .contains("<span class=\"nx-option\" data-color=\"green\">Erledigt</span>")
    );
    let editor = as_alice.get(&site, &format!("{TABLE}/r/1/f/status")).await;
    assert!(
        editor
            .body
            .contains("<option value=\"Erledigt\" selected>Erledigt</option>")
    );
    assert!(!editor.body.contains("Old"));
    // The main label is taken too.
    let answer = as_alice
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("status", "Open")], 5),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    // The filter: by the label of an option, by several, by a member's name.
    olga.post(
        &site,
        RECORDS,
        "_form=1&back=&f.name=Nut&f.status=Done&f.tags=Green&f.tags=Blue&f.owner=",
    )
    .await;
    for (query, found) in [
        ("field=status&test=eq&value=done", "Nut"),
        ("field=status&test=in&value=Open%3B+Old", "Bolt M8"),
        ("field=tags&test=has_any&value=Red%3B+Green", "Bolt M8+Nut"),
        ("field=tags&test=has_all&value=Green%3BBlue", "Nut"),
        ("field=tags&test=has_none&value=Red", "Nut"),
        ("field=mail&test=contains&value=EXAMPLE", "Bolt M8"),
        ("field=owner&test=is_empty&value=", "Bolt M8+Nut"),
    ] {
        let to = olga
            .clone()
            .get(&site, &format!("{VIEW}/filter?{query}"))
            .await;
        assert_eq!(to.status, StatusCode::SEE_OTHER, "{query}: {}", to.body);
        let page = olga.clone().get(&site, to.header(LOCATION)).await;
        assert_eq!(page.status, StatusCode::OK, "{query}");
        let mut names: Vec<&str> = ["Bolt M8", "Nut"]
            .into_iter()
            .filter(|n| {
                page.body
                    .contains(&format!("<td data-f=\"name\" data-kind=\"text\">{n}</td>"))
            })
            .collect();
        names.sort();
        assert_eq!(names.join("+"), found, "{query}");
    }
    // The form shows the filter again with its labels.
    let to = olga
        .clone()
        .get(
            &site,
            &format!("{VIEW}/filter?field=tags&test=has_any&value=green%3B+red"),
        )
        .await;
    let page = olga.clone().get(&site, to.header(LOCATION)).await;
    assert!(
        page.body.contains("name=\"value\" value=\"Red; Green\""),
        "{}",
        page.body
    );
    for query in [
        "field=status&test=eq&value=Nope",
        "field=status&test=has_any&value=Open",
        "field=tags&test=eq&value=Red",
        "field=owner&test=eq&value=nobody",
    ] {
        let refused = olga
            .clone()
            .get(&site, &format!("{VIEW}/filter?{query}"))
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{query}");
    }

    // The history names options and members, not their ids.
    let history = panel.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert_eq!(history.status, StatusCode::OK);
    for text in ["Green; Blue", "Alice", "Bob", "Old", "Done"] {
        assert!(history.body.contains(text), "{text}: {}", history.body);
    }
    assert!(!history.body.contains(&alice));

    // Bob only reads: values as text and links, no controls; his writes are refused.
    let mut bob_browser = Browser::of(&site, "bob").await;
    let mut as_bob = bob_browser.htmx(&site, Some("nx-panel")).await;
    let form = as_bob.get(&site, &format!("{VIEW}/r/1")).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(!form.body.contains("name=\"f.status\""));
    assert!(form.body.contains(
        "<span class=\"nx-field-value\" data-f=\"mail\"><a href=\"mailto:ada@example.org\">ada@example.org</a></span>"
    ), "{}", form.body);
    assert!(form.body.contains("<span class=\"nx-field-value\" data-f=\"status\"><span class=\"nx-option\" data-color=\"blue\">Open</span></span>"));
    let editor = as_bob.get(&site, &format!("{TABLE}/r/1/f/status")).await;
    assert_eq!(editor.status, StatusCode::FORBIDDEN);
    let denied = as_bob
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[("status", "Done")], 6),
        )
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    // Carol finds nothing: no options, no members.
    let mut carol_browser = Browser::of(&site, "carol").await;
    for path in [
        format!("{VIEW}/r/new"),
        format!("{TABLE}/r/1/f/owner"),
        format!("{TABLE}/fields/status"),
    ] {
        let answer = carol_browser.get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!answer.body.contains("Alice") && !answer.body.contains("Done"));
    }

    // Ordered by the owner, the view follows the names of the members — not
    // their ids — with the records nobody owns last.
    let by_name = scalar_text(
        &site.t,
        "SELECT string_agg(i.id::text, ',' ORDER BY (i.owner IS NULL), \
           coalesce((SELECT lower(u.display_name) FROM meta.usr u JOIN meta.membership m \
                     ON m.user_id = u.id AND m.workspace_id = 4 WHERE u.id = i.owner), ''), i.id) \
         FROM ws_4_v.items i",
    )
    .await;
    let mut plain = Browser::of(&site, "olga").await;
    let page = plain.get(&site, &format!("{VIEW}?sort=owner")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let shown: Vec<&str> = page
        .body
        .match_indices("<tr id=\"r")
        .map(|(at, _)| {
            let rest = &page.body[at + 9..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    assert_eq!(shown.join(","), by_name);
    assert!(by_name.contains(','), "{by_name}");
}

/// Release 1.2 (PROGRESS Q166 (2)): options entered several at once, one
/// per line, and an icon before an option's label wherever it is shown.
#[tokio::test]
async fn options_are_added_one_per_line_and_carry_an_icon() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let settings = format!("{TABLE}/fields/status");
    olga.post(&site, &format!("{TABLE}/fields"), "name=Status&type=choice")
        .await;
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &settings).await;
    assert!(form.body.contains("name=\"options_bulk\""), "{}", form.body);
    assert!(form.body.contains("name=\"o.0.icon\""), "{}", form.body);

    // One row typed, three lines below it: an empty line and a label that
    // is there already are left out; the lines come after the rows.
    let saved = olga
        .patch(
            &site,
            &settings,
            "name=Status&internal_name=status&type=choice&o.0.id=&o.0.pos=1&o.0.label=Open&o.0.icon=%F0%9F%9F%A2\
             &options_bulk=Waiting%0D%0A%0D%0A+Done+%0D%0Aopen%0D%0A",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(options(&site, "status").await, "Open,Waiting,Done");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT coalesce(icon, '-') FROM meta.choice_option WHERE workspace_id = 4 AND label = 'Open'"
        )
        .await,
        "\u{1F7E2}"
    );

    // An icon is short; a long one is refused and nothing changes.
    let open = option(&site, "Open").await;
    let refused = olga
        .patch(
            &site,
            &settings,
            &format!(
                "name=Status&internal_name=status&type=choice&o.0.id={open}&o.0.pos=1&o.0.label=Open&o.0.icon=far+too+long+an+icon"
            ),
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("An icon has at most 8 characters."),
        "{}",
        refused.body
    );
    assert_eq!(options(&site, "status").await, "Open,Waiting,Done");

    // The grid shows it before the label; the editor keeps it.
    let made = olga
        .post(&site, RECORDS, "_form=1&back=&f.name=Bolt&f.status=Open")
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let grid = olga.get(&site, VIEW).await;
    assert!(
        grid.body
            .contains("<span class=\"nx-option-icon\" aria-hidden=\"true\">\u{1F7E2}</span> Open"),
        "{}",
        grid.body
    );
    let form = panel.get(&site, &settings).await;
    assert!(form.body.contains("value=\"\u{1F7E2}\""), "{}", form.body);
    // As JSON (release 1.3): labels, or objects with a colour and an icon.
    olga.post(&site, &format!("{TABLE}/fields"), "name=Size&type=choice")
        .await;
    let sizes = format!("{TABLE}/fields/size");
    let bad = olga
        .patch(
            &site,
            &sizes,
            "name=Size&internal_name=size&type=choice&options_bulk=%5B%22S%22%2C",
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", bad.body);
    assert!(
        bad.body.contains("not a JSON list of options"),
        "{}",
        bad.body
    );
    // The box keeps what was typed.
    assert!(bad.body.contains("[&quot;S&quot;,"), "{}", bad.body);
    // Labels that start with a bracket are lines, as before 1.3.
    olga.post(
        &site,
        &format!("{TABLE}/fields"),
        "name=Priority&type=choice",
    )
    .await;
    let bracketed = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/priority"),
            "name=Priority&internal_name=priority&type=choice&options_bulk=%5BA%5D+Urgent%0A%5BB%5D+Normal",
        )
        .await;
    assert_eq!(
        bracketed.status,
        StatusCode::NO_CONTENT,
        "{}",
        bracketed.body
    );
    assert_eq!(options(&site, "priority").await, "[A] Urgent,[B] Normal");
    let json = r#"["S", {"label": "M", "color": "red", "icon": "👕"}, {"label": "s"}]"#;
    let saved = olga
        .patch(
            &site,
            &sizes,
            &format!(
                "name=Size&internal_name=size&type=choice&options_bulk={}",
                encoded(json)
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(options(&site, "size").await, "S,M[red]");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT color || ' ' || icon FROM meta.choice_option WHERE workspace_id = 4 AND label = 'M'"
        )
        .await,
        "red 👕"
    );
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
