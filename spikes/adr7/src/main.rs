//! ADR 7: the URL scheme as a route table. axum refuses overlapping routes
//! when the router is built, and the sample URLs must reach the intended route.
//! Throwaway code; the table moves into no50kyear-web / no50kyear-api.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::routing::{MethodFilter, on};
use tower::ServiceExt;

const GET: u8 = 1;
const POST: u8 = 2;
const PATCH: u8 = 4;
const PUT: u8 = 8;
const DELETE: u8 = 16;

/// (path, methods, what it is)
const ROUTES: &[(&str, u8, &str)] = &[
    // ---- outside a workspace
    ("/", GET, "home: the user's workspaces"),
    ("/login", GET | POST, "login form"),
    ("/logout", POST, "logout"),
    ("/invite/{token}", GET | POST, "accept an invitation"),
    (
        "/account",
        GET | PATCH,
        "own profile: name, language, time zone, password",
    ),
    ("/healthz", GET, "liveness, no session"),
    (
        "/assets/{hash}/{*path}",
        GET,
        "embedded assets, content-hashed, cached forever",
    ),
    ("/admin", GET, "instance administration"),
    (
        "/admin/{*rest}",
        GET | POST | PATCH | DELETE,
        "instance administration pages",
    ),
    (
        "/o/{org}",
        GET | PATCH,
        "organization: workspaces, members, roles",
    ),
    (
        "/o/{org}/{*rest}",
        GET | POST | PATCH | DELETE,
        "organization pages",
    ),
    ("/p/{token}", GET, "public view link (step 5)"),
    ("/p/{token}/{*rest}", GET, "fragments of a public view"),
    // ---- workspace
    ("/w/{ws}", GET, "workspace home: its apps"),
    ("/w/{ws}/events", GET, "SSE stream of the tab (0.2)"),
    ("/w/{ws}/search", GET, "workspace-wide search"),
    ("/w/{ws}/history", GET, "workspace history"),
    ("/w/{ws}/jobs", GET, "job list"),
    ("/w/{ws}/jobs/{job}", GET | POST, "one job; POST retries"),
    ("/w/{ws}/files", POST, "upload"),
    (
        "/w/{ws}/files/{doc}/{name}",
        GET,
        "download, permission-checked",
    ),
    ("/w/{ws}/settings", GET | PATCH, "workspace settings"),
    (
        "/w/{ws}/settings/{*rest}",
        GET | POST | PATCH | DELETE,
        "members, roles, API keys, backup",
    ),
    (
        "/w/{ws}/structure",
        GET | POST,
        "structure changes: POST a plan (dry run or apply)",
    ),
    (
        "/w/{ws}/structure/{migration}",
        GET,
        "one structure change and its follow-ups",
    ),
    // ---- app and table
    ("/w/{ws}/a/{app}", GET | PATCH | DELETE, "app home"),
    (
        "/w/{ws}/a/{app}/t/{table}",
        GET | PATCH | DELETE,
        "table: redirects to its default view",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields",
        GET | POST,
        "field list (builder); POST adds a field",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}",
        GET | PATCH | DELETE,
        "field settings panel",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/rules",
        GET | PUT,
        "permission rules of the table",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/import",
        GET | POST,
        "import wizard",
    ),
    ("/w/{ws}/a/{app}/t/{table}/views", POST, "new saved view"),
    (
        "/w/{ws}/a/{app}/t/{table}/forms/{form}",
        GET | PUT,
        "form layout (builder)",
    ),
    // ---- view: page, fragments, export
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
        GET | PUT | DELETE,
        "the view; query string holds unsaved sort / filter",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/rows",
        GET,
        "next rows (keyset cursor in ?after=)",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/footer",
        GET,
        "aggregates",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/export",
        GET | POST,
        "export of the view",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}",
        GET,
        "the view with this record open in the panel",
    ),
    // ---- records
    (
        "/w/{ws}/a/{app}/t/{table}/records",
        POST | PATCH | DELETE,
        "create; batch PATCH (ADR 4); multi-delete",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}",
        GET | PATCH | DELETE,
        "record panel / form",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/f/{field}",
        GET,
        "editor fragment of one cell",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/history",
        GET,
        "history tab",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/links/{field}",
        GET,
        "embedded grid of a link-many field",
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/pick/{field}",
        GET,
        "record picker for a link field",
    ),
    // ---- JSON for browser scripts (step 5): same session, same services
    (
        "/_nx/w/{ws}/{*rest}",
        GET | POST | PATCH | DELETE,
        "JSON endpoints for page scripts",
    ),
    // ---- REST, shape of generic Low Code Database 4
    ("/api/v1/workspace/{ws}", GET, "workspace info"),
    (
        "/api/v1/workspace/{ws}/openapi.json",
        GET,
        "OpenAPI document of the workspace",
    ),
    ("/api/v1/workspace/{ws}/modules", GET, "apps"),
    ("/api/v1/workspace/{ws}/modules/{app}/tables", GET, "tables"),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}",
        GET,
        "table schema",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records",
        GET | POST | PATCH,
        "list, create, batch update",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/upsert",
        POST,
        "upsert on a unique field",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/changes",
        GET,
        "changes since",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/import/csv",
        POST,
        "CSV import",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/{record}",
        GET | PATCH | DELETE,
        "one record",
    ),
    (
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/{record}/files/{field}",
        GET | POST,
        "files of a record",
    ),
];

/// (method, URL, the route it must reach — or "" for 404)
const SAMPLES: &[(&str, &str, &str)] = &[
    (
        "GET",
        "/w/7/a/inventory/t/items/v/all",
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
    ),
    (
        "GET",
        "/w/7/a/inventory/t/items/v/all?sort=-name&after=abc",
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
    ),
    (
        "GET",
        "/w/7/a/inventory/t/items/v/all/rows?after=abc",
        "/w/{ws}/a/{app}/t/{table}/v/{view}/rows",
    ),
    (
        "GET",
        "/w/7/a/inventory/t/items/v/all/r/42",
        "/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}",
    ),
    (
        "PATCH",
        "/w/7/a/inventory/t/items/records",
        "/w/{ws}/a/{app}/t/{table}/records",
    ),
    (
        "GET",
        "/w/7/a/inventory/t/items/r/42/f/name",
        "/w/{ws}/a/{app}/t/{table}/r/{record}/f/{field}",
    ),
    (
        "PATCH",
        "/w/7/a/inventory/t/items/r/42",
        "/w/{ws}/a/{app}/t/{table}/r/{record}",
    ),
    // A table, view or field may be called like a fixed segment without clashing.
    (
        "GET",
        "/w/7/a/records/t/records/v/rows",
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
    ),
    (
        "GET",
        "/w/7/a/a/t/t/v/v/r/1",
        "/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}",
    ),
    (
        "GET",
        "/w/7/a/inventory/t/fields/fields/fields",
        "/w/{ws}/a/{app}/t/{table}/fields/{field}",
    ),
    ("GET", "/w/7/settings/members", "/w/{ws}/settings/{*rest}"),
    (
        "GET",
        "/w/7/files/99/invoice.pdf",
        "/w/{ws}/files/{doc}/{name}",
    ),
    (
        "GET",
        "/api/v1/workspace/7/modules/inventory/tables/items/records",
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records",
    ),
    (
        "GET",
        "/api/v1/workspace/7/modules/inventory/tables/items/records/42",
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/{record}",
    ),
    (
        "GET",
        "/api/v1/workspace/7/modules/inventory/tables/items/records/changes",
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/changes",
    ),
    (
        "POST",
        "/api/v1/workspace/7/modules/inventory/tables/items/records/upsert",
        "/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/upsert",
    ),
    ("GET", "/_nx/w/7/records/items", "/_nx/w/{ws}/{*rest}"),
    ("GET", "/assets/3f9a/js/grid.js", "/assets/{hash}/{*path}"),
    ("GET", "/p/abcdef", "/p/{token}"),
    ("GET", "/w/7/a/inventory/t/items/v/all/", ""),
    ("GET", "/W/7", ""),
    ("GET", "/w/7/a/inventory/t/items/r/42/f", ""),
];

fn filter(m: u8) -> MethodFilter {
    let mut f: Option<MethodFilter> = None;
    for (bit, mf) in [
        (GET, MethodFilter::GET),
        (POST, MethodFilter::POST),
        (PATCH, MethodFilter::PATCH),
        (PUT, MethodFilter::PUT),
        (DELETE, MethodFilter::DELETE),
    ] {
        if m & bit != 0 {
            f = Some(f.map_or(mf, |x| x.or(mf)));
        }
    }
    f.expect("a route needs a method")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Building the router is the first check: axum panics on overlapping routes.
    let mut router = Router::new();
    for (path, methods, _) in ROUTES {
        let name: &'static str = path;
        router = router.route(path, on(filter(*methods), move || async move { name }));
    }
    println!("{} routes registered without overlap", ROUTES.len());

    let mut failed = 0;
    for (method, url, want) in SAMPLES {
        let req = Request::builder()
            .method(Method::from_bytes(method.as_bytes()).unwrap())
            .uri(*url)
            .body(Body::empty())
            .unwrap();
        let res = router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), 1 << 16)
            .await
            .unwrap();
        let got = if status == StatusCode::OK {
            String::from_utf8_lossy(&body).to_string()
        } else {
            String::new()
        };
        let ok = got == *want;
        failed += usize::from(!ok);
        println!(
            "{} {method:5} {url}  →  {}",
            if ok { "ok  " } else { "FAIL" },
            if got.is_empty() {
                status.to_string()
            } else {
                got
            }
        );
    }
    println!(
        "{} of {} sample URLs resolve as intended",
        SAMPLES.len() - failed,
        SAMPLES.len()
    );
    if std::env::args().nth(1).as_deref() == Some("table") {
        for (path, m, what) in ROUTES {
            let ms: Vec<&str> = [
                (GET, "GET"),
                (POST, "POST"),
                (PATCH, "PATCH"),
                (PUT, "PUT"),
                (DELETE, "DELETE"),
            ]
            .iter()
            .filter(|(b, _)| m & b != 0)
            .map(|(_, n)| *n)
            .collect();
            println!("| `{path}` | {} | {what} |", ms.join(", "));
        }
    }
    std::process::exit(i32::from(failed > 0));
}
