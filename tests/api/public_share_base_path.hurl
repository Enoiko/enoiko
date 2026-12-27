# A share link must still grant its scoped anonymous session access when the
# whole API is nested beneath OXICLOUD_BASE_PATH.
#
# Scenario by @wesleyhawes, from AtalayaLabs/oxicloud#939, which fixed this
# upstream in `ANONYMOUS_ALLOWLIST`. That table no longer exists here — scope
# gates PR 1 folded it into per-route `Condition::visitor_allowed()` — so the
# PATCH could not be taken, only the test. The bug was ours all the same:
# axum's `MatchedPath` includes `/oxi`, while the policy registry is keyed by
# the prefix-free route template, so every operation resolved as undeclared,
# compiled to `Policy::default()`'s `MinPrincipal::User`, and refused the
# visitor. Fixed in Enoiko#116; see AtalayaLabs/OxiCloud#922.
#
# This is the ONLY wire coverage of OXICLOUD_BASE_PATH. It covers REST, one
# WebDAV request and the `{base}/` redirect; CalDAV, CardDAV, NextCloud and
# WOPI ride the same nest and are not repeated here.
POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "{{username}}", "password": "{{password}}" }

HTTP 200
[Captures]
admin_token: jsonpath "$.access_token"

GET {{base_url}}/api/auth/me
Authorization: Bearer {{admin_token}}

HTTP 200
[Captures]
owner_id: jsonpath "$.full.user.id"

GET {{base_url}}/api/folders
Authorization: Bearer {{admin_token}}

HTTP 200
[Captures]
home_id: jsonpath "$[0].id"

POST {{base_url}}/api/folders
Authorization: Bearer {{admin_token}}
Content-Type: application/json
{ "name": "base-path-share-test", "parent_id": "{{home_id}}" }

HTTP 201
[Captures]
shared_folder_id: jsonpath "$.id"

POST {{base_url}}/api/files/upload
Authorization: Bearer {{admin_token}}
[MultipartFormData]
folder_id: {{shared_folder_id}}
file: file,fixtures/hello.txt; text/plain

HTTP 201
[Captures]
shared_file_id: jsonpath "$.id"

POST {{base_url}}/api/shares
Authorization: Bearer {{admin_token}}
Content-Type: application/json
{
  "item_id": "{{shared_folder_id}}",
  "item_type": "folder"
}

HTTP 201
[Captures]
share_token: jsonpath "$.token"

# WebDAV answers under the prefix (Enoiko#115). An admin satisfies the REST
# default policy too; the external user at the end is what proves `Op::Dav`.
PROPFIND {{base_url}}/webdav/
Authorization: Bearer {{admin_token}}
Depth: 0

HTTP 207

# axum's `nest` leaves out the bare `{base}/`, so main.rs registers this
# redirect by hand. Without it the address people type is a 404.
GET {{base_url}}/?from=slash

HTTP 308
[Asserts]
header "Location" == "/oxi?from=slash"

# Hurl keeps the login cookies for the whole file. Clear the authenticated
# session before creating the anonymous share session, while preserving the
# separately named oxi_shares cookie that the public link will set.
POST {{base_url}}/api/auth/logout
Authorization: Bearer {{admin_token}}

HTTP 200

GET {{base_url}}/api/auth/me

HTTP 401

# The response installs the anonymous share cookie. A successful scoped read
# proves the prefixed MatchedPath is normalized before the policy gate resolves
# the operation. THIS is the request that returned 403 before the fix.
GET {{base_url}}/api/s/{{share_token}}

HTTP 200
[Asserts]
cookie "oxi_shares" exists

GET {{base_url}}/api/folders/{{shared_folder_id}}/resources

HTTP 200
[Asserts]
body contains "{{shared_file_id}}"

# Prefix normalization must not WIDEN what a visitor may reach. The strip is
# anchored at a segment boundary precisely so it cannot turn a real operation
# into a wrong key; this is that claim at the wire.
GET {{base_url}}/api/users/{{owner_id}}

HTTP 403

# DAV takes the other branch of the resolver: `dav_area()` prefix-matches
# `/webdav/`, so before Enoiko#116 a prefixed DAV request was judged by the
# REST default, which admits external users. The DAV policy refuses them.
POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "{{username}}", "password": "{{password}}" }

HTTP 200
[Captures]
admin_token_2: jsonpath "$.access_token"

POST {{base_url}}/api/grants
Authorization: Bearer {{admin_token_2}}
Content-Type: application/json
{
  "subject":  { "type": "email", "email": "guest@base-path.example" },
  "resource": { "type": "folder", "id": "{{shared_folder_id}}" },
  "role":     "viewer"
}

HTTP 201

GET {{base_url}}/api/admin/smtp/test/captured?to=guest@base-path.example
Authorization: Bearer {{admin_token_2}}

HTTP 200
[Captures]
magic_token: jsonpath "$.text_body" regex "/magic/v1/([A-Za-z0-9_-]+)"

GET {{base_url}}/magic/v1/{{magic_token}}

HTTP 302
[Captures]
guest_token: cookie "oxicloud_access"

PROPFIND {{base_url}}/webdav/
Authorization: Bearer {{guest_token}}
Depth: 0

HTTP 403

# ── RFC 6764 discovery stays at the ORIGIN root ──────────────────────────────
#
# A CalDAV client is given a HOST, not a path, and probes
# `https://host/.well-known/caldav` — never `https://host/{base}/.well-known/…`.
# The discovery routers used to be merged into the app router, which the
# base-path `nest` then prefixed along with everything else, so the only
# answering path moved under the prefix and discovery failed on every prefixed
# deployment: users had to paste collection URLs by hand.
#
# Both halves are pinned here, because the fix is only half a fix without the
# second: the PATH is the origin's, and the LOCATION carries the prefix.
# `{{origin_url}}` is `{{base_url}}` minus OXICLOUD_BASE_PATH — see run.sh.
GET {{origin_url}}/.well-known/caldav
[Options]
location: false

HTTP 301
[Asserts]
header "Location" == "/oxi/caldav/"

GET {{origin_url}}/.well-known/carddav
[Options]
location: false

HTTP 301
[Asserts]
header "Location" == "/oxi/carddav/"

# ── …and ALSO under the prefix ───────────────────────────────────────────────
#
# Both locations are probed, so serving only one is half a fix in either
# direction. The first attempt at the fix above hoisted the routers out of the
# base-path nest entirely, which moved the 404 rather than removing it: clients
# were served, and NextCloud's setup check — which requests the PREFIXED
# `{base}/.well-known/carddav` whatever its `overwritewebroot` says — was not.
# The Location is identical; only the path differs.
GET {{base_url}}/.well-known/caldav
[Options]
location: false

HTTP 301
[Asserts]
header "Location" == "/oxi/caldav/"

GET {{base_url}}/.well-known/carddav
[Options]
location: false

HTTP 301
[Asserts]
header "Location" == "/oxi/carddav/"


# ── Container probes stay at the ORIGIN root ─────────────────────────────────
#
# `Dockerfile`'s HEALTHCHECK runs `wget http://127.0.0.1:8086/health` and
# `docker-compose.yml` probes `/ready`. Both paths are compiled into the image
# and cannot read OXICLOUD_BASE_PATH, so when the nest moved these under the
# prefix the healthcheck failed forever: Docker marked a correctly-serving
# container unhealthy and the orchestrator restarted it, on a loop, with
# nothing in the logs naming the prefix.
#
# That makes this the most consequential of the root-anchored surfaces — the
# others cost discovery or compatibility, this one costs availability — and the
# cheapest to regress, since `create_health_routes` looks root-mounted at its
# own call site and only `main.rs` reveals the nest.
GET {{origin_url}}/health

HTTP 200

GET {{origin_url}}/ready

HTTP 200

# Also under the prefix, for a probe routed through the proxy rather than
# aimed at the container. Same handlers, so only the path differs.
GET {{base_url}}/health

HTTP 200

GET {{base_url}}/ready

HTTP 200


# ── The API itself answers under the prefix ──────────────────────────────────
#
# `/api/config` is the discovery endpoint the SPA fetches BEFORE login, so it
# is the first prefixed request a browser makes and the one whose failure looks
# like "the whole app is broken" rather than like a routing bug. Public by
# design — no credential here on purpose.
#
# `$.auth` mirrors the load-bearing pin in `auth_config_discovery.hurl`: the
# shape, not instance-specific values.
GET {{base_url}}/api/config

HTTP 200
[Asserts]
jsonpath "$.auth" exists

# And not at the origin, for the same reason as the NextCloud paths below: the
# API moves with the install.
GET {{origin_url}}/api/config

HTTP 404


# ── NextCloud compat follows the PREFIX, and only the prefix ─────────────────
#
# The mirror image of the `.well-known` pins above, and the distinction is
# deliberate rather than an inconsistency:
#
# - `.well-known/*` is anchored to the ORIGIN by RFC 8615, because a client is
#   handed a host and probes there. Hence both paths above.
# - NextCloud is anchored to the INSTALL. NextCloud itself ships subdirectory
#   installs (`overwritewebroot`), and its clients take a server URL WITH a
#   path and append `/status.php` and `/remote.php/dav/…` to it. A client
#   pointed at `https://host/oxi` therefore finds these exactly here.
#
# Pulling NextCloud to the origin root would DIVERGE from the clients we claim
# compatibility with, so the 404s below are the assertion, not a gap.
# Assertions mirror `nc_status_capabilities.hurl` A1 and A2.
GET {{base_url}}/status.php

HTTP 200
[Asserts]
jsonpath "$.installed"     == true
jsonpath "$.maintenance"   == false
jsonpath "$.productname"   == "Enoiko"

GET {{base_url}}/index.php/204

HTTP 204
[Asserts]
bytes count == 0

# …and NOT at the origin. The SPA fallback lives inside the nested router, so
# nothing at the origin root answers these — which is what lets an unrelated
# app own `/` on the same host.
GET {{origin_url}}/status.php

HTTP 404

GET {{origin_url}}/index.php/204

HTTP 404
