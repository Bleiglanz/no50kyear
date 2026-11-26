// SPDX-License-Identifier: MIT OR Apache-2.0

//! Members, roles and invitations through the router, against PostgreSQL.
//!
//! The workspace (id 4) is created through the pages by Olga, who
//! administers organization 1. Alice, Bob and Carol have accounts and are
//! no members of it.

mod common;

use axum::http::StatusCode;
use axum::http::header::LOCATION;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const MEMBERS: &str = "/w/4/settings/members";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx
}

/// The link of the invitation a page shows.
fn link(body: &str) -> String {
    let at = body.find("<code>/invite/").expect("an invitation link");
    let rest = &body[at + 6..];
    rest[..rest.find('<').unwrap()].to_string()
}

async fn user(site: &Site, who: &str) -> String {
    scalar_text(
        &site.t,
        &format!("SELECT id::text FROM meta.usr WHERE email = '{who}@example.org'"),
    )
    .await
}

async fn roles_of(site: &Site, who: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT coalesce((SELECT m.base_role || ':' || coalesce((SELECT string_agg(r.name, '+' ORDER BY r.name) \
               FROM meta.role_assignment a JOIN meta.role r ON r.id = a.role_id \
               WHERE a.workspace_id = 4 AND a.user_id = m.user_id), '') \
             FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id \
             WHERE m.workspace_id = 4 AND u.email = '{who}@example.org'), 'no member')"
        ),
    )
    .await
}

#[tokio::test]
async fn people_are_invited_by_link_and_get_and_lose_their_roles() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;

    // A role of the organization, made on its page.
    let page = plain.get(&site, "/o/1").await;
    assert!(page.body.contains("<a href=\"/o/1/roles\">Roles</a>"));
    let made = olga.post(&site, "/o/1/roles", "name=Buyers").await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let buyers = scalar_text(
        &site.t,
        "SELECT id::text FROM meta.role WHERE name = 'Buyers'",
    )
    .await;
    let page = plain.get(&site, "/o/1/roles").await;
    assert!(page.body.contains(&format!("data-role=\"{buyers}\"")));
    assert!(page.body.contains("value=\"Buyers\""));
    let again = olga.post(&site, "/o/1/roles", "name=Buyers").await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        again.body.contains("has a role of this name already"),
        "{}",
        again.body
    );
    let renamed = olga
        .patch(&site, &format!("/o/1/roles/{buyers}"), "name=Purchasing")
        .await;
    assert_eq!(renamed.status, StatusCode::NO_CONTENT);

    // The members of the workspace: Olga alone; the navigation leads there.
    let page = plain.get(&site, MEMBERS).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("href=\"/w/4/settings/members\""));
    assert_eq!(page.body.matches("data-member=").count(), 1);
    assert!(
        page.body
            .contains("<option value=\"admin\" selected>Administrator</option>")
    );
    assert!(page.body.contains(&format!(
        "<input type=\"checkbox\" name=\"role\" value=\"{buyers}\"><span>Purchasing</span>"
    )));

    // Alice is invited: the answer shows the link, once.
    let invited = olga
        .post(
            &site,
            MEMBERS,
            &format!("email=alice%40example.org&base_role=viewer&role={buyers}"),
        )
        .await;
    assert_eq!(invited.status, StatusCode::OK, "{}", invited.body);
    let alice_link = link(&invited.body);
    assert!(invited.body.contains("data-invitation="));
    let page = plain.get(&site, MEMBERS).await;
    assert!(
        !page.body.contains("/invite/"),
        "the link is not shown again"
    );
    assert!(
        page.body
            .contains("<span class=\"nx-row-name\">alice@example.org</span>")
    );
    // What cannot be invited is said in the form.
    let refused = olga
        .post(&site, MEMBERS, "email=nobody&base_role=viewer")
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("value=\"nobody\""),
        "{}",
        refused.body
    );
    let refused = olga
        .post(&site, MEMBERS, "email=olga%40example.org&base_role=viewer")
        .await;
    assert!(
        refused
            .body
            .contains("belongs to a member of the workspace already")
    );

    // Bob has the link but not the address: it is not for him.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, &alice_link).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("alice@example.org is invited to the workspace “Lab”.")
    );
    assert!(page.body.contains("for another address"));
    assert!(!page.body.contains("<button"));
    // Alice joins with her account.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(alice.get(&site, "/w/4").await.status, StatusCode::NOT_FOUND);
    let page = alice.get(&site, &alice_link).await;
    assert!(page.body.contains("<button type=\"submit\">Join</button>"));
    let joined = alice
        .post(&site, &alice_link, &format!("_csrf={}", page.csrf()))
        .await;
    assert_eq!(joined.status, StatusCode::SEE_OTHER, "{}", joined.body);
    assert_eq!(joined.header(LOCATION), "/w/4");
    assert_eq!(alice.get(&site, "/w/4").await.status, StatusCode::OK);
    assert_eq!(roles_of(&site, "alice").await, "viewer:Purchasing");
    // The link is used up.
    assert_eq!(
        alice.get(&site, &alice_link).await.status,
        StatusCode::NOT_FOUND
    );

    // Someone without an account makes one with the link and is in.
    let invited = olga
        .post(&site, MEMBERS, "email=erin%40example.org&base_role=editor")
        .await;
    let erin_link = link(&invited.body);
    let mut erin = Browser::default();
    let page = erin.get(&site, &erin_link).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("name=\"display_name\""));
    assert!(page.body.contains("autocomplete=\"new-password\""));
    // A password too short: the form again, the name kept.
    let weak = erin
        .post(
            &site,
            &erin_link,
            &format!("_csrf={}&display_name=Erin&password=short", page.csrf()),
        )
        .await;
    assert_eq!(
        weak.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        weak.body
    );
    assert!(weak.body.contains("value=\"Erin\""));
    assert!(!weak.body.contains("short"));
    let joined = erin
        .post(
            &site,
            &erin_link,
            &format!(
                "_csrf={}&display_name=Erin&password={PASSWORD}",
                page.csrf()
            ),
        )
        .await;
    assert_eq!(joined.status, StatusCode::SEE_OTHER, "{}", joined.body);
    assert_eq!(joined.header(LOCATION), "/w/4");
    assert_eq!(erin.get(&site, "/w/4").await.status, StatusCode::OK);
    assert_eq!(roles_of(&site, "erin").await, "editor:");
    // Without the token of the form nothing is accepted.
    let invited = olga
        .post(&site, MEMBERS, "email=frank%40example.org&base_role=viewer")
        .await;
    let frank_link = link(&invited.body);
    let mut frank = Browser::default();
    frank.get(&site, &frank_link).await;
    let forged = frank
        .post(
            &site,
            &frank_link,
            "display_name=Frank&password=correct+horse+battery",
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    assert_eq!(roles_of(&site, "frank").await, "no member");
    // Olga takes that invitation back.
    let pending = scalar_text(
        &site.t,
        "SELECT id::text FROM meta.invitation WHERE accepted_at IS NULL",
    )
    .await;
    let revoked = olga
        .delete(&site, &format!("/w/4/settings/invitations/{pending}"))
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    assert_eq!(
        frank.get(&site, &frank_link).await.status,
        StatusCode::NOT_FOUND
    );

    // Roles change and members go.
    let alice_id = user(&site, "alice").await;
    let changed = olga
        .patch(&site, &format!("{MEMBERS}/{alice_id}"), "base_role=editor")
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    assert_eq!(roles_of(&site, "alice").await, "editor:");
    let page = plain.get(&site, MEMBERS).await;
    assert_eq!(page.body.matches("data-member=").count(), 3);
    // The workspace keeps an administrator.
    let olga_id = user(&site, "olga").await;
    let kept = olga
        .patch(&site, &format!("{MEMBERS}/{olga_id}"), "base_role=viewer")
        .await;
    assert_eq!(kept.status, StatusCode::CONFLICT);
    assert!(
        kept.body.contains("needs an administrator"),
        "{}",
        kept.body
    );
    // An editor does not see the list, let alone change it.
    assert_eq!(
        alice.get(&site, MEMBERS).await.status,
        StatusCode::FORBIDDEN
    );
    let mut as_alice = alice.htmx(&site, None).await;
    let denied = as_alice
        .patch(&site, &format!("{MEMBERS}/{alice_id}"), "base_role=admin")
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let denied = as_alice.post(&site, "/o/1/roles", "name=Hers").await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    // Removed, the workspace is gone for her.
    let removed = olga.delete(&site, &format!("{MEMBERS}/{alice_id}")).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(alice.get(&site, "/w/4").await.status, StatusCode::NOT_FOUND);
    // The role goes; nobody holds it then.
    let deleted = olga.delete(&site, &format!("/o/1/roles/{buyers}")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.role_assignment WHERE workspace_id = 4")
            .await,
        0
    );
}

#[tokio::test]
async fn a_mail_that_cannot_be_sent_leaves_the_link_to_pass_on() {
    // A port nobody listens on: the mail server is down.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let site = site_mailing(port).await;
    let mut olga = lab(&site).await;
    let invited = olga
        .post(&site, MEMBERS, "email=gina%40example.org&base_role=viewer")
        .await;
    assert_eq!(invited.status, StatusCode::OK, "{}", invited.body);
    assert!(
        invited.body.contains("the mail could not be sent"),
        "{}",
        invited.body
    );
    // The invitation stands and its link works.
    let mut gina = Browser::default();
    assert_eq!(
        gina.get(&site, &link(&invited.body)).await.status,
        StatusCode::OK
    );
}
