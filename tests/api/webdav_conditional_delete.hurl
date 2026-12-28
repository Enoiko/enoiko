# =============================================================
# Enoiko — conditional DELETE (RFC 7232 §3.1 / §3.2)
# =============================================================
# Scenario by @swissiety, written for AtalayaLabs/OxiCloud#989 and
# transferred here with the fix. Case 5b is dropped and the reason is
# recorded at the point where it used to be; everything else is theirs.
#
# Regression pin: DELETE ignored `If-Match` / `If-None-Match` on both
# WebDAV surfaces. A client holding a stale ETag (it last saw v1, another
# writer has since stored v2) deleted v2 anyway — a lost update, i.e.
# silent data loss. PUT and PATCH already honoured the headers; DELETE
# never read them. Both handlers now go through `DavPreconditions`
# (`dav_preconditions.rs`), the engine CalDAV and CardDAV object writes
# already used, so all four DAV surfaces answer the same way.
#
# Coverage, on /webdav and on /remote.php/dav/files:
#   1. Stale If-Match on a file → 412, and the newer content survives.
#   2. If-None-Match: * on an existing file → 412; a list split over
#      two header lines is read whole.
#   3. Current If-Match → 204, the file is gone.
#   4. If-Match on a MISSING resource → 404, not 412: RFC 7232 §5 says
#      preconditions are ignored when the unconditional response would
#      not be 2xx. The first draft of this fix returned 412 here.
#   5. Stale If-Match on a folder → 412, the folder survives;
#      If-Match: * then deletes it.
#   6. (/webdav only) A caller who may not delete gets the response an
#      unconditional DELETE gets, never 412: 404 with no access, 403
#      as a viewer — so 412 can never serve as an existence oracle.
#
# Self-contained: own paths, own app password, own second user and
# shared drive, all removed by the scenario itself.
# =============================================================


# ─────────────────────────────────────────────────────────────
# Setup — JWT for /webdav, an app password for /remote.php.
# ─────────────────────────────────────────────────────────────
POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "{{username}}", "password": "{{password}}" }

HTTP 200
[Captures]
token: jsonpath "$.access_token"
admin_user_id: jsonpath "$.user.full.user.id"


POST {{base_url}}/api/auth/app-passwords
Authorization: Bearer {{token}}
Content-Type: application/json
{ "label": "webdav_conditional_delete" }

HTTP 200
[Captures]
nc_username: jsonpath "$.username"
nc_password: jsonpath "$.password"
ap_id:       jsonpath "$.id"


# =============================================================
# /webdav
# =============================================================

# v1, then v2 by "another writer": the v1 ETag is now stale.
PUT {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`version-1`

HTTP 201
[Captures]
dav_etag_v1: header "ETag"


PUT {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`version-2`

HTTP 204
[Captures]
dav_etag_v2: header "ETag"
[Asserts]
variable "dav_etag_v2" != "{{dav_etag_v1}}"


# 1. Stale If-Match → 412, v2 survives.
DELETE {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
If-Match: {{dav_etag_v1}}

HTTP 412


GET {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "version-2"


# 2. If-None-Match: * on an existing file → 412.
DELETE {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
If-None-Match: *

HTTP 412


# 2b. If-None-Match split over two header lines, the second naming the
#     current ETag → 412. The first draft read only the first line
#     (`headers.get`), saw no match, and deleted v2. Both surfaces share
#     the helper, so /webdav alone pins it.
DELETE {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
If-None-Match: "not-the-current-etag"
If-None-Match: {{dav_etag_v2}}

HTTP 412


# 3. Current If-Match → 204, gone.
DELETE {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
If-Match: {{dav_etag_v2}}

HTTP 204


GET {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}

HTTP 404


# 4. If-Match on a missing resource → 404 (preconditions ignored).
DELETE {{base_url}}/webdav/cond-delete-probe.txt
Authorization: Bearer {{token}}
If-Match: *

HTTP 404


# 5. Folder: stale If-Match → 412 and the folder survives; * deletes it.
MKCOL {{base_url}}/webdav/cond-delete-folder
Authorization: Bearer {{token}}

HTTP 201


DELETE {{base_url}}/webdav/cond-delete-folder
Authorization: Bearer {{token}}
If-Match: "stale-folder-etag"

HTTP 412


PROPFIND {{base_url}}/webdav/cond-delete-folder
Authorization: Bearer {{token}}
Depth: 0

HTTP 207


DELETE {{base_url}}/webdav/cond-delete-folder
Authorization: Bearer {{token}}
If-Match: *

HTTP 204


# 5b. NOT PINNED HERE — deliberately, and this note is the record of why.
#
#     @swissiety's original scenario had a case here for a folder ETag that
#     lags an upload into the folder: `TreeEtagFlushService` bumps the tree
#     ETag asynchronously (`tree_etag_flush_ms`, 500ms by default), so for a
#     moment after the PUT the folder still serves its pre-upload tag. An
#     `If-Match` with that tag therefore MATCHES, the folder is deleted, and
#     the just-uploaded file goes with it — a lost update that the client's
#     own precondition appeared to have guarded against.
#
#     Upstream closed it in the store, which refuses while a bump for the
#     subtree is queued. Enoiko has no such guard (`grep -rn
#     tree_etag_flush src/` finds the flusher and no pending-bump check), so
#     the case would fail here — and worse, it would fail INTERMITTENTLY,
#     because whether the flush has landed by the time Hurl issues the
#     DELETE is a race between a 500ms timer and a few sequential
#     round-trips. A pin that passes or fails on timing teaches a future
#     reader nothing and gets muted.
#
#     So it is Enoiko#215, to land with this case restored rather than
#     rewritten: once the guard exists, 412 is correct whether or not the
#     flush has run, which is what turns the assertion back into a pin. The rest of this file holds regardless of the
#     flusher, which is why it is here and that case is not.


# =============================================================
# /remote.php/dav/files — the NextCloud desktop/mobile door
# =============================================================

PUT {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
Content-Type: text/plain
[BasicAuth]
{{nc_username}}: {{nc_password}}
`nc-version-1`

HTTP 201
[Captures]
nc_etag_v1: header "ETag"


PUT {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
Content-Type: text/plain
[BasicAuth]
{{nc_username}}: {{nc_password}}
`nc-version-2`

HTTP 204
[Captures]
nc_etag_v2: header "ETag"


# 1. Stale If-Match → 412, v2 survives.
DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
If-Match: {{nc_etag_v1}}
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 412


GET {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 200
[Asserts]
body == "nc-version-2"


# 2. If-None-Match: * on an existing file → 412.
DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
If-None-Match: *
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 412


# 3. Current If-Match → 204.
DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
If-Match: {{nc_etag_v2}}
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 204


# 4. If-Match on a missing resource → 404.
DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc.txt
If-Match: *
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 404


# 5. Folder: stale If-Match → 412; * deletes it.
MKCOL {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc-folder
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 201


DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc-folder
If-Match: "stale-folder-etag"
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 412


DELETE {{base_url}}/remote.php/dav/files/{{username}}/cond-delete-nc-folder
If-Match: *
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 204


# 5b. NOT PINNED HERE either — same reason as the /webdav case above
#     (Enoiko#215). The trash path this door takes instead of deleting
#     does not change it: the file is still lost, and without a
#     pending-bump guard the assertion is still a race.


# =============================================================
# 6. A caller who may not delete never sees the precondition
# =============================================================
# `delete_preconditions` requires Permission::Delete BEFORE comparing
# ETags. Compared first, a stale If-Match would answer 412 to a caller
# whose unconditional DELETE is refused, and a non-member would learn
# from 412 vs 404 that the file exists. Both surfaces share the helper;
# the `@drive` scheme that reaches another owner's file is /webdav's.

# A second principal. Created idempotently: a failed earlier run may
# have left the account behind, so the id comes from login.
POST {{base_url}}/api/admin/users
Authorization: Bearer {{token}}
Content-Type: application/json
{
  "username": "cond_delete_peer",
  "password": "CondDeletePeerPassword1!",
  "email": "cond_delete_peer@example.com",
  "role": "user"
}

HTTP *


POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "cond_delete_peer", "password": "CondDeletePeerPassword1!" }

HTTP 200
[Captures]
peer_token:   jsonpath "$.access_token"
peer_user_id: jsonpath "$.user.full.user.id"


POST {{base_url}}/api/drives
Authorization: Bearer {{token}}
Content-Type: application/json
{
  "kind": "shared",
  "name": "cond-delete-perm",
  "owner": { "type": "user", "id": "{{admin_user_id}}" }
}

HTTP 201
[Captures]
perm_drive_id: jsonpath "$.id"


PUT {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`owner-version`

HTTP 201
[Captures]
perm_etag: header "ETag"


# 6a. No access at all: 404 with a stale If-Match, exactly as without
#     one. A 412 here would confirm the file exists.
DELETE {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{peer_token}}
If-Match: "stale-etag"

HTTP 404


# 6b. Viewer (Read, no Delete): 403, the graduated denial an
#     unconditional DELETE gets, for a stale AND for the current tag.
POST {{base_url}}/api/grants
Authorization: Bearer {{token}}
Content-Type: application/json
{
  "subject":  { "type": "user",  "id": "{{peer_user_id}}" },
  "resource": { "type": "drive", "id": "{{perm_drive_id}}" },
  "role": "viewer"
}

HTTP 201


DELETE {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{peer_token}}
If-Match: "stale-etag"

HTTP 403


DELETE {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{peer_token}}
If-Match: {{perm_etag}}

HTTP 403


GET {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "owner-version"


# ─────────────────────────────────────────────────────────────
# Teardown
# ─────────────────────────────────────────────────────────────
DELETE {{base_url}}/webdav/@drive/{{perm_drive_id}}/guarded.txt
Authorization: Bearer {{token}}

HTTP 204


DELETE {{base_url}}/api/drives/{{perm_drive_id}}
Authorization: Bearer {{token}}

HTTP 204


DELETE {{base_url}}/api/admin/users/{{peer_user_id}}
Authorization: Bearer {{token}}

HTTP 200


DELETE {{base_url}}/api/auth/app-passwords/{{ap_id}}
Authorization: Bearer {{token}}

HTTP 200