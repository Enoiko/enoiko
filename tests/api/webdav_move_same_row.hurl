# =============================================================
# Enoiko — MOVE/COPY of a resource onto itself under another spelling
# =============================================================
# Names are stored NFC, and a file lookup also accepts the NFD spelling. An
# NFD -> NFC MOVE with `Overwrite: T` therefore found the source itself as the
# destination, moved nothing and then deleted it, answering 204. Every pin
# reads the content back. Folder lookups are exact, so the NFD spelling of a
# folder is a 404 as a source and unmapped as a destination.
#
# NFC `é` = %C3%A9, NFD `é` = e%CC%81. Fixtures: `same-row/`.
# =============================================================

POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "{{username}}", "password": "{{password}}" }

HTTP 200
[Captures]
token: jsonpath "$.access_token"

POST {{base_url}}/api/auth/app-passwords
Authorization: Bearer {{token}}
Content-Type: application/json
{ "label": "webdav_move_same_row" }

HTTP 200
[Captures]
nc_username: jsonpath "$.username"
nc_password: jsonpath "$.password"
ap_id:       jsonpath "$.id"

DELETE {{base_url}}/webdav/same-row/
Authorization: Bearer {{token}}

HTTP *

MKCOL {{base_url}}/webdav/same-row/
Authorization: Bearer {{token}}

HTTP 201

# One file per door, so a loss on one cannot hide behind the other.
PUT {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`dav`

HTTP 201

PUT {{base_url}}/webdav/same-row/nc-%C3%A9.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`nc`

HTTP 201

MKCOL {{base_url}}/webdav/same-row/dir-%C3%A9/
Authorization: Bearer {{token}}

HTTP 201

PUT {{base_url}}/webdav/same-row/dir-%C3%A9/inner.txt
Authorization: Bearer {{token}}
Content-Type: text/plain
`inner`

HTTP 201


# ── Native, file, NFD -> NFC: the loss ──────────────────────
MOVE {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Overwrite: T

HTTP 403

GET {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "dav"

# No Overwrite header means T.
MOVE {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-%C3%A9.txt

HTTP 403

MOVE {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Overwrite: F

HTTP 412

COPY {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Overwrite: T

HTTP 403

GET {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "dav"


# ── Native, file, NFC -> NFD: destination probe is exact ────
# A rename to the name it already has.
MOVE {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Overwrite: T

HTTP 201

COPY {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Overwrite: T

HTTP 409

GET {{base_url}}/webdav/same-row/dav-%C3%A9.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "dav"


# ── Native, folder ──────────────────────────────────────────
MOVE {{base_url}}/webdav/same-row/dir-e%CC%81/
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dir-%C3%A9/
Overwrite: T

HTTP 404

COPY {{base_url}}/webdav/same-row/dir-e%CC%81/
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dir-%C3%A9/
Overwrite: T

HTTP 404

MOVE {{base_url}}/webdav/same-row/dir-%C3%A9/
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dir-e%CC%81/
Overwrite: T

HTTP 201

COPY {{base_url}}/webdav/same-row/dir-%C3%A9/
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dir-e%CC%81/
Overwrite: T

HTTP 409

GET {{base_url}}/webdav/same-row/dir-%C3%A9/inner.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "inner"


# ── Native, folder, repeated slash ──────────────────────────
# `Depth: 0` creates an empty folder, so the old one was dropped with its files.
COPY {{base_url}}/webdav/same-row//dir-%C3%A9/
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/dir-%C3%A9/
Depth: 0
Overwrite: T

HTTP 403

GET {{base_url}}/webdav/same-row/dir-%C3%A9/inner.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "inner"


# ── NextCloud, file, both directions ────────────────────────
MOVE {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-e%CC%81.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-%C3%A9.txt
Overwrite: T
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 403

GET {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-%C3%A9.txt
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 200
[Asserts]
body == "nc"

MOVE {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-%C3%A9.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-e%CC%81.txt
Overwrite: T
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 403

MOVE {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-e%CC%81.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-%C3%A9.txt
Overwrite: F
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 412

GET {{base_url}}/remote.php/dav/files/{{username}}/same-row/nc-%C3%A9.txt
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 200
[Asserts]
body == "nc"


# ── NextCloud, folder, both directions ──────────────────────
MOVE {{base_url}}/remote.php/dav/files/{{username}}/same-row/dir-e%CC%81
Destination: {{base_url}}/remote.php/dav/files/{{username}}/same-row/dir-%C3%A9
Overwrite: T
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 404

MOVE {{base_url}}/remote.php/dav/files/{{username}}/same-row/dir-%C3%A9
Destination: {{base_url}}/remote.php/dav/files/{{username}}/same-row/dir-e%CC%81
Overwrite: T
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 201

GET {{base_url}}/remote.php/dav/files/{{username}}/same-row/dir-%C3%A9/inner.txt
[BasicAuth]
{{nc_username}}: {{nc_password}}

HTTP 200
[Asserts]
body == "inner"


# ── Allowed: an NFD-spelled source still replaces ANOTHER file
MOVE {{base_url}}/webdav/same-row/dav-e%CC%81.txt
Authorization: Bearer {{token}}
Destination: {{base_url}}/webdav/same-row/nc-%C3%A9.txt
Overwrite: T

HTTP 204

GET {{base_url}}/webdav/same-row/nc-%C3%A9.txt
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
body == "dav"


# ── Teardown ─────────────────────────────────────────────────
DELETE {{base_url}}/webdav/same-row/
Authorization: Bearer {{token}}

HTTP 204

DELETE {{base_url}}/api/auth/app-passwords/{{ap_id}}
Authorization: Bearer {{token}}

HTTP 200
