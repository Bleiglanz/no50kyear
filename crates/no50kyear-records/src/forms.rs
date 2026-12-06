// SPDX-License-Identifier: MIT OR Apache-2.0

//! The layout of the form of a table: saved and removed by the
//! administrators of the workspace (ADR 6 §4), on the request transaction.
//!
//! A table has at most one layout that is used, its default one. Without
//! one the form is made from the fields in their order. A layout says
//! where things are; it gives nobody a field they may not read or write —
//! the form asks the record service about that as before.

use crate::{Records, forbidden, internal};
use no50kyear_core::catalog::{
    FORM_COLUMNS_MAX, FORM_ITEMS_MAX, FORM_SECTIONS_MAX, FORM_TABS_MAX, FieldState, FieldType,
    FormDef, FormItem,
};
use no50kyear_core::document::encode;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::PgConnection;

/// The longest label and heading, in characters.
const TEXT_MAX: usize = 200;

fn problem(code: FieldError) -> Error {
    Error::not_valid(vec![code])
}

impl Records<'_> {
    /// Whether a layout holds together for this table: its sizes, and that
    /// every field it names is there — once, and of the right kind.
    pub fn check_form(&self, def: &FormDef) -> Result<(), Error> {
        let text_ok =
            |text: &str| text.chars().count() <= TEXT_MAX && !text.chars().any(char::is_control);
        if def.tabs.is_empty() || def.tabs.len() > FORM_TABS_MAX {
            return Err(problem(FieldError::new("layout", "form.size_not_valid")));
        }
        if def.roles.len() > 50
            || def
                .roles
                .iter()
                .any(|r| !no50kyear_core::catalog::is_role_token(r))
        {
            return Err(problem(FieldError::new("roles", "form.roles_not_valid")));
        }
        let mut seen: Vec<&str> = Vec::new();
        for tab in &def.tabs {
            if tab.sections.len() > FORM_SECTIONS_MAX || !text_ok(&tab.label) {
                return Err(problem(FieldError::new("layout", "form.size_not_valid")));
            }
            for section in &tab.sections {
                if section
                    .visible_if
                    .as_ref()
                    .is_some_and(|c| self.condition(c).is_err())
                {
                    return Err(problem(
                        FieldError::new("layout", "form.condition_not_valid")
                            .param("field", &section.label),
                    ));
                }
                if !(1..=FORM_COLUMNS_MAX).contains(&section.columns)
                    || section.items.len() > FORM_ITEMS_MAX
                    || !text_ok(&section.label)
                {
                    return Err(problem(FieldError::new("layout", "form.size_not_valid")));
                }
                for item in &section.items {
                    let (name, list) = match item {
                        FormItem::Heading { text } => {
                            if text.trim().is_empty() || !text_ok(text) {
                                return Err(problem(FieldError::new(
                                    "layout",
                                    "form.text_not_valid",
                                )));
                            }
                            continue;
                        }
                        FormItem::Separator => continue,
                        // A script that is gone is said so when the button is
                        // pressed; its name must be one a script can have.
                        FormItem::Button { label, script } => {
                            if label.trim().is_empty()
                                || !text_ok(label)
                                || !no50kyear_core::catalog::is_internal_name(script)
                            {
                                return Err(problem(FieldError::new(
                                    "layout",
                                    "form.button_not_valid",
                                )));
                            }
                            continue;
                        }
                        // Like a button, a component that is gone shows that
                        // it is; its props are checked as on a page.
                        FormItem::Component { script, props } => {
                            let fits = no50kyear_core::catalog::is_internal_name(script)
                                && crate::pages::checked_props(props)
                                    .is_ok_and(|checked| checked.len() == props.len());
                            if !fits {
                                return Err(problem(FieldError::new(
                                    "layout",
                                    "form.component_not_valid",
                                )));
                            }
                            continue;
                        }
                        FormItem::Field {
                            field,
                            label,
                            width,
                            visible_if,
                            editable_if,
                            ..
                        } => {
                            // A condition of the form is one on this table.
                            if [visible_if, editable_if]
                                .into_iter()
                                .flatten()
                                .any(|c| self.condition(c).is_err())
                            {
                                return Err(problem(
                                    FieldError::new("layout", "form.condition_not_valid")
                                        .param("field", field),
                                ));
                            }
                            if !(1..=section.columns).contains(width)
                                || label
                                    .as_deref()
                                    .is_some_and(|l| l.trim().is_empty() || !text_ok(l))
                            {
                                return Err(problem(
                                    FieldError::new("layout", "form.field_not_valid")
                                        .param("field", field),
                                ));
                            }
                            (field.as_str(), None)
                        }
                        FormItem::Links { field } => (field.as_str(), Some(FieldType::LinkMany)),
                        FormItem::Embedded { field } => (field.as_str(), Some(FieldType::LinkOne)),
                    };
                    let known = self
                        .table
                        .fields
                        .iter()
                        .find(|f| f.internal_name == name && f.state == FieldState::Active)
                        .filter(|f| match list {
                            Some(ty) => f.ty == ty,
                            None => f.ty != FieldType::LinkMany,
                        });
                    if known.is_none() {
                        return Err(problem(
                            FieldError::new("layout", "form.field_unknown").param("field", name),
                        ));
                    }
                    if seen.contains(&name) {
                        return Err(problem(
                            FieldError::new("layout", "form.field_twice").param("field", name),
                        ));
                    }
                    seen.push(name);
                }
            }
        }
        Ok(())
    }

    /// Saves a layout of the form of this table: `default`, or another
    /// one by its name (an internal name), for the roles it names. `rev` is
    /// the revision of the layout that was changed; None for a new one.
    pub async fn save_form(
        &self,
        conn: &mut PgConnection,
        name: &str,
        def: &FormDef,
        rev: Option<i64>,
    ) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let default = name == "default";
        if !no50kyear_core::catalog::is_internal_name(name) {
            return Err(problem(FieldError::new("name", "form.name_not_valid")));
        }
        if !default && def.roles.is_empty() {
            return Err(problem(FieldError::new("roles", "form.roles_missing")));
        }
        self.check_form(def)?;
        let mut def = def.clone();
        if default {
            def.roles.clear();
        }
        let stale =
            |current: i64| Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current);
        let current = self
            .catalog
            .forms(self.table.id)
            .into_iter()
            .find(|f| f.name == name);
        let done = match (current, rev) {
            (Some(current), Some(rev)) => sqlx::query(
                "UPDATE meta.form_layout SET def = $3, rev = rev + 1, \
                        updated_by = (SELECT meta.ctx_user()), updated_at = now() \
                 WHERE id = $1 AND rev = $2",
            )
            .bind(current.id)
            .bind(rev)
            .bind(encode(&def))
            .execute(&mut *conn)
            .await
            .map_err(internal)?
            .rows_affected(),
            // Someone else made one in the meantime.
            (Some(current), None) => return Err(stale(current.rev)),
            (None, _) => sqlx::query(
                "INSERT INTO meta.form_layout (workspace_id, tbl_id, name, is_default, def, updated_by) \
                 VALUES ($1, $2, $3, $4, $5, (SELECT meta.ctx_user()))",
            )
            .bind(self.catalog.workspace.id)
            .bind(self.table.id)
            .bind(name)
            .bind(default)
            .bind(encode(&def))
            .execute(&mut *conn)
            .await
            .map_err(internal)?
            .rows_affected(),
        };
        if done == 0 {
            return Err(stale(current.map_or(0, |f| f.rev)));
        }
        self.announce_definitions(conn).await
    }

    /// Removes a layout; without the default one the form is made from
    /// the fields again.
    pub async fn delete_form(&self, conn: &mut PgConnection, name: &str) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        sqlx::query("DELETE FROM meta.form_layout WHERE tbl_id = $1 AND name = $2")
            .bind(self.table.id)
            .bind(name)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.announce_definitions(conn).await
    }

    async fn announce_definitions(&self, conn: &mut PgConnection) -> Result<(), Error> {
        sqlx::query("SELECT meta.announce_definitions($1)")
            .bind(self.catalog.workspace.id)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }
}
