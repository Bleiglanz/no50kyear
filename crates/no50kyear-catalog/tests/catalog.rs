// SPDX-License-Identifier: MIT OR Apache-2.0

//! Loading and caching the catalog as `no50kyear_app`, against PostgreSQL.

use no50kyear_catalog::cache::{self, CatalogCache};
use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::load;
use no50kyear_catalog::testing::{TestDb, who};
use no50kyear_core::ErrorKind;
use no50kyear_core::catalog::{Action, FieldType, Labelled, Locale, RelationKind};
use std::time::Duration;

async fn inventory() -> TestDb {
    TestDb::migrated().await.with_inventory().await
}

#[tokio::test]
async fn a_member_loads_the_catalog_of_the_workspace() {
    let t = inventory().await;
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let c = load::load(&mut tx, 1)
        .await
        .unwrap()
        .expect("alice is a member");

    assert_eq!(
        (
            c.workspace.schema_name.as_str(),
            c.workspace.settings.main_locale.as_str()
        ),
        ("ws_1", "de")
    );
    assert_eq!(c.apps().len(), 1);
    let tables: Vec<&str> = c
        .tables()
        .iter()
        .map(|t| t.internal_name.as_str())
        .collect();
    assert_eq!(tables, ["items", "categories", "suppliers"]);

    let items = c.table("items").unwrap();
    let fields: Vec<(&str, FieldType, Option<&str>)> = items
        .active_fields()
        .map(|f| (f.internal_name.as_str(), f.ty, f.physical_column.as_deref()))
        .collect();
    assert_eq!(
        fields,
        [
            ("name", FieldType::Text, Some("f_10")),
            ("stock", FieldType::Number, Some("f_11")),
            ("status", FieldType::Choice, Some("f_12")),
            ("category", FieldType::LinkOne, Some("f_13")),
            ("suppliers", FieldType::LinkMany, None),
        ]
    );
    assert_eq!(
        items.display_field_id,
        Some(items.field("name").unwrap().id)
    );
    assert!(items.field("name").unwrap().required && items.field("name").unwrap().searchable);

    let category = items.field("category").unwrap();
    assert_eq!(
        c.relation(category.link.as_ref().unwrap().relation_id)
            .unwrap()
            .kind,
        RelationKind::One
    );
    assert_eq!(
        c.other_side(category).unwrap().tbl_id,
        c.table("categories").unwrap().id
    );

    let status = items.field("status").unwrap();
    let labels: Vec<&str> = c
        .choice_options(status.id)
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(labels, ["aktiv", "gesperrt", "ausgelaufen"]);
    assert_eq!(
        c.label(Labelled::ChoiceOption, 1, Locale::En, "aktiv"),
        "active"
    );
    assert_eq!(
        c.label(Labelled::Table, items.id, Locale::En, &items.name),
        "Items"
    );
    assert_eq!(
        c.label(Labelled::Table, items.id, Locale::De, &items.name),
        "Artikel"
    );

    let read = c.rule(items.id, Action::Read).unwrap();
    assert_eq!(read.roles, ["editor", "viewer", "r1"]);
    assert_eq!(read.condition.as_ref().unwrap().expr["op"], "ne");
    assert!(c.rule(items.id, Action::Edit).unwrap().condition.is_none());
    assert!(c.rule(items.id, Action::Delete).is_none());

    let view = c.view(items.id, "all").unwrap();
    assert!(view.is_default);
    assert_eq!(view.def.body["columns"][1], "stock");
}

#[tokio::test]
async fn nobody_else_gets_that_catalog() {
    let t = inventory().await;
    for token in [who::CAROL, who::DAVE, who::EXPIRED, "guess", ""] {
        let mut tx = begin_session(&t.db.app, token).await.unwrap();
        assert!(
            load::load(&mut tx, 1).await.unwrap().is_none(),
            "token {token:?}"
        );
    }
    // Without any session setting at all.
    let mut conn = t.db.app.acquire().await.unwrap();
    assert!(load::load(&mut conn, 1).await.unwrap().is_none());
    // Carol's own workspace has a table with the same physical name; she gets hers.
    let mut tx = begin_session(&t.db.app, who::CAROL).await.unwrap();
    let hers = load::load(&mut tx, 3).await.unwrap().unwrap();
    assert_eq!(hers.table("things").unwrap().physical_name, "t_1");
    assert!(hers.table("items").is_none());
}

#[tokio::test]
async fn an_api_key_sees_its_workspace_only() {
    let t = inventory().await;
    t.owner_sql(
        "INSERT INTO meta.membership VALUES (2, '00000000-0000-7000-8000-0000000000e1', 'editor')",
    )
    .await;
    let mut tx = begin_session(&t.db.app, who::KEY).await.unwrap();
    assert!(load::load(&mut tx, 1).await.unwrap().is_some());
    assert!(
        load::load(&mut tx, 2).await.unwrap().is_none(),
        "the key is bound to workspace 1"
    );
}

#[tokio::test]
async fn the_cache_loads_once_and_reloads_after_a_structure_change() {
    let t = inventory().await;
    let cache = CatalogCache::new();

    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let first = cache.get(&mut tx, 1).await.unwrap();
    let again = cache.get(&mut tx, 1).await.unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &again));
    assert_eq!(cache.loads(), 1);
    drop(tx);

    // Another member is served from the cache.
    let mut tx = begin_session(&t.db.app, who::BOB).await.unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &first,
        &cache.get(&mut tx, 1).await.unwrap()
    ));
    assert_eq!(cache.loads(), 1);
    drop(tx);

    // A structure change as the owner: a new field, announced in the same transaction.
    let mut change = t.db.owner().begin().await.unwrap();
    sqlx::query(
        "INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position) \
         VALUES (1, 1, 'Preis', 'price', 'f_14', 'number', 6)",
    )
    .execute(&mut *change)
    .await
    .unwrap();
    cache::announce_change(&mut change, 1).await.unwrap();

    // Not committed yet: readers still see, and get, the old structure.
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    assert!(
        cache
            .get(&mut tx, 1)
            .await
            .unwrap()
            .table("items")
            .unwrap()
            .field("price")
            .is_none()
    );
    drop(tx);
    change.commit().await.unwrap();

    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let fresh = cache.get(&mut tx, 1).await.unwrap();
    assert!(fresh.table("items").unwrap().field("price").is_some());
    assert_eq!(
        fresh.workspace.structure_rev,
        first.workspace.structure_rev + 1
    );
    assert_eq!(cache.loads(), 2);
}

#[tokio::test]
async fn a_cached_catalog_is_not_handed_to_a_session_outside_the_workspace() {
    let t = inventory().await;
    let cache = CatalogCache::new();
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    cache.get(&mut tx, 1).await.unwrap();
    drop(tx);
    assert!(cache.contains(1));

    for token in [who::CAROL, who::DAVE, who::EXPIRED, "guess", ""] {
        let mut tx = begin_session(&t.db.app, token).await.unwrap();
        let err = cache.get(&mut tx, 1).await.unwrap_err();
        assert_eq!(
            (err.kind, err.code),
            (ErrorKind::NotFound, "workspace.not_found"),
            "token {token:?}"
        );
    }
    // A workspace that does not exist answers the same way.
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let missing = cache.get(&mut tx, 999).await.unwrap_err();
    assert_eq!(
        (missing.kind, missing.code),
        (ErrorKind::NotFound, "workspace.not_found")
    );
    assert_eq!(cache.loads(), 1);
}

#[tokio::test]
async fn a_member_who_is_removed_loses_the_cached_catalog_at_once() {
    let t = inventory().await;
    let cache = CatalogCache::new();
    let mut tx = begin_session(&t.db.app, who::BOB).await.unwrap();
    cache.get(&mut tx, 1).await.unwrap();
    drop(tx);
    t.owner_sql("DELETE FROM meta.membership WHERE workspace_id = 1 AND user_id = '00000000-0000-7000-8000-00000000000b'").await;
    let mut tx = begin_session(&t.db.app, who::BOB).await.unwrap();
    assert_eq!(
        cache.get(&mut tx, 1).await.unwrap_err().code,
        "workspace.not_found"
    );
}

#[tokio::test]
async fn a_notification_evicts_the_entry() {
    let t = inventory().await;
    let cache = CatalogCache::new();
    let listener = cache::listen(cache.clone(), &t.db.app).await.unwrap();

    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    cache.get(&mut tx, 1).await.unwrap();
    cache.get(&mut tx, 2).await.unwrap();
    drop(tx);
    assert!(cache.contains(1) && cache.contains(2));

    let mut change = t.db.owner().begin().await.unwrap();
    cache::announce_change(&mut change, 1).await.unwrap();
    change.commit().await.unwrap();

    let mut waited = 0;
    while cache.contains(1) && waited < 200 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        waited += 1;
    }
    assert!(
        !cache.contains(1),
        "the announced workspace must be evicted"
    );
    assert!(cache.contains(2), "other workspaces stay cached");
    listener.abort();
}

#[tokio::test]
async fn rows_this_release_cannot_read_are_an_internal_error_naming_the_row() {
    let t = inventory().await;
    t.owner_sql("UPDATE meta.field SET settings = '{\"v\": 7}' WHERE internal_name = 'stock'")
        .await;
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let err = load::load(&mut tx, 1).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "catalog: field 2: field settings: version 7 is newer than this release understands (1)"
    );

    let cache = CatalogCache::new();
    let err = cache.get(&mut tx, 1).await.unwrap_err();
    assert_eq!((err.kind, err.code), (ErrorKind::Internal, "internal"));
    assert_eq!(
        err.to_string(),
        "internal",
        "the cause stays out of the text shown to users"
    );
}
