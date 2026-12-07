// SPDX-License-Identifier: MIT OR Apache-2.0

//! The isolation suite: every route of the router, tried by people it is
//! not for, and every page checked for its structure.
//!
//! The table [`ROUTES`] lists every route with every method it answers.
//! A test compares it with `src/lib.rs`, so a route that is added without
//! being added here fails the suite.
//!
//! The workspace (id 4, app `lab`, table `items` with one record) is made
//! through the pages by Olga, its administrator. Carol administers a
//! workspace of another organization; Erin is a member of workspace 4 with
//! the role "none", which is no membership; nobody is no session at all.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

/// Whom a route is for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum For {
    /// Needs no session.
    Everyone,
    /// Any signed-in person, about themselves.
    Self_,
    /// Instance administrators.
    Instance,
    /// Administrators of organization 1.
    Organization,
    /// Members of workspace 4.
    Workspace,
}

/// (pattern as in `src/lib.rs`, method, an address that exists, form body, for whom)
const ROUTES: &[(&str, &str, &str, &str, For)] = &[
    ("/healthz", "GET", "/healthz", "", For::Everyone),
    (
        "/assets/{hash}/{*path}",
        "GET",
        "/assets/0/css/base.css",
        "",
        For::Everyone,
    ),
    ("/login", "GET", "/login", "", For::Everyone),
    (
        "/login",
        "POST",
        "/login",
        "email=x&password=y",
        For::Everyone,
    ),
    ("/login/code", "GET", "/login/code", "", For::Everyone),
    (
        "/login/code",
        "POST",
        "/login/code",
        "code=123456",
        For::Everyone,
    ),
    ("/login/sso", "POST", "/login/sso", "next=/", For::Everyone),
    (
        "/login/sso/back",
        "GET",
        "/login/sso/back?state=x&code=y",
        "",
        For::Everyone,
    ),
    ("/logout", "POST", "/logout", "", For::Everyone),
    ("/", "GET", "/", "", For::Self_),
    ("/account", "GET", "/account", "", For::Self_),
    ("/notifications", "GET", "/notifications", "", For::Self_),
    (
        "/notifications/count",
        "GET",
        "/notifications/count",
        "",
        For::Self_,
    ),
    (
        "/notifications/read",
        "POST",
        "/notifications/read",
        "",
        For::Self_,
    ),
    (
        "/notifications/{id}",
        "POST",
        "/notifications/1",
        "",
        For::Self_,
    ),
    (
        "/account",
        "PATCH",
        "/account",
        "form=profile&display_name=X&locale=en&time_zone=UTC",
        For::Self_,
    ),
    (
        "/account/second-factor",
        "POST",
        "/account/second-factor",
        "",
        For::Self_,
    ),
    (
        "/account/second-factor",
        "PUT",
        "/account/second-factor",
        "code=123456",
        For::Self_,
    ),
    (
        "/account/second-factor",
        "DELETE",
        "/account/second-factor",
        "",
        For::Self_,
    ),
    (
        "/account/second-factor/off",
        "POST",
        "/account/second-factor/off",
        "current_password=x",
        For::Self_,
    ),
    (
        "/account/second-factor/recovery-codes",
        "POST",
        "/account/second-factor/recovery-codes",
        "code=123456",
        For::Self_,
    ),
    (
        "/account/sessions",
        "DELETE",
        "/account/sessions",
        "",
        For::Self_,
    ),
    (
        "/account/sessions/{id}",
        "DELETE",
        "/account/sessions/000000000000000000000000",
        "",
        For::Self_,
    ),
    ("/admin", "GET", "/admin", "", For::Instance),
    ("/admin/mail", "GET", "/admin/mail", "", For::Instance),
    (
        "/admin/mail",
        "POST",
        "/admin/mail",
        "to=x%40example.org",
        For::Instance,
    ),
    (
        "/admin/organizations",
        "POST",
        "/admin/organizations",
        "name=X",
        For::Instance,
    ),
    (
        "/admin/organizations/{org}",
        "DELETE",
        "/admin/organizations/1",
        "",
        For::Instance,
    ),
    (
        "/invite/{token}",
        "GET",
        "/invite/no-such-token",
        "",
        For::Everyone,
    ),
    (
        "/invite/{token}",
        "POST",
        "/invite/no-such-token",
        "display_name=X&password=y",
        For::Everyone,
    ),
    ("/o/{org}/roles", "GET", "/o/1/roles", "", For::Organization),
    (
        "/o/{org}/branding",
        "GET",
        "/o/1/branding",
        "",
        For::Organization,
    ),
    (
        "/o/{org}/branding",
        "POST",
        "/o/1/branding",
        "nav=%23123456&nav_on=1",
        For::Organization,
    ),
    ("/o/{org}/logo", "GET", "/o/1/logo", "", For::Organization),
    (
        "/o/{org}/roles",
        "POST",
        "/o/1/roles",
        "name=X",
        For::Organization,
    ),
    (
        "/o/{org}/roles/{role}",
        "PATCH",
        "/o/1/roles/1",
        "name=X",
        For::Organization,
    ),
    (
        "/o/{org}/roles/{role}",
        "DELETE",
        "/o/1/roles/1",
        "",
        For::Organization,
    ),
    ("/w/{ws}/history", "GET", "/w/4/history", "", For::Workspace),
    (
        "/w/{ws}/search",
        "GET",
        "/w/4/search?q=secret",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/files",
        "POST",
        "/w/4/files?name=a.txt",
        "text",
        For::Workspace,
    ),
    (
        "/w/{ws}/files/{doc}/{name}",
        "GET",
        "/w/4/files/1/a.txt",
        "",
        For::Workspace,
    ),
    (
        "/o/{org}/samples/{sample}",
        "POST",
        "/o/1/samples/nothing",
        "",
        For::Organization,
    ),
    (
        "/w/{ws}/settings/api-keys",
        "GET",
        "/w/4/settings/api-keys",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/api-keys",
        "POST",
        "/w/4/settings/api-keys",
        "name=Sync&base_role=viewer",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/backups",
        "GET",
        "/w/4/settings/backups",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/backups",
        "POST",
        "/w/4/settings/backups",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/backups/{backup}",
        "GET",
        "/w/4/settings/backups/ws_4-20261202T010000Z.zip",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/backups/{backup}/restore",
        "POST",
        "/w/4/settings/backups/ws_4-20261202T010000Z.zip/restore",
        "name=Copy",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/backups/{backup}/replace",
        "POST",
        "/w/4/settings/backups/ws_4-20261202T010000Z.zip/replace",
        "confirm=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/database",
        "GET",
        "/w/4/settings/database",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/database",
        "POST",
        "/w/4/settings/database",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/database",
        "DELETE",
        "/w/4/settings/database",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/api-keys/{key}",
        "DELETE",
        "/w/4/settings/api-keys/00000000-0000-7000-8000-00000000000a",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/members",
        "GET",
        "/w/4/settings/members",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/members",
        "POST",
        "/w/4/settings/members",
        "email=x%40example.org&base_role=viewer",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/members/{user}",
        "PATCH",
        "/w/4/settings/members/00000000-0000-7000-8000-00000000000a",
        "base_role=admin",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/members/{user}",
        "DELETE",
        "/w/4/settings/members/00000000-0000-7000-8000-00000000000a",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/sso-groups",
        "POST",
        "/w/4/settings/sso-groups",
        "group=staff&base_role=admin",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/sso-groups/{group}",
        "DELETE",
        "/w/4/settings/sso-groups/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/automation-role",
        "PATCH",
        "/w/4/settings/automation-role",
        "base_role=editor",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/invitations/{invitation}",
        "DELETE",
        "/w/4/settings/invitations/1",
        "",
        For::Workspace,
    ),
    ("/o/{org}", "GET", "/o/1", "", For::Organization),
    ("/o/{org}", "PATCH", "/o/1", "name=X", For::Organization),
    (
        "/o/{org}/workspaces",
        "POST",
        "/o/1/workspaces",
        "name=X&main_locale=en",
        For::Organization,
    ),
    (
        "/o/{org}/workspaces/{ws}",
        "DELETE",
        "/o/1/workspaces/4?confirmation=lab",
        "",
        For::Organization,
    ),
    (
        "/o/{org}/workspaces/{ws}",
        "PATCH",
        "/o/1/workspaces/4",
        "state=archived",
        For::Organization,
    ),
    (
        "/o/{org}/workspaces/{ws}/join",
        "POST",
        "/o/1/workspaces/4/join",
        "",
        For::Organization,
    ),
    ("/w/{ws}", "GET", "/w/4", "", For::Workspace),
    (
        "/w/{ws}/apps",
        "POST",
        "/w/4/apps",
        "name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/apps/import",
        "POST",
        "/w/4/apps/import",
        "doc=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/bundle",
        "GET",
        "/w/4/a/lab/bundle",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/template",
        "POST",
        "/w/4/a/lab/template",
        "name=Lab+template",
        For::Workspace,
    ),
    (
        "/w/{ws}/templates",
        "GET",
        "/w/4/templates",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/templates/install",
        "POST",
        "/w/4/templates/install",
        "starter=tasks",
        For::Workspace,
    ),
    (
        "/w/{ws}/templates/{template}",
        "DELETE",
        "/w/4/templates/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings",
        "GET",
        "/w/4/settings",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings",
        "PATCH",
        "/w/4/settings",
        "name=X&internal_name=lab&main_locale=en",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/ai/structure",
        "GET",
        "/w/4/a/lab/ai/structure",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/ai/structure",
        "POST",
        "/w/4/a/lab/ai/structure",
        "prompt=Suppliers",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/ai/structure/apply",
        "POST",
        "/w/4/a/lab/ai/structure/apply",
        "proposal=%7B%22tables%22%3A%5B%7B%22name%22%3A%22X%22%7D%5D%7D&pick=t0",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/filter/ai",
        "POST",
        "/w/4/a/lab/t/items/v/all/filter/ai",
        "prompt=Cheap+items",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}/ai",
        "POST",
        "/w/4/a/lab/scripts/check/ai",
        "prompt=Hello&rev=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/ai",
        "GET",
        "/w/4/settings/ai",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/ai",
        "PATCH",
        "/w/4/settings/ai",
        "on=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/ai/test",
        "POST",
        "/w/4/settings/ai/test",
        "prompt=Hello",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections",
        "GET",
        "/w/4/settings/connections",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections",
        "POST",
        "/w/4/settings/connections",
        "name=X&base_url=https%3A%2F%2Fapi.example.org",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections/{connection}",
        "GET",
        "/w/4/settings/connections/stock",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections/{connection}",
        "POST",
        "/w/4/settings/connections/stock",
        "name=X&base_url=https%3A%2F%2Fapi.example.org&auth=none",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections/{connection}",
        "DELETE",
        "/w/4/settings/connections/stock",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections/{connection}/credentials",
        "POST",
        "/w/4/settings/connections/stock/credentials",
        "secret=s3cret",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/connections/{connection}/test",
        "POST",
        "/w/4/settings/connections/stock/test",
        "action=level&input=",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks",
        "GET",
        "/w/4/settings/webhooks",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks",
        "POST",
        "/w/4/settings/webhooks",
        "name=X&url=https%3A%2F%2Fhooks.example.org",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks/{hook}",
        "GET",
        "/w/4/settings/webhooks/shipping",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks/{hook}",
        "DELETE",
        "/w/4/settings/webhooks/shipping",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks/{hook}/secret",
        "POST",
        "/w/4/settings/webhooks/shipping/secret",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/webhooks/{hook}/deliveries/{delivery}",
        "POST",
        "/w/4/settings/webhooks/shipping/deliveries/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/sync",
        "GET",
        "/w/4/a/lab/t/items/sync",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/sync",
        "POST",
        "/w/4/a/lab/t/items/sync",
        "source=stock%2Flevel&key=name&key_path=%2Fname&enabled=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/sync",
        "DELETE",
        "/w/4/a/lab/t/items/sync",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/sync/run",
        "POST",
        "/w/4/a/lab/t/items/sync/run",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound",
        "GET",
        "/w/4/a/lab/t/items/inbound",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound",
        "POST",
        "/w/4/a/lab/t/items/inbound",
        "name=X&mode=create&map.name=%2Fname",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound/{hook}",
        "GET",
        "/w/4/a/lab/t/items/inbound/orders",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound/{hook}",
        "PUT",
        "/w/4/a/lab/t/items/inbound/orders",
        "mode=create&map.name=%2Fname&enabled=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound/{hook}",
        "DELETE",
        "/w/4/a/lab/t/items/inbound/orders",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/inbound/{hook}/secret",
        "POST",
        "/w/4/a/lab/t/items/inbound/orders/secret",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/settings/mail",
        "PATCH",
        "/w/4/settings/mail",
        "mail_sender_name=X",
        For::Workspace,
    ),
    ("/w/{ws}/a/{app}", "GET", "/w/4/a/lab", "", For::Workspace),
    (
        "/w/{ws}/a/{app}",
        "PATCH",
        "/w/4/a/lab",
        "name=X&internal_name=lab",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}",
        "DELETE",
        "/w/4/a/lab",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/settings",
        "GET",
        "/w/4/a/lab/settings",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/tables",
        "POST",
        "/w/4/a/lab/tables",
        "name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/tables/arrange",
        "POST",
        "/w/4/a/lab/tables/arrange",
        "pos.items=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/switches",
        "POST",
        "/w/4/a/lab/t/items/switches",
        "no_history=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/model",
        "GET",
        "/w/4/a/lab/model",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/model/positions",
        "PUT",
        "/w/4/a/lab/model/positions",
        "table=items&x=10&y=10",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/model/tables",
        "POST",
        "/w/4/a/lab/model/tables",
        "name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/model/fields",
        "POST",
        "/w/4/a/lab/model/fields",
        "table=items&name=X&type=text",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/model/relations",
        "POST",
        "/w/4/a/lab/model/relations",
        "from=items&to=items&kind=one&name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}",
        "GET",
        "/w/4/a/lab/t/items",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}",
        "PATCH",
        "/w/4/a/lab/t/items",
        "name=X&internal_name=items",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}",
        "DELETE",
        "/w/4/a/lab/t/items?confirm=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields",
        "GET",
        "/w/4/a/lab/t/items/fields",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields",
        "POST",
        "/w/4/a/lab/t/items/fields",
        "name=X&type=text",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}",
        "GET",
        "/w/4/a/lab/t/items/fields/name",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}/formula",
        "GET",
        "/w/4/a/lab/t/items/fields/total/formula",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}/formula",
        "POST",
        "/w/4/a/lab/t/items/fields/total/formula",
        "n.k=number&n.v=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}/formula",
        "PUT",
        "/w/4/a/lab/t/items/fields/total/formula",
        "n.k=number&n.v=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}",
        "PATCH",
        "/w/4/a/lab/t/items/fields/name",
        "name=X&internal_name=name&type=text",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/fields/{field}",
        "DELETE",
        "/w/4/a/lab/t/items/fields/name?confirm=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
        "GET",
        "/w/4/a/lab/t/items/v/all",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
        "PUT",
        "/w/4/a/lab/t/items/v/all",
        "rev=1&name=Renamed&internal_name=all",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/computed/{at}",
        "GET",
        "/w/4/a/lab/t/items/v/all/computed/new",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/computed/{at}",
        "POST",
        "/w/4/a/lab/t/items/v/all/computed/new",
        "label=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/computed/{at}",
        "PUT",
        "/w/4/a/lab/t/items/v/all/computed/new",
        "rev=1&label=X&n.k=field&n.v=name",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/computed/{at}",
        "DELETE",
        "/w/4/a/lab/t/items/v/all/computed/0",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/columns",
        "POST",
        "/w/4/a/lab/t/items/v/all/columns",
        "rev=1&c=name",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}",
        "DELETE",
        "/w/4/a/lab/t/items/v/all",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/forms/{form}",
        "GET",
        "/w/4/a/lab/t/items/forms/default",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/forms/{form}",
        "PUT",
        "/w/4/a/lab/t/items/forms/default",
        "t.0.label=&t.0.s.0.columns=1&t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts",
        "GET",
        "/w/4/a/lab/scripts",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts",
        "POST",
        "/w/4/a/lab/scripts",
        "name=Mine&kind=button",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}",
        "GET",
        "/w/4/a/lab/scripts/check",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}",
        "PUT",
        "/w/4/a/lab/scripts/check",
        "name=Check&internal_name=check&rev=2&source=export default () => 0;",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}",
        "DELETE",
        "/w/4/a/lab/scripts/check",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}/publish",
        "POST",
        "/w/4/a/lab/scripts/check/publish",
        "name=Check&internal_name=check&rev=2&source=export default () => 0;",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}/versions/{version}",
        "GET",
        "/w/4/a/lab/scripts/check/versions/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/scripts/{script}/versions/{version}",
        "POST",
        "/w/4/a/lab/scripts/check/versions/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/bookmarks",
        "POST",
        "/w/4/bookmarks",
        "title=Mine",
        For::Workspace,
    ),
    (
        "/w/{ws}/bookmarks/{id}",
        "DELETE",
        "/w/4/bookmarks/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/comments",
        "GET",
        "/w/4/a/lab/t/items/r/1/comments",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/comments",
        "POST",
        "/w/4/a/lab/t/items/r/1/comments",
        "body=Mine",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/comments/{comment}",
        "DELETE",
        "/w/4/a/lab/t/items/r/1/comments/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages",
        "POST",
        "/w/4/a/lab/pages",
        "name=Mine",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}",
        "GET",
        "/w/4/a/lab/pages/dash",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}",
        "PUT",
        "/w/4/a/lab/pages/dash",
        "rev=1&name=Dash&internal_name=dash",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}",
        "DELETE",
        "/w/4/a/lab/pages/dash",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/edit",
        "GET",
        "/w/4/a/lab/pages/dash/edit",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/settings",
        "GET",
        "/w/4/a/lab/pages/dash/settings",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/components",
        "POST",
        "/w/4/a/lab/pages/dash/components",
        "kind=text",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}",
        "GET",
        "/w/4/a/lab/pages/dash/c/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}",
        "PUT",
        "/w/4/a/lab/pages/dash/c/1",
        "rev=2&width=12&source=items/all&rows=5",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}",
        "DELETE",
        "/w/4/a/lab/pages/dash/c/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}/settings",
        "GET",
        "/w/4/a/lab/pages/dash/c/1/settings",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}/place",
        "PATCH",
        "/w/4/a/lab/pages/dash/c/1/place",
        "parent=&slot=0&index=0",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/pages/{page}/c/{component}/width",
        "PATCH",
        "/w/4/a/lab/pages/dash/c/1/width",
        "width=6",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/a/{app}/scripts/{file}",
        "GET",
        "/_nx/w/4/a/lab/scripts/check.js",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/a/{app}/nx.d.ts",
        "GET",
        "/_nx/w/4/a/lab/nx.d.ts",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/a/{app}/components/{file}",
        "GET",
        "/_nx/w/4/a/lab/components/badge.json",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/a/{app}/components/{name}/frame",
        "GET",
        "/_nx/w/4/a/lab/components/outside/frame",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints",
        "GET",
        "/w/4/a/lab/t/items/prints",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints",
        "POST",
        "/w/4/a/lab/t/items/prints",
        "name=Mine",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints/{print}",
        "GET",
        "/w/4/a/lab/t/items/prints/sheet",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints/{print}",
        "PUT",
        "/w/4/a/lab/t/items/prints/sheet",
        "name=Sheet&internal_name=sheet&rev=1&p.paper=a4&b.body.0.kind=text&b.body.0.text=Hi",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints/{print}",
        "DELETE",
        "/w/4/a/lab/t/items/prints/sheet",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints/{print}/preview",
        "GET",
        "/w/4/a/lab/t/items/prints/sheet/preview?record=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/prints/{print}/preview",
        "POST",
        "/w/4/a/lab/t/items/prints/sheet/preview",
        "record=1&p.paper=a4&b.body.0.kind=fields&b.body.0.fields=name",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/print/{print}",
        "GET",
        "/w/4/a/lab/t/items/r/1/print/sheet",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/print/{print}",
        "POST",
        "/w/4/a/lab/t/items/r/1/print/sheet",
        "field=name",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/print/{print}",
        "POST",
        "/w/4/a/lab/t/items/v/all/print/sheet",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/print/run/{job}",
        "GET",
        "/w/4/a/lab/t/items/v/all/print/run/9003",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/rules",
        "GET",
        "/w/4/a/lab/t/items/rules",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/rules",
        "PUT",
        "/w/4/a/lab/t/items/rules",
        "roles.read.viewer=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations",
        "GET",
        "/w/4/a/lab/t/items/automations",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations",
        "POST",
        "/w/4/a/lab/t/items/automations",
        "name=Mine&ev.create=1&a.0.do=refuse&a.0.msg=No",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations/order",
        "POST",
        "/w/4/a/lab/t/items/automations/order",
        "order=low",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations/{automation}",
        "GET",
        "/w/4/a/lab/t/items/automations/low",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations/{automation}",
        "PUT",
        "/w/4/a/lab/t/items/automations/low",
        "name=Low&rev=1&ev.create=1&a.0.do=refuse&a.0.msg=No",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations/{automation}",
        "DELETE",
        "/w/4/a/lab/t/items/automations/low",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automations/{automation}/enabled",
        "PATCH",
        "/w/4/a/lab/t/items/automations/low/enabled",
        "rev=1&enabled=0",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/automation-form",
        "POST",
        "/w/4/a/lab/t/items/automation-form",
        "ev.create=1&do=step_more",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/import",
        "GET",
        "/w/4/a/lab/t/items/import",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/import",
        "POST",
        "/w/4/a/lab/t/items/import",
        "doc=1&map.0=name&mode=append",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/import/run/{job}",
        "GET",
        "/w/4/a/lab/t/items/import/run/9001",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/bulk",
        "GET",
        "/w/4/a/lab/t/items/v/all/bulk",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/bulk",
        "POST",
        "/w/4/a/lab/t/items/v/all/bulk",
        "field=name&value=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/bulk",
        "DELETE",
        "/w/4/a/lab/t/items/v/all/bulk?count=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/records",
        "DELETE",
        "/w/4/a/lab/t/items/records?id=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/duplicate",
        "POST",
        "/w/4/a/lab/t/items/r/1/duplicate",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/export",
        "GET",
        "/w/4/a/lab/t/items/v/all/export?format=csv",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/export",
        "POST",
        "/w/4/a/lab/t/items/v/all/export?format=csv",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/export/run/{job}",
        "GET",
        "/w/4/a/lab/t/items/v/all/export/run/9002",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/views",
        "POST",
        "/w/4/a/lab/t/items/views",
        "name=Mine&from=all",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/rows",
        "GET",
        "/w/4/a/lab/t/items/v/all/rows",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/links",
        "GET",
        "/w/4/a/lab/t/items/v/all/links",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/links",
        "POST",
        "/w/4/a/lab/t/items/v/all/links",
        "label=Shared",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/links/{link}",
        "DELETE",
        "/w/4/a/lab/t/items/v/all/links/1",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/a/{app}/t/{table}/v/{view}/links",
        "POST",
        "/_nx/w/4/a/lab/t/items/v/all/links",
        "{}",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents",
        "GET",
        "/w/4/documents",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/folders",
        "POST",
        "/w/4/documents/folders",
        "name=Strange",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/folders/{folder}",
        "POST",
        "/w/4/documents/folders/1",
        "name=Renamed",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/folders/{folder}/delete",
        "POST",
        "/w/4/documents/folders/1/delete",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/files",
        "POST",
        "/w/4/documents/files",
        "document=1&folder=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/files/{doc}",
        "GET",
        "/w/4/documents/files/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/files/{doc}/out",
        "POST",
        "/w/4/documents/files/1/out",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/files/{doc}/shares",
        "POST",
        "/w/4/documents/files/1/shares",
        "days=3",
        For::Workspace,
    ),
    (
        "/w/{ws}/documents/files/{doc}/shares/end",
        "POST",
        "/w/4/documents/files/1/shares/end",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/files/{doc}/shares",
        "POST",
        "/_nx/w/4/files/1/shares",
        "",
        For::Workspace,
    ),
    (
        "/_nx/w/{ws}/files/{doc}/shares",
        "DELETE",
        "/_nx/w/4/files/1/shares",
        "",
        For::Workspace,
    ),
    ("/f/{token}", "GET", "/f/no-such-token", "", For::Everyone),
    ("/p/{token}", "GET", "/p/no-such-token", "", For::Everyone),
    (
        "/p/{token}/files/{doc}/{name}",
        "GET",
        "/p/no-such-token/files/1/a.txt",
        "",
        For::Everyone,
    ),
    (
        "/p/{token}/data/{file}",
        "GET",
        "/p/no-such-token/data/records.csv",
        "",
        For::Everyone,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/footer",
        "GET",
        "/w/4/a/lab/t/items/v/all/footer",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/filter",
        "GET",
        "/w/4/a/lab/t/items/v/all/filter?field=name&test=eq&value=x",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/records",
        "POST",
        "/w/4/a/lab/t/items/records?view=all",
        "_form=1&f.name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/records",
        "PATCH",
        "/w/4/a/lab/t/items/records?view=all",
        "{\"rows\":[{\"id\":1,\"rev\":1,\"set\":{\"name\":\"X\"}}]}",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}",
        "GET",
        "/w/4/a/lab/t/items/v/all/r/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}",
        "GET",
        "/w/4/a/lab/t/items/r/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}",
        "PATCH",
        "/w/4/a/lab/t/items/r/1",
        "_form=1&rev=1&f.name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}",
        "DELETE",
        "/w/4/a/lab/t/items/r/1?rev=1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/history",
        "GET",
        "/w/4/a/lab/t/items/r/1/history",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/history",
        "POST",
        "/w/4/a/lab/t/items/r/1/history",
        "seq=1&field=name&rev=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/undelete",
        "POST",
        "/w/4/a/lab/t/items/r/1/undelete",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/events",
        "GET",
        "/w/4/events?app=lab&table=items",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/board",
        "GET",
        "/w/4/a/lab/t/items/v/board/board",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/move",
        "PATCH",
        "/w/4/a/lab/t/items/v/board/move",
        "record=1&rev=1&to=W251bGxd&after=",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/calendar",
        "GET",
        "/w/4/a/lab/t/items/v/calendar/calendar?at=2026-11-24",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/day",
        "PATCH",
        "/w/4/a/lab/t/items/v/calendar/day",
        "record=1&rev=1&from=2026-11-24&to=2026-11-25",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/end",
        "PATCH",
        "/w/4/a/lab/t/items/v/calendar/end",
        "record=1&rev=1&to=2026-11-25",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt",
        "GET",
        "/w/4/a/lab/t/items/v/gantt/gantt?at=2026-11-24",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/move",
        "PATCH",
        "/w/4/a/lab/t/items/v/gantt/gantt/move",
        "record=1&rev=1&days=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/end",
        "PATCH",
        "/w/4/a/lab/t/items/v/gantt/gantt/end",
        "record=1&rev=1&days=1",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/link",
        "PATCH",
        "/w/4/a/lab/t/items/v/gantt/gantt/link",
        "record=1&rev=1&after=2",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/geo",
        "GET",
        "/w/4/a/lab/t/items/v/map/geo?zoom=3",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/v/{view}/row/{record}",
        "GET",
        "/w/4/a/lab/t/items/v/all/row/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/list/{field}",
        "GET",
        "/w/4/a/lab/t/items/r/1/list/parts",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/card",
        "GET",
        "/w/4/a/lab/t/items/r/1/card",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/card",
        "PATCH",
        "/w/4/a/lab/t/items/r/1/card",
        "card.1.rev=1&card.1.f.name=X",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/r/{record}/f/{field}",
        "GET",
        "/w/4/a/lab/t/items/r/1/f/name",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/a/{app}/t/{table}/pick/{field}",
        "GET",
        "/w/4/a/lab/t/items/pick/part_of",
        "",
        For::Workspace,
    ),
    ("/w/{ws}/jobs", "GET", "/w/4/jobs", "", For::Workspace),
    (
        "/w/{ws}/jobs/{job}",
        "GET",
        "/w/4/jobs/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/jobs/{job}",
        "POST",
        "/w/4/jobs/1",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/jobs/{job}/cancel",
        "POST",
        "/w/4/jobs/1/cancel",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/structure",
        "GET",
        "/w/4/structure",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/structure/followups",
        "POST",
        "/w/4/structure/followups",
        "",
        For::Workspace,
    ),
    (
        "/w/{ws}/structure/{migration}",
        "GET",
        "/w/4/structure/1",
        "",
        For::Workspace,
    ),
];

#[test]
fn the_table_of_routes_is_the_router() {
    let source = include_str!("../src/lib.rs");
    // Every route of the router is in the table, and the table names no other.
    let mut patterns: Vec<&str> = source
        .match_indices(".route(")
        .map(|(at, _)| {
            let rest = &source[at..];
            let start = rest.find('"').expect("a pattern") + 1;
            &rest[start..start + rest[start..].find('"').unwrap()]
        })
        .collect();
    patterns.sort();
    let mut listed: Vec<&str> = ROUTES.iter().map(|r| r.0).collect();
    listed.sort();
    listed.dedup();
    assert_eq!(listed, patterns);
    // And every method: as many handlers in the router as rows here.
    let handlers = ["get(", "post(", "patch(", "delete(", "put("]
        .iter()
        .map(|method| {
            source
                .match_indices(method)
                .filter(|(at, _)| {
                    // `get(` after a dot or an opening parenthesis is a handler; `target(` is not.
                    source[..*at].ends_with(['.', ' ', '(', '\n'])
                })
                .count()
        })
        .sum::<usize>();
    assert_eq!(
        handlers,
        ROUTES.len(),
        "a route or a method was added without adding it to the suite"
    );
}

/// Olga's browser (sending like htmx) with workspace 4, app `lab`, table
/// `items`, field `name` and record 1; and Erin, who has the role "none" there.
async fn world(site: &Site) -> Browser {
    with_administrators(site).await;
    no50kyear_auth::create_user(
        site.t.db.auth(),
        no50kyear_auth::NewUser {
            email: "erin@example.org".into(),
            display_name: "Erin".into(),
            password: PASSWORD.into(),
            locale: "en".into(),
            time_zone: "UTC".into(),
            instance_admin: false,
        },
    )
    .await
    .unwrap();
    let mut olga = Browser::of(site, "olga").await.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(site, "/w/4/a/lab/t/items/fields", "name=Name&type=text")
        .await;
    // A link of the table to itself, for the address that searches linked records.
    olga.post(
        site,
        "/w/4/a/lab/t/items/fields",
        "name=Part+of&type=link_one&target=items&reverse_name=Parts",
    )
    .await;
    olga.post(site, "/w/4/a/lab/t/items/fields", "name=Due&type=date")
        .await;
    // A calculated field, for the page of its formula.
    olga.post(
        site,
        "/w/4/a/lab/t/items/fields",
        "name=Total&type=number&calculated=1",
    )
    .await;
    let made = olga
        .post(
            site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&f.name=Secret+bolt&f.due=2026-11-24",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT);
    // A second view that is a board, for the addresses of boards.
    olga.post(site, "/w/4/a/lab/t/items/views", "from=all&name=Board")
        .await;
    let board = olga
        .put(
            site,
            "/w/4/a/lab/t/items/v/board",
            "name=Board&internal_name=board&rev=1&c.name.on=1&no_filter=1&board_by=part_of",
        )
        .await;
    assert_eq!(board.status, StatusCode::NO_CONTENT, "{}", board.body);
    // And one that is a calendar.
    olga.post(site, "/w/4/a/lab/t/items/views", "from=all&name=Calendar")
        .await;
    let calendar = olga
        .put(
            site,
            "/w/4/a/lab/t/items/v/calendar",
            "name=Calendar&internal_name=calendar&rev=1&c.name.on=1&no_filter=1&calendar_start=due",
        )
        .await;
    assert_eq!(calendar.status, StatusCode::NO_CONTENT, "{}", calendar.body);
    // And one that is a Gantt chart.
    olga.post(site, "/w/4/a/lab/t/items/views", "from=all&name=Gantt")
        .await;
    let gantt = olga
        .put(
            site,
            "/w/4/a/lab/t/items/v/gantt",
            "name=Gantt&internal_name=gantt&rev=1&c.name.on=1&no_filter=1&gantt_start=due",
        )
        .await;
    assert_eq!(gantt.status, StatusCode::NO_CONTENT, "{}", gantt.body);
    // And one that is a map, of a place.
    olga.post(
        site,
        "/w/4/a/lab/t/items/fields",
        "name=Place&type=location",
    )
    .await;
    olga.post(site, "/w/4/a/lab/t/items/views", "from=all&name=Map")
        .await;
    let map = olga
        .put(
            site,
            "/w/4/a/lab/t/items/v/map",
            "name=Map&internal_name=map&rev=1&c.name.on=1&no_filter=1&map_location=place",
        )
        .await;
    assert_eq!(map.status, StatusCode::NO_CONTENT, "{}", map.body);
    // A file of the workspace: number 1.
    let stored = olga
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            site,
            Method::POST,
            "/w/4/files?name=a.txt",
            Some("Secret bolt, the drawing"),
            false,
        )
        .await;
    assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.body);
    // A published button script, for the addresses of scripts (plan 5.5).
    let check = olga
        .post(site, "/w/4/a/lab/scripts", "name=Check&kind=button")
        .await;
    assert_eq!(check.status, StatusCode::NO_CONTENT, "{}", check.body);
    let published = olga
        .post(
            site,
            "/w/4/a/lab/scripts/check/publish",
            "name=Check&internal_name=check&rev=1&source=export default () => 'Secret bolt';",
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
    // A folder of the documents area that holds the file (plan 7.4).
    let folder = olga
        .post(site, "/w/4/documents/folders", "name=Secret folder")
        .await;
    assert_eq!(folder.status, StatusCode::NO_CONTENT, "{}", folder.body);
    let filed = olga
        .post(site, "/w/4/documents/files", "document=1&folder=1")
        .await;
    assert_eq!(filed.status, StatusCode::NO_CONTENT, "{}", filed.body);
    // Two published custom components, a trusted one and a sandboxed one,
    // for the addresses of components (plan 7.3).
    for (name, sandboxed) in [("Badge", ""), ("Outside", "&sandboxed=1")] {
        let lower = name.to_lowercase();
        let made = olga
            .post(
                site,
                "/w/4/a/lab/scripts",
                &format!("name={name}&kind=component"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
        let published = olga
            .post(
                site,
                &format!("/w/4/a/lab/scripts/{lower}/publish"),
                &format!(
                    "name={name}&internal_name={lower}&rev=1&source=export default () => 1;&template=Secret bolt{sandboxed}"
                ),
            )
            .await;
        assert_eq!(
            published.status,
            StatusCode::NO_CONTENT,
            "{}",
            published.body
        );
    }
    // A comment on the record, for the addresses of comments (plan 5.6).
    let said = olga
        .post(
            site,
            "/w/4/a/lab/t/items/r/1/comments",
            "body=Secret+bolt+remark",
        )
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    // A page with a view of the items, for the addresses of pages (plan 5.4).
    for (path, form) in [
        ("/w/4/a/lab/pages", "name=Dash"),
        ("/w/4/a/lab/pages/dash/components", "kind=view"),
    ] {
        let made = olga.post(site, path, form).await;
        assert!(made.status.is_success(), "{path}: {}", made.body);
    }
    let shown = olga
        .put(
            site,
            "/w/4/a/lab/pages/dash/c/1",
            "rev=1&width=12&source=items/all&rows=5",
        )
        .await;
    assert_eq!(shown.status, StatusCode::NO_CONTENT, "{}", shown.body);
    // A print layout, for the addresses of printing.
    let sheet = olga
        .post(site, "/w/4/a/lab/t/items/prints", "name=Sheet")
        .await;
    assert_eq!(sheet.status, StatusCode::NO_CONTENT, "{}", sheet.body);
    // An inbound webhook, for the addresses of inbound webhooks.
    let inbound = olga
        .post(
            site,
            "/w/4/a/lab/t/items/inbound",
            "name=Orders&mode=create&map.name=%2Fname",
        )
        .await;
    assert_eq!(inbound.status, StatusCode::OK, "{}", inbound.body);
    // A connection with an action, for the addresses of connections.
    let stock = olga
        .post(
            site,
            "/w/4/settings/connections",
            "name=Stock&base_url=https%3A%2F%2Fapi.example.org",
        )
        .await;
    assert_eq!(stock.status, StatusCode::NO_CONTENT, "{}", stock.body);
    let level = olga
        .post(
            site,
            "/w/4/settings/connections/stock",
            "name=Stock&base_url=https%3A%2F%2Fapi.example.org&auth=bearer&a.0.name=level&a.0.method=GET&a.0.path=%2Flevel",
        )
        .await;
    assert_eq!(level.status, StatusCode::NO_CONTENT, "{}", level.body);
    // A webhook, for the addresses of webhooks.
    let hook = olga
        .post(
            site,
            "/w/4/settings/webhooks",
            "name=Shipping&url=https%3A%2F%2Fhooks.example.org%2Fin",
        )
        .await;
    assert_eq!(hook.status, StatusCode::OK, "{}", hook.body);
    // An automation, for the addresses of automations; switched off, so it
    // never takes part in a write of this world.
    let low = olga
        .post(
            site,
            "/w/4/a/lab/t/items/automations",
            "name=Low&ev.update=1&a.0.do=refuse&a.0.msg=Low",
        )
        .await;
    assert_eq!(low.status, StatusCode::NO_CONTENT, "{}", low.body);
    let off = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/automations/low/enabled",
            "rev=1&enabled=0",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    site.t
.owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'none' FROM meta.usr WHERE email = 'erin@example.org'; \
             INSERT INTO meta.job (workspace_id, kind, state, attempts, last_error, finished_at) \
             VALUES (4, 'import.csv', 'dead', 5, 'Secret bolt could not be read', now()); \
             INSERT INTO meta.job (id, workspace_id, kind, state, payload, created_by) OVERRIDING SYSTEM VALUE \
             SELECT 9001, 4, 'records.import', 'queued', '{\"table\": \"items\"}', id FROM meta.usr WHERE email = 'olga@example.org'; \
             INSERT INTO meta.job (id, workspace_id, kind, state, payload, created_by) OVERRIDING SYSTEM VALUE \
             SELECT 9002, 4, 'records.export', 'queued', '{\"table\": \"items\", \"view\": \"all\"}', id FROM meta.usr WHERE email = 'olga@example.org'; \
             INSERT INTO meta.job (id, workspace_id, kind, state, payload, created_by) OVERRIDING SYSTEM VALUE \
             SELECT 9003, 4, 'records.print', 'queued', '{\"table\": \"items\", \"view\": \"all\", \"print\": \"sheet\"}', id FROM meta.usr WHERE email = 'olga@example.org'",
        )
        .await;
    olga
}

/// Everything in the database that a refused request must not have changed.
async fn fingerprint(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT md5(concat_ws('|', \
           (SELECT jsonb_agg(to_jsonb(o) ORDER BY o.id) FROM meta.organization o), \
           (SELECT jsonb_agg(to_jsonb(w) ORDER BY w.id) FROM meta.workspace w), \
           (SELECT jsonb_agg(to_jsonb(m) ORDER BY m.workspace_id, m.user_id) FROM meta.membership m), \
           (SELECT jsonb_agg(to_jsonb(a) ORDER BY a.id) FROM meta.app a), \
           (SELECT jsonb_agg(to_jsonb(t) ORDER BY t.id) FROM meta.tbl t), \
           (SELECT jsonb_agg(to_jsonb(f) ORDER BY f.id) FROM meta.field f), \
           (SELECT jsonb_agg(jsonb_build_object('n', u.display_name, 'l', u.locale, 'p', u.password_hash) ORDER BY u.id) FROM meta.usr u), \
           (SELECT count(*) FROM meta.structure_migration), \
           (SELECT jsonb_agg(to_jsonb(r) ORDER BY r.id) FROM ws_4_v.items r), \
           (SELECT count(*) FROM ws_4.history), \
           (SELECT jsonb_agg(to_jsonb(d) ORDER BY d.id) FROM meta.document d), \
           (SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'ws\\_%')))",
    )
    .await
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

/// Sends one row of the table the way htmx or the grid script would.
async fn send(browser: &mut Browser, site: &Site, route: &(&str, &str, &str, &str, For)) -> Answer {
    let (_, name, path, body, _) = *route;
    match (name, body.starts_with('{')) {
        ("GET", _) => browser.get(site, path).await,
        (_, true) => browser.json(site, method(name), path, body).await,
        _ => browser.send(site, method(name), path, Some(body)).await,
    }
}

/// The site of the suite: the sample, with a backup directory that holds
/// one archive of workspace 4 by the name the routes use.
async fn isolated() -> Site {
    let dir = std::env::temp_dir().join(format!(
        "no50kyear-isolation-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ws_4-20261202T010000Z.zip"), b"PK\x05\x06").unwrap();
    site_changed(|state| state.backups = Some(std::sync::Arc::new(dir))).await
}

#[tokio::test]
async fn nobody_reaches_a_route_that_is_not_for_them() {
    let site = isolated().await;
    let mut olga = world(&site).await;

    // The addresses of the table exist: the administrator of the workspace gets
    // an answer to every read of the workspace that is not "not found".
    for route in ROUTES
        .iter()
        .filter(|r| r.1 == "GET" && r.4 == For::Workspace && r.0 != EVENTS)
    {
        let answer = send(&mut olga, &site, route).await;
        assert!(
            matches!(answer.status, StatusCode::OK | StatusCode::SEE_OTHER),
            "olga GET {}: {}",
            route.2,
            answer.status
        );
    }
    let before = fingerprint(&site).await;

    // Carol belongs to another organization; Erin's role in the workspace is "none".
    for who in ["carol", "erin"] {
        let mut plain = Browser::of(&site, who).await;
        let mut browser = plain.htmx(&site, None).await;
        for route in ROUTES {
            let expected = match route.4 {
                For::Everyone | For::Self_ => continue,
                // They know the instance exists, and that they do not administer it.
                For::Instance => StatusCode::FORBIDDEN,
                For::Organization | For::Workspace => StatusCode::NOT_FOUND,
            };
            // Deleting an organization is refused as "not theirs" before "not an administrator".
            let expected = if route.0 == "/admin/organizations/{org}" {
                StatusCode::NOT_FOUND
            } else {
                expected
            };
            let answer = send(&mut browser, &site, route).await;
            assert_eq!(answer.status, expected, "{who} {} {}", route.1, route.2);
            // Nothing of the workspace is in what they get.
            for secret in ["Secret bolt", "Items", "ws_4", "t_"] {
                assert!(
                    !answer.body.contains(secret),
                    "{who} {} {}: {secret}",
                    route.1,
                    route.2
                );
            }
            // The same as a whole page, for the reads.
            if route.1 == "GET" {
                let page = plain.get(&site, route.2).await;
                assert_eq!(page.status, expected, "{who} GET {} as a page", route.2);
                assert!(!page.body.contains("Secret bolt"), "{who} GET {}", route.2);
            }
        }
    }
    assert_eq!(
        fingerprint(&site).await,
        before,
        "a refused request changed something"
    );

    // Nobody: no session. Reads lead to the login; writes are refused before anything is looked at.
    let mut nobody = Browser::default();
    let mut nobody_htmx = Browser::default().with("hx-request", "true");
    for route in ROUTES.iter().filter(|r| r.4 != For::Everyone) {
        // What page scripts load answers JSON: 401, no way to the login.
        if route.0.starts_with("/_nx/") && route.1 == "GET" {
            for browser in [&mut nobody, &mut nobody_htmx] {
                let answer = browser.get(&site, route.2).await;
                assert_eq!(
                    answer.status,
                    StatusCode::UNAUTHORIZED,
                    "nobody GET {}",
                    route.2
                );
                assert!(!answer.body.contains("Secret"));
            }
            continue;
        }
        if route.1 == "GET" {
            let page = nobody.get(&site, route.2).await;
            assert_eq!(page.status, StatusCode::SEE_OTHER, "nobody GET {}", route.2);
            assert!(
                page.header("location").starts_with("/login?next="),
                "{}",
                route.2
            );
            let part = nobody_htmx.get(&site, route.2).await;
            assert_eq!(
                part.status,
                StatusCode::UNAUTHORIZED,
                "nobody GET {} (htmx)",
                route.2
            );
            assert_eq!(part.header("hx-redirect"), "/login");
            assert!(!part.body.contains("Secret"));
        } else {
            let answer = send(&mut nobody_htmx, &site, route).await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "nobody {} {}",
                route.1,
                route.2
            );
        }
    }
    // A signed-in person without the token of their session writes nothing either,
    // whoever they are; and not with the token of somebody else.
    let mut olga_plain = Browser::of(&site, "olga").await;
    let foreign = Browser::of(&site, "carol")
        .await
        .get(&site, "/")
        .await
        .csrf_header();
    let mut with_foreign = olga_plain.clone().with("x-csrf-token", &foreign);
    for route in ROUTES.iter().filter(|r| r.1 != "GET" && r.0 != "/login") {
        for browser in [&mut olga_plain, &mut with_foreign] {
            let answer = send(browser, &site, route).await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "no token: {} {}",
                route.1,
                route.2
            );
        }
    }
    assert_eq!(
        fingerprint(&site).await,
        before,
        "a request without a token changed something"
    );
}

// ---------------------------------------------------------------- the structure of pages

/// The values of an attribute in a piece of HTML, in order.
fn attributes<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let marker = format!(" {name}=\"");
    html.match_indices(&marker)
        .map(|(at, _)| {
            let start = at + marker.len();
            &html[start..start + html[start..].find('"').unwrap_or(0)]
        })
        .collect()
}

/// What every full page must be, whatever it shows.
fn check_page(path: &str, html: &str) {
    assert!(
        html.starts_with("<!DOCTYPE html><html lang=\""),
        "{path}: no doctype"
    );
    assert!(html.ends_with("</body></html>"), "{path}: cut off");
    for (part, times) in [
        ("<main id=\"nx-content\">", 1),
        ("<aside id=\"nx-panel\"", 1),
        ("<div id=\"nx-messages\"", 1),
        ("<title>", 1),
        ("<nav class=\"nx-main\"", 1),
    ] {
        assert_eq!(html.matches(part).count(), times, "{path}: {part}");
    }
    let title = html
        .split("<title>")
        .nth(1)
        .and_then(|t| t.split("</title>").next())
        .unwrap_or("");
    assert!(!title.trim().is_empty(), "{path}: empty title");
    assert!(html.matches("<h1").count() >= 1, "{path}: no heading");
    // An id names one element.
    let mut ids = attributes(html, "id");
    let all = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), all, "{path}: an id is used twice");
    // htmx sends the token of the session with every request of the page …
    assert!(
        html.contains("<body class=\"nx-shell\" hx-headers=\"{&quot;x-csrf-token&quot;:&quot;"),
        "{path}"
    );
    // … and a form that also works without it carries the token itself.
    for form in html.split("<form ").skip(1) {
        let form = form.split("</form>").next().unwrap_or("");
        let head = form.split('>').next().unwrap_or("");
        if head.contains("method=\"post\"") {
            assert!(
                form.contains("name=\"_csrf\""),
                "{path}: a POST form without the CSRF field: {head}"
            );
        }
        // No form sends to another site.
        for action in attributes(&format!(" {head}"), "action") {
            assert!(
                action.starts_with('/') && !action.starts_with("//"),
                "{path}: {action}"
            );
        }
    }
    // Every link and every htmx address stays on this site.
    for name in ["href", "hx-get", "hx-post", "hx-patch", "hx-delete", "src"] {
        for address in attributes(html, name) {
            assert!(
                address.starts_with('/') && !address.starts_with("//"),
                "{path}: {name}=\"{address}\""
            );
        }
    }
    // A message key that has no text would be shown as the key. (The kind of
    // a job is a name of the same shape; the job list shows it as it is.)
    let html = &html.replace(">structure.followups", ">");
    for key in [
        "form.",
        "field.",
        "error.",
        "view.",
        "record.",
        "history.",
        "structure.",
        "table.",
        "workspace.",
    ] {
        assert!(
            !html.contains(&format!(">{key}")),
            "{path}: an untranslated key starting with {key}"
        );
    }
}

/// A stream of events is no page, and reading it to its end would take as
/// long as a stream lives. That a member gets it is in `tests/live.rs`.
const EVENTS: &str = "/w/{ws}/events";

#[tokio::test]
async fn every_page_has_the_shell_unique_ids_and_forms_that_carry_the_token() {
    let site = isolated().await;
    world(&site).await;
    // Olga administers organization 1 and workspace 4; Root the instance.
    let mut olga = Browser::of(&site, "olga").await;
    let mut root = Browser::of(&site, "root").await;
    let mut seen = 0;
    for route in ROUTES
        .iter()
        .filter(|r| r.1 == "GET" && r.4 != For::Everyone && r.0 != EVENTS)
    {
        let browser = if route.4 == For::Instance {
            &mut root
        } else {
            &mut olga
        };
        let page = browser.get(&site, route.2).await;
        // Addresses that only lead on, or only make a part of a page.
        if page.status == StatusCode::SEE_OTHER
            || route.0.ends_with("/rows")
            || route.0.ends_with("/f/{field}")
            || route.0.ends_with("/pick/{field}")
            || route.0.ends_with("/list/{field}")
            || route.0.ends_with("/r/{record}/card")
            || route.0.ends_with("/row/{record}")
            || route.0.ends_with("/board")
            || route.0.ends_with("/calendar")
            || route.0.ends_with("/gantt")
            || route.0.ends_with("/geo")
            || route.0.ends_with("/footer")
            || route.0.contains("/files/")
            || route.0.ends_with("/export")
            || route.0.ends_with("/bundle")
            || route.0.ends_with("/backups/{backup}")
            || route.0.ends_with("/logo")
            || route.0.ends_with("/bulk")
            || route.0.ends_with("/preview")
            || route.0.starts_with("/_nx/")
            || route.0.ends_with("/print/{print}")
            || route.0.ends_with("/c/{component}")
            || route.0.ends_with("/comments")
            || route.0.ends_with("/notifications/count")
        {
            continue;
        }
        assert_eq!(page.status, StatusCode::OK, "{}", route.2);
        check_page(route.2, &page.body);
        seen += 1;
    }
    assert!(seen >= 14, "only {seen} pages were checked");
    // The same pages in German: the language of the page, and no English left in the shell.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'olga@example.org'")
        .await;
    let mut olga = Browser::of(&site, "olga").await;
    for route in ROUTES
        .iter()
        .filter(|r| r.1 == "GET" && r.4 == For::Workspace && r.0 != EVENTS)
    {
        let page = olga.get(&site, route.2).await;
        if page.status != StatusCode::OK
            || route.0.ends_with("/rows")
            || route.0.ends_with("/f/{field}")
            || route.0.ends_with("/pick/{field}")
            || route.0.ends_with("/list/{field}")
            || route.0.ends_with("/r/{record}/card")
            || route.0.ends_with("/row/{record}")
            || route.0.ends_with("/board")
            || route.0.ends_with("/calendar")
            || route.0.ends_with("/gantt")
            || route.0.ends_with("/geo")
            || route.0.ends_with("/footer")
            || route.0.contains("/files/")
            || route.0.ends_with("/export")
            || route.0.ends_with("/bundle")
            || route.0.ends_with("/backups/{backup}")
            || route.0.ends_with("/logo")
            || route.0.ends_with("/bulk")
            || route.0.ends_with("/preview")
            || route.0.starts_with("/_nx/")
            || route.0.ends_with("/print/{print}")
            || route.0.ends_with("/c/{component}")
            || route.0.ends_with("/comments")
            || route.0.ends_with("/notifications/count")
        {
            continue;
        }
        check_page(route.2, &page.body);
        assert!(
            page.body.starts_with("<!DOCTYPE html><html lang=\"de\">"),
            "{}",
            route.2
        );
        for english in [
            "Sign out",
            "Workspace settings",
            "Structure changes",
            "Main navigation",
        ] {
            assert!(!page.body.contains(english), "{}: {english}", route.2);
        }
    }
}
