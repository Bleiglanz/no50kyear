// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a gallery (plan 5.2): a card for each record, in rows, with
//! the first picture of a file field on top, the first column of the view
//! as its title and the other columns below. The records are read through
//! `Records::page` with the view's filter and order, as a grid reads them;
//! a card opens the record in the panel.

use super::*;

/// The most cards a gallery shows; the grid of the same view has the rest.
const CARDS_MAX: u32 = 200;

/// The first document of a value that is a picture, with its address.
fn cover(grid: &Grid, value: &Value) -> Option<(String, bool)> {
    let ids: Vec<i64> = match value {
        Value::File(id) => vec![*id],
        Value::Files(ids) => ids.clone(),
        _ => Vec::new(),
    };
    ids.into_iter().find_map(|id| {
        let file = grid.files.iter().find(|f| f.id == id)?;
        file.content_type.starts_with("image/").then(|| {
            (
                crate::files::address(grid.inside().ws(), file.id, &file.name),
                file.thumbnail,
            )
        })
    })
}

fn card(grid: &Grid, cover_field: Option<&Field>, record: &Record) -> Markup {
    let l = grid.l();
    let open = format!("{}/r/{}", grid.address(), record.id);
    let mut columns = grid
        .columns
        .iter()
        .filter(|f| Some(f.id) != cover_field.map(|c| c.id));
    let first = columns.next();
    let title = first
        .map(|f| grid.text(f, record.value(f.id)))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| i18n::t_with(l, "board.untitled", &[("id", record.id.to_string())]));
    let picture = cover_field.and_then(|f| cover(grid, record.value(f.id)));
    html! {
        a.nx-gcard href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true" data-id=(record.id) {
            div.nx-gcover {
                @if let Some((address, small)) = &picture {
                    img src={ (address) @if *small { "?thumb=1" } } alt="" loading="lazy";
                }
            }
            h3.nx-gtitle { (title) }
            dl.nx-gfields {
                @for field in columns {
                    @let value = record.value(field.id);
                    @if !value.is_null() {
                        dt { (field.name) }
                        dd { (grid.display(field, value)) }
                    }
                }
            }
        }
    }
}

/// The gallery of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let gallery = grid.def.gallery.clone().unwrap_or_default();
    let request = PageRequest {
        limit: CARDS_MAX,
        after: None,
        ..query.request(&grid.def)?
    };
    let page = grid.records.page(tx, &request).await?;
    let shown: Vec<&Record> = page.records.iter().collect();
    grid.name_links(tx, &shown).await?;
    let cover_field = gallery.cover.as_deref().and_then(|name| {
        grid.records
            .readable()
            .into_iter()
            .find(|f| f.internal_name == name)
    });
    let l = grid.l();
    Ok(html! {
        div #nx-gallery {
            @if page.next.is_some() {
                p.nx-note { (i18n::t_with(l, "gallery.more", &[("count", CARDS_MAX.to_string())])) }
            }
            @if page.records.is_empty() {
                p.nx-empty { (i18n::t(l, "view.no_records")) }
            }
            div.nx-gallery {
                @for record in &page.records {
                    (card(grid, cover_field, record))
                }
            }
        }
    })
}
