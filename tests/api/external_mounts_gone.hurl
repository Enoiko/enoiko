# A mount whose host directory is missing is a temporary error (503), not 404.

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
root_id: jsonpath "$[0].root_folder_id"

POST {{base_url}}/api/auth/app-passwords
Authorization: Bearer {{token}}
Content-Type: application/json
{ "label": "hurl-gone" }

HTTP 200
[Captures]
ap_id: jsonpath "$.id"
ap_pw: jsonpath "$.password"

POST {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-gone-host", "host_path": "{{mount_rest_root}}", "read_only": false, "drive_id": "{{drive_id}}" }

HTTP 201
[Captures]
host: jsonpath "$.mount_folder_id"

POST {{base_url}}/api/folders
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-disk", "parent_id": "{{host}}" }

HTTP 201
[Captures]
disk_id: jsonpath "$.id"

POST {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-gone-disk", "host_path": "{{mount_rest_root}}/hurl-disk", "read_only": false, "drive_id": "{{drive_id}}" }

HTTP 201
[Captures]
disk: jsonpath "$.mount_folder_id"

POST {{base_url}}/api/files/upload
Authorization: Bearer {{token}}
[MultipartFormData]
folder_id: {{disk}}
file: file,fixtures/hello.txt; text/plain

HTTP 201
[Captures]
fid: jsonpath "$.id"

# A file that is really missing stays 404.

GET {{base_url}}/webdav/hurl-gone-disk/none.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

GET {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/none.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

# The host directory goes away: remove it through the first mount.

DELETE {{base_url}}/webdav/hurl-gone-host/hurl-disk/
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 204

# Regression: every door answered 404 (the client deletes its copy), PROPFIND broke
# off after 207, and PUT answered 201 with the bytes in native storage.

GET {{base_url}}/webdav/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PROPFIND {{base_url}}/webdav/hurl-gone-disk/hello.txt
Depth: 0
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PROPFIND {{base_url}}/webdav/hurl-gone-disk/
Depth: 1
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PUT {{base_url}}/webdav/hurl-gone-disk/hurl-gone-dav.txt
[BasicAuth]
{{username}}: {{ap_pw}}
`x`

HTTP 503

MKCOL {{base_url}}/webdav/hurl-gone-disk/sub
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

DELETE {{base_url}}/webdav/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

MOVE {{base_url}}/webdav/hurl-gone-disk/hello.txt
Destination: {{base_url}}/webdav/hurl-gone-disk/b.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

GET {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PROPFIND {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hello.txt
Depth: 0
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PROPFIND {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/
Depth: 1
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PUT {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hurl-gone-nc.txt
[BasicAuth]
{{username}}: {{ap_pw}}
`x`

HTTP 503

MKCOL {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/sub
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

DELETE {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

MOVE {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hello.txt
Destination: {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/b.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

GET {{base_url}}/api/files/{{fid}}
Authorization: Bearer {{token}}

HTTP 503
[Asserts]
jsonpath "$.error_type" == "TransientBackend"
body not contains "hurl-disk"

GET {{base_url}}/api/folders/{{disk}}/resources
Authorization: Bearer {{token}}

HTTP 503

POST {{base_url}}/api/folders
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "sub", "parent_id": "{{disk}}" }

HTTP 503

POST {{base_url}}/api/files/upload
Authorization: Bearer {{token}}
[MultipartFormData]
folder_id: {{disk}}
file: file,fixtures/hello.txt; text/plain

HTTP 503

DELETE {{base_url}}/api/files/{{fid}}
Authorization: Bearer {{token}}

HTTP 503

# Native storage has no row of either upload (the search reads only native rows).

GET {{base_url}}/api/search?query=hurl-gone-dav
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
jsonpath "$.items" count == 0

GET {{base_url}}/api/search?query=hurl-gone-nc
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
jsonpath "$.items" count == 0

# The parent, the trash and the mount list still work.

GET {{base_url}}/api/folders/{{root_id}}/resources
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
jsonpath "$.items[?(@.resource.id=='{{disk}}')]" exists

PROPFIND {{base_url}}/webdav/
Depth: 1
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 207
[Asserts]
body contains "hurl-gone-disk"

PROPFIND {{base_url}}/remote.php/dav/files/{{username}}/
Depth: 1
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 207
[Asserts]
body contains "hurl-gone-disk"

GET {{base_url}}/api/trash/resources
Authorization: Bearer {{token}}

HTTP 200

GET {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}

HTTP 200
[Asserts]
jsonpath "$[?(@.mount_folder_id=='{{disk}}')]" exists

# A new mount loads all of them again, like a start: the missing one was dropped
# and its folder took uploads as a plain one.
POST {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-gone-other", "host_path": "{{mount_rest_root}}", "read_only": false, "drive_id": "{{drive_id}}" }

HTTP 201
[Captures]
other: jsonpath "$.mount_folder_id"

GET {{base_url}}/webdav/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 503

PUT {{base_url}}/webdav/hurl-gone-disk/hurl-gone-dav.txt
[BasicAuth]
{{username}}: {{ap_pw}}
`x`

HTTP 503

DELETE {{base_url}}/api/admin/external-mounts/{{other}}
Authorization: Bearer {{token}}

HTTP 204

# A new mount on a missing directory is still refused.

POST {{base_url}}/api/admin/external-mounts
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-gone-new", "host_path": "{{mount_rest_root}}/hurl-disk", "read_only": false, "drive_id": "{{drive_id}}" }

HTTP 400

# The directory is back: works without a restart, and none of the uploads is there.

POST {{base_url}}/api/folders
Authorization: Bearer {{token}}
Content-Type: application/json
{ "name": "hurl-disk", "parent_id": "{{host}}" }

HTTP 201
[Captures]
disk_id2: jsonpath "$.id"

GET {{base_url}}/webdav/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

GET {{base_url}}/webdav/hurl-gone-disk/hurl-gone-dav.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

GET {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

GET {{base_url}}/remote.php/dav/files/{{username}}/hurl-gone-disk/hurl-gone-nc.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 404

POST {{base_url}}/api/files/upload
Authorization: Bearer {{token}}
[MultipartFormData]
folder_id: {{disk}}
file: file,fixtures/hello.txt; text/plain

HTTP 201

# Read through the other mount: the upload reached the disk.
GET {{base_url}}/webdav/hurl-gone-host/hurl-disk/hello.txt
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 200

# Teardown

DELETE {{base_url}}/webdav/hurl-gone-host/hurl-disk/
[BasicAuth]
{{username}}: {{ap_pw}}

HTTP 204

DELETE {{base_url}}/api/admin/external-mounts/{{disk}}
Authorization: Bearer {{token}}

HTTP 204

DELETE {{base_url}}/api/admin/external-mounts/{{host}}
Authorization: Bearer {{token}}

HTTP 204

DELETE {{base_url}}/api/auth/app-passwords/{{ap_id}}
Authorization: Bearer {{token}}

HTTP *
