# Recovery and backup expiry

Stop capture, readers and background writers before backup or cutover.
Store encrypted backups away from the host. Use separate restricted
storage for the external vault key and the latest encrypted policy.
Do not log the key, credentials or contents. Configure an explicit
maximum backup age with the storage provider and inventory every copy.
Use the shortest permitted lifetime for included material. Delete expired
copies and versions, including staging files and replicas. The live sweep
cannot delete offline media. Retire the old key only after every dependent
backup has expired. Test recovery on a disposable profile before upgrading.

```sh
omni backup /backup/current.db
omni recovery-policy /ledger/policy-001.db
# After a deletion or deadline change, export again to a fresh file.
omni recovery-policy /ledger/policy-002.db
omni --home /private/rehearsal restore /backup/current.db --policy /ledger/policy-002.db
```

Keep policy exports independently replicated for at least as long as the
oldest backup. Export after each change and before any restore. A matching
origin and revision can rule out a foreign policy or one older than the
backup. They cannot detect an omitted later export. Confirm freshness
against the change history. If uncertain, keep the restored host offline.
Versions created before the recovery identity was introduced require a
new baseline backup and policy from the current vault.

The command stages a new encrypted file, migrates its schema, clears user,
integration, voice and worker access, revokes device grants, replays
deletions and applies retention before rebuilding the transcript index.
It checks foreign keys and integrity before publishing without overwrite.
Deleted recordings lose chunks, jobs, derived summaries, text vectors,
images and OCR. Fresh consent is required to recreate voice profiles.
Recheck counts, source hashes and a known deletion before serving traffic.
Use a fresh device ID and reader credentials. Back up configuration and
TLS material separately. If migration fails, retain the untouched source
and use the last compatible binary on a copy.
