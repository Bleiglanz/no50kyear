// SPDX-License-Identifier: MIT OR Apache-2.0

//! The layout of the form of a table (`…/t/{table}/forms/{form}`, ADR 7):
//! tabs, in them sections of one to four columns, in them fields,
//! headings, separators and lists of links.
//!
//! The editor holds nothing: the whole layout is in the controls of its
//! form. A button that adds, moves or removes something asks for the page
//! again (GET) with the controls and what to do, and gets it back changed;
//! "save" sends the controls as they are (PUT), and the engine of the
//! record service checks and stores the layout. A table has one layout,
//! `default`; without one its form is made from the fields in their order.

use super::*;
use no50kyear_core::catalog::{
    FORM_COLUMNS_MAX, FieldState, FormDef, FormItem, FormSection, FormTab,
};
use no50kyear_records::Records;

fn sent<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The tests a condition of a form can make.
const CONDITION_TESTS: [&str; 9] = [
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "contains",
    "is_empty",
    "not_empty",
];

fn condition_test_label(l: Locale, test: &str) -> String {
    match test {
        "eq" => i18n::t(l, "filter.test.eq"),
        "ne" => i18n::t(l, "filter.test.ne"),
        "lt" => i18n::t(l, "filter.test.lt"),
        "le" => i18n::t(l, "filter.test.le"),
        "gt" => i18n::t(l, "filter.test.gt"),
        "ge" => i18n::t(l, "filter.test.ge"),
        "contains" => i18n::t(l, "filter.test.contains"),
        "is_empty" => i18n::t(l, "filter.test.is_empty"),
        _ => i18n::t(l, "filter.test.not_empty"),
    }
}

fn condition_test(name: &str) -> Option<no50kyear_query::Test> {
    use no50kyear_query::Test;
    Some(match name {
        "eq" => Test::Eq,
        "ne" => Test::Ne,
        "lt" => Test::Lt,
        "le" => Test::Le,
        "gt" => Test::Gt,
        "ge" => Test::Ge,
        "contains" => Test::Contains,
        "is_empty" => Test::IsEmpty,
        "not_empty" => Test::NotEmpty,
        _ => return None,
    })
}

fn condition_test_name(test: no50kyear_query::Test) -> &'static str {
    use no50kyear_query::Test;
    match test {
        Test::Eq => "eq",
        Test::Ne => "ne",
        Test::Lt => "lt",
        Test::Le => "le",
        Test::Gt => "gt",
        Test::Ge => "ge",
        Test::Contains => "contains",
        Test::IsEmpty => "is_empty",
        _ => "not_empty",
    }
}

/// A condition as the editor shows it: (field, test, value as typed).
fn shown_test(
    place: &Place,
    condition: &serde_json::Value,
) -> Option<(String, &'static str, String)> {
    let fields: Vec<&Field> = place.table.active_fields().collect();
    let filter = no50kyear_query::Filter::from_ast(condition, &fields).ok()?;
    let l = place.inside.visitor.locale;
    let options =
        no50kyear_records::Records::option_names(&place.inside.catalog, filter.field, l.into());
    let reading = no50kyear_core::value::Reading {
        locale: l,
        zone: zone(place.inside),
        options: &options,
        people: &[],
        links: &[],
        files: &[],
    };
    Some((
        filter.field.internal_name.clone(),
        condition_test_name(filter.test),
        filter.value.show(&reading),
    ))
}

/// One test of one field from the controls of the editor, as a condition
/// of the AST: None where no field is chosen.
fn typed_condition(
    place: &Place,
    field: &str,
    test: &str,
    typed: &str,
) -> Result<Option<serde_json::Value>, Error> {
    if field.is_empty() {
        return Ok(None);
    }
    let wrong = || {
        Error::not_valid(vec![
            no50kyear_core::FieldError::new("layout", "form.condition_not_valid")
                .param("field", field),
        ])
    };
    let found = place
        .table
        .active_fields()
        .find(|f| f.internal_name == field && f.physical_column.is_some())
        .ok_or_else(wrong)?;
    let test = condition_test(test).ok_or_else(wrong)?;
    if !test.fits(found.ty) {
        return Err(wrong());
    }
    let l = place.inside.visitor.locale;
    let options = no50kyear_records::Records::option_names(&place.inside.catalog, found, l.into());
    let reading = no50kyear_core::value::Reading {
        locale: l,
        zone: zone(place.inside),
        options: &options,
        people: &[],
        links: &[],
        files: &[],
    };
    let value = match test {
        no50kyear_query::Test::IsEmpty | no50kyear_query::Test::NotEmpty => Value::Null,
        _ if found.ty.is_text() => {
            no50kyear_core::value::Value::Text(typed.trim().to_string()).to_json()
        }
        _ => no50kyear_core::value::Value::read(found.ty, typed, &reading)
            .map_err(|_| wrong())?
            .to_json(),
    };
    let value = no50kyear_core::value::Value::from_json(found.ty, &value)
        .unwrap_or(no50kyear_core::value::Value::Null);
    if value.is_null()
        && !matches!(
            test,
            no50kyear_query::Test::IsEmpty | no50kyear_query::Test::NotEmpty
        )
    {
        return Err(wrong());
    }
    Ok(Some(
        no50kyear_query::Filter {
            field: found,
            test,
            value,
            ci: found.ty.is_text(),
        }
        .to_ast(),
    ))
}

/// The layout the controls of the editor hold; None if there are none.
fn read(pairs: &[(String, String)]) -> Option<FormDef> {
    let has = |prefix: &str| pairs.iter().any(|(name, _)| name.starts_with(prefix));
    if !has("t.") {
        return None;
    }
    let text = |name: String| sent(pairs, &name).unwrap_or("").trim().to_string();
    let mut tabs = Vec::new();
    for i in 0.. {
        if !has(&format!("t.{i}.")) {
            break;
        }
        let mut sections = Vec::new();
        for j in 0.. {
            let section = format!("t.{i}.s.{j}.");
            if !has(&section) {
                break;
            }
            let mut items = Vec::new();
            for k in 0.. {
                let item = format!("{section}i.{k}.");
                let Some(kind) = sent(pairs, &format!("{item}kind")) else {
                    break;
                };
                let field = text(format!("{item}field"));
                items.push(match kind {
                    "heading" => FormItem::Heading {
                        text: text(format!("{item}text")),
                    },
                    "separator" => FormItem::Separator,
                    "links" => FormItem::Links { field },
                    "embedded" => FormItem::Embedded { field },
                    "button" => FormItem::Button {
                        label: text(format!("{item}label")),
                        script: text(format!("{item}script")),
                    },
                    "component" => {
                        let prefix = format!("{item}p.");
                        FormItem::Component {
                            script: text(format!("{item}script")),
                            props: pairs
                                .iter()
                                .filter_map(|(k, v)| {
                                    Some((
                                        k.strip_prefix(&prefix)?.to_string(),
                                        v.trim().to_string(),
                                    ))
                                })
                                .filter(|(_, v)| !v.is_empty())
                                .collect(),
                        }
                    }
                    _ => FormItem::Field {
                        field,
                        label: Some(text(format!("{item}label"))).filter(|l| !l.is_empty()),
                        width: text(format!("{item}width")).parse().unwrap_or(1),
                        read_only: sent(pairs, &format!("{item}ro")).is_some(),
                        // Kept as they come; `save` reads the one-test controls into them.
                        visible_if: sent(pairs, &format!("{item}vis"))
                            .and_then(|c| serde_json::from_str(c).ok()),
                        editable_if: sent(pairs, &format!("{item}edit"))
                            .and_then(|c| serde_json::from_str(c).ok()),
                    },
                });
            }
            sections.push(FormSection {
                label: text(format!("{section}label")),
                columns: text(format!("{section}columns")).parse().unwrap_or(1),
                items,
                // Kept as it comes; `save` reads the one-test controls into it.
                visible_if: sent(pairs, &format!("{section}vis"))
                    .and_then(|c| serde_json::from_str(c).ok()),
            });
        }
        tabs.push(FormTab {
            label: text(format!("t.{i}.label")),
            sections,
        });
    }
    let roles = pairs
        .iter()
        .filter(|(n, _)| n == "roles")
        .map(|(_, v)| v.clone())
        .collect();
    Some(FormDef { tabs, roles })
}

/// The form as it is without a layout: every field with a column, then
/// the lists of links, one under the other.
fn automatic(place: &Place) -> FormDef {
    let active = |f: &&Field| f.state == FieldState::Active;
    let mut items: Vec<FormItem> = place
        .table
        .fields
        .iter()
        .filter(active)
        .filter(|f| f.physical_column.is_some())
        .map(|f| FormItem::Field {
            field: f.internal_name.clone(),
            label: None,
            width: 1,
            read_only: false,
            visible_if: None,
            editable_if: None,
        })
        .collect();
    items.extend(
        place
            .table
            .fields
            .iter()
            .filter(active)
            .filter(|f| f.ty == FieldType::LinkMany)
            .map(|f| FormItem::Links {
                field: f.internal_name.clone(),
            }),
    );
    FormDef {
        tabs: vec![FormTab {
            label: String::new(),
            sections: vec![FormSection {
                label: String::new(),
                columns: 1,
                items,
                visible_if: None,
            }],
        }],
        roles: Vec::new(),
    }
}

fn swap<T>(list: &mut [T], at: usize, down: bool) {
    let other = if down { at + 1 } else { at.wrapping_sub(1) };
    if at < list.len() && other < list.len() {
        list.swap(at, other);
    }
}

/// Does what a button of the editor says: `tab`, `sec:<tab>`,
/// `add:<tab>.<section>` (with what `new.<tab>.<section>` names), and
/// `up:`, `down:`, `del:` with the path of a tab, a section or an item.
fn act(def: &mut FormDef, action: &str, pairs: &[(String, String)]) {
    let (verb, path) = action.split_once(':').unwrap_or((action, ""));
    let at: Vec<usize> = path.split('.').filter_map(|n| n.parse().ok()).collect();
    match (verb, at.as_slice()) {
        ("tab", _) => def.tabs.push(FormTab {
            label: String::new(),
            sections: Vec::new(),
        }),
        ("sec", [i]) => {
            if let Some(tab) = def.tabs.get_mut(*i) {
                tab.sections.push(FormSection {
                    label: String::new(),
                    columns: 1,
                    items: Vec::new(),
                    visible_if: None,
                });
            }
        }
        ("add", [i, j]) => {
            let what = sent(pairs, &format!("new.{i}.{j}")).unwrap_or("");
            let item = match what.split_once(':') {
                Some(("field", name)) => Some(FormItem::Field {
                    visible_if: None,
                    editable_if: None,
                    field: name.to_string(),
                    label: None,
                    width: 1,
                    read_only: false,
                }),
                Some(("links", name)) => Some(FormItem::Links {
                    field: name.to_string(),
                }),
                Some(("embedded", name)) => Some(FormItem::Embedded {
                    field: name.to_string(),
                }),
                _ if what == "heading" => Some(FormItem::Heading {
                    text: String::new(),
                }),
                _ if what == "separator" => Some(FormItem::Separator),
                Some(("button", script)) => Some(FormItem::Button {
                    label: String::new(),
                    script: script.to_string(),
                }),
                Some(("component", script)) => Some(FormItem::Component {
                    script: script.to_string(),
                    props: Default::default(),
                }),
                _ => None,
            };
            if let (Some(item), Some(section)) = (
                item,
                def.tabs.get_mut(*i).and_then(|t| t.sections.get_mut(*j)),
            ) {
                section.items.push(item);
            }
        }
        ("up" | "down", [i]) => swap(&mut def.tabs, *i, verb == "down"),
        ("up" | "down", [i, j]) => {
            if let Some(tab) = def.tabs.get_mut(*i) {
                swap(&mut tab.sections, *j, verb == "down");
            }
        }
        ("up" | "down", [i, j, k]) => {
            if let Some(section) = def.tabs.get_mut(*i).and_then(|t| t.sections.get_mut(*j)) {
                swap(&mut section.items, *k, verb == "down");
            }
        }
        // A drag (assets/js/formdesign.js): `move:<from>><to>`, both paths
        // of items or both of sections; `to` may be one past the end.
        ("move", _) => moved(def, path),
        ("del", [i]) if *i < def.tabs.len() => {
            def.tabs.remove(*i);
        }
        ("del", [i, j]) => {
            if let Some(tab) = def.tabs.get_mut(*i).filter(|t| *j < t.sections.len()) {
                tab.sections.remove(*j);
            }
        }
        ("del", [i, j, k]) => {
            if let Some(section) = def
                .tabs
                .get_mut(*i)
                .and_then(|t| t.sections.get_mut(*j))
                .filter(|s| *k < s.items.len())
            {
                section.items.remove(*k);
            }
        }
        _ => {}
    }
}

/// Moves an item or a section from one place to another: it takes the
/// place of the one it was dropped on (one past the end: the end).
fn moved(def: &mut FormDef, path: &str) {
    let Some((from, to)) = path.split_once('>') else {
        return;
    };
    let parse = |p: &str| -> Vec<usize> { p.split('.').filter_map(|n| n.parse().ok()).collect() };
    match (parse(from).as_slice(), parse(to).as_slice()) {
        ([i, j, k], [i2, j2, k2]) => {
            let Some(item) = def
                .tabs
                .get_mut(*i)
                .and_then(|t| t.sections.get_mut(*j))
                .filter(|s| *k < s.items.len())
                .map(|s| s.items.remove(*k))
            else {
                return;
            };
            match def.tabs.get_mut(*i2).and_then(|t| t.sections.get_mut(*j2)) {
                Some(target) => target.items.insert((*k2).min(target.items.len()), item),
                // Nowhere to go: back where it was.
                None => def.tabs[*i].sections[*j].items.insert(*k, item),
            }
        }
        ([i, j], [i2, j2]) => {
            let Some(section) = def
                .tabs
                .get_mut(*i)
                .filter(|t| *j < t.sections.len())
                .map(|t| t.sections.remove(*j))
            else {
                return;
            };
            match def.tabs.get_mut(*i2) {
                Some(target) => target
                    .sections
                    .insert((*j2).min(target.sections.len()), section),
                None => def.tabs[*i].sections.insert(*j, section),
            }
        }
        _ => {}
    }
}

/// The names of the fields a layout places.
fn placed(def: &FormDef) -> Vec<&str> {
    def.tabs
        .iter()
        .flat_map(|t| &t.sections)
        .flat_map(|s| &s.items)
        .filter_map(|item| match item {
            FormItem::Field { field, .. }
            | FormItem::Links { field }
            | FormItem::Embedded { field } => Some(field.as_str()),
            _ => None,
        })
        .collect()
}

fn editor(
    place: &Place,
    name: &str,
    def: &FormDef,
    rev: Option<i64>,
    saved: bool,
    roles: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let address = format!("{}/forms/{name}", place.base());
    let layouts = inside.catalog.forms(place.table.id);
    let fields: Vec<&Field> = place
        .table
        .fields
        .iter()
        .filter(|f| f.state == FieldState::Active)
        .collect();
    let name_of = |internal: &str| {
        fields
            .iter()
            .find(|f| f.internal_name == internal)
            .map_or(internal.to_string(), |f| f.name.clone())
    };
    let used = placed(def);
    // The button scripts of the app, for buttons of the form (plan 5.5).
    let scripts: Vec<&no50kyear_core::catalog::Script> = inside
        .catalog
        .scripts(place.app.id)
        .filter(|s| s.kind == "button")
        .collect();
    // And its custom components (plan 7.3).
    let components: Vec<&no50kyear_core::catalog::Script> = inside
        .catalog
        .scripts(place.app.id)
        .filter(|s| s.kind == "component")
        .collect();
    let left: Vec<&&Field> = fields
        .iter()
        .filter(|f| !used.contains(&f.internal_name.as_str()))
        .collect();
    // The three buttons everything that has a place carries.
    let moves = |path: String| {
        html! {
            span.nx-form-moves {
                button type="submit" name="do" value={ "up:" (path) } aria-label=(i18n::t(l, "form_layout.up")) { "↑" }
                button type="submit" name="do" value={ "down:" (path) } aria-label=(i18n::t(l, "form_layout.down")) { "↓" }
                button type="submit" name="do" value={ "del:" (path) } aria-label=(i18n::t(l, "form_layout.remove")) { "×" }
            }
        }
    };
    html! {
        h1 { (i18n::t_with(l, "form_layout.title", &[("table", place.table.name.clone())])) }
        p { a href={ (place.base()) "/fields" } { (i18n::t(l, "field.list")) } }
        p.nx-note {
            @if saved { (i18n::t(l, "form_layout.saved_hint")) } @else { (i18n::t(l, "form_layout.automatic_hint")) }
        }
        details.nx-help open {
            summary { (i18n::t(l, "form_layout.help_title")) }
            ul {
                li { (i18n::t(l, "form_layout.help_parts")) }
                li { (i18n::t(l, "form_layout.help_buttons")) }
                li { (i18n::t(l, "form_layout.help_fields")) }
                li { (i18n::t(l, "form_layout.help_save")) }
            }
        }
        // The layouts of the table (release 1.2): the default one, and
        // others for members of some roles.
        nav.nx-form-layouts {
            span.nx-note { (i18n::t(l, "form_layout.layouts")) " " }
            a href={ (place.base()) "/forms/default" } aria-current=[(name == "default").then_some("page")] { (i18n::t(l, "form_layout.default")) }
            @for other in layouts.iter().filter(|f| !f.is_default) {
                " · " a href={ (place.base()) "/forms/" (other.name) } aria-current=[(other.name == name).then_some("page")] { (other.name) }
            }
            form.nx-inline method="get" action=(address) hx-get=(address) hx-target="#nx-content" {
                input type="text" name="open" pattern="[a-z][a-z0-9_]*" aria-label=(i18n::t(l, "form_layout.new_name")) placeholder=(i18n::t(l, "form_layout.new_name"));
                button type="submit" { (i18n::t(l, "form_layout.new")) }
            }
        }
        @if let Some(problem) = problems.field("layout").or(problems.field("roles")).or(problems.field("name")) {
            p.nx-message-error role="alert" { (problem) }
        }
        form.nx-form #nx-form-layout method="get" action=(address) hx-get=(address) hx-target="#nx-content" {
            (form_start(&inside.principal.csrf(), problems))
            @if let Some(rev) = rev { input type="hidden" name="rev" value=(rev); }
            @if name != "default" {
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "form_layout.roles")) }
                    p.nx-note { (i18n::t(l, "form_layout.roles_hint")) }
                    @for (token, label) in roles {
                        label.nx-check {
                            input type="checkbox" name="roles" value=(token) checked[def.roles.contains(token)];
                            span { (label) }
                        }
                    }
                }
            }
            @for (i, tab) in def.tabs.iter().enumerate() {
                fieldset.nx-view-part data-tab=(i) {
                    legend { (i18n::t_with(l, "form_layout.tab", &[("n", (i + 1).to_string())])) " " (moves(i.to_string())) }
                    (field(&i18n::t(l, "form_layout.tab_label"), &format!("t.{i}.label"), "text", &tab.label, false, &Problems::none()))
                    @for (j, section) in tab.sections.iter().enumerate() {
                        @let at = format!("t.{i}.s.{j}");
                        fieldset.nx-view-part data-section=(j) data-drag=(format!("{i}.{j}")) {
                            legend { span.nx-drag-handle aria-hidden="true" { "⠿" } " " (i18n::t_with(l, "form_layout.section", &[("n", (j + 1).to_string())])) " " (moves(format!("{i}.{j}"))) }
                            (field(&i18n::t(l, "form_layout.section_label"), &format!("{at}.label"), "text", &section.label, false, &Problems::none()))
                            label.nx-field {
                                span.nx-field-label { (i18n::t(l, "form_layout.columns")) }
                                select name={ (at) ".columns" } {
                                    @for n in 1..=FORM_COLUMNS_MAX {
                                        option value=(n) selected[n == section.columns] { (n) }
                                    }
                                }
                            }
                            // When the section is shown (release 1.2): one test of one field.
                            @let shown = section.visible_if.as_ref().and_then(|c| shown_test(place, c));
                            @let label = i18n::t(l, "form_layout.section_visible_if");
                            div.nx-form-condition {
                                span.nx-note { (label) }
                                select name={ (at) ".vf" } aria-label=(label) {
                                    option value="" { "—" }
                                    @for f in fields.iter().filter(|f| f.physical_column.is_some() && no50kyear_core::expr::Ty::of(f.ty).is_some()) {
                                        option value=(f.internal_name) selected[shown.as_ref().is_some_and(|s| s.0 == f.internal_name)] { (f.name) }
                                    }
                                }
                                select name={ (at) ".vt" } aria-label=(i18n::t(l, "highlight.test")) {
                                    @for (test, text) in CONDITION_TESTS.iter().map(|t| (*t, condition_test_label(l, t))) {
                                        option value=(test) selected[shown.as_ref().is_some_and(|s| s.1 == test)] { (text) }
                                    }
                                }
                                input type="text" name={ (at) ".vv" } value=(shown.as_ref().map_or("", |s| s.2.as_str())) aria-label=(i18n::t(l, "highlight.value"));
                            }
                            @for (k, item) in section.items.iter().enumerate() {
                                @let it = format!("{at}.i.{k}");
                                div.nx-row data-item=(k) data-drag=(format!("{i}.{j}.{k}")) {
                                    span.nx-drag-handle aria-hidden="true" { "⠿" }
                                    @match item {
                                        FormItem::Field { field: name, label, width, read_only, visible_if, editable_if } => {
                                            input type="hidden" name={ (it) ".kind" } value="field";
                                            input type="hidden" name={ (it) ".field" } value=(name);
                                            span.nx-row-name { (name_of(name)) }
                                            input type="text" name={ (it) ".label" } value=(label.as_deref().unwrap_or(""))
                                              placeholder=(i18n::t(l, "form_layout.label")) aria-label=(i18n::t(l, "form_layout.label"));
                                            select name={ (it) ".width" } aria-label=(i18n::t(l, "form_layout.width")) {
                                                @for n in 1..=FORM_COLUMNS_MAX {
                                                    option value=(n) selected[n == *width] { (n) }
                                                }
                                            }
                                            label.nx-check {
                                                input type="checkbox" name={ (it) ".ro" } value="1" checked[*read_only];
                                                span { (i18n::t(l, "form_layout.read_only")) }
                                            }
                                            // Conditions (plan 5.3): one test of one field each.
                                            @for (code, label, saved) in [("v", i18n::t(l, "form_layout.visible_if"), visible_if), ("e", i18n::t(l, "form_layout.editable_if"), editable_if)] {
                                                @let shown = saved.as_ref().and_then(|c| shown_test(place, c));
                                                div.nx-form-condition {
                                                    span.nx-note { (label) }
                                                    select name={ (it) "." (code) "f" } aria-label=(label) {
                                                        option value="" { "—" }
                                                        @for f in fields.iter().filter(|f| f.physical_column.is_some() && no50kyear_core::expr::Ty::of(f.ty).is_some()) {
                                                            option value=(f.internal_name) selected[shown.as_ref().is_some_and(|s| s.0 == f.internal_name)] { (f.name) }
                                                        }
                                                    }
                                                    select name={ (it) "." (code) "t" } aria-label=(i18n::t(l, "highlight.test")) {
                                                        @for (test, text) in CONDITION_TESTS.iter().map(|t| (*t, condition_test_label(l, t))) {
                                                            option value=(test) selected[shown.as_ref().is_some_and(|s| s.1 == test)] { (text) }
                                                        }
                                                    }
                                                    input type="text" name={ (it) "." (code) "v" } value=(shown.as_ref().map_or("", |s| s.2.as_str())) aria-label=(i18n::t(l, "highlight.value"));
                                                }
                                            }
                                        }
                                        FormItem::Links { field: name } => {
                                            input type="hidden" name={ (it) ".kind" } value="links";
                                            input type="hidden" name={ (it) ".field" } value=(name);
                                            span.nx-row-name { (name_of(name)) }
                                            span.nx-note { (i18n::t(l, "form_layout.links")) }
                                        }
                                        FormItem::Embedded { field: name } => {
                                            input type="hidden" name={ (it) ".kind" } value="embedded";
                                            input type="hidden" name={ (it) ".field" } value=(name);
                                            span.nx-row-name { (name_of(name)) }
                                            span.nx-note { (i18n::t(l, "form_layout.embedded")) }
                                        }
                                        FormItem::Heading { text } => {
                                            input type="hidden" name={ (it) ".kind" } value="heading";
                                            input type="text" name={ (it) ".text" } value=(text)
                                              placeholder=(i18n::t(l, "form_layout.heading")) aria-label=(i18n::t(l, "form_layout.heading"));
                                        }
                                        FormItem::Separator => {
                                            input type="hidden" name={ (it) ".kind" } value="separator";
                                            span.nx-note { (i18n::t(l, "form_layout.separator")) }
                                        }
                                        FormItem::Button { label, script } => {
                                            input type="hidden" name={ (it) ".kind" } value="button";
                                            span.nx-note { (i18n::t(l, "form_layout.button")) }
                                            input type="text" name={ (it) ".label" } value=(label)
                                              placeholder=(i18n::t(l, "form_layout.button_label")) aria-label=(i18n::t(l, "form_layout.button_label"));
                                            select name={ (it) ".script" } aria-label=(i18n::t(l, "form_layout.button_script")) {
                                                @if !scripts.iter().any(|s| &s.internal_name == script) {
                                                    option value=(script) selected { (script) }
                                                }
                                                @for s in &scripts {
                                                    option value=(s.internal_name) selected[&s.internal_name == script] { (s.name) }
                                                }
                                            }
                                        }
                                        FormItem::Component { script, props } => {
                                            input type="hidden" name={ (it) ".kind" } value="component";
                                            input type="hidden" name={ (it) ".script" } value=(script);
                                            @let found = components.iter().find(|s| &s.internal_name == script);
                                            span.nx-row-name { (found.map_or(script.as_str(), |s| s.name.as_str())) }
                                            span.nx-note { (i18n::t(l, "form_layout.component")) }
                                            @let declared: Vec<&String> = found.map(|s| s.props.iter().collect()).unwrap_or_default();
                                            @for name in declared.iter().copied().chain(props.keys().filter(|k| !declared.contains(k))) {
                                                input type="text" name={ (it) ".p." (name) } value=(props.get(name).map_or("", String::as_str))
                                                  placeholder=(name) aria-label=(name);
                                            }
                                        }
                                    }
                                    (moves(format!("{i}.{j}.{k}")))
                                }
                            }
                            div.nx-row {
                                select name={ "new." (i) "." (j) } aria-label=(i18n::t(l, "form_layout.add")) {
                                    @for f in &left {
                                        @let kind = if f.ty == FieldType::LinkMany { "links" } else { "field" };
                                        @if f.ty == FieldType::LinkMany || f.physical_column.is_some() {
                                            option value={ (kind) ":" (f.internal_name) } { (f.name) }
                                        }
                                        @if f.ty == FieldType::LinkOne {
                                            option value={ "embedded:" (f.internal_name) } {
                                                (i18n::t_with(l, "form_layout.add_embedded", &[("field", f.name.clone())]))
                                            }
                                        }
                                    }
                                    option value="heading" { (i18n::t(l, "form_layout.heading")) }
                                    option value="separator" { (i18n::t(l, "form_layout.separator")) }
                                    @for s in &scripts {
                                        option value={ "button:" (s.internal_name) } {
                                            (i18n::t_with(l, "form_layout.add_button", &[("script", s.name.clone())]))
                                        }
                                    }
                                    @for s in &components {
                                        option value={ "component:" (s.internal_name) } {
                                            (i18n::t_with(l, "form_layout.add_component", &[("component", s.name.clone())]))
                                        }
                                    }
                                }
                                button type="submit" name="do" value={ "add:" (i) "." (j) } { (i18n::t(l, "form_layout.add")) }
                            }
                        }
                    }
                    button type="submit" name="do" value={ "sec:" (i) } { (i18n::t(l, "form_layout.add_section")) }
                }
            }
            button type="submit" name="do" value="tab" { (i18n::t(l, "form_layout.add_tab")) }
            // What the form does not show: nobody can fill a required field there.
            @if !left.is_empty() {
                p.nx-note #nx-form-left {
                    (i18n::t(l, "form_layout.left_out")) " "
                    @for (n, f) in left.iter().enumerate() {
                        @if n > 0 { ", " }
                        span data-left=(f.internal_name) data-required[f.required] { (f.name) @if f.required { " *" } }
                    }
                }
            }
            button type="submit" hx-put=(address) hx-target="#nx-content" { (i18n::t(l, "form.save")) }
            @if saved {
                button.nx-danger type="submit" name="auto" value="1" hx-put=(address) hx-target="#nx-content"
                  hx-confirm=(i18n::t(l, "form_layout.reset_confirm")) { (i18n::t(l, "form_layout.reset")) }
            }
        }
    }
}

fn known_name(form: &str, inside: &Inside) -> Result<(), Box<Response>> {
    if no50kyear_core::catalog::is_internal_name(form) {
        Ok(())
    } else {
        let e = Error::new(ErrorKind::NotFound, "form.not_found");
        Err(Box::new(respond(&e, &inside.visitor)))
    }
}

/// The editor: the saved layout, or what its controls say after a button.
/// A name no layout has yet starts from the default layout (release 1.2).
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, form)): Path<(String, String, String, String)>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    if let Err(answer) = known_name(&form, &inside) {
        return *answer;
    }
    // "New layout": to its own address.
    if let Some(open) = sent(&pairs, "open")
        .map(str::trim)
        .filter(|o| !o.is_empty())
    {
        if !no50kyear_core::catalog::is_internal_name(open) {
            let e = Error::not_valid(vec![no50kyear_core::FieldError::new(
                "name",
                "form.name_not_valid",
            )]);
            return respond(&e, &inside.visitor);
        }
        return page::go(&inside.visitor, &format!("{}/forms/{open}", place.base()));
    }
    let l = inside.visitor.locale;
    let layouts = inside.catalog.forms(place.table.id);
    let saved = layouts.iter().copied().find(|f| f.name == form);
    let stored = saved
        .or_else(|| inside.catalog.form(place.table.id))
        .and_then(|f| f.definition());
    let mut def = read(&pairs).or(stored).unwrap_or_else(|| automatic(&place));
    if let Some(action) = sent(&pairs, "do") {
        act(&mut def, action, &pairs);
    }
    let rev = sent(&pairs, "rev")
        .and_then(|r| r.parse().ok())
        .or(saved.map(|f| f.rev));
    let roles = crate::members::role_choices(&state, &inside).await;
    inside.page(
        &i18n::t_with(
            l,
            "form_layout.title",
            &[("table", place.table.name.clone())],
        ),
        Some(&app),
        editor(
            &place,
            &form,
            &def,
            rev,
            saved.is_some(),
            &roles,
            &Problems::none(),
        ),
        None,
    )
}

/// Saves the layout the controls hold, or with `auto` removes it.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, form)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    if let Err(answer) = known_name(&form, &inside) {
        return *answer;
    }
    let l = inside.visitor.locale;
    let mut def = read(&pairs).unwrap_or_default();
    // The conditions as their one-test controls say them.
    let conditions = (|| -> Result<(), Error> {
        for (i, tab) in def.tabs.iter_mut().enumerate() {
            for (j, section) in tab.sections.iter_mut().enumerate() {
                let at = format!("t.{i}.s.{j}.");
                if sent(&pairs, &format!("{at}vf")).is_some() {
                    let part = |name: &str| sent(&pairs, &format!("{at}{name}")).unwrap_or("");
                    section.visible_if =
                        typed_condition(&place, part("vf"), part("vt"), part("vv"))?;
                }
                for (k, item) in section.items.iter_mut().enumerate() {
                    let at = format!("t.{i}.s.{j}.i.{k}.");
                    if let FormItem::Field {
                        visible_if,
                        editable_if,
                        ..
                    } = item
                    {
                        let part = |name: &str| sent(&pairs, &format!("{at}{name}")).unwrap_or("");
                        if sent(&pairs, &format!("{at}vf")).is_some() {
                            *visible_if =
                                typed_condition(&place, part("vf"), part("vt"), part("vv"))?;
                        }
                        if sent(&pairs, &format!("{at}ef")).is_some() {
                            *editable_if =
                                typed_condition(&place, part("ef"), part("et"), part("ev"))?;
                        }
                    }
                }
            }
        }
        Ok(())
    })();
    let rev = sent(&pairs, "rev").and_then(|r| r.parse().ok());
    let done = async {
        conditions?;
        let records = Records::open(&mut tx, &inside.catalog, &table).await?;
        if sent(&pairs, "auto").is_some() {
            records.delete_form(&mut tx, &form).await?;
        } else {
            records.save_form(&mut tx, &form, &def, rev).await?;
        }
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{}/forms/{form}", place.base())),
        Err(e) if Problems::belongs_in_form(&e) => page::form_again(
            &e,
            &inside.visitor,
            &inside.principal,
            &i18n::t_with(
                l,
                "form_layout.title",
                &[("table", place.table.name.clone())],
            ),
            editor(
                &place,
                &form,
                &def,
                rev,
                inside
                    .catalog
                    .forms(place.table.id)
                    .iter()
                    .any(|f| f.name == form),
                &crate::members::role_choices(&state, &inside).await,
                &Problems::of(&e, &inside.visitor),
            ),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}
