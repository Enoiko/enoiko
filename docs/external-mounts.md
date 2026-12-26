# External mounts

External mounts expose files from a provider such as a host directory inside an
Enoiko drive. Enable the feature with `OXICLOUD_ENABLE_EXTERNAL_MOUNTS=true`,
then configure mounts from **Administration > External Mounts**.

Each mount must be attached to a drive. The mount-root is a normal folder in
that drive, and access to all provider content is inherited from the drive's
membership and roles:

- a mount in a personal drive is visible only to that drive's owner;
- a mount in a shared drive is visible to members who can read the drive;
- mutations additionally require the corresponding drive permission and are
  always rejected when the mount is configured as read-only.

WebDAV `sync-collection` is not supported inside a mount: the server answers `403`
with `DAV:supported-report`. Clients have to list the folders with `PROPFIND`.

An upload in the web interface or over the REST API never replaces a file of the
mount: if the name is taken, it is refused. Delete or rename the old file first.

Removing a mount deletes only its Enoiko mount-root and configuration. It does
not delete the provider's root directory. If files were stored in Enoiko itself
below the mount, which the mount hid, the folder stays as a normal folder that
shows them; rename it before creating a mount with the same name. Deleting files
or folders *inside* a writable mount is permanent because external mounts do not
use Enoiko trash.

A folder that is, or contains, a mount-root cannot be trashed or deleted (`409`,
or `405` for a direct delete of the mount-root itself) until an administrator
removes the mount. A folder that contains one can still be renamed or moved.

While the host directory is missing, requests for its files answer 503, and
it works again once the directory is back. Point a mount at a directory inside a
disk, not at its mount point: an unmounted disk usually leaves an empty mount
point behind, which looks like an empty mount.

Mounts created before drive selection was introduced remain attached to their
existing drive, normally the configuring administrator's personal drive. To
make one available through a shared drive, remove it and recreate it with that
shared drive selected; removing the old mount does not remove host content.
