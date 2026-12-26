# =============================================================
# Enoiko — MOVE inside an external mount never loses a file
# =============================================================
# A mount has no trash. The NextCloud door deleted the destination before the
# rename; through a symlink, or as `a.txt` -> `A.txt` on a case-insensitive
# disk, that was the source itself, so the file was gone. The native door never
# looked for a destination and replaced it even with `Overwrite: F`.
#
# run.sh seeds the files on disk: `link.txt -> real.txt`, and `<name>.txt`
# holding `<name>`. A WebDAV PUT would not do, it does not reach the mount.
# =============================================================

POST {{base_url}}/api/auth/login
Content-Type: application/json
{ "username": "{{username}}", "password": "{{password}}" }

HTTP 200
[Captures]
token: jsonpath "$.access_token"

GET {{base_url}}/api/drives
Authorization: Bearer {{token}}

HTTP 200
[Captures]
drive_id: jsonpath "$[0].id"

POST {{base_url}}/api/auth/app-passwords
Authorization: Bearer {{token}}
Content-Type: application/json
{ "label": "external_mounts_move" }

HTTP 200
[Captures]
ap_id: jsonpath "$.id"
ap_pw: jsonpath "$.password"

POST {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-move-mount", "host_path": "{{mount_move_root}}", "read_only": false, "drive_id": "{{drive_id}}" }

HTTP 201
[Captures]
mount_id: jsonpath "$.mount_folder_id"

# ── The destination is a symlink to the source ──────────────
# Refused with 409; the name must still lead to the content.
MOVE {{base_url}}/remote.php/dav/files/{{username}}/hurl-move-mount/real.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/hurl-move-mount/link.txt
Overwrite: T
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP *

GET {{base_url}}/webdav/hurl-move-mount/link.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 200
[Asserts]
body == "real"


# ── Only the case changes ───────────────────────────────────
MOVE {{base_url}}/remote.php/dav/files/{{username}}/hurl-move-mount/case-nc.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/hurl-move-mount/CASE-nc.txt
Overwrite: T
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP *
[Asserts]
status < 300

GET {{base_url}}/webdav/hurl-move-mount/CASE-nc.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 200
[Asserts]
body == "case-nc"

MOVE {{base_url}}/webdav/hurl-move-mount/case-dav.txt
Destination: {{base_url}}/webdav/hurl-move-mount/CASE-dav.txt
Overwrite: T
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP *
[Asserts]
status < 300

GET {{base_url}}/webdav/hurl-move-mount/CASE-dav.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 200
[Asserts]
body == "case-dav"


# ── Teardown ────────────────────────────────────────────────
DELETE {{base_url}}/webdav/hurl-move-mount/CASE-nc.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 204

DELETE {{base_url}}/webdav/hurl-move-mount/CASE-dav.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 204

DELETE {{base_url}}/webdav/hurl-move-mount/three.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 204

DELETE {{base_url}}/api/admin/external-mounts/{{mount_id}}
Authorization: Bearer {{token}}

HTTP 204

DELETE {{base_url}}/api/auth/app-passwords/{{ap_id}}
Authorization: Bearer {{token}}

HTTP *
