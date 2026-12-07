// SPDX-License-Identifier: MIT OR Apache-2.0

//! The calculated columns of a view (release 1.3, PROGRESS Q167 (5)): a
//! label and a formula put together in the builder of calculated fields
//! (`table::formula`), kept in the view's definition (`ViewDef::computed`)
//! and worked out for each row as the visitor reads it
//! (`Records::view_formulas`). For administrators, like the settings.
//!
//! `…/v/{view}/computed/{at}` (`at` a number, or `new`): GET the builder,
//! POST it again after a change of a part, PUT to save, DELETE to remove.

use super::*;
use crate::page::{Problems, form_start};
use crate::table::formula::{Form, Node, from_expr, read, to_expr};
use no50kyear_core::catalog::{COMPUTED_MAX, ComputedColumn};
use no50kyear_core::expr::Expr;
use no50kyear_records::views::ViewInput;

type ComputedPath = Path<(String, String, String, String, String)>;

/// Which column: `Some(n)` one there is, `None` a new one.
fn which(grid: &Grid, at: &str) -> Result<Option<usize>, Error> {
    if at == "new" {
        return Ok(None);
    }
    at.parse::<usize>()
        .ok()
        .filter(|n| *n < grid.view.definition().computed.len())
        .map(Some)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))
}

/// The fields a formula can be made of: readable, with a value of their own.
fn usable(grid: &Grid) -> Vec<(String, String)> {
    grid.records
        .readable()
        .into_iter()
        .filter(|f| {
            f.physical_column.is_some()
                && no50kyear_core::expr::Ty::of(f.ty)
                    .is_some_and(no50kyear_records::views::shown_plainly)
        })
        .map(|f| (f.internal_name.clone(), f.name.clone()))
        .collect()
}

fn panel(
    grid: &Grid,
    at: &str,
    label: &str,
    root: &Node,
    problem: Option<&str>,
    wrong: Option<&str>,
) -> Markup {
    let inside = grid.inside();
    let l = inside.visitor.locale;
    let address = format!("{}/computed/{at}", grid.address());
    let fields = usable(grid);
    let form = Form {
        l,
        fields: &fields,
        wrong,
    };
    let back = format!("{}?settings=1", grid.address());
    html! {
        section.nx-panel-body #nx-formula {
            header.nx-panel-head {
                h2 { (i18n::t(l, "view.computed")) }
                a.nx-panel-close href=(back) { (i18n::t(l, "form.close")) }
            }
            p.nx-note { (i18n::t(l, "view.computed_hint")) }
            form.nx-form.nx-formula hx-post=(address) hx-trigger="change, submit" hx-sync="this:replace" hx-target="#nx-formula" hx-swap="outerHTML" {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                input type="hidden" name="rev" value=(grid.view.rev);
                @if let Some(problem) = problem {
                    p.nx-message-error role="alert" { (problem) }
                }
                label {
                    span { (i18n::t(l, "form.name")) }
                    input type="text" name="label" value=(label) maxlength="100" required;
                }
                (form.node("n", root))
                button type="submit" hx-put=(address) hx-target="#nx-formula" hx-swap="outerHTML" { (i18n::t(l, "form.save")) }
            }
            @if at != "new" {
                form.nx-form hx-delete=(address) hx-confirm=(i18n::t(l, "view.computed_remove_confirm")) {
                    button.nx-danger type="submit" { (i18n::t(l, "view.computed_remove")) }
                }
            }
        }
    }
}

fn label_of(sent: &[(String, String)]) -> String {
    sent.iter()
        .find(|(k, _)| k == "label")
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

/// The list in the settings of the view: each column to its builder, and a new one.
pub(super) fn list(grid: &Grid) -> Markup {
    let l = grid.l();
    let computed = grid.view.definition().computed;
    let link = |at: &str| format!("{}/computed/{at}", grid.address());
    html! {
        fieldset.nx-computed-list {
            legend { (i18n::t(l, "view.computed_list")) }
            ul {
                @for (at, column) in computed.iter().enumerate() {
                    li { a href=(link(&at.to_string())) hx-get=(link(&at.to_string())) hx-target="#nx-panel" { (column.label) } }
                }
            }
            @if computed.len() < COMPUTED_MAX {
                a href=(link("new")) hx-get=(link("new")) hx-target="#nx-panel" { (i18n::t(l, "view.computed_new")) }
            }
        }
    }
}

fn admins_only(grid: &Grid) -> Result<(), Box<Response>> {
    if grid.inside().admin() {
        Ok(())
    } else {
        Err(Box::new(grid.inside().forbidden()))
    }
}

/// `GET …/computed/{at}`.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, at)): ComputedPath,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    if let Err(answer) = admins_only(&grid) {
        return *answer;
    }
    let l = inside.visitor.locale;
    let found = match which(&grid, &at) {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let (label, root) = match found {
        None => (String::new(), Node::Empty),
        Some(n) => {
            let column = grid.view.definition().computed[n].clone();
            let root = serde_json::from_value::<Expr>(column.formula)
                .map_or(Node::Empty, |e| from_expr(&e, l));
            (column.label, root)
        }
    };
    let body = panel(&grid, &at, &label, &root, None, None);
    let content = html! {
        h1 { (grid.place.table.name) ": " (grid.view.name) }
        p { a href=(grid.address()) { (grid.view.name) } }
    };
    inside.page(
        &i18n::t(l, "view.computed"),
        Some(&app),
        content,
        Some(body),
    )
}

/// `POST …/computed/{at}`: the builder after a change of a part.
pub async fn rebuild(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, at)): ComputedPath,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    if let Err(answer) = admins_only(&grid) {
        return *answer;
    }
    if let Err(e) = which(&grid, &at) {
        return respond(&e, &inside.visitor);
    }
    let root = read(&sent, "n", 0);
    crate::table::formula::fragment(
        StatusCode::OK,
        panel(&grid, &at, &label_of(&sent), &root, None, None),
    )
}

/// Saves the view with its calculated columns changed by `change`.
async fn saved(
    grid: &Grid<'_>,
    tx: &mut Transaction<'static, Postgres>,
    rev: i64,
    change: impl FnOnce(&mut Vec<ComputedColumn>),
) -> Result<String, Error> {
    let mut def = grid.view.definition();
    change(&mut def.computed);
    let inside = grid.inside();
    let name = inside
        .plain
        .view(grid.view.tbl_id, &grid.view.internal_name)
        .map_or(grid.view.name.clone(), |v| v.name.clone());
    grid.records
        .update_view(
            tx,
            &grid.view.internal_name,
            rev,
            &ViewInput {
                name,
                internal_name: grid.view.internal_name.clone(),
                def,
            },
        )
        .await
}

fn rev_of(sent: &[(String, String)]) -> Result<i64, Error> {
    sent.iter()
        .find(|(k, _)| k == "rev")
        .and_then(|(_, v)| v.parse().ok())
        .ok_or_else(bad_request)
}

/// `PUT …/computed/{at}`: the column saved in the view.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, at)): ComputedPath,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    if let Err(answer) = admins_only(&grid) {
        return *answer;
    }
    let l = inside.visitor.locale;
    let found = match which(&grid, &at) {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let label = label_of(&sent);
    let root = read(&sent, "n", 0);
    let again = |problem: &str, wrong: Option<&str>| {
        crate::table::formula::fragment(
            StatusCode::UNPROCESSABLE_ENTITY,
            panel(&grid, &at, &label, &root, Some(problem), wrong),
        )
    };
    let expr = match to_expr(&root, "n", l) {
        Ok(expr) => expr,
        Err(wrong) => return again(&i18n::t(l, "formula.incomplete"), Some(&wrong)),
    };
    let rev = match rev_of(&sent) {
        Ok(rev) => rev,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let column = ComputedColumn {
        label: label.clone(),
        formula: serde_json::to_value(&expr).unwrap_or_default(),
    };
    let done = async {
        let name = saved(&grid, &mut tx, rev, |computed| match found {
            Some(n) => computed[n] = column,
            None => computed.push(column),
        })
        .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match done {
        Ok(name) => page::go(
            &inside.visitor,
            &format!("{}/v/{name}?settings=1", grid.place.base()),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            let problems = Problems::of(&e, &inside.visitor);
            let problem = problems
                .field("computed")
                .map(str::to_string)
                .or(problems.general.clone())
                .unwrap_or_else(|| i18n::t(l, "formula.incomplete"));
            again(&problem, None)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `DELETE …/computed/{at}`: the column taken out of the view as it is now
/// (an `hx-delete` form carries no fields).
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, at)): ComputedPath,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    if let Err(answer) = admins_only(&grid) {
        return *answer;
    }
    let done = async {
        let n = which(&grid, &at)?.ok_or_else(bad_request)?;
        let rev = grid.view.rev;
        let name = saved(&grid, &mut tx, rev, |computed| {
            computed.remove(n);
        })
        .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match done {
        Ok(name) => page::go(
            &inside.visitor,
            &format!("{}/v/{name}?settings=1", grid.place.base()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}
