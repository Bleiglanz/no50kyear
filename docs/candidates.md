# Candidates after 1.0

Features that 1.0 does not have and that no plan schedules. They come from
the parity audit of 8.8 (`parity.csv`, column `differences`; the user
guides, "Known differences"). Nothing here is decided: the owner picks
what is built, and each one picked becomes a package with its PROGRESS
entry. Sizes are relative, as in the plans (S < M < L < XL).

Not listed: the importer from the generic Low Code Database (plan step 4,
waiting for access to the product) and what was decided against (a formula
or script language of its own, the email inbox, stored script fields,
quotas, barcodes, auto-number formats).

## Small to medium

| Candidate | Size | Notes |
|---|---|---|
| Hide the navigation of an app | S | An app setting; the pages leave out the side column for members who are not builders. |
| Order and hide tables in the navigation | S–M | A position and a hidden flag per table (catalog columns, backups, bundles); dragging in builder mode. |
| Restore a deleted record from its history | M | The history keeps the last values; a restore makes a new record through `Records::create` (new id, rules decide), links that pointed to it are gone. |
| Icons on choice options | S | The icon set exists for icon fields; an option gets one in its settings, shown in cells, boards and forms. |
| Enter choice options in bulk | S | One per line in the field settings; the existing checks for labels apply. |
| More chart kinds | M | Area, stacked bars, scatter, gauge, funnel, heat map — drawn as SVG on the server like the three there are, read through `Records::groups`. |
| Public view links as CSV / JSON | S–M | The rows a link shows, through the export path, under the link's principal. |
| Synced tables carry deletions | M | A record gone at the source is deleted here (or marked), and the other way round through a delete action; needs a policy setting like conflicts. |
| `nx.connection` in server scripts | M | Only as a call put in the queue in the write (like the automation action), answered to a later job — never waiting inside the transaction. |
| Released binaries for Windows, macOS, Linux aarch64 | S | Built and tested by the workflows already; attach them to the release. |
| S3 in the released binaries | S | Build the release with `--features s3`; the size grows. |

## Larger

| Candidate | Size | Notes |
|---|---|---|
| Embedded form for a linked record | L | The linked record's form inside the form, saved with its own revision; rules of both tables decide. |
| Form designer with dragging; layouts per role | L | The canvas script of pages and print layouts as the model; a layout chosen by the visitor's role. |
| Conditions on sections of a form | M | The conditions of fields, on a section; decided again on save. |
| Gantt: milestones, baselines, critical path | L | Milestones as records without length; a baseline as a copy of the dates; the critical path computed in Rust over the dependencies. |
| Print layouts from Office / ODF templates | L–XL | Needs a template engine and probably a converter (LibreOffice) outside the binary — a dependency question for the owner. |
| REST endpoints for views, prints, pages, file upload | L | Through the same services as the pages (`Grid`, `print`, `Files::upload`); each with permission tests on every path. |
| Connections of an organization or of a person | L | Credentials sealed per owner; who may call them; how they reach a workspace. |
| Ready-made connectors | L each | Accounting and ERP systems, spreadsheets — each a definition of actions and syncs on top of the generic REST connection. |
| Signed releases | M | Signing keys held by the owner; signatures in the release files. |
