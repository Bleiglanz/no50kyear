// SPDX-License-Identifier: MIT OR Apache-2.0

//! The formula builder of a calculated field (plan 5.3): a formula put
//! together by pointing — a field, a number, a sum, a condition — with no
//! text syntax (FINAL-project.md §6), in the manner of the filter builder.
//!
//! The builder is a form in the panel. Its controls are named by where
//! they stand in the tree (`n.k` is what the top is, `n.0.v` the value of
//! its first part); choosing another kind of part sends the form, and the
//! answer is the form as it is then. "Save" sends it as the formula of the
//! field, which the engine checks and makes the generated column of.
//! Nothing is kept anywhere in between.

use super::*;
use no50kyear_core::expr::{Expr, Ty};

/// Deepest a part can stand, and most parts a list (text, first with a value) has.
const DEPTH_MAX: usize = 6;
const LIST_MAX: usize = 10;

/// What a part of a formula can be, as the select names it.
const KINDS: [&str; 15] = [
    "field", "number", "text", "date", "yes", "no", "add", "sub", "mul", "div", "neg", "round",
    "concat", "coalesce", "if",
];

/// What a condition of "if" can be.
const TESTS: [&str; 7] = ["eq", "ne", "lt", "le", "gt", "ge", "empty"];

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Node {
    /// Not chosen yet.
    Empty,
    Field(String),
    Number(String),
    Text(String),
    Date(String),
    Yes(bool),
    /// add, sub, mul, div.
    Op(&'static str, Box<Node>, Box<Node>),
    Neg(Box<Node>),
    Round(Box<Node>, String),
    /// concat, coalesce.
    List(&'static str, Vec<Node>),
    If(Box<Cond>, Box<Node>, Box<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Cond {
    /// eq, ne, lt, le, gt, ge.
    Compare(&'static str, Node, Node),
    Empty(Node),
}

fn kind_label(l: Locale, kind: &str) -> String {
    match kind {
        "field" => i18n::t(l, "formula.field"),
        "number" => i18n::t(l, "formula.number"),
        "text" => i18n::t(l, "formula.text"),
        "date" => i18n::t(l, "formula.date"),
        "yes" => i18n::t(l, "field.yes"),
        "no" => i18n::t(l, "field.no"),
        "add" => i18n::t(l, "formula.add"),
        "sub" => i18n::t(l, "formula.sub"),
        "mul" => i18n::t(l, "formula.mul"),
        "div" => i18n::t(l, "formula.div"),
        "neg" => i18n::t(l, "formula.neg"),
        "round" => i18n::t(l, "formula.round"),
        "concat" => i18n::t(l, "formula.concat"),
        "coalesce" => i18n::t(l, "formula.coalesce"),
        "if" => i18n::t(l, "formula.if"),
        _ => i18n::t(l, "formula.choose"),
    }
}

fn test_label(l: Locale, test: &str) -> String {
    match test {
        "eq" => i18n::t(l, "formula.eq"),
        "ne" => i18n::t(l, "formula.ne"),
        "lt" => i18n::t(l, "formula.lt"),
        "le" => i18n::t(l, "formula.le"),
        "gt" => i18n::t(l, "formula.gt"),
        "ge" => i18n::t(l, "formula.ge"),
        _ => i18n::t(l, "formula.is_empty"),
    }
}

fn known(list: &'static [&'static str], name: &str) -> Option<&'static str> {
    list.iter().copied().find(|k| *k == name)
}

// ---------------------------------------------------------------- from and to the AST

pub(super) fn from_expr(e: &Expr, l: Locale) -> Node {
    let b = |e: &Expr| Box::new(from_expr(e, l));
    match e {
        Expr::Field { name } => Node::Field(name.clone()),
        Expr::Lit {
            ty: Ty::Number,
            value,
        } => Node::Number(
            value
                .as_str()
                .map(|n| format::decimal(l, n))
                .unwrap_or_default(),
        ),
        Expr::Lit {
            ty: Ty::Text,
            value,
        } => Node::Text(value.as_str().unwrap_or("").to_string()),
        Expr::Lit {
            ty: Ty::Date,
            value,
        } => Node::Date(value.as_str().unwrap_or("").to_string()),
        Expr::Lit {
            ty: Ty::Bool,
            value,
        } => Node::Yes(value.as_bool().unwrap_or(false)),
        Expr::Add { left, right } => Node::Op("add", b(left), b(right)),
        Expr::Sub { left, right } => Node::Op("sub", b(left), b(right)),
        Expr::Mul { left, right } => Node::Op("mul", b(left), b(right)),
        Expr::Div { left, right } => Node::Op("div", b(left), b(right)),
        Expr::Neg { arg } => Node::Neg(b(arg)),
        Expr::Round { arg, digits } => Node::Round(b(arg), digits.to_string()),
        Expr::Concat { args } => {
            Node::List("concat", args.iter().map(|a| from_expr(a, l)).collect())
        }
        Expr::Coalesce { args } => {
            Node::List("coalesce", args.iter().map(|a| from_expr(a, l)).collect())
        }
        Expr::If {
            cond,
            then,
            otherwise,
        } => {
            let cond = match cond.as_ref() {
                Expr::IsEmpty { arg } => Cond::Empty(from_expr(arg, l)),
                Expr::Eq { left, right, .. } => {
                    Cond::Compare("eq", from_expr(left, l), from_expr(right, l))
                }
                Expr::Ne { left, right, .. } => {
                    Cond::Compare("ne", from_expr(left, l), from_expr(right, l))
                }
                Expr::Lt { left, right } => {
                    Cond::Compare("lt", from_expr(left, l), from_expr(right, l))
                }
                Expr::Le { left, right } => {
                    Cond::Compare("le", from_expr(left, l), from_expr(right, l))
                }
                Expr::Gt { left, right } => {
                    Cond::Compare("gt", from_expr(left, l), from_expr(right, l))
                }
                Expr::Ge { left, right } => {
                    Cond::Compare("ge", from_expr(left, l), from_expr(right, l))
                }
                _ => Cond::Empty(Node::Empty),
            };
            Node::If(Box::new(cond), b(then), b(otherwise))
        }
        _ => Node::Empty,
    }
}

/// The formula as the AST has it; Err names the control that is wrong.
pub(super) fn to_expr(node: &Node, path: &str, l: Locale) -> Result<Expr, String> {
    let b = |n: &Node, at: usize| to_expr(n, &format!("{path}.{at}"), l).map(Box::new);
    Ok(match node {
        Node::Empty => return Err(path.to_string()),
        Node::Field(name) if !name.is_empty() => Expr::Field { name: name.clone() },
        Node::Field(_) => return Err(path.to_string()),
        Node::Number(typed) => Expr::Lit {
            ty: Ty::Number,
            value: serde_json::Value::String(
                format::parse_number(l, typed).ok_or_else(|| format!("{path}.v"))?,
            ),
        },
        Node::Text(text) => Expr::Lit {
            ty: Ty::Text,
            value: serde_json::Value::String(text.clone()),
        },
        Node::Date(date) => Expr::Lit {
            ty: Ty::Date,
            value: serde_json::Value::String(
                format::parse_date(l, date)
                    .ok_or_else(|| format!("{path}.v"))?
                    .to_string(),
            ),
        },
        Node::Yes(yes) => Expr::Lit {
            ty: Ty::Bool,
            value: serde_json::Value::Bool(*yes),
        },
        Node::Op(op, a, c) => {
            let (left, right) = (b(a, 0)?, b(c, 1)?);
            match *op {
                "add" => Expr::Add { left, right },
                "sub" => Expr::Sub { left, right },
                "mul" => Expr::Mul { left, right },
                _ => Expr::Div { left, right },
            }
        }
        Node::Neg(a) => Expr::Neg { arg: b(a, 0)? },
        Node::Round(a, digits) => Expr::Round {
            arg: b(a, 0)?,
            digits: digits
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|d| *d <= 10)
                .ok_or_else(|| format!("{path}.v"))?,
        },
        Node::List(op, items) => {
            let args = items
                .iter()
                .enumerate()
                .map(|(at, n)| b(n, at).map(|e| *e))
                .collect::<Result<Vec<_>, _>>()?;
            if *op == "concat" {
                Expr::Concat { args }
            } else {
                Expr::Coalesce { args }
            }
        }
        Node::If(cond, then, otherwise) => {
            let at = format!("{path}.0");
            let c = |n: &Node, i: usize| to_expr(n, &format!("{at}.{i}"), l).map(Box::new);
            let cond = match cond.as_ref() {
                Cond::Empty(a) => Expr::IsEmpty { arg: c(a, 0)? },
                Cond::Compare(op, a, z) => {
                    let (left, right) = (c(a, 0)?, c(z, 1)?);
                    match *op {
                        "eq" => Expr::Eq {
                            left,
                            right,
                            ci: false,
                        },
                        "ne" => Expr::Ne {
                            left,
                            right,
                            ci: false,
                        },
                        "lt" => Expr::Lt { left, right },
                        "le" => Expr::Le { left, right },
                        "gt" => Expr::Gt { left, right },
                        _ => Expr::Ge { left, right },
                    }
                }
            };
            Expr::If {
                cond: Box::new(cond),
                then: b(then, 1)?,
                otherwise: b(otherwise, 2)?,
            }
        }
    })
}

// ---------------------------------------------------------------- from the form

fn lookup<'t>(sent: &'t [(String, String)], name: &str) -> Option<&'t str> {
    sent.iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The part at `path` as the form has it, with "more" and "drop" done.
pub(super) fn read(sent: &[(String, String)], path: &str, depth: usize) -> Node {
    if depth > DEPTH_MAX {
        return Node::Empty;
    }
    let kind = lookup(sent, &format!("{path}.k")).unwrap_or("");
    let value = || lookup(sent, &format!("{path}.v")).unwrap_or("").to_string();
    let child = |at: usize| read(sent, &format!("{path}.{at}"), depth + 1);
    match known(&KINDS, kind) {
        None => Node::Empty,
        Some("field") => Node::Field(value()),
        Some("number") => Node::Number(value()),
        Some("text") => Node::Text(value()),
        Some("date") => Node::Date(value()),
        Some("yes") => Node::Yes(true),
        Some("no") => Node::Yes(false),
        Some(op @ ("add" | "sub" | "mul" | "div")) => {
            Node::Op(op, Box::new(child(0)), Box::new(child(1)))
        }
        Some("neg") => Node::Neg(Box::new(child(0))),
        Some("round") => Node::Round(Box::new(child(0)), {
            let v = value();
            if v.is_empty() { "0".into() } else { v }
        }),
        Some(op @ ("concat" | "coalesce")) => {
            let dropped = lookup(sent, "drop");
            let mut items = Vec::new();
            for at in 0..LIST_MAX {
                let here = format!("{path}.{at}");
                if lookup(sent, &format!("{here}.k")).is_none() {
                    break;
                }
                if dropped != Some(here.as_str()) {
                    items.push(child(at));
                }
            }
            if lookup(sent, "more") == Some(path) && items.len() < LIST_MAX || items.is_empty() {
                items.push(Node::Empty);
            }
            Node::List(op, items)
        }
        Some(_) => {
            // "if": a condition, then, else.
            let at = format!("{path}.0");
            let test = lookup(sent, &format!("{at}.k")).unwrap_or("gt");
            let part = |i: usize| read(sent, &format!("{at}.{i}"), depth + 2);
            let cond = match known(&TESTS, test) {
                Some("empty") | None => Cond::Empty(part(0)),
                Some(op) => Cond::Compare(op, part(0), part(1)),
            };
            Node::If(Box::new(cond), Box::new(child(1)), Box::new(child(2)))
        }
    }
}

// ---------------------------------------------------------------- the form

/// An answer for htmx that is not kept by any cache.
pub(super) fn fragment(status: StatusCode, body: Markup) -> Response {
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

pub(super) struct Form<'a> {
    pub(super) l: Locale,
    /// (internal name, name) of the fields a formula can be made of.
    pub(super) fields: &'a [(String, String)],
    /// The control that was wrong, marked.
    pub(super) wrong: Option<&'a str>,
}

impl Form<'_> {
    fn kinds(&self, path: &str, chosen: &str) -> Markup {
        let l = self.l;
        html! {
            select name={ (path) ".k" } aria-label=(i18n::t(l, "formula.part")) {
                option value="" selected[chosen.is_empty()] { (kind_label(l, "")) }
                @for kind in KINDS {
                    option value=(kind) selected[kind == chosen] { (kind_label(l, kind)) }
                }
            }
        }
    }

    pub(super) fn node(&self, path: &str, node: &Node) -> Markup {
        let l = self.l;
        let kind = match node {
            Node::Empty => "",
            Node::Field(_) => "field",
            Node::Number(_) => "number",
            Node::Text(_) => "text",
            Node::Date(_) => "date",
            Node::Yes(true) => "yes",
            Node::Yes(false) => "no",
            Node::Op(op, ..) => op,
            Node::Neg(_) => "neg",
            Node::Round(..) => "round",
            Node::List(op, _) => op,
            Node::If(..) => "if",
        };
        let wrong = |name: &str| self.wrong == Some(name);
        let v = format!("{path}.v");
        html! {
            div.nx-formula-part data-kind=(kind) aria-invalid=[wrong(path).then_some("true")] {
                (self.kinds(path, kind))
                @match node {
                    Node::Field(name) => {
                        select name=(v) aria-label=(i18n::t(l, "formula.field")) aria-invalid=[wrong(path).then_some("true")] {
                            option value="" {}
                            @for (internal, label) in self.fields {
                                option value=(internal) selected[internal == name] { (label) }
                            }
                        }
                    }
                    Node::Number(typed) => input type="text" inputmode="decimal" name=(v) value=(typed) size="10"
                        aria-label=(i18n::t(l, "formula.number")) aria-invalid=[wrong(&v).then_some("true")];
                    Node::Text(text) => input type="text" name=(v) value=(text) aria-label=(i18n::t(l, "formula.text"));
                    Node::Date(date) => input type="date" name=(v) value=(date)
                        aria-label=(i18n::t(l, "formula.date")) aria-invalid=[wrong(&v).then_some("true")];
                    Node::Op(_, a, b) => {
                        div.nx-formula-parts {
                            (self.node(&format!("{path}.0"), a))
                            (self.node(&format!("{path}.1"), b))
                        }
                    }
                    Node::Neg(a) => div.nx-formula-parts { (self.node(&format!("{path}.0"), a)) },
                    Node::Round(a, digits) => {
                        label.nx-formula-inline {
                            span { (i18n::t(l, "formula.places")) }
                            input type="number" min="0" max="10" name=(v) value=(digits) size="3" aria-invalid=[wrong(&v).then_some("true")];
                        }
                        div.nx-formula-parts { (self.node(&format!("{path}.0"), a)) }
                    }
                    Node::List(_, items) => {
                        div.nx-formula-parts {
                            @for (at, item) in items.iter().enumerate() {
                                @let here = format!("{path}.{at}");
                                div.nx-formula-item {
                                    (self.node(&here, item))
                                    @if items.len() > 1 {
                                        button type="submit" name="drop" value=(here) aria-label=(i18n::t(l, "formula.remove")) { "×" }
                                    }
                                }
                            }
                            @if items.len() < LIST_MAX {
                                button type="submit" name="more" value=(path) { (i18n::t(l, "formula.more")) }
                            }
                        }
                    }
                    Node::If(cond, then, otherwise) => {
                        @let at = format!("{path}.0");
                        div.nx-formula-parts {
                            div.nx-formula-if {
                                span { (i18n::t(l, "formula.when")) }
                                @let (test, parts): (&str, Vec<&Node>) = match cond.as_ref() {
                                    Cond::Empty(a) => ("empty", vec![a]),
                                    Cond::Compare(op, a, b) => (op, vec![a, b]),
                                };
                                (self.node(&format!("{at}.0"), parts[0]))
                                select name={ (at) ".k" } aria-label=(i18n::t(l, "formula.test")) {
                                    @for t in TESTS {
                                        option value=(t) selected[t == test] { (test_label(l, t)) }
                                    }
                                }
                                @if let Some(b) = parts.get(1) {
                                    (self.node(&format!("{at}.1"), b))
                                }
                            }
                            div.nx-formula-if { span { (i18n::t(l, "formula.then")) } (self.node(&format!("{path}.1"), then)) }
                            div.nx-formula-if { span { (i18n::t(l, "formula.else")) } (self.node(&format!("{path}.2"), otherwise)) }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The fields of the table a formula of `field` can be made of: in use,
/// with a value of their own, not calculated, not the field itself.
fn usable(place: &Place, field: &Field) -> Vec<(String, String)> {
    place
        .table
        .active_fields()
        .filter(|f| {
            f.id != field.id
                && f.physical_column.is_some()
                && f.settings.formula.is_none()
                && f.settings.rollup.is_none()
                && no50kyear_core::expr::Ty::of(f.ty).is_some()
        })
        .map(|f| (f.internal_name.clone(), f.name.clone()))
        .collect()
}

fn panel(
    place: &Place,
    field: &Field,
    root: &Node,
    problem: Option<&str>,
    wrong: Option<&str>,
) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let base = place.base();
    let address = format!("{base}/fields/{}/formula", field.internal_name);
    let fields = usable(place, field);
    let form = Form {
        l,
        fields: &fields,
        wrong,
    };
    html! {
        section.nx-panel-body #nx-formula {
            header.nx-panel-head {
                h2 { (i18n::t_with(l, "formula.title", &[("field", field.name.clone())])) }
                a.nx-panel-close href={ (base) "/fields/" (field.internal_name) } { (i18n::t(l, "form.close")) }
            }
            p.nx-note { (i18n::t_with(l, "formula.hint", &[("type", type_label(l, field.ty))])) }
            form.nx-form.nx-formula hx-post=(address) hx-trigger="change, submit" hx-sync="this:replace" hx-target="#nx-formula" hx-swap="outerHTML" {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                @if let Some(problem) = problem {
                    p.nx-message-error role="alert" { (problem) }
                }
                (form.node("n", root))
                button type="submit" hx-put=(address) hx-target="#nx-formula" hx-swap="outerHTML" { (i18n::t(l, "form.save")) }
            }
        }
    }
}

fn calculated<'a>(place: &Place<'a>, name: &str) -> Result<&'a Field, Box<Response>> {
    let field = find_field(place, name)?;
    if field.settings.formula.is_none() || field.state != FieldState::Active {
        return Err(no_field(place.inside));
    }
    Ok(field)
}

/// `GET …/fields/{field}/formula` — the builder with the field's formula.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let field = match calculated(&place, &name) {
        Ok(field) => field,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let root = field
        .settings
        .formula
        .as_ref()
        .and_then(|j| serde_json::from_value::<Expr>(j.clone()).ok())
        .map_or(Node::Empty, |e| from_expr(&e, l));
    let body = panel(&place, field, &root, None, None);
    inside.page(
        &i18n::t(l, "formula.title_short"),
        Some(&app),
        fields_content(&place),
        Some(body),
    )
}

/// `POST …/fields/{field}/formula` — the builder after a change of a part.
pub async fn rebuild(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let field = match calculated(&place, &name) {
        Ok(field) => field,
        Err(answer) => return *answer,
    };
    let root = read(&sent, "n", 0);
    fragment(StatusCode::OK, panel(&place, field, &root, None, None))
}

/// `PUT …/fields/{field}/formula` — the formula saved: the engine checks it
/// and makes the column anew from it.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let field = match calculated(&place, &name) {
        Ok(field) => field,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let root = read(&sent, "n", 0);
    let expr = match to_expr(&root, "n", l) {
        Ok(expr) => expr,
        Err(wrong) => {
            let problem = i18n::t(l, "formula.incomplete");
            return fragment(
                StatusCode::UNPROCESSABLE_ENTITY,
                panel(&place, field, &root, Some(&problem), Some(&wrong)),
            );
        }
    };
    let plain = inside.plain.field_by_id(field.id).unwrap_or(field);
    let change = Change::UpdateField {
        table: place.table.internal_name.clone(),
        field: field.internal_name.clone(),
        input: FieldInput {
            name: plain.name.clone(),
            internal_name: field.internal_name.clone(),
            ty: field.ty,
            required: field.required,
            unique: field.unique_values,
            indexed: field.indexed,
            searchable: field.searchable,
            default: None,
            options: None,
            link: None,
            roles: None,
            settings: Some(FieldSettings {
                formula: Some(serde_json::to_value(&expr).unwrap_or_default()),
                ..field.settings.clone()
            }),
        },
    };
    match engine::apply(&state.db, &inside.principal, inside.ws(), &change, false).await {
        Ok(_) => page::go(
            &inside.visitor,
            &format!("{}/fields/{}", place.base(), field.internal_name),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            let problems = Problems::of(&e, &inside.visitor);
            let problem = problems
                .field("formula")
                .or(problems.field("type"))
                .map(str::to_string)
                .or(problems.general.clone())
                .unwrap_or_else(|| i18n::t(l, "formula.incomplete"));
            fragment(
                StatusCode::UNPROCESSABLE_ENTITY,
                panel(&place, field, &root, Some(&problem), None),
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}
