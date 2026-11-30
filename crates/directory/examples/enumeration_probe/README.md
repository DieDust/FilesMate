# Isolated enumeration feasibility probe

This example is not imported by the desktop or directory service. It compares the exact b168 Catalog, the preserved d49 two-reader Catalog, and a prototype batch-enumeration stage followed by exact first-page verification.

`b168_catalog_body.rs` is copied from b168b906c9102ecfb5045336e9a15bc194835b81 with only its first inner documentation line removed for `include!`. `stage_snapshot.rs` is a probe-only extension. Its snapshot-to-Entry conversion is deliberately isolated here: the production contract does not encode field freshness, and the example does not make that conversion safe for production.

The batch reader requires a fixed local NTFS volume and matching root identity, retains a no-delete-sharing directory handle, validates every variable-length native record and returns a separate snapshot type. It rejects unknown/zero IDs, reparse roots, malformed paths and cancellation. A selected item becomes an exact Entry only after no-follow inspection matches the recorded ID. No path-derived IDs, user configuration changes, desktop input or content mutations are used.

Run only against existing isolated fixtures, with a new private output directory. The command writes disposable SQLite databases and RESULT.json to that output. It does not prove asynchronous service routing, stale navigation rejection or GUI behavior. Those require a separate integration with metadata provenance, bounded page/primary refinement, explicit failure states, sort invalidation and patch updates that preserve visible rows.
