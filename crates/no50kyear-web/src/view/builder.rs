// SPDX-License-Identifier: MIT OR Apache-2.0

//! The filter builder: conditions put together by pointing — field, test,
//! value — in groups of which all or any must hold, groups within groups
//! (FINAL-project.md §6: no text syntax).
//!
//! The builder is a form in the panel. Its controls are named by where
//! they stand in the tree (`r.0.f`, `r.1.2.v`); every button sends the form
//! to the same address, which answers with the form as it is then — one
//! condition more, one less — or, for "apply", leads to the view with the
//! expression in its address. Nothing is kept anywhere in between.

use super::*;

/// What the builder builds a condition for: the filter of the view it is
/// opened in, or one condition of the rules of the table — then "apply"
/// leads to the page of the rules with the condition in its address.
#[derive(Debug, Clone, PartialEq)]
enum Purpose {
    View,
    Rule {
        /// Which condition: `read`, `create`, `edit`, `after`, `delete`.
        slot: String,
        /// The other conditions the rules page holds unsaved, as its query string.
        carry: String,
    },
}

/// The conditions a rule has, as the rules page names them in its address.
pub(crate) const RULE_SLOTS: [&str; 5] = ["read", "create", "edit", "after", "delete"];

/// The field of a row that is no field: the roles of the user.
const ROLE_FIELD: &str = "@role";

fn purpose(sent: &[(String, String)]) -> Purpose {
    match (lookup(sent, "to"), lookup(sent, "as")) {
        (Some("rules"), Some(slot)) if RULE_SLOTS.contains(&slot) => Purpose::Rule {
            slot: slot.to_string(),
            // Names, base64url and the signs between them; nothing else is carried.
            carry: lookup(sent, "carry")
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '=' | '&' | '_' | '-' | '.'))
                .collect(),
        },
        _ => Purpose::View,
    }
}

/// Deepest a group can stand in groups, and most conditions a filter has.
const DEPTH_MAX: usize = 3;
const NODES_MAX: usize = 60;

/// One node of the tree as the form shows it.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Group {
        any: bool,
        items: Vec<Node>,
    },
    /// One test, as typed: field, name of the test, value.
    Test {
        field: String,
        test: String,
        value: String,
    },
    /// A condition this form cannot show (one across a link, one about the
    /// session): kept as it is, as JSON in base64url.
    Kept(String),
}

fn empty_test() -> Node {
    Node::Test {
        field: String::new(),
        test: "contains".into(),
        value: String::new(),
    }
}

fn lookup<'t>(sent: &'t [(String, String)], name: &str) -> Option<&'t str> {
    sent.iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// Reads the node at `path` from the controls of a form.
fn read(sent: &[(String, String)], path: &str, depth: usize) -> Option<Node> {
    if let Some(mode) = lookup(sent, &format!("{path}.m")) {
        let prefix = format!("{path}.");
        // The children are numbered; a number that is missing was removed.
        let mut numbers: Vec<usize> = sent
            .iter()
            .filter_map(|(name, _)| name.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('.').next()?.parse().ok())
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let items = numbers
            .into_iter()
            .take(NODES_MAX)
            .filter_map(|n| read(sent, &format!("{path}.{n}"), depth + 1))
            .collect();
        return (depth <= DEPTH_MAX).then_some(Node::Group {
            any: mode == "any",
            items,
        });
    }
    if let Some(kept) = lookup(sent, &format!("{path}.x")) {
        return Some(Node::Kept(kept.to_string()));
    }
    let field = lookup(sent, &format!("{path}.f"))?;
    Some(Node::Test {
        field: field.to_string(),
        test: lookup(sent, &format!("{path}.t"))
            .unwrap_or("contains")
            .to_string(),
        value: lookup(sent, &format!("{path}.v")).unwrap_or("").to_string(),
    })
}

/// The tree of an expression, as far as the form can show it.
fn from_expr(grid: &Grid, expr: &serde_json::Value, depth: usize) -> Node {
    let op = expr.get("op").and_then(|o| o.as_str());
    if let (Some("and" | "or"), Some(args), true) = (
        op,
        expr.get("args").and_then(|a| a.as_array()),
        depth < DEPTH_MAX,
    ) {
        return Node::Group {
            any: op == Some("or"),
            items: args.iter().map(|a| from_expr(grid, a, depth + 1)).collect(),
        };
    }
    // What only rules and the session know: the roles of the user, the user themselves.
    if let (Some("has_role"), Some(tokens)) = (op, expr.get("roles").and_then(|r| r.as_array())) {
        return Node::Test {
            field: ROLE_FIELD.into(),
            test: "in".into(),
            value: tokens
                .iter()
                .filter_map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        };
    }
    if let (Some("eq" | "ne"), Some("field"), Some(name), Some("current_user")) = (
        op,
        expr.pointer("/left/op").and_then(|o| o.as_str()),
        expr.pointer("/left/name").and_then(|n| n.as_str()),
        expr.pointer("/right/op").and_then(|o| o.as_str()),
    ) {
        return Node::Test {
            field: name.to_string(),
            test: if op == Some("eq") { "is_me" } else { "not_me" }.into(),
            value: String::new(),
        };
    }
    match grid.records.simple_filter(expr) {
        Some(filter) => Node::Test {
            field: filter.field.internal_name.clone(),
            test: TESTS
                .iter()
                .find(|(test, _)| *test == filter.test)
                .map_or("eq", |(_, name)| *name)
                .to_string(),
            value: grid.text(filter.field, &filter.value),
        },
        None => Node::Kept(URL_SAFE_NO_PAD.encode(expr.to_string())),
    }
}

fn count(node: &Node) -> usize {
    match node {
        Node::Group { items, .. } => 1 + items.iter().map(count).sum::<usize>(),
        _ => 1,
    }
}

/// The node at a path below the root (`r.1.0` → [1, 0]), to change it.
fn at<'n>(root: &'n mut Node, path: &str) -> Option<&'n mut Node> {
    let mut node = root;
    for step in path.split('.').skip(1) {
        let index: usize = step.parse().ok()?;
        match node {
            Node::Group { items, .. } => node = items.get_mut(index)?,
            _ => return None,
        }
    }
    Some(node)
}

/// Does what a button of the form asks: one condition or group more in a
/// group, or a node less. Paths are those of the form that was sent, in
/// which the children of a group are numbered without gaps.
fn act(root: &mut Node, action: &str) {
    let Some((what, path)) = action.split_once(':') else {
        return;
    };
    match what {
        "add" | "group" => {
            if let Some(Node::Group { items, .. }) = at(root, path) {
                items.push(if what == "add" {
                    empty_test()
                } else {
                    Node::Group {
                        any: false,
                        items: vec![empty_test()],
                    }
                });
            }
        }
        "del" => {
            let Some((parent, index)) = path.rsplit_once('.') else {
                return;
            };
            if let (Some(Node::Group { items, .. }), Ok(index)) =
                (at(root, parent), index.parse::<usize>())
                && index < items.len()
            {
                items.remove(index);
            }
        }
        _ => {}
    }
}

/// The expression of a tree; None for one that says nothing. Tests without
/// a field are left out, as are groups without a condition.
async fn to_expr(
    grid: &Grid<'_>,
    tx: &mut sqlx::PgConnection,
    roles: &[(String, String)],
    node: &Node,
) -> Result<Option<serde_json::Value>, Error> {
    let not_valid = || Error::new(ErrorKind::BadRequest, "view.filter_value_not_valid");
    match node {
        // "The user has one of these roles": by the names of the roles, or their tokens.
        Node::Test { field, value, .. } if field == ROLE_FIELD => {
            let mut tokens = Vec::new();
            for part in value.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                let folded = part.to_lowercase();
                let token = roles
                    .iter()
                    .find(|(token, label)| *token == folded || label.to_lowercase() == folded)
                    .map(|(token, _)| token.clone())
                    .or_else(|| (folded == "admin").then(|| "admin".to_string()))
                    .ok_or_else(not_valid)?;
                tokens.push(token);
            }
            if tokens.is_empty() {
                return Err(not_valid());
            }
            Ok(Some(
                serde_json::json!({ "op": "has_role", "roles": tokens }),
            ))
        }
        // "Is the current user": for fields that hold a user.
        Node::Test { field, test, .. } if test == "is_me" || test == "not_me" => {
            if field.is_empty() {
                return Ok(None);
            }
            let known = grid
                .records
                .readable()
                .into_iter()
                .find(|f| f.internal_name == *field)
                .ok_or_else(bad_request)?;
            if known.ty != FieldType::User {
                return Err(Error::new(
                    ErrorKind::BadRequest,
                    "view.filter_test_not_for_type",
                ));
            }
            Ok(Some(serde_json::json!({
                "op": if test == "is_me" { "eq" } else { "ne" },
                "left": { "op": "field", "name": field },
                "right": { "op": "current_user" },
            })))
        }
        Node::Test { field, test, value } => leaf(grid, tx, field, test, value).await,
        Node::Kept(encoded) => {
            let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| bad_request())?;
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| bad_request())
        }
        Node::Group { any, items } => {
            let mut args = Vec::new();
            for item in items {
                if let Some(expr) = Box::pin(to_expr(grid, tx, roles, item)).await? {
                    args.push(expr);
                }
            }
            Ok(match args.len() {
                0 => None,
                1 => args.pop(),
                _ => {
                    Some(serde_json::json!({ "op": if *any { "or" } else { "and" }, "args": args }))
                }
            })
        }
    }
}

fn node_markup(grid: &Grid, node: &Node, path: &str, depth: usize) -> Markup {
    let l = grid.l();
    let remove = |path: &str| {
        html! {
            button.nx-cond-remove type="submit" name="do" value={ "del:" (path) }
              aria-label=(i18n::t(l, "filter.remove")) title=(i18n::t(l, "filter.remove")) { "×" }
        }
    };
    match node {
        Node::Group { any, items } => html! {
            fieldset.nx-cond-group {
                legend {
                    select name={ (path) ".m" } aria-label=(i18n::t(l, "filter.group_mode")) {
                        option value="all" selected[!*any] { (i18n::t(l, "filter.all_of")) }
                        option value="any" selected[*any] { (i18n::t(l, "filter.any_of")) }
                    }
                    @if depth > 0 { (remove(path)) }
                }
                @for (index, item) in items.iter().enumerate() {
                    (node_markup(grid, item, &format!("{path}.{index}"), depth + 1))
                }
                div.nx-cond-add {
                    button type="submit" name="do" value={ "add:" (path) } { (i18n::t(l, "filter.add_condition")) }
                    @if depth < DEPTH_MAX {
                        button type="submit" name="do" value={ "group:" (path) } { (i18n::t(l, "filter.add_group")) }
                    }
                }
            }
        },
        Node::Test { field, test, value } => html! {
            div.nx-cond {
                select name={ (path) ".f" } aria-label=(i18n::t(l, "filter.field")) {
                    option value="" selected[field.is_empty()] { "" }
                    @for f in grid.records.readable().iter().filter(|f| f.physical_column.is_some()) {
                        option value=(f.internal_name) selected[f.internal_name == *field] { (f.name) }
                    }
                    option value=(ROLE_FIELD) selected[field == ROLE_FIELD] { (i18n::t(l, "filter.role_field")) }
                }
                select name={ (path) ".t" } aria-label=(i18n::t(l, "filter.test_label")) {
                    @for (t, name) in TESTS {
                        option value=(name) selected[name == *test] { (test_label(l, t)) }
                    }
                    option value="is_me" selected[test == "is_me"] { (i18n::t(l, "filter.test.is_me")) }
                    option value="not_me" selected[test == "not_me"] { (i18n::t(l, "filter.test.not_me")) }
                }
                input type="text" name={ (path) ".v" } value=(value) aria-label=(i18n::t(l, "filter.value"));
                (remove(path))
            }
        },
        Node::Kept(encoded) => html! {
            div.nx-cond data-kept {
                input type="hidden" name={ (path) ".x" } value=(encoded);
                span.nx-note { (i18n::t(l, "filter.kept")) }
                (remove(path))
            }
        },
    }
}

/// The builder in the panel.
fn panel(
    grid: &Grid,
    query: &ViewQuery,
    purpose: &Purpose,
    root: &Node,
    problem: Option<&str>,
) -> Markup {
    let l = grid.l();
    let address = format!("{}/filter", grid.address());
    let close = match purpose {
        Purpose::View => format!(
            "{}{}",
            grid.address(),
            query.to(query.sort.as_deref(), query.filter.as_deref(), None)
        ),
        Purpose::Rule { carry, .. } => format!("{}/rules?{carry}", grid.place.base()),
    };
    html! {
        section.nx-panel-body #nx-filter-builder {
            header.nx-panel-head {
                h2 {
                    @match purpose {
                        Purpose::View => (i18n::t(l, "filter.builder")),
                        Purpose::Rule { .. } => (i18n::t(l, "rule.condition")),
                    }
                }
                a.nx-panel-close href=(close) { (i18n::t(l, "form.close")) }
            }
            @if *purpose == Purpose::View && grid.inside().membership.workspace.settings.ai.on {
                form.nx-form #nx-ai-filter hx-post={ (address) "/ai" } hx-target="#nx-filter-builder" hx-swap="outerHTML" {
                    input type="hidden" name="_csrf" value=(grid.inside().principal.csrf());
                    @if let Some(sort) = query.sort.as_deref() {
                        input type="hidden" name="sort" value=(sort);
                    }
                    @if let Some(group) = query.group.as_deref() {
                        input type="hidden" name="group" value=(group);
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "ai.filter_prompt")) }
                        input type="text" name="prompt" maxlength="4000" required;
                    }
                    button type="submit" { (i18n::t(l, "ai.filter_ask")) }
                }
            }
            form.nx-form method="get" action=(address) hx-get=(address)
              hx-target="#nx-filter-builder" hx-swap="outerHTML" {
                @if let Some(problem) = problem {
                    p.nx-message-error role="alert" { (problem) }
                }
                @if let Purpose::Rule { slot, carry } = purpose {
                    input type="hidden" name="to" value="rules";
                    input type="hidden" name="as" value=(slot);
                    input type="hidden" name="carry" value=(carry);
                }
                @if let Some(sort) = query.sort.as_deref() {
                    input type="hidden" name="sort" value=(sort);
                }
                @if let Some(group) = query.group.as_deref() {
                    input type="hidden" name="group" value=(group);
                }
                (node_markup(grid, root, "r", 0))
                button type="submit" name="do" value="apply" { (i18n::t(l, "filter.apply")) }
            }
        }
    }
}

/// The builder (GET `…/filter` without the fields of the quick filter):
/// the form as its controls and its button make it, or, for "apply", the
/// way to the view with the filter in its address — or, opened for a rule,
/// to the page of the rules with the condition in its address. `roles` are
/// the roles of the workspace by token and name.
pub(super) async fn answer(
    grid: &Grid<'_>,
    tx: &mut sqlx::PgConnection,
    roles: &[(String, String)],
    sent: &[(String, String)],
) -> Response {
    let inside = grid.inside();
    let l = grid.l();
    let purpose = purpose(sent);
    let query = ViewQuery {
        sort: lookup(sent, "sort").map(String::from),
        group: lookup(sent, "group").map(String::from),
        filter: lookup(sent, "filter").map(String::from),
        ..ViewQuery::default()
    };
    // Opened anew: what the view filters by; for a rule, the condition that came along.
    let given = match (&purpose, &query.filter) {
        (Purpose::Rule { .. }, None) => Ok(None),
        _ => query.condition(&grid.def),
    };
    let mut root = match read(sent, "r", 0) {
        Some(root) => root,
        None => match given {
            Ok(Some(expr)) => match from_expr(grid, &expr, 0) {
                group @ Node::Group { .. } => group,
                other => Node::Group {
                    any: false,
                    items: vec![other],
                },
            },
            _ => Node::Group {
                any: false,
                items: vec![empty_test()],
            },
        },
    };
    // Roles are shown by their names.
    name_roles(&mut root, roles);
    let action = lookup(sent, "do").unwrap_or("");
    if action != "apply" {
        act(&mut root, action);
        let problem = (count(&root) > NODES_MAX).then(|| i18n::t(l, "error.view.filter_too_large"));
        return super::fragment(
            StatusCode::OK,
            panel(grid, &query, &purpose, &root, problem.as_deref()),
        );
    }
    let built = async {
        if count(&root) > NODES_MAX {
            return Err(Error::new(ErrorKind::BadRequest, "view.filter_too_large"));
        }
        let expr = to_expr(grid, tx, roles, &root).await?;
        // What is built must be a condition the table can run.
        if let Some(expr) = &expr {
            grid.records.condition(expr)?;
        }
        Ok::<_, Error>(expr)
    }
    .await;
    match (built, &purpose) {
        (Ok(expr), Purpose::Rule { slot, carry }) => {
            let encoded = expr.map_or(String::new(), |e| URL_SAFE_NO_PAD.encode(e.to_string()));
            let to = format!(
                "{}/rules?{carry}{}{slot}={encoded}",
                grid.place.base(),
                if carry.is_empty() { "" } else { "&" }
            );
            page::go(&inside.visitor, &to)
        }
        (Ok(expr), Purpose::View) => {
            let filter = match expr {
                Some(expr) => Some(URL_SAFE_NO_PAD.encode(expr.to_string())),
                // "No filter" has to be said where the view has one of its own.
                None => grid.def.filter.as_ref().map(|_| String::new()),
            };
            let to = format!(
                "{}{}",
                grid.address(),
                query.to(query.sort.as_deref(), filter.as_deref(), None)
            );
            page::go(&inside.visitor, &to)
        }
        (Err(e), _) => {
            let problem = message(&e, l, &inside.visitor.request_id);
            super::fragment(
                StatusCode::UNPROCESSABLE_ENTITY,
                panel(grid, &query, &purpose, &root, Some(&problem)),
            )
        }
    }
}

/// Replaces the tokens of roles in the rows about roles by their names.
fn name_roles(node: &mut Node, roles: &[(String, String)]) {
    match node {
        Node::Group { items, .. } => items.iter_mut().for_each(|item| name_roles(item, roles)),
        Node::Test { field, value, .. } if field == ROLE_FIELD => {
            *value = value
                .split(';')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| {
                    roles
                        .iter()
                        .find(|(token, _)| token == part)
                        .map_or(part, |(_, label)| label.as_str())
                })
                .collect::<Vec<_>>()
                .join("; ");
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- from words (plan 5.9 c)

/// What the model is told: the fields it may name (readable, with a
/// column), their types and option labels, the tests, today — no records.
fn filter_instructions(grid: &Grid, today: chrono::NaiveDate) -> String {
    let mut fields = String::new();
    for f in grid
        .records
        .readable()
        .into_iter()
        .filter(|f| f.physical_column.is_some())
    {
        fields.push_str(&format!(
            "- {} \"{}\" [{}]",
            f.internal_name,
            f.name,
            f.ty.as_str()
        ));
        let options = grid.options(f);
        if !options.is_empty() {
            let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
            fields.push_str(&format!(" options: {}", labels.join("; ")));
        }
        fields.push('\n');
    }
    let tests: Vec<&str> = TESTS.iter().map(|(_, name)| *name).collect();
    format!(
        "You turn a request into a filter of the records of the table \"{}\". Answer with one JSON object \
         and nothing else, a group of conditions: {{\"any\": false, \"items\": [{{\"field\": \"status\", \"test\": \"eq\", \
         \"value\": \"Open\"}}, {{\"any\": true, \"items\": [...]}}]}} — \"any\": false means all items must hold, \
         true that one is enough; groups may stand in groups, at most three deep. \"field\" is the internal name \
         of one of these fields:\n{fields}\
         Tests: {}; is_me and not_me (a user field is the person asking). is_empty and not_empty take no value. \
         in, has_any, has_all, has_none take several values separated by \"; \". Values: numbers with a dot \
         (12.5), dates YYYY-MM-DD, date and time YYYY-MM-DDTHH:MM, true or false, options by their label. \
         Today is {}.",
        grid.place.table.name,
        tests.join(", "),
        today.format("%Y-%m-%d"),
    )
}

/// A value as the model wrote it (canonical), as the visitor would type
/// it: the builder reads values as typed.
fn as_typed(grid: &Grid, field: &no50kyear_core::catalog::Field, value: &str) -> String {
    use no50kyear_core::catalog::FieldType as T;
    if !matches!(
        field.ty,
        T::Number | T::Date | T::Time | T::Datetime | T::Bool | T::Duration
    ) {
        return value.to_string();
    }
    let mut json = serde_json::Value::String(value.to_string());
    if field.ty == T::Bool {
        json = serde_json::Value::Bool(value == "true");
    }
    if field.ty == T::Datetime && value.len() == 16 {
        // A time of day without seconds and zone: in the visitor's zone.
        if let Ok(local) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M") {
            return no50kyear_core::format::date_time(grid.l(), local);
        }
    }
    match Value::from_json(field.ty, &json) {
        Ok(read) => grid.text(field, &read),
        Err(_) => value.to_string(),
    }
}

/// The model's group as the controls of the builder (`r.m`, `r.0.f`, …).
fn as_controls(
    grid: &Grid,
    node: &serde_json::Value,
    path: &str,
    depth: usize,
    count: &mut usize,
    into: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    *count += 1;
    if *count > NODES_MAX || depth > DEPTH_MAX {
        return Err(Error::new(ErrorKind::BadRequest, "view.filter_too_large"));
    }
    if let Some(items) = node.get("items").and_then(|i| i.as_array()) {
        let any = node.get("any").and_then(|a| a.as_bool()).unwrap_or(false);
        into.push((format!("{path}.m"), if any { "any" } else { "all" }.into()));
        for (index, item) in items.iter().enumerate() {
            as_controls(
                grid,
                item,
                &format!("{path}.{index}"),
                depth + 1,
                count,
                into,
            )?;
        }
        return Ok(());
    }
    let text = |name: &str| {
        node.get(name).and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
    };
    let (Some(name), Some(test)) = (text("field"), text("test")) else {
        return Err(Error::new(ErrorKind::BadRequest, "ai.filter_not_valid"));
    };
    let Some(field) = grid
        .records
        .readable()
        .into_iter()
        .find(|f| f.physical_column.is_some() && f.internal_name == name)
    else {
        return Err(
            Error::new(ErrorKind::BadRequest, "ai.filter_unknown_field").param("field", name)
        );
    };
    if !TESTS.iter().any(|(_, t)| *t == test) && test != "is_me" && test != "not_me" {
        return Err(Error::new(ErrorKind::BadRequest, "ai.filter_unknown_test").param("test", test));
    }
    let value = text("value").unwrap_or_default();
    let value = value
        .split("; ")
        .map(|v| as_typed(grid, field, v))
        .collect::<Vec<_>>()
        .join("; ");
    into.push((format!("{path}.f"), field.internal_name.clone()));
    into.push((format!("{path}.t"), test));
    into.push((format!("{path}.v"), value));
    Ok(())
}

/// `POST …/v/{view}/filter/ai`: a sentence, asked of the model, answered
/// with the builder holding the conditions it made — not applied: the
/// visitor reads them and applies them there, through the same path as
/// conditions they put together themselves.
pub(super) async fn from_words(
    state: &AppState,
    grid: &Grid<'_>,
    tx: Transaction<'static, Postgres>,
    sent: &[(String, String)],
) -> Response {
    let inside = grid.inside();
    let prompt: String = lookup(sent, "prompt")
        .unwrap_or("")
        .trim()
        .chars()
        .take(no50kyear_records::ai::PROMPT_MAX)
        .collect();
    if prompt.is_empty() {
        return respond(
            &Error::new(ErrorKind::BadRequest, "ai.prompt_needed"),
            &inside.visitor,
        );
    }
    let today = chrono::Utc::now().with_timezone(&zone(inside)).date_naive();
    let messages = [
        no50kyear_script::ai::Message::system(filter_instructions(grid, today)),
        no50kyear_script::ai::Message::user(prompt.clone()),
    ];
    let said = match crate::ai::ask(
        state,
        inside,
        tx,
        no50kyear_records::ai::Purpose::Filter,
        &prompt,
        &messages,
        true,
    )
    .await
    {
        Ok(answer) => answer,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let read: serde_json::Value = serde_json::from_str(&said).unwrap_or_default();
    // A single condition is a group of one.
    let read = if read.get("items").is_some() {
        read
    } else {
        serde_json::json!({ "any": false, "items": [read] })
    };
    let mut controls: Vec<(String, String)> = ["sort", "group"]
        .iter()
        .filter_map(|name| lookup(sent, name).map(|v| (name.to_string(), v.to_string())))
        .collect();
    if let Err(e) = as_controls(grid, &read, "r", 0, &mut 0, &mut controls) {
        return respond(&e, &inside.visitor);
    }
    let mut tx = match inside.principal.begin(&state.db).await {
        Ok(tx) => tx,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let roles = crate::members::role_choices(state, inside).await;
    answer(grid, &mut tx, &roles, &controls).await
}
