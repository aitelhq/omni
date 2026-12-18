# Experimental managed vault

Build `cargo build --locked -p omni-cli --features postgres` on a Unix host
with a private PostgreSQL socket. Use a dedicated database and role with
peer authentication and permission to create tables in its private public
schema. Do not share that schema with untrusted writers.

PostgreSQL stores numbered 1 MiB blocks of an encrypted SQLCipher image
and a revision per namespace. Each operation loads the complete encrypted
image into a private temporary file, applies the same vault operations and
commits changed blocks only if the revision is still current. Concurrent
writers may require a retry. A failed lease or pairing attempt can leave
an unusable output file. Use a new private destination for each attempt.
The SQL queries still run in SQLCipher. This profile is for small vaults
and parity testing. Memory and temporary space scale with vault size.
Continuous high-rate capture and multi-host production use are unverified.

## Migrate and rehearse rollback

1. Stop every process using the profile. Make an encrypted backup and
   check its restore on a copy. Retain the external key separately.
2. On a copy of the home directory, create a private `managed.json` with
   a fresh namespace. Keep the original offline.

   ```json
   {"socket":"/private/pg","port":5432,"database":"omni","user":"omni","namespace":"test-copy"}
   ```

3. Run `omni import-managed` with that home and the external key. Import
   validates the source and compares every byte retrieved from PostgreSQL
   before committing. It rejects existing namespaces. Move the original
   capture database out of the copied profile to prevent stale reuse.
4. Test reader access, recording counts, source hashes and job replay.
   Do not remove the managed configuration to switch a live profile.
5. To roll back after writes, stop clients and run `omni backup ARCHIVE`
   from the managed profile. Restore that current archive into a new
   standalone home. Verify recovery and reissue grants before resuming.

For the parity test set `OMNI_TEST_MANAGED` to a disposable managed JSON
configuration. The test uses its own random namespace. Drop the disposable
database after the test.

```sh
cargo test --locked -p omni-storage --features postgres postgres_and_sqlite_contract -- --ignored
```
