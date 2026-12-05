// SPDX-License-Identifier: MIT OR Apache-2.0

//! The `nx.d.ts` of an app (FINAL-project §6.4, C6): the API, and the
//! tables of the app with the fields a visitor may read and write, as
//! TypeScript types of their JSON form (the one the REST API has).
//! Internal names are identifiers already; names and option labels go
//! into comments only, made harmless there.

use no50kyear_core::catalog::{Field, FieldType, Table, WorkspaceCatalog};

const API: &str = include_str!("nx.d.ts");

/// A table as one visitor may use it: the fields they read, and of those
/// whether they may write it.
pub struct TableTypes<'a> {
    pub table: &'a Table,
    pub fields: Vec<(&'a Field, bool)>,
}

/// The TypeScript type of a field's value.
fn type_of(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Text
        | FieldType::Multiline
        | FieldType::Email
        | FieldType::Phone
        | FieldType::Url
        | FieldType::Color
        | FieldType::Icon
        | FieldType::RichText
        | FieldType::Number
        | FieldType::Date
        | FieldType::Time
        | FieldType::Datetime
        | FieldType::User => "string",
        FieldType::Bool => "boolean",
        FieldType::Choice
        | FieldType::LinkOne
        | FieldType::File
        | FieldType::Signature
        | FieldType::DynamicChoice
        | FieldType::Duration => "number",
        FieldType::MultiChoice
        | FieldType::Files
        | FieldType::LinkMany
        | FieldType::DynamicMultiChoice => "number[]",
        FieldType::Appointment => "{ start: string; end: string }",
        FieldType::Location => "{ address: string | null; lat: number | null; lon: number | null }",
    }
}

/// What a value of the type looks like, for the comment.
fn form_of(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Number => "exact number as decimal text, \"12.50\"",
        FieldType::Date => "date, \"2026-11-28\"",
        FieldType::Time => "time, \"14:30:00\"",
        FieldType::Datetime => "instant in UTC, \"2026-11-28T13:30:00Z\"",
        FieldType::User => "id of a user",
        FieldType::Choice | FieldType::MultiChoice => "id of an option",
        FieldType::LinkOne | FieldType::DynamicChoice | FieldType::DynamicMultiChoice => {
            "id of a record"
        }
        FieldType::File | FieldType::Files | FieldType::Signature => "id of a file",
        FieldType::Duration => "seconds",
        FieldType::Appointment => "start and end, instants in UTC",
        FieldType::RichText => "HTML",
        _ => "",
    }
}

/// Text that may stand in a `/** … */` comment.
fn comment(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace("*/", "* /")
}

fn field_line(out: &mut String, catalog: &WorkspaceCatalog, field: &Field) {
    let mut about = comment(&field.name);
    let form = form_of(field.ty);
    if !form.is_empty() {
        about.push_str(" — ");
        about.push_str(form);
    }
    if field.ty.has_options() {
        let options: Vec<String> = catalog
            .choice_options(field.id)
            .iter()
            .filter(|o| !o.archived)
            .map(|o| format!("{} = {}", o.id, comment(&o.label)))
            .collect();
        if !options.is_empty() {
            about.push_str(": ");
            about.push_str(&options.join(", "));
        }
    }
    out.push_str(&format!(
        "        /** {about} */\n        {}: {} | null;\n",
        field.internal_name,
        type_of(field.ty)
    ));
}

/// The `nx.d.ts` of the tables given, for page scripts.
pub fn declarations(catalog: &WorkspaceCatalog, tables: &[TableTypes]) -> String {
    declarations_for(catalog, tables, false)
}

/// The `nx.d.ts` of the tables given; for a server script (`server`) `nx`
/// is the reduced API the server offers (PROGRESS Q162 c).
pub fn declarations_for(catalog: &WorkspaceCatalog, tables: &[TableTypes], server: bool) -> String {
    let mut out = if server {
        API.replace(
            "declare const nx: nx.Api;",
            "declare const nx: nx.ServerApi;",
        )
    } else {
        String::from(API)
    };
    out.push_str("\n// The tables of this app.\ndeclare namespace nx {\n  interface Tables {\n");
    for types in tables {
        out.push_str(&format!(
            "    /** {} */\n    {}: {{\n      read: {{\n",
            comment(&types.table.name),
            types.table.internal_name
        ));
        for (field, _) in &types.fields {
            field_line(&mut out, catalog, field);
        }
        out.push_str("      };\n      write: {\n");
        for (field, _) in types.fields.iter().filter(|(_, writable)| *writable) {
            field_line(&mut out, catalog, field);
        }
        out.push_str("      };\n    };\n");
    }
    out.push_str("  }\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_end_its_comment() {
        assert_eq!(comment("a */ b\nc"), "a * / b c");
    }
}
