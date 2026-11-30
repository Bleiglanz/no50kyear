// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a map (plan 7.2): a point for every record of the view that
//! has one in its location field. The page holds an empty map that the
//! script (`assets/js/mapview.js`) fills from `GET …/v/{view}/geo`, which
//! answers GeoJSON for the part of the world in sight: the records read
//! through `Records::page` with the view's filter, as the visitor may read
//! them, points close together at that zoom as one group with its count
//! (a grid of cells about 64 pixels wide, counted here: there is no
//! PostGIS). A point carries the view's columns as text, which the script
//! shows with `textContent`, never as HTML.
//!
//! Without a tile source there is no map: the view is a table of the
//! records' places, with a note that says why.

use super::*;
use no50kyear_core::catalog::MapView;
use no50kyear_core::value::{Place, Point};
use no50kyear_records::PAGE_MAX;
use serde_json::json;

/// The most records a map reads; past that, a filter is needed.
const POINTS_MAX: usize = 5000;
/// The most rows the table of places shows without a map.
const ROWS_MAX: u32 = 500;

struct Fields<'a> {
    location: &'a Field,
    color: Option<&'a Field>,
}

fn fields<'a>(grid: &Grid<'a>, map: &MapView) -> Result<Fields<'a>, Error> {
    let readable = grid.records.readable();
    let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
    // A field that is gone, or that this visitor may not read: no map for them.
    let location =
        find(&map.location).ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    if location.ty != FieldType::Location {
        return Err(Error::new(ErrorKind::NotFound, "view.not_found"));
    }
    Ok(Fields {
        location,
        color: map.color.as_deref().and_then(find),
    })
}

fn the_map(grid: &Grid) -> Result<MapView, Error> {
    grid.def
        .map
        .clone()
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))
}

/// The point of a record, if it has one.
fn point(fields: &Fields, record: &Record) -> Option<Point> {
    match record.value(fields.location.id) {
        Value::Location(Place {
            point: Some(point), ..
        }) if point.is_valid() => Some(*point),
        _ => None,
    }
}

/// The records of the view that have something in the location field,
/// up to `most`, and whether there are more.
async fn records(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
    fields: &Fields<'_>,
    most: usize,
) -> Result<(Vec<Record>, bool), Error> {
    let has = json!({ "op": "not", "arg": { "op": "is_empty",
        "arg": { "op": "field", "name": fields.location.internal_name } } });
    let filter = match query.request(&grid.def)?.filter {
        Some(filter) => json!({ "op": "and", "args": [has, filter] }),
        None => has,
    };
    let mut read = Vec::new();
    let mut after = None;
    loop {
        let request = PageRequest {
            filter: Some(filter.clone()),
            after: after.take(),
            limit: PAGE_MAX.min(u32::try_from(most - read.len()).unwrap_or(PAGE_MAX)),
            ..PageRequest::default()
        };
        let page = grid.records.page(tx, &request).await?;
        read.extend(page.records);
        match page.next {
            Some(next) if read.len() < most => after = Some(next),
            Some(_) => return Ok((read, true)),
            None => return Ok((read, false)),
        }
    }
}

/// What a record is called: the first column of the view, other than the
/// place, that has something to say.
fn title(grid: &Grid, fields: &Fields, record: &Record) -> String {
    grid.columns
        .iter()
        .filter(|f| f.id != fields.location.id)
        .map(|f| grid.text(f, record.value(f.id)))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| {
            i18n::t_with(grid.l(), "board.untitled", &[("id", record.id.to_string())])
        })
}

fn color(grid: &Grid, fields: &Fields, record: &Record) -> Option<String> {
    let field = fields.color?;
    match record.value(field.id) {
        Value::Choice(id) => grid
            .inside()
            .catalog
            .choice_options(field.id)
            .iter()
            .find(|o| o.id == *id)
            .and_then(|o| o.color.clone()),
        _ => None,
    }
}

/// The table of places, for an instance without a tile source.
async fn places(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
    fields: &Fields<'_>,
) -> Result<Markup, Error> {
    let l = grid.l();
    let (records, more) = records(grid, tx, query, fields, ROWS_MAX as usize).await?;
    let shown: Vec<&Record> = records.iter().collect();
    grid.name_links(tx, &shown).await?;
    let grid = &*grid;
    Ok(html! {
        div #nx-mapview.nx-map-places {
            p.nx-note { (i18n::t(l, "map.no_tiles")) }
            @if more {
                p.nx-note { (i18n::t_with(l, "map.more", &[("count", ROWS_MAX.to_string())])) }
            }
            @if records.is_empty() {
                p.nx-empty { (i18n::t(l, "map.empty")) }
            } @else {
                table.nx-page-table {
                    thead { tr {
                        th scope="col" { (i18n::t(l, "map.record")) }
                        th scope="col" { (i18n::t(l, "location.address")) }
                        th scope="col" { (i18n::t(l, "location.lat")) }
                        th scope="col" { (i18n::t(l, "location.lon")) }
                    } }
                    tbody {
                        @for record in &records {
                            @let (address, point) = match record.value(fields.location.id) {
                                Value::Location(Place { address, point }) => (address.clone().unwrap_or_default(), *point),
                                _ => (String::new(), None),
                            };
                            @let open = format!("{}/r/{}", grid.address(), record.id);
                            tr {
                                td { a href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true" { (title(grid, fields, record)) } }
                                td { (address) }
                                td { @if let Some(p) = &point { (format!("{:.6}", p.lat)) } }
                                td { @if let Some(p) = &point { (format!("{:.6}", p.lon)) } }
                            }
                        }
                    }
                }
            }
        }
    })
}

/// The map of a view that is one, for the page and for the fragment: an
/// empty map that its script fills, or the table of places.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let map = the_map(grid)?;
    let fields = fields(grid, &map)?;
    let Some(tiles) = grid.inside().map.clone() else {
        return places(grid, tx, query, &fields).await;
    };
    let l = grid.l();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    Ok(html! {
        div #nx-mapview.nx-mapview data-geo={ (grid.address()) "/geo" (state) }
          data-tiles=(tiles.tiles) data-attribution=(tiles.attribution)
          data-leaflet-js=(crate::assets::url("vendor/leaflet.js"))
          data-leaflet-css=(crate::assets::url("vendor/leaflet.css"))
          data-live={ "/w/" (grid.inside().ws()) "/events?app=" (grid.place.app.internal_name) "&table=" (grid.place.table.internal_name) "&last=" (grid.inside().live_at) }
          data-msg-open=(i18n::t(l, "map.open"))
          data-msg-more=(i18n::t_with(l, "map.more", &[("count", POINTS_MAX.to_string())]))
          role="application"
          aria-label=(i18n::t_with(l, "map.label", &[("view", grid.view.name.clone())])) {}
    })
}

#[derive(Deserialize, Default)]
pub struct Sight {
    /// The zoom of the map, 0 to 20.
    #[serde(default)]
    zoom: Option<u8>,
    /// West, south, east, north in degrees; none: the whole world.
    #[serde(default)]
    bbox: Option<String>,
}

/// A cell of the grid that groups points, and the records in it.
type Cell<'r> = ((i64, i64), Vec<(&'r Record, Point)>);

/// The part of the world in sight: west, south, east, north.
fn bounds(text: Option<&str>) -> Result<Option<[f64; 4]>, Error> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let parts: Vec<f64> = text
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| bad_request())?;
    let [w, s, e, n] = parts[..] else {
        return Err(bad_request());
    };
    if !(parts.iter().all(|p| p.is_finite())
        && s <= n
        && (-90.0..=90.0).contains(&s)
        && (-90.0..=90.0).contains(&n))
    {
        return Err(bad_request());
    }
    Ok(Some([w, s, e, n]))
}

/// Whether a point is in sight. A map turned past the date line has west
/// greater than east, or longitudes past ±180.
fn in_sight(at: &Point, [w, s, e, n]: [f64; 4]) -> bool {
    if at.lat < s || at.lat > n {
        return false;
    }
    if e - w >= 360.0 {
        return true;
    }
    let wrap = |x: f64| (x + 180.0).rem_euclid(360.0) - 180.0;
    let (w, e) = (wrap(w), wrap(e));
    if w <= e {
        at.lon >= w && at.lon <= e
    } else {
        at.lon >= w || at.lon <= e
    }
}

/// `GET …/v/{view}/geo` — the records in sight as GeoJSON: a point each,
/// or a group of those that lie in one cell at this zoom. `bbox` of the
/// collection is the box around all points of the view, for the first
/// look; `more` says that only the first records were read.
pub async fn geo(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    Query(sight): Query<Sight>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let answer = async {
        let map = the_map(&grid)?;
        let zoom = sight.zoom.unwrap_or(2);
        if zoom > 20 {
            return Err(bad_request());
        }
        let sight = bounds(sight.bbox.as_deref())?;
        let fields = fields(&grid, &map)?;
        let (records, more) = records(&mut grid, &mut tx, &query, &fields, POINTS_MAX).await?;
        let placed: Vec<(&Record, Point)> = records
            .iter()
            .filter_map(|r| point(&fields, r).map(|p| (r, p)))
            .collect();
        let all = placed.iter().fold(None::<[f64; 4]>, |b, (_, p)| {
            Some(match b {
                None => [p.lon, p.lat, p.lon, p.lat],
                Some([w, s, e, n]) => [w.min(p.lon), s.min(p.lat), e.max(p.lon), n.max(p.lat)],
            })
        });
        // Cells about 64 pixels wide at this zoom (256 pixels a tile).
        let cell = 90.0 / f64::from(1u32 << zoom);
        let mut cells: Vec<Cell> = Vec::new();
        for (record, at) in placed
            .iter()
            .filter(|(_, p)| sight.is_none_or(|b| in_sight(p, b)))
        {
            let key = (
                ((at.lon + 180.0) / cell).floor() as i64,
                ((at.lat + 90.0) / cell).floor() as i64,
            );
            match cells.iter_mut().find(|(k, _)| *k == key) {
                Some((_, points)) => points.push((record, *at)),
                None => cells.push((key, vec![(record, *at)])),
            }
        }
        let alone: Vec<&Record> = cells
            .iter()
            .filter(|(_, points)| points.len() == 1)
            .map(|(_, points)| points[0].0)
            .collect();
        grid.name_links(&mut tx, &alone).await?;
        let mut features = Vec::new();
        for (_, points) in &cells {
            if let [(record, at)] = points.as_slice() {
                let shown: Vec<serde_json::Value> = grid
                    .columns
                    .iter()
                    .filter(|f| f.id != fields.location.id)
                    .map(|f| (f.name.clone(), grid.text(f, record.value(f.id))))
                    .filter(|(_, text)| !text.is_empty())
                    .map(|(name, text)| json!([name, text]))
                    .collect();
                features.push(json!({
                    "type": "Feature",
                    "geometry": { "type": "Point", "coordinates": [at.lon, at.lat] },
                    "properties": {
                        "id": record.id,
                        "title": title(&grid, &fields, record),
                        "fields": shown,
                        "color": color(&grid, &fields, record),
                        "open": format!("{}/r/{}", grid.address(), record.id),
                    },
                }));
            } else {
                let count = points.len() as f64;
                let (lon, lat) = points.iter().fold((0.0, 0.0), |(x, y), (_, p)| {
                    (x + p.lon / count, y + p.lat / count)
                });
                let [w, s, e, n] = points.iter().fold(
                    [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
                    |[w, s, e, n], (_, p)| [w.min(p.lon), s.min(p.lat), e.max(p.lon), n.max(p.lat)],
                );
                features.push(json!({
                    "type": "Feature",
                    "geometry": { "type": "Point", "coordinates": [lon, lat] },
                    "properties": { "count": points.len(), "bbox": [w, s, e, n] },
                }));
            }
        }
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(json!({
            "type": "FeatureCollection",
            "bbox": all,
            "more": more,
            "features": features,
        }))
    }
    .await;
    match answer {
        Ok(body) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/geo+json")],
            body.to_string(),
        )
            .into_response(),
        Err(e) => respond(&e, &inside.visitor),
    }
}
