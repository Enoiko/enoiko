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

Removing a mount deletes only its Enoiko mount-root and configuration. It does
not delete the provider's root directory. Deleting files or folders *inside* a
writable mount is permanent because external mounts do not use Enoiko trash.

While the host directory is missing, requests for its files answer 503, and
it works again once the directory is back. Point a mount at a directory inside a
disk, not at its mount point: an unmounted disk usually leaves an empty mount
point behind, which looks like an empty mount.

Mounts created before drive selection was introduced remain attached to their
existing drive, normally the configuring administrator's personal drive. To
make one available through a shared drive, remove it and recreate it with that
shared drive selected; removing the old mount does not remove host content.
