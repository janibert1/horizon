# CoreProtect 23.1 history cutover rehearsal

This is a plan for a later, authorized cutover. No production history has been copied, imported or changed. The inspected production database is 5,406,633,984 bytes. All importer execution evidence in this lane uses a small synthetic database with the inspected SQL schema and synthetic Java-serialization payloads.

## Source requirements

Use a consistent, frozen SQLite backup taken through SQLite's backup mechanism or after the database writer has stopped and its WAL is fully checkpointed. Copying the main file from an active WAL database is insufficient. Arrange acquisition separately with the server operator; this tool does not stop Paper, checkpoint production or fetch anything from fedora. Retain the untouched original and its manifest/checksum.

Work on a separate cutover machine/directory. Budget at least 20 GiB of free disk for a 5.1 GiB source, destination, WAL, indexes and retained originals; measure the actual destination and peak space in a rehearsal before scheduling production downtime. This is planning headroom, not a measured upper bound. Do not put the destination inside a live server directory.

## Read-only preflight

Build the `coreprotect-import` development tool with no game dependency, through the lane wrapper:

```sh
/home/jan/horizon-port/scripts/nc_hp.sh cargo build -p hplug-plugin-coreprotect --no-default-features --bin coreprotect-import
target/debug/coreprotect-import --dry-run FROZEN_SOURCE.db 100
```

Dry-run opens the source read-only, checks all expected table column contracts against `schema.sql`, reports database/page sizes, first/last rowids and at most 100 sampled rows per table. Item/container metadata samples are bounded to 1 MiB each and use the conservative, data-only converter. Unsupported counts concern this sample only. Rowid extents are not row counts; neither the sample nor successful copying proves complete historical rollback compatibility. Non-empty WAL/journal sidecars are rejected. Dry-run creates no destination.

## Two supported routes

For an immutable history overlay, configure `horizon-history` to the local frozen source and use a separate new writable database. Original dictionaries, BLOBs and history remain untouched; new writes, operation journals and rollback flags live separately. This avoids rewriting 5.1 GiB before testing lookups.

For a standalone migrated database, use a fresh dedicated destination:

```sh
nice -n 19 ionice -c 3 target/debug/coreprotect-import FROZEN_SOURCE.db NEW_DATABASE.db 5000 20
# Continue the same frozen source/destination; 0 means process the remaining chunks.
nice -n 19 ionice -c 3 target/debug/coreprotect-import FROZEN_SOURCE.db NEW_DATABASE.db 5000 0
```

Each transaction copies at most the requested number of original rows and atomically advances its table checkpoint. Original rowids, dictionary ids, SQL values and BLOB bytes are preserved. Stop between invocations with `max-chunks`; restarting resumes the last committed checkpoint. An interrupted transaction rolls back. Source path/size/modification time guard resume identity; source size/time and sidecars are checked before each chunk commit. These guards detect ordinary accidental source changes, not adversarial replacement with forged timestamps. Same-path and same-inode destinations are refused; incompatible schemas are rejected before opening the destination. The importer requires an otherwise empty destination and refuses merging existing history. It never invokes Java or executes deserialized classes.

## Verification before any server switch

Keep the destination isolated. Record source checksum before and after, SQLite integrity/foreign-reference checks, per-table counts, rowid/dictionary ranges and streamed row/value/BLOB digests against the frozen source. Large checks run on the cutover copy, never the live Minecraft host. Rehearse cancellation/resume and take measurements for elapsed time, disk growth and lookup latency. Validate representative supported and unsupported metadata, rollback/restore/undo and conflict preservation on disposable worlds. Unknown metadata must stay visible and refuse mutation; successful row copying does not make it convertible.

Only after the operator reviews those results should the server configuration point at the chosen local database. Retain a configuration rollback path and untouched source. World mutations and the plugin journal are separate durability domains; do not claim a transaction across them or perform a database-only rollback after players have resumed.

## Reproducible synthetic exercise

`tools/import_fixture.py prepare NEW_DIRECTORY --rows 25000` creates 25,000 block rows with sparse dictionary ids and blockdata, 1,000 item rows with known synthetic metadata, and an independent expected manifest. Run dry-run, a three-chunk import with batch 250, then resume to completion. `tools/import_fixture.py verify DIRECTORY` streams every original rowid/value/BLOB and checks table digests, completed checkpoints and the unchanged source SHA-256. The fixture is generated locally and is not production data. Actual run evidence is recorded in `coreprotect.md` once the queued rehearsal completes; no 5.1 GiB throughput claim follows from this small exercise.


For historical tamed animals, the legacy stream stores an owner name but no owner
UUID. Before applying their records, review independent identity evidence and populate
`horizon-owner-uuids` with exact historical names and verified UUIDs. An empty map is
the default. Unresolved or malformed identities prevent conversion; the importer itself
still preserves every original metadata byte and does not manufacture owner identities.
A name reused by different people needs record-specific review and cannot safely be
represented by one global mapping; leave it unresolved. The synthetic owner fixture
contains only `FixtureOwner` and UUID words1,2,3,4.
