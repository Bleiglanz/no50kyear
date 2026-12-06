// SPDX-License-Identifier: MIT OR Apache-2.0

//! The structure service against PostgreSQL: every operation as every kind
//! of caller.
//!
//! Callers, from the sample data: Alice is admin of workspace 1 and editor of
//! workspace 2 (both in organization 1), Bob is viewer of workspace 1, Carol
//! is admin of workspace 3 in organization 2. Added here: Root, an instance
//! administrator, and Olga, administrator of organization 1; neither is a
//! member of any workspace.

mod common;

use common::*;
use no50kyear_auth::Principal;
use no50kyear_catalog::CatalogCache;
use no50kyear_catalog::testing::{TestDb, scalar_text};
use no50kyear_core::catalog::{BaseRole, Labelled, Locale};
use no50kyear_core::error::ErrorKind;
use no50kyear_ddl::structure::{self, AppInput, WorkspaceInput};

fn workspace(name: &str) -> WorkspaceInput {
    WorkspaceInput {
        name: name.into(),
        main_locale: "en".into(),
        ..WorkspaceInput::default()
    }
}

fn app(name: &str) -> AppInput {
    AppInput {
        name: name.into(),
        ..AppInput::default()
    }
}

/// The structure revision of workspace 1.
async fn rev(t: &TestDb) -> i64 {
    t.count("SELECT structure_rev FROM meta.workspace WHERE id = 1")
        .await
}

async fn schemas(t: &TestDb, schema: &str) -> i64 {
    t.count(&format!(
        "SELECT count(*) FROM pg_namespace WHERE nspname IN ('{schema}', '{schema}_v')"
    ))
    .await
}

/// Every app, every structure revision and the length of the structure log.
async fn state(t: &TestDb) -> String {
    scalar_text(
        t,
        "SELECT (SELECT string_agg(workspace_id || ':' || internal_name || ':' || name, ',' ORDER BY id) FROM meta.app) \
         || ' ' || (SELECT string_agg(structure_rev::text, ',' ORDER BY id) FROM meta.workspace) \
         || ' ' || (SELECT count(*) FROM meta.structure_migration)",
    )
    .await
}

// ---------------------------------------------------------------- organizations

#[tokio::test]
async fn only_instance_administrators_create_and_delete_organizations() {
    let w = world().await;
    let db = &w.t.db;
    for who in [&w.alice, &w.olga] {
        refused(
            structure::create_organization(db, who, "Mine").await,
            ErrorKind::Forbidden,
            "structure.forbidden",
        );
    }
    assert_eq!(
        fields(structure::create_organization(db, &w.root, "  ").await),
        one("name", "structure.name_not_valid")
    );
    let made = structure::create_organization(db, &w.root, " New Org ")
        .await
        .unwrap();
    assert_eq!(made.name, "New Org");
    // The creator administers it.
    let admins = w
        .t
        .count(&format!(
            "SELECT count(*) FROM meta.organization_member WHERE organization_id = {} AND user_id = '{}' AND is_org_admin",
            made.id, w.root.user_id
        ))
        .await;
    assert_eq!(admins, 1);

    // Olga administers organization 1 and may not delete it; nobody deletes one with workspaces.
    refused(
        structure::delete_organization(db, &w.olga, 1).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        structure::delete_organization(db, &w.root, 1).await,
        ErrorKind::Conflict,
        "organization.not_empty",
    );
    refused(
        structure::delete_organization(db, &w.alice, made.id).await,
        ErrorKind::NotFound,
        "organization.not_found",
    );
    structure::delete_organization(db, &w.root, made.id)
        .await
        .unwrap();
    refused(
        structure::delete_organization(db, &w.root, made.id).await,
        ErrorKind::NotFound,
        "organization.not_found",
    );
    let logged =
        w.t.count("SELECT count(*) FROM meta.audit_log WHERE action LIKE 'organization.%'")
            .await;
    assert_eq!(logged, 2);
}

#[tokio::test]
async fn an_organization_is_seen_and_renamed_by_its_administrators_only() {
    let w = world().await;
    let db = &w.t.db;
    let names = |list: Vec<structure::Organization>| -> Vec<String> {
        list.into_iter().map(|o| o.name).collect()
    };
    assert_eq!(
        names(structure::organizations(db, &w.root).await.unwrap()),
        ["Acme", "Other"]
    );
    assert_eq!(
        names(structure::organizations(db, &w.olga).await.unwrap()),
        ["Acme"]
    );
    // A workspace administrator administers no organization.
    assert!(
        structure::organizations(db, &w.alice)
            .await
            .unwrap()
            .is_empty()
    );

    let seen = structure::organization(db, &w.olga, 1).await.unwrap();
    assert_eq!(seen.organization.name, "Acme");
    let listed: Vec<&str> = seen.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(listed, ["Inventory", "Sandbox"]);
    assert!(!seen.may_delete);
    assert!(
        structure::organization(db, &w.root, 1)
            .await
            .unwrap()
            .may_delete
    );
    for (who, id) in [(&w.alice, 1), (&w.carol, 1), (&w.olga, 2), (&w.root, 99)] {
        refused(
            structure::organization(db, who, id).await,
            ErrorKind::NotFound,
            "organization.not_found",
        );
        refused(
            structure::rename_organization(db, who, id, "X").await,
            ErrorKind::NotFound,
            "organization.not_found",
        );
    }
    let renamed = structure::rename_organization(db, &w.olga, 1, "Acme GmbH")
        .await
        .unwrap();
    assert_eq!(renamed.name, "Acme GmbH");
    assert_eq!(
        scalar_text(&w.t, "SELECT name FROM meta.organization WHERE id = 1").await,
        "Acme GmbH"
    );
    assert_eq!(
        scalar_text(&w.t, "SELECT name FROM meta.organization WHERE id = 2").await,
        "Other"
    );
}

// ---------------------------------------------------------------- workspaces

#[tokio::test]
async fn a_new_workspace_has_its_schemas_its_history_table_and_its_first_administrator() {
    let w = world().await;
    let db = &w.t.db;
    let made = structure::create_workspace(
        db,
        &w.olga,
        1,
        WorkspaceInput {
            name: "Lager Süd".into(),
            main_locale: "de".into(),
            icon: Some("📦".into()),
            color: Some("teal".into()),
            ..WorkspaceInput::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(made.internal_name, "lager_sued");
    assert_eq!(made.settings.main_locale, "de");
    let schema = format!("ws_{}", made.id);
    assert_eq!(
        scalar_text(
            &w.t,
            &format!(
                "SELECT schema_name FROM meta.workspace WHERE id = {}",
                made.id
            )
        )
        .await,
        schema
    );
    let schemas =
        w.t.count(&format!(
            "SELECT count(*) FROM pg_namespace n JOIN pg_roles r ON r.oid = n.nspowner \
             WHERE n.nspname IN ('{schema}', '{schema}_v') AND r.rolname = 'no50kyear_owner'"
        ))
        .await;
    assert_eq!(schemas, 2);
    // The history table: partitioned, row-level security enabled and forced.
    let history = scalar_text(
        &w.t,
        &format!(
            "SELECT relkind::text || relrowsecurity::text || relforcerowsecurity::text \
             || has_schema_privilege('no50kyear_app', '{schema}', 'USAGE')::text \
             || has_table_privilege('no50kyear_app', '{schema}.history', 'SELECT')::text \
             FROM pg_class WHERE oid = '{schema}.history'::regclass"
        ),
    )
    .await;
    // The request role may select from it, and no policy shows it a row yet:
    // each table adds the policy for the history of its own records.
    assert_eq!(history, "ptruetruetruetrue");
    let parts =
        w.t.count(&format!(
            "SELECT count(*) FROM pg_inherits WHERE inhparent = '{schema}.history'::regclass"
        ))
        .await;
    assert_eq!(parts, 1, "the partition of the current month");

    // The creator is its administrator and sees it through row-level security.
    let mut tx = w.olga.begin(db).await.unwrap();
    let mine = structure::memberships(&mut tx).await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].workspace, made);
    assert_eq!(mine[0].role, BaseRole::Admin);
    assert_eq!(mine[0].organization.name, "Acme");
    let catalog = CatalogCache::new().get(&mut tx, made.id).await.unwrap();
    assert_eq!(catalog.workspace.settings.icon.as_deref(), Some("📦"));
    assert!(catalog.apps().is_empty());
    drop(tx);
    // Nobody else does.
    let mut tx = w.alice.begin(db).await.unwrap();
    refused(
        structure::membership(&mut tx, made.id).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    drop(tx);

    // The same name again gets another internal name; a given one that is taken is refused.
    let second = structure::create_workspace(db, &w.root, 1, workspace("Lager Süd"))
        .await
        .unwrap();
    assert_eq!(second.internal_name, "lager_sued_2");
    assert_eq!(second.id, made.id + 1);
    let taken = WorkspaceInput {
        internal_name: "sandbox".into(),
        ..workspace("Another")
    };
    assert_eq!(
        fields(structure::create_workspace(db, &w.olga, 1, taken.clone()).await),
        one("internal_name", "structure.internal_name_taken")
    );
    // Internal names are unique per organization only.
    structure::create_workspace(db, &w.root, 2, taken)
        .await
        .unwrap();
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.audit_log WHERE action = 'workspace.created'")
            .await,
        3
    );
}

#[tokio::test]
async fn a_workspace_is_created_by_administrators_of_the_organization_only() {
    let w = world().await;
    let db = &w.t.db;
    for (who, organization) in [(&w.alice, 1), (&w.bob, 1), (&w.carol, 1), (&w.olga, 2)] {
        refused(
            structure::create_workspace(db, who, organization, workspace("X")).await,
            ErrorKind::NotFound,
            "organization.not_found",
        );
    }
    let bad = WorkspaceInput {
        name: "".into(),
        internal_name: "Not Valid".into(),
        main_locale: "fr".into(),
        icon: Some("far too long for an icon".into()),
        color: Some("#ff0000".into()),
    };
    assert_eq!(
        fields(structure::create_workspace(db, &w.olga, 1, bad).await),
        [
            ("name".to_string(), "structure.name_not_valid"),
            (
                "internal_name".to_string(),
                "structure.internal_name_not_valid"
            ),
            ("icon".to_string(), "structure.icon_not_valid"),
            ("color".to_string(), "structure.color_not_valid"),
            ("main_locale".to_string(), "structure.locale_not_valid"),
        ]
    );
    assert_eq!(w.t.count("SELECT count(*) FROM meta.workspace").await, 3);
    assert_eq!(
        w.t.count("SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'ws\\_%'")
            .await,
        0
    );
}

#[tokio::test]
async fn workspace_settings_are_changed_by_its_administrators_and_those_of_the_organization() {
    let w = world().await;
    let db = &w.t.db;
    let change = |name: &str| WorkspaceInput {
        internal_name: "inventory".into(),
        main_locale: "de".into(),
        color: Some("blue".into()),
        ..workspace(name)
    };
    // Viewer of 1, editor of 2: they see it, they may not change it.
    refused(
        structure::update_workspace(db, &w.bob, 1, change("X")).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        structure::update_workspace(db, &w.alice, 2, change("X")).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    // Not a member, not an administrator of that organization: it does not exist.
    for (who, id) in [(&w.carol, 1), (&w.alice, 3), (&w.olga, 3), (&w.bob, 2)] {
        refused(
            structure::update_workspace(db, who, id, change("X")).await,
            ErrorKind::NotFound,
            "workspace.not_found",
        );
    }
    let before = rev(&w.t).await;
    let changed = structure::update_workspace(db, &w.alice, 1, change("Lager"))
        .await
        .unwrap();
    assert_eq!(
        (changed.name.as_str(), changed.settings.color.as_deref()),
        ("Lager", Some("blue"))
    );
    assert_eq!(rev(&w.t).await, before + 1);
    // Olga and Root administer the organization without being members.
    structure::update_workspace(db, &w.olga, 1, change("Lager 2"))
        .await
        .unwrap();
    structure::update_workspace(db, &w.root, 1, change("Lager 3"))
        .await
        .unwrap();
    assert_eq!(
        scalar_text(
            &w.t,
            "SELECT name || ' ' || (settings->>'color') || ' ' || (settings->>'v') FROM meta.workspace WHERE id = 1"
        )
        .await,
        "Lager 3 blue 1"
    );
    // The internal name can change, but not to one that is taken.
    let rename = |to: &str| WorkspaceInput {
        internal_name: to.into(),
        ..change("Lager")
    };
    assert_eq!(
        fields(structure::update_workspace(db, &w.alice, 1, rename("sandbox")).await),
        one("internal_name", "structure.internal_name_taken")
    );
    let renamed = structure::update_workspace(db, &w.alice, 1, rename("lager"))
        .await
        .unwrap();
    assert_eq!(renamed.internal_name, "lager");
    // Nothing else changed.
    assert_eq!(
        scalar_text(
            &w.t,
            "SELECT string_agg(name, ',' ORDER BY id) FROM meta.workspace WHERE id <> 1"
        )
        .await,
        "Sandbox,Other"
    );
}

#[tokio::test]
async fn a_workspace_is_deleted_by_an_administrator_of_the_organization_who_confirms() {
    let w = world().await;
    let db = &w.t.db;
    let made = structure::create_workspace(db, &w.olga, 1, workspace("Short lived"))
        .await
        .unwrap();
    let schema = format!("ws_{}", made.id);
    // An administrator of the workspace alone may not; others do not see it.
    refused(
        structure::delete_workspace(db, &w.alice, 1, "inventory").await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    for who in [&w.alice, &w.carol] {
        refused(
            structure::delete_workspace(db, who, made.id, "short_lived").await,
            ErrorKind::NotFound,
            "workspace.not_found",
        );
    }
    // Not while it is in use: it is archived first.
    refused(
        structure::delete_workspace(db, &w.olga, made.id, "short_lived").await,
        ErrorKind::Conflict,
        "workspace.not_archived",
    );
    structure::archive_workspace(db, &w.olga, made.id, true)
        .await
        .unwrap();
    assert_eq!(
        fields(structure::delete_workspace(db, &w.olga, made.id, "Short lived").await),
        one("confirmation", "structure.confirmation_wrong")
    );
    assert_eq!(schemas(&w.t, &schema).await, 2);

    structure::delete_workspace(db, &w.olga, made.id, "short_lived")
        .await
        .unwrap();
    assert_eq!(schemas(&w.t, &schema).await, 0);
    let left = w
        .t
        .count(&format!(
            "SELECT (SELECT count(*) FROM meta.workspace WHERE id = {0}) + (SELECT count(*) FROM meta.membership WHERE workspace_id = {0})",
            made.id
        ))
        .await;
    assert_eq!(left, 0);
    assert_eq!(w.t.count("SELECT count(*) FROM meta.workspace").await, 3);

    // A workspace with a catalog goes with all of it (the sample has no schemas).
    structure::archive_workspace(db, &w.root, 1, true)
        .await
        .unwrap();
    structure::delete_workspace(db, &w.root, 1, "inventory")
        .await
        .unwrap();
    let rows = w
        .t
        .count(
            "SELECT (SELECT count(*) FROM meta.app WHERE workspace_id = 1) + (SELECT count(*) FROM meta.field WHERE workspace_id = 1) \
             + (SELECT count(*) FROM meta.session WHERE workspace_id = 1)",
        )
        .await;
    assert_eq!(rows, 0);
    // Workspace 3 of the other organization is untouched.
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.tbl WHERE workspace_id = 3")
            .await,
        1
    );
}

#[tokio::test]
async fn an_archived_workspace_is_closed_to_its_members_and_can_be_restored() {
    let w = world().await;
    let db = &w.t.db;
    // Not by an administrator of the workspace, not by strangers.
    refused(
        structure::archive_workspace(db, &w.alice, 1, true).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        structure::archive_workspace(db, &w.carol, 1, true).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    let before = rev(&w.t).await;
    structure::archive_workspace(db, &w.olga, 1, true)
        .await
        .unwrap();
    // A second time changes nothing.
    structure::archive_workspace(db, &w.olga, 1, true)
        .await
        .unwrap();
    assert_eq!(rev(&w.t).await, before + 1);

    // Alice, its administrator, has no workspace 1 any more; her other one is there.
    let mut tx = w.alice.begin(db).await.unwrap();
    let mine: Vec<i64> = structure::memberships(&mut tx)
        .await
        .unwrap()
        .iter()
        .map(|m| m.workspace.id)
        .collect();
    assert_eq!(mine, [2]);
    drop(tx);
    let not_found = (ErrorKind::NotFound, "workspace.not_found");
    refused(
        structure::create_app(db, &w.alice, 1, app("X")).await,
        not_found.0,
        not_found.1,
    );
    refused(
        structure::update_workspace(db, &w.alice, 1, workspace("X")).await,
        not_found.0,
        not_found.1,
    );
    refused(
        structure::update_workspace(db, &w.olga, 1, workspace("X")).await,
        not_found.0,
        not_found.1,
    );
    refused(
        structure::join_workspace(db, &w.olga, 1).await,
        not_found.0,
        not_found.1,
    );
    refused(
        structure::archive_workspace(db, &w.alice, 1, false).await,
        not_found.0,
        not_found.1,
    );
    // The organization still lists it, marked.
    let seen = structure::organization(db, &w.olga, 1).await.unwrap();
    let marks: Vec<(i64, bool)> = seen.workspaces.iter().map(|w| (w.id, w.archived)).collect();
    assert_eq!(marks, [(1, true), (2, false)]);

    // Restored, everything is as before: nothing was lost.
    structure::archive_workspace(db, &w.root, 1, false)
        .await
        .unwrap();
    let mut tx = w.alice.begin(db).await.unwrap();
    assert_eq!(structure::memberships(&mut tx).await.unwrap().len(), 2);
    drop(tx);
    structure::create_app(db, &w.alice, 1, app("X"))
        .await
        .unwrap();
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.tbl WHERE workspace_id = 1")
            .await,
        3
    );
    assert_eq!(
        scalar_text(
            &w.t,
            "SELECT string_agg(action, ',' ORDER BY id) FROM meta.audit_log WHERE action LIKE 'workspace.%'"
        )
        .await,
        "workspace.archived,workspace.restored"
    );
}

#[tokio::test]
async fn an_administrator_of_the_organization_sees_inside_a_workspace_by_joining_it() {
    let w = world().await;
    let db = &w.t.db;
    // Before: Olga administers the organization and is not inside workspace 1.
    refused(
        structure::create_app(db, &w.olga, 1, app("X")).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    // Joining is for administrators of that organization (or the instance).
    for (who, ws, kind, code) in [
        (&w.alice, 1, ErrorKind::Forbidden, "structure.forbidden"),
        (&w.bob, 1, ErrorKind::Forbidden, "structure.forbidden"),
        (&w.carol, 1, ErrorKind::NotFound, "workspace.not_found"),
        (&w.olga, 3, ErrorKind::NotFound, "workspace.not_found"),
    ] {
        refused(structure::join_workspace(db, who, ws).await, kind, code);
    }
    let before = scalar_text(&w.t, "SELECT count(*)::text FROM meta.membership").await;
    assert_eq!(before, "6");

    structure::join_workspace(db, &w.olga, 1).await.unwrap();
    structure::join_workspace(db, &w.olga, 1).await.unwrap();
    structure::join_workspace(db, &w.root, 3).await.unwrap();
    let mut tx = w.olga.begin(db).await.unwrap();
    let mine = structure::memberships(&mut tx).await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!((mine[0].workspace.id, mine[0].role), (1, BaseRole::Admin));
    drop(tx);
    structure::create_app(db, &w.olga, 1, app("From Olga"))
        .await
        .unwrap();
    // Olga did not get into workspace 2, and nobody else's role changed.
    assert_eq!(w.t.count("SELECT count(*) FROM meta.membership").await, 8);
    assert_eq!(
        w.t.count(&format!(
            "SELECT count(*) FROM meta.membership WHERE user_id = '{}'",
            w.olga.user_id
        ))
        .await,
        1
    );
    // Each joining is in the audit log once.
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.audit_log WHERE action = 'workspace.joined'")
            .await,
        2
    );
}

// ---------------------------------------------------------------- apps

#[tokio::test]
async fn apps_are_created_changed_and_deleted_by_workspace_administrators() {
    let w = world().await;
    let db = &w.t.db;
    let cache = CatalogCache::new();
    let before = rev(&w.t).await;

    let made = structure::create_app(
        db,
        &w.alice,
        1,
        AppInput {
            name: "Einkauf".into(),
            icon: Some("🛒".into()),
            color: Some("green".into()),
            // Workspace 1 is written in German: "de" is the name itself and is ignored.
            translations: vec![
                ("en".into(), "Purchasing".into()),
                ("de".into(), "ignored".into()),
            ],
            ..AppInput::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(made, "einkauf");
    assert_eq!(rev(&w.t).await, before + 1);

    let mut tx = w.alice.begin(db).await.unwrap();
    let catalog = cache.get(&mut tx, 1).await.unwrap();
    let app_names: Vec<&str> = catalog
        .apps()
        .iter()
        .map(|a| a.internal_name.as_str())
        .collect();
    assert_eq!(app_names, ["inventory", "einkauf"]);
    let new = catalog.app("einkauf").unwrap();
    assert_eq!(
        (new.icon.as_deref(), new.color.as_deref(), new.hidden),
        (Some("🛒"), Some("green"), false)
    );
    assert_eq!(
        catalog.label(Labelled::App, new.id, Locale::En, &new.name),
        "Purchasing"
    );
    assert_eq!(
        catalog.label(Labelled::App, new.id, Locale::De, &new.name),
        "Einkauf"
    );
    drop(tx);
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.translation WHERE object_kind = 'app'")
            .await,
        1
    );

    // A second one with the same name, one with a given name that is taken.
    assert_eq!(
        structure::create_app(db, &w.alice, 1, app("Einkauf"))
            .await
            .unwrap(),
        "einkauf_2"
    );
    let taken = AppInput {
        internal_name: "inventory".into(),
        ..app("Zweites Lager")
    };
    assert_eq!(
        fields(structure::create_app(db, &w.alice, 1, taken.clone()).await),
        one("internal_name", "structure.internal_name_taken")
    );

    // Change: a new internal name, hidden, the translation removed.
    let changed = structure::update_app(
        db,
        &w.alice,
        1,
        "einkauf",
        AppInput {
            name: "Beschaffung".into(),
            internal_name: "purchasing".into(),
            hidden: true,
            translations: vec![("en".into(), "".into())],
            ..AppInput::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(changed, "purchasing");
    let mut tx = w.alice.begin(db).await.unwrap();
    let catalog = cache.get(&mut tx, 1).await.unwrap();
    assert!(catalog.app("einkauf").is_none());
    let app_now = catalog.app("purchasing").unwrap();
    assert_eq!(
        (
            app_now.name.as_str(),
            app_now.icon.as_deref(),
            app_now.hidden
        ),
        ("Beschaffung", None, true)
    );
    assert_eq!(
        catalog.label(Labelled::App, app_now.id, Locale::En, &app_now.name),
        "Beschaffung"
    );
    drop(tx);
    assert_eq!(
        fields(structure::update_app(db, &w.alice, 1, "purchasing", taken).await),
        one("internal_name", "structure.internal_name_taken")
    );
    refused(
        structure::update_app(db, &w.alice, 1, "einkauf", app("X")).await,
        ErrorKind::NotFound,
        "app.not_found",
    );

    // Delete: not while it has tables.
    refused(
        structure::delete_app(db, &w.alice, 1, "inventory").await,
        ErrorKind::Conflict,
        "app.not_empty",
    );
    structure::delete_app(db, &w.alice, 1, "purchasing")
        .await
        .unwrap();
    refused(
        structure::delete_app(db, &w.alice, 1, "purchasing").await,
        ErrorKind::NotFound,
        "app.not_found",
    );

    // Every change is in the structure log with what was there before and after.
    let log = scalar_text(
        &w.t,
        "SELECT string_agg(class || ':' || coalesce(before->'app'->>'internal_name', '-') || '>' \
         || coalesce(after->'app'->>'internal_name', '-'), ' ' ORDER BY id) FROM meta.structure_migration WHERE workspace_id = 1",
    )
    .await;
    assert_eq!(
        log,
        "instant:->einkauf instant:->einkauf_2 instant:einkauf>purchasing destructive:purchasing>-"
    );
    assert_eq!(
        scalar_text(
            &w.t,
            "SELECT string_agg(DISTINCT actor::text, ',') FROM meta.structure_migration"
        )
        .await,
        w.alice.user_id.to_string()
    );
    assert_eq!(rev(&w.t).await, before + 4);
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.translation WHERE object_kind = 'app'")
            .await,
        0
    );
}

#[tokio::test]
async fn nobody_but_a_workspace_administrator_touches_its_apps() {
    let w = world().await;
    let db = &w.t.db;
    let before = state(&w.t).await;

    // (who, workspace, what they get): viewer and editor see the workspace;
    // everybody else gets "not found", also administrators of the
    // organization or the instance who are not members.
    let forbidden = (ErrorKind::Forbidden, "structure.forbidden");
    let not_found = (ErrorKind::NotFound, "workspace.not_found");
    for (who, ws, (kind, code)) in [
        (&w.bob, 1, forbidden),
        (&w.alice, 2, forbidden),
        (&w.olga, 1, not_found),
        (&w.root, 1, not_found),
        (&w.root, 3, not_found),
        (&w.carol, 1, not_found),
        (&w.carol, 2, not_found),
        (&w.alice, 3, not_found),
        (&w.bob, 3, not_found),
        (&w.olga, 3, not_found),
        (&w.alice, 99, not_found),
    ] {
        refused(
            structure::create_app(db, who, ws, app("X")).await,
            kind,
            code,
        );
        // "inventory" exists in workspace 1 and "other" in workspace 3.
        for name in ["inventory", "other"] {
            refused(
                structure::update_app(db, who, ws, name, app("X")).await,
                kind,
                code,
            );
            refused(structure::delete_app(db, who, ws, name).await, kind, code);
        }
    }
    // Alice administers workspace 1; an app of workspace 3 is not there for her.
    refused(
        structure::update_app(db, &w.alice, 1, "other", app("X")).await,
        ErrorKind::NotFound,
        "app.not_found",
    );
    refused(
        structure::delete_app(db, &w.alice, 1, "other").await,
        ErrorKind::NotFound,
        "app.not_found",
    );
    assert_eq!(state(&w.t).await, before);
}

#[tokio::test]
async fn bad_input_for_an_app_is_named_field_by_field() {
    let w = world().await;
    let bad = AppInput {
        name: "x".repeat(201),
        internal_name: "9lives".into(),
        icon: Some("line\nbreak".into()),
        color: Some("mauve".into()),
        hidden: false,
        nav_hidden: false,
        access_roles: None,
        translations: vec![("fr".into(), "Achats".into())],
    };
    assert_eq!(
        fields(structure::create_app(&w.t.db, &w.alice, 1, bad).await),
        [
            ("name".to_string(), "structure.name_not_valid"),
            (
                "internal_name".to_string(),
                "structure.internal_name_not_valid"
            ),
            ("icon".to_string(), "structure.icon_not_valid"),
            ("color".to_string(), "structure.color_not_valid"),
            ("label_fr".to_string(), "structure.name_not_valid"),
        ]
    );
}

// ---------------------------------------------------------------- the caller

#[tokio::test]
async fn a_session_that_ended_or_an_account_that_was_disabled_changes_nothing() {
    let w = world().await;
    let db = &w.t.db;
    // Olga logs out; her principal is still in the hands of a request.
    w.t.owner_sql(&format!(
        "DELETE FROM meta.session WHERE user_id = '{}'",
        w.olga.user_id
    ))
    .await;
    refused(
        structure::create_workspace(db, &w.olga, 1, workspace("X")).await,
        ErrorKind::Unauthenticated,
        "auth.required",
    );
    w.t.owner_sql("UPDATE meta.usr SET state = 'disabled' WHERE email = 'alice@example.org'")
        .await;
    refused(
        structure::create_app(db, &w.alice, 1, app("X")).await,
        ErrorKind::Unauthenticated,
        "auth.required",
    );
    refused(
        structure::organizations(db, &w.alice).await,
        ErrorKind::Unauthenticated,
        "auth.required",
    );
    // A membership with the role "none" is no membership.
    w.t.owner_sql("UPDATE meta.membership SET base_role = 'none' WHERE workspace_id = 3")
        .await;
    refused(
        structure::create_app(db, &w.carol, 3, app("X")).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    // An archived workspace is not changed either.
    w.t.owner_sql("UPDATE meta.workspace SET state = 'archived' WHERE id = 2")
        .await;
    refused(
        structure::update_workspace(db, &w.root, 2, workspace("X")).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    let _ = &w.auth;
}

#[tokio::test]
async fn the_start_page_list_holds_the_callers_workspaces_with_their_roles() {
    let w = world().await;
    let db = &w.t.db;
    let list = |who: &Principal| {
        let who = who.clone();
        async move {
            let mut tx = who.begin(db).await.unwrap();
            structure::memberships(&mut tx)
                .await
                .unwrap()
                .into_iter()
                .map(|m| format!("{}/{}:{}", m.organization.name, m.workspace.name, m.role))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        list(&w.alice).await,
        ["Acme/Inventory:admin", "Acme/Sandbox:editor"]
    );
    assert_eq!(list(&w.bob).await, ["Acme/Inventory:viewer"]);
    assert_eq!(list(&w.carol).await, ["Other/Other:admin"]);
    assert!(list(&w.root).await.is_empty());
    assert!(list(&w.olga).await.is_empty());
}

#[tokio::test]
async fn next_months_history_partition_is_made_for_workspaces_in_use() {
    let w = world().await;
    let db = &w.t.db;
    let workspace = |name: &str| WorkspaceInput {
        name: name.into(),
        main_locale: "en".into(),
        ..WorkspaceInput::default()
    };
    let used = structure::create_workspace(db, &w.root, 1, workspace("Used"))
        .await
        .unwrap();
    let idle = structure::create_workspace(db, &w.root, 1, workspace("Idle"))
        .await
        .unwrap();
    let archived = structure::create_workspace(db, &w.root, 1, workspace("Archived"))
        .await
        .unwrap();
    // "Idle" has no partition of this month (it was not written to for a while).
    w.t.owner_sql(&format!(
        "DROP TABLE ws_{}.history_{}",
        idle.id,
        scalar_text(&w.t, "SELECT to_char(now(), 'YYYY_MM')").await
    ))
    .await;
    structure::archive_workspace(db, &w.root, archived.id, true)
        .await
        .unwrap();
    let partitions = |id: i64| {
        let sql = format!(
            "SELECT coalesce(string_agg(c.relname, ',' ORDER BY c.relname), '') FROM pg_inherits i \
             JOIN pg_class c ON c.oid = i.inhrelid WHERE i.inhparent = 'ws_{id}.history'::regclass"
        );
        let t = &w.t;
        async move { scalar_text(t, &sql).await }
    };
    let this = scalar_text(&w.t, "SELECT 'history_' || to_char(now(), 'YYYY_MM')").await;
    let next = scalar_text(
        &w.t,
        "SELECT 'history_' || to_char(now() + interval '1 month', 'YYYY_MM')",
    )
    .await;

    // Only the workspace in use gets one; the sample workspaces have no schema at all.
    assert_eq!(
        no50kyear_ddl::history::make_next_partitions(db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(partitions(used.id).await, format!("{this},{next}"));
    assert_eq!(partitions(idle.id).await, "");
    assert_eq!(partitions(archived.id).await, this);
    // Again: nothing new, no error.
    assert_eq!(
        no50kyear_ddl::history::make_next_partitions(db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(partitions(used.id).await, format!("{this},{next}"));
    // The bounds are whole months in UTC, one after the other.
    let bounds = scalar_text(
        &w.t,
        &format!(
            "SELECT string_agg(pg_get_expr(c.relpartbound, c.oid), ' | ' ORDER BY c.relname) FROM pg_inherits i \
             JOIN pg_class c ON c.oid = i.inhrelid WHERE i.inhparent = 'ws_{}.history'::regclass",
            used.id
        ),
    )
    .await;
    let months: Vec<&str> = bounds.split(" | ").collect();
    let end_of_first = months[0].split("TO (").nth(1).unwrap();
    let start_of_second = months[1]
        .split("FROM (")
        .nth(1)
        .unwrap()
        .split(") TO")
        .next()
        .unwrap();
    assert_eq!(
        end_of_first.trim_end_matches(')'),
        start_of_second,
        "{bounds}"
    );
    assert!(start_of_second.contains("-01 00:00:00+00"), "{bounds}");

    no50kyear_ddl::history::ensure_schedule(db.owner())
        .await
        .unwrap();
    no50kyear_ddl::history::ensure_schedule(db.owner())
        .await
        .unwrap();
    assert_eq!(
        w.t.count("SELECT count(*) FROM meta.job_schedule WHERE kind = 'history.partitions' AND workspace_id IS NULL")
            .await,
        1
    );
}
