// SPDX-License-Identifier: MIT OR Apache-2.0

//! Members, custom roles and invitations against PostgreSQL.
//!
//! The sample data: the organization Acme with the workspaces Inventory (1:
//! Alice administrator, Bob viewer with the role "Warehouse", Dave a
//! disabled administrator) and Sandbox (2: Alice editor); the organization
//! Other with the workspace Other (3: Carol administrator).

use no50kyear_auth::{Accept, Auth, NewUser, Principal, Settings, create_user};
use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::testing::{TestDb, scalar_text};
use no50kyear_core::error::{Error, ErrorKind};

const PASSWORD: &str = "correct horse battery";

struct World {
    t: TestDb,
    auth: Auth,
    alice: Principal,
    bob: Principal,
    carol: Principal,
    root: Principal,
}

async fn world() -> World {
    let t = TestDb::migrated().await.with_inventory().await;
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            account_burst: 1000,
            client_burst: 1000,
            ..Settings::default()
        },
    );
    create_user(
        t.db.auth(),
        NewUser {
            email: "root@example.org".into(),
            display_name: "Root".into(),
            password: PASSWORD.into(),
            locale: "en".into(),
            time_zone: "UTC".into(),
            instance_admin: true,
        },
    )
    .await
    .unwrap();
    let login = auth
        .login("root@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let root = auth.authenticate(&login.token).await.unwrap().unwrap();
    let who = |token: &'static str| {
        let auth = &auth;
        async move { auth.authenticate(token).await.unwrap().unwrap() }
    };
    let (alice, bob, carol) = (
        who("tok-alice").await,
        who("tok-bob").await,
        who("tok-carol").await,
    );
    World {
        t,
        auth,
        alice,
        bob,
        carol,
        root,
    }
}

#[track_caller]
fn refused<T: std::fmt::Debug>(result: Result<T, Error>, kind: ErrorKind, code: &str) {
    let e = result.expect_err("must be refused");
    let found = e.fields.first().map_or(e.code, |f| f.code);
    assert_eq!((e.kind, found), (kind, code), "{e:?}");
}

/// The role tokens the database gives a session in a workspace.
async fn tokens(t: &TestDb, session: &str, workspace: i64) -> Option<Vec<String>> {
    let mut tx = begin_session(&t.db.app, session).await.unwrap();
    sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

#[tokio::test]
async fn roles_belong_to_an_organization_and_are_given_per_workspace() {
    let w = world().await;
    // Alice administers a workspace, not the organization: its roles are not hers to make.
    refused(
        w.auth.create_role(&w.alice, 1, "Buyers").await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    // For Carol the organization does not exist.
    refused(
        w.auth.create_role(&w.carol, 1, "Buyers").await,
        ErrorKind::NotFound,
        "organization.not_found",
    );
    let buyers = w.auth.create_role(&w.root, 1, " Buyers ").await.unwrap();
    assert_eq!(buyers.name, "Buyers");
    refused(
        w.auth.create_role(&w.root, 1, "Buyers").await,
        ErrorKind::NotValid,
        "role.name_taken",
    );
    refused(
        w.auth.create_role(&w.root, 1, "  ").await,
        ErrorKind::NotValid,
        "role.name_not_valid",
    );
    // The same name in another organization is another role.
    let other = w.auth.create_role(&w.root, 2, "Buyers").await.unwrap();
    assert_ne!(other.id, buyers.id);
    let names = |roles: Vec<no50kyear_auth::Role>| {
        roles
            .into_iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
            .join(",")
    };
    // Members of a workspace see the roles of its organization.
    assert_eq!(
        names(w.auth.roles(&w.bob, 1).await.unwrap()),
        "Buyers,Warehouse"
    );
    refused(
        w.auth.roles(&w.carol, 1).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    w.auth
        .rename_role(&w.root, 1, buyers.id, "Purchasing")
        .await
        .unwrap();
    refused(
        w.auth.rename_role(&w.root, 1, buyers.id, "Warehouse").await,
        ErrorKind::NotValid,
        "role.name_taken",
    );
    refused(
        w.auth.rename_role(&w.root, 2, buyers.id, "X").await,
        ErrorKind::NotFound,
        "role.not_found",
    );

    // Alice gives Bob the role in her workspace; the database sees it at once.
    let bob = w.bob.user_id;
    assert_eq!(tokens(&w.t, "tok-bob", 1).await.unwrap(), ["viewer", "r1"]);
    w.auth
        .set_member(&w.alice, 1, bob, "editor", &[buyers.id])
        .await
        .unwrap();
    assert_eq!(
        tokens(&w.t, "tok-bob", 1).await.unwrap(),
        ["editor".to_string(), format!("r{}", buyers.id)]
    );
    // A role of another organization, a base role that is none.
    refused(
        w.auth
            .set_member(&w.alice, 1, bob, "editor", &[other.id])
            .await,
        ErrorKind::NotValid,
        "member.role_not_valid",
    );
    refused(
        w.auth.set_member(&w.alice, 1, bob, "owner", &[]).await,
        ErrorKind::NotValid,
        "member.role_not_valid",
    );
    // Bob changes nobody; Carol finds no such workspace.
    refused(
        w.auth.set_member(&w.bob, 1, bob, "admin", &[]).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        w.auth.members(&w.carol, 1).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );

    // The list: people only, with their roles.
    let members = w.auth.members(&w.alice, 1).await.unwrap();
    let shown: Vec<String> = members
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{:?}{}",
                m.display_name,
                m.base_role,
                m.roles,
                if m.disabled { ":disabled" } else { "" }
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            "Alice:admin:[]".to_string(),
            format!("Bob:editor:[{}]", buyers.id),
            "Dave:admin:[]:disabled".to_string()
        ]
    );

    // The workspace keeps an administrator who can log in: Dave does not count.
    refused(
        w.auth
            .set_member(&w.alice, 1, w.alice.user_id, "editor", &[])
            .await,
        ErrorKind::Conflict,
        "member.last_admin",
    );
    refused(
        w.auth.remove_member(&w.alice, 1, w.alice.user_id).await,
        ErrorKind::Conflict,
        "member.last_admin",
    );
    assert_eq!(tokens(&w.t, "tok-alice", 1).await.unwrap(), ["admin"]);
    // A deleted role is gone from whoever held it.
    w.auth.delete_role(&w.root, 1, buyers.id).await.unwrap();
    assert_eq!(tokens(&w.t, "tok-bob", 1).await.unwrap(), ["editor"]);
    // Removed, Bob is no member: the database gives him no roles there.
    w.auth.remove_member(&w.alice, 1, bob).await.unwrap();
    assert_eq!(tokens(&w.t, "tok-bob", 1).await, None);
    refused(
        w.auth.remove_member(&w.alice, 1, bob).await,
        ErrorKind::NotFound,
        "member.not_found",
    );
    assert!(
        w.t.count("SELECT count(*) FROM meta.audit_log WHERE action LIKE 'member.%' OR action LIKE 'role.%'")
            .await
            >= 5
    );
}

#[tokio::test]
async fn an_invitation_is_a_link_that_one_account_accepts_once() {
    let w = world().await;
    // Carol is invited to Inventory as an editor with the role "Warehouse".
    let secret = w
        .auth
        .invite(&w.alice, 1, "Carol@example.org", "editor", &[1])
        .await
        .unwrap();
    assert!(secret.len() >= 32);
    // Only the hash is stored.
    assert_eq!(
        scalar_text(
            &w.t,
            "SELECT (encode(token_hash, 'hex') = encode(sha256(convert_to('x', 'UTF8')), 'hex'))::text || length(token_hash) FROM meta.invitation"
        )
        .await,
        "false32"
    );
    assert_eq!(
        w.t.count(&format!(
            "SELECT count(*) FROM meta.invitation WHERE token_hash = sha256(convert_to('{secret}', 'UTF8'))"
        ))
        .await,
        1
    );
    let pending = w.auth.invitations(&w.alice, 1).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (
            pending[0].email.as_str(),
            pending[0].base_role.as_str(),
            pending[0].invited_by.as_str(),
            pending[0].expired
        ),
        ("Carol@example.org", "editor", "Alice", false)
    );
    // What cannot be an invitation.
    for (email, role, roles, code) in [
        ("nobody", "editor", vec![], "auth.email_not_valid"),
        ("x@example.org", "boss", vec![], "member.role_not_valid"),
        ("x@example.org", "editor", vec![99], "member.role_not_valid"),
        ("BOB@example.org", "editor", vec![], "member.already"),
    ] {
        refused(
            w.auth.invite(&w.alice, 1, email, role, &roles).await,
            ErrorKind::NotValid,
            code,
        );
    }
    refused(
        w.auth
            .invite(&w.bob, 1, "x@example.org", "viewer", &[])
            .await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        w.auth.invitations(&w.carol, 1).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );

    // The link says where it leads; a wrong token leads nowhere.
    let invited = w.auth.invited(&secret, None).await.unwrap();
    assert_eq!(
        (
            invited.workspace.as_str(),
            invited.email.as_str(),
            invited.has_account
        ),
        ("Inventory", "Carol@example.org", true)
    );
    refused(
        w.auth.invited("not-the-token", None).await,
        ErrorKind::NotFound,
        "invitation.not_found",
    );
    // It is for Carol's account, not for whoever has the link.
    refused(
        w.auth
            .accept(&secret, Accept::As(&w.bob), None)
            .await
            .map(|_| ()),
        ErrorKind::Forbidden,
        "invitation.other_account",
    );
    // An account exists: it cannot be made a second time through the link.
    refused(
        w.auth
            .accept(
                &secret,
                Accept::New {
                    display_name: "Carol".into(),
                    password: PASSWORD.into(),
                    locale: "en".into(),
                    time_zone: "UTC".into(),
                },
                None,
            )
            .await
            .map(|_| ()),
        ErrorKind::Conflict,
        "invitation.has_account",
    );
    assert_eq!(tokens(&w.t, "tok-carol", 1).await, None);
    let (workspace, login) = w
        .auth
        .accept(&secret, Accept::As(&w.carol), None)
        .await
        .unwrap();
    assert!((workspace, login.is_none()) == (1, true));
    assert_eq!(
        tokens(&w.t, "tok-carol", 1).await.unwrap(),
        ["editor", "r1"]
    );
    // Once.
    refused(
        w.auth
            .accept(&secret, Accept::As(&w.carol), None)
            .await
            .map(|_| ()),
        ErrorKind::NotFound,
        "invitation.not_found",
    );
    assert!(w.auth.invitations(&w.alice, 1).await.unwrap().is_empty());

    // Someone without an account makes one with the link and is logged in.
    let secret = w
        .auth
        .invite(&w.alice, 1, "erin@example.org", "viewer", &[])
        .await
        .unwrap();
    assert!(!w.auth.invited(&secret, None).await.unwrap().has_account);
    // A password the rules refuse makes no account and uses up nothing.
    let weak = w
        .auth
        .accept(
            &secret,
            Accept::New {
                display_name: "Erin".into(),
                password: "short".into(),
                locale: "en".into(),
                time_zone: "UTC".into(),
            },
            None,
        )
        .await;
    assert_eq!(weak.map(|_| ()).unwrap_err().kind, ErrorKind::NotValid);
    let (workspace, login) = w
        .auth
        .accept(
            &secret,
            Accept::New {
                display_name: "Erin".into(),
                password: PASSWORD.into(),
                locale: "de".into(),
                time_zone: "Europe/Berlin".into(),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(workspace, 1);
    let login = login.expect("a new account is logged in");
    let erin = w.auth.authenticate(&login.token).await.unwrap().unwrap();
    assert_eq!(
        (erin.email.as_str(), erin.locale.as_str()),
        ("erin@example.org", "de")
    );
    assert_eq!(tokens(&w.t, &login.token, 1).await.unwrap(), ["viewer"]);

    // A second invitation of an address replaces the first; one that is taken back or too old is nothing.
    let first = w
        .auth
        .invite(&w.alice, 1, "frank@example.org", "viewer", &[])
        .await
        .unwrap();
    let second = w
        .auth
        .invite(&w.alice, 1, "Frank@example.org", "editor", &[])
        .await
        .unwrap();
    refused(
        w.auth.invited(&first, None).await,
        ErrorKind::NotFound,
        "invitation.not_found",
    );
    w.t.owner_sql("UPDATE meta.invitation SET expires_at = now() - interval '1 minute' WHERE accepted_at IS NULL")
        .await;
    refused(
        w.auth.invited(&second, None).await,
        ErrorKind::NotFound,
        "invitation.not_found",
    );
    let pending = w.auth.invitations(&w.alice, 1).await.unwrap();
    assert_eq!((pending.len(), pending[0].expired), (1, true));
    refused(
        w.auth.revoke_invitation(&w.bob, 1, pending[0].id).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    w.auth
        .revoke_invitation(&w.alice, 1, pending[0].id)
        .await
        .unwrap();
    refused(
        w.auth.revoke_invitation(&w.alice, 1, pending[0].id).await,
        ErrorKind::NotFound,
        "invitation.not_found",
    );
    // The request role cannot touch any of this.
    let mut tx = begin_session(&w.t.db.app, "tok-alice").await.unwrap();
    for sql in [
        "SELECT count(*) FROM meta.invitation",
        "SELECT count(*) FROM meta.membership",
        "INSERT INTO meta.role_assignment VALUES (1, '00000000-0000-7000-8000-00000000000a', 1)",
    ] {
        let mut point = sqlx::Connection::begin(&mut *tx).await.unwrap();
        assert!(
            sqlx::query(sql).execute(&mut *point).await.is_err(),
            "{sql}"
        );
        point.rollback().await.unwrap();
    }
}

/// A mail server for one mail: speaks just enough SMTP, without TLS, and
/// gives back what it was sent between `DATA` and the closing dot.
async fn mail_server() -> (u16, tokio::task::JoinHandle<(String, String)>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 test ESMTP\r\n").await.unwrap();
        let (mut recipient, mut data, mut in_data) = (String::new(), String::new(), false);
        while let Some(line) = lines.next_line().await.unwrap() {
            if in_data {
                if line == "." {
                    in_data = false;
                    write.write_all(b"250 OK\r\n").await.unwrap();
                } else {
                    data.push_str(&line);
                    data.push('\n');
                }
                continue;
            }
            let upper = line.to_uppercase();
            let answer: &[u8] = if upper.starts_with("EHLO") {
                b"250 test\r\n"
            } else if upper.starts_with("RCPT") {
                recipient = line.clone();
                b"250 OK\r\n"
            } else if upper.starts_with("DATA") {
                in_data = true;
                b"354 go on\r\n"
            } else if upper.starts_with("QUIT") {
                write.write_all(b"221 bye\r\n").await.unwrap();
                break;
            } else {
                b"250 OK\r\n"
            };
            write.write_all(answer).await.unwrap();
        }
        (recipient, data)
    });
    (port, served)
}

/// The text of a mail as it was written: its body is base64.
fn mail_text(data: &str) -> String {
    use base64::Engine;
    let (head, body) = data.split_once("\n\n").expect("headers and a body");
    assert!(head.contains("Content-Transfer-Encoding: base64"), "{head}");
    let packed: String = body.split_whitespace().collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(packed)
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

fn mailing(w: &World, port: u16) -> Auth {
    use no50kyear_core::config::{Mail, MailSecurity};
    let mail = Mail {
        host: "127.0.0.1".into(),
        port,
        security: MailSecurity::Off,
        login: None,
        from: "no-reply@example.org".into(),
        per_hour: 500,
    };
    Auth::new(w.t.db.clone(), Settings::default())
        .with_mailer(no50kyear_auth::Mailer::new(&mail, "https://data.example.org").unwrap())
}

#[tokio::test]
async fn an_invitation_goes_out_by_mail_when_there_is_a_server() {
    use no50kyear_auth::Mailed;
    let w = world().await;
    // Without a server the link is all there is.
    let (_, mailed) = w
        .auth
        .invite_by_mail(&w.alice, 1, "gina@example.org", "viewer", &[])
        .await
        .unwrap();
    assert_eq!(mailed, Mailed::NoServer);

    let (port, served) = mail_server().await;
    let auth = mailing(&w, port);
    let (secret, mailed) = auth
        .invite_by_mail(&w.alice, 1, "gina@example.org", "viewer", &[])
        .await
        .unwrap();
    assert_eq!(mailed, Mailed::Sent);
    let (recipient, data) = served.await.unwrap();
    assert!(recipient.contains("<gina@example.org>"), "{recipient}");
    assert!(data.contains("From: <no-reply@example.org>"), "{data}");
    let text = mail_text(&data);
    assert!(
        text.contains(&format!("https://data.example.org/invite/{secret}")),
        "{text}"
    );
    // In the main language of the workspace, which is German here.
    assert!(text.contains("Alice") && text.contains("14 Tage"), "{text}");
    // The link of the mail is the invitation.
    assert_eq!(
        auth.invited(&secret, None).await.unwrap().email,
        "gina@example.org"
    );
    // Who may not invite sends no mail either.
    assert!(
        auth.invite_by_mail(&w.bob, 1, "x@example.org", "viewer", &[])
            .await
            .is_err()
    );

    // A server that is not there: the invitation stands, the link is to pass on.
    let gone = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let auth = mailing(&w, gone);
    let (secret, mailed) = auth
        .invite_by_mail(&w.alice, 1, "hank@example.org", "viewer", &[])
        .await
        .unwrap();
    assert_eq!(mailed, Mailed::Failed);
    assert_eq!(
        auth.invited(&secret, None).await.unwrap().email,
        "hank@example.org"
    );
}

/// A mention is mailed to a member only, in their language, with who and
/// where and the link — nothing of the comment or the record.
#[tokio::test]
async fn a_mention_is_mailed_to_members_only_and_says_nothing_of_the_record() {
    let w = world().await;
    let (port, served) = mail_server().await;
    let auth = mailing(&w, port);
    // Carol is no member of workspace 1: no mail, not even a connection.
    auth.mail_mention(
        &w.alice,
        1,
        "Items",
        &[w.carol.user_id],
        "/w/1/a/inventory/t/items/r/7",
    )
    .await;
    assert!(!served.is_finished());
    auth.mail_mention(
        &w.alice,
        1,
        "Items",
        &[w.bob.user_id],
        "/w/1/a/inventory/t/items/r/7",
    )
    .await;
    let (recipient, data) = served.await.unwrap();
    assert!(recipient.contains("<bob@example.org>"), "{recipient}");
    let text = mail_text(&data);
    assert!(
        text.contains("Alice") && text.contains("Inventory") && text.contains("Items"),
        "{text}"
    );
    assert!(
        text.contains("https://data.example.org/w/1/a/inventory/t/items/r/7"),
        "{text}"
    );
}

#[tokio::test]
async fn a_key_is_a_principal_of_one_workspace_shown_once_and_ended_at_once() {
    let w = world().await;
    // Alice administers workspace 1; Bob does not.
    let (key, secret) = w
        .auth
        .create_api_key(&w.alice, 1, " Stock sync ", "editor")
        .await
        .unwrap();
    assert_eq!(
        (key.name.as_str(), key.base_role.as_str(), key.last_used_at),
        ("Stock sync", "editor", None)
    );
    assert!(secret.len() >= 32);
    assert!(
        w.auth
            .create_api_key(&w.bob, 1, "His", "viewer")
            .await
            .is_err()
    );
    for (name, role) in [("", "viewer"), ("Key", "owner"), ("a\nb", "viewer")] {
        assert!(
            w.auth
                .create_api_key(&w.alice, 1, name, role)
                .await
                .is_err(),
            "{name:?} {role}"
        );
    }
    // Only the hash of the key is stored; it is bound to the workspace and does not expire.
    assert_eq!(
        scalar_text(
            &w.t,
            &format!(
                "SELECT s.kind || ' ' || s.workspace_id || ' ' || s.expires_at || ' ' || u.kind || ' ' || m.base_role \
                 FROM meta.session s JOIN meta.usr u ON u.id = s.user_id \
                 JOIN meta.membership m ON m.user_id = u.id WHERE u.id = '{}'",
                key.id
            )
        )
        .await,
        "api_key 1 infinity api_key editor"
    );

    // The key says who it is; nothing else does.
    let (principal, workspace) = w
        .auth
        .authenticate_key(&secret, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (principal.user_id, workspace, principal.instance_admin),
        (key.id, 1, false)
    );
    assert_eq!(principal.display_name, "Stock sync");
    assert!(!format!("{principal:?}").contains(&secret));
    for other in ["tok-alice", "", "not a key", &secret[1..]] {
        assert!(
            w.auth
                .authenticate_key(other, None)
                .await
                .unwrap()
                .is_none(),
            "{other}"
        );
    }
    // A key is no browser session.
    assert!(w.auth.authenticate(&secret).await.unwrap().is_none());
    // As a session of the database it is the member it was made as, there and only there.
    let mut tx = principal.begin(&w.t.db).await.unwrap();
    let seen: (Option<Vec<String>>, Option<Vec<String>>) =
        sqlx::query_as("SELECT meta.ctx_roles(1), meta.ctx_roles(2)")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(seen, (Some(vec!["editor".to_string()]), None));
    drop(tx);

    // It is listed for administrators, without the key.
    let keys = w.auth.api_keys(&w.alice, 1).await.unwrap();
    assert!(
        keys.iter()
            .any(|k| k.id == key.id && k.name == "Stock sync")
    );
    assert!(w.auth.api_keys(&w.bob, 1).await.is_err());
    // Not among the people of the workspace.
    let members = w.auth.members(&w.alice, 1).await.unwrap();
    assert!(members.iter().all(|m| m.user_id != key.id));

    // Revoked: gone at once, for good; the principal stays, disabled.
    assert!(w.auth.revoke_api_key(&w.bob, 1, key.id).await.is_err());
    w.auth.revoke_api_key(&w.alice, 1, key.id).await.unwrap();
    assert!(
        w.auth
            .authenticate_key(&secret, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        w.auth
            .api_keys(&w.alice, 1)
            .await
            .unwrap()
            .iter()
            .all(|k| k.id != key.id)
    );
    assert_eq!(
        scalar_text(
            &w.t,
            &format!(
                "SELECT u.state || ' ' || (SELECT count(*) FROM meta.membership m WHERE m.user_id = u.id) FROM meta.usr u WHERE u.id = '{}'",
                key.id
            )
        )
        .await,
        "disabled 0"
    );
    assert!(w.auth.revoke_api_key(&w.alice, 1, key.id).await.is_err());
    // A person cannot be ended as if they were a key.
    assert!(
        w.auth
            .revoke_api_key(&w.alice, 1, w.bob.user_id)
            .await
            .is_err()
    );
}
