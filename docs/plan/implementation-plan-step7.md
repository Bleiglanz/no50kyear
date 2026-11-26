# No50kyear implementation plan — step 7: rich features (releases 0.6–0.9)

> Previous: [[implementation-plan-step6]] · Next: [[implementation-plan-step8]]

## Goal

The remaining generic Low Code Database 4 features that are not needed for daily data work but for parity and for building polished applications. The packages are independent of each other; each can be its own minor release.

## Work packages

| ID | Package | Size | Depends on | Suggested release |
|---|---|---|---|---|
| 7.1 | Gantt view and component | L | 5.1 | 0.6 |
| 7.2 | Map view and component | M | 3.5 | 0.6 |
| 7.3 | Custom components | L | 5.5 | 0.7 |
| 7.4 | Workspace documents area | M | 2.6 | 0.7 |
| 7.5 | App bundles, templates, template gallery | L | 2.12 | 0.8 |
| 7.6 | Data-model graph editor | L | 1.6 | 0.8 |
| 7.7 | Print layout drag canvas | L | 3.7 | 0.9 |
| 7.8 | Backup UI, branding, workspace home polish | S | 2.12 | 0.9 |

## Task breakdown

**7.1 Gantt**
- Start / end or appointment field; optional progress field; dependency link table between records.
- Server-rendered SVG timeline with zoom levels; island for drag, resize and drawing dependencies; each change is a PATCH.
- Grouping by a field; today marker; page component.

**7.2 Map**
- GeoJSON endpoint for a view (RLS applies); server-side clustering with PostGIS, simple grid clustering without.
- Leaflet island; needs the configured tile source; without one the view shows a table of coordinates and a notice.
- Popup with configurable fields; click opens the record.

**7.3 Custom components**
- Component = HTML template + CSS + ES module, stored and versioned in the catalog.
- Trusted mode: custom element with shadow root, receives `record`, props and `nx`.
- Sandboxed mode for third-party code: `<iframe sandbox>` on a separate path with its own CSP; `postMessage` bridge to a reduced `nx`.
- Usable on pages and in forms; error isolation per component.

**7.4 Documents**
- Workspace-level file list with folders, search by name and extracted text, links to the records a file is attached to.
- `nx.files.share()` / unshare with signed, expiring links.

**7.5 Bundles and templates**
- Export an app as a directory or archive: catalog definitions as JSON, scripts as `.js` files, optional data as CSV.
- Import as a new app with id remapping; diff view when importing over an existing app.
- Organization template list ("publish as template"); bundled starter templates including Inventory.

**7.6 Data-model graph**
- SVG graph of tables and relations with saved positions.
- Create tables, fields and relations from the graph through the DDL engine.

**7.7 Print canvas**
- Free positioning and resizing of blocks, snap grid, repeating header / footer areas — on top of the block model from step 3, same JSON, same Typst backend.

**7.8 Admin polish**
- Backups page: list, restore as new, replace existing with confirmation.
- Organization branding: logo, navigation colour, background.
- Workspace home: apps, bookmarks, recent history, documents.

## Exit criteria

Per package: feature works through the UI, respects permissions on every path, is covered by backup and bundle export, documented in both languages, and marked `tested` in the parity register.
