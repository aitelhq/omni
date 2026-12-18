# Encrypted audio ingest

This development path accepts synthetic PCM fixtures from native clients. For microphone clients and authenticated local playback, follow the [operator runbook](operations.md). The [integration test](../crates/omni-cli/tests/upload.rs) is a runnable reference client.

## Exercise the complete path

```sh
cargo test --locked -p omni-cli --test upload
cargo test --locked -p omni-storage crash_before_commit
```

The tests generate temporary keys, create an isolated loopback TLS listener and use a test certificate trusted by the test client only. They cover process termination, out-of-order delivery, conflicting replay, quota enforcement, revocation, secret markers in logs and restoration. No microphone or AI model is needed.

## Configure a test server

Build the CLI and put its directory on PATH. Use a private local profile and an independent secrets directory accessible only to the operator. On Windows, restrict access to that directory with OS permissions before provisioning. Unix secret files are created with mode 0600. Keep keys and credentials outside the repository and outside the profile.

```sh
umask 077
export OMNI_HOME="$HOME/.omni-lab"
mkdir -p "$HOME/.omni-secrets"
export OMNI_KEY_FILE="$HOME/.omni-secrets/capture.key"
omni init
omni keygen "$OMNI_KEY_FILE"
omni pair phone-01 --library personal --token-file "$HOME/.omni-secrets/phone-01.token"
```

Key generation and pairing refuse to overwrite files. Provision the token file to one device over a secure channel. Store it in the device's secure credential store and remove the transfer copy when appropriate. Never distribute the vault key. Device names are unique across this profile. A revoked device needs a new ID and token. The default cumulative PCM quota is 10 GiB per grant. Set a different limit with `--quota-bytes` during pairing.

Supply a PEM certificate chain valid for the listener hostname and its separate private key. Replace the example paths in `$OMNI_HOME/config.json` with absolute paths.

```json
{
  "listen": "127.0.0.1:8787",
  "allow_remote": false,
  "tls": {
    "certificate": "/private/omni/server-chain.pem",
    "private_key": "/private/omni/server-key.pem"
  }
}
```

Run `omni server`. Without TLS, the only route is loopback HTTP health. With TLS, health uses HTTPS and uploads require WSS. A non-loopback listener also requires `allow_remote` set to true. Choose a specific private interface and restrict reachability at the network layer. Validate the certificate chain and hostname even on a LAN or Tailscale. The opt-in alone does not enforce a network allowlist. Do not expose this development build to the public internet.

Use `omni revoke phone-01` from another terminal with the same environment. Each upload transaction verifies the grant. Idle sessions poll every 250 ms. A blocked send has a five-second timeout. Use `omni stop` for local shutdown.

## Wire contract

1. Open `wss://HOST:PORT/v1/upload` with the HTTP header `Authorization: Bearer <token>`. Use the 64 hex characters in the token file. Requests with a browser Origin are rejected. There are no history or playback routes. The server looks up the device by token digest and resolves library membership through the device record.
2. Send one **text** message within ten seconds, limited to 4 KiB. The WebSocket hello contains the offer directly without a length prefix. Use a short conversion description or `none`. Set `resume` to the server-issued stream ID to reconnect with the identical offer and conversion.

```json
{"format":{"version":1,"encoding":"s16le","sample_rate_hz":48000,"channels":1,"max_payload_bytes":1048576},"conversion":"none","resume":null}
```

3. Read a JSON reply containing `session` and `ack`. Keep the assigned recording and stream IDs and negotiated format. On resume use the acknowledgement for replay. The session decoder's initial counters describe a fresh stream.
4. Send one binary message per [PCM frame](architecture.md#pcm-session-v1). Prefix the UTF-8 JSON header with its four-byte big-endian length, followed by exactly the declared PCM bytes. The server limits each header to 4 KiB and PCM to the smaller of 1 MiB or the offered maximum. The server closes malformed, unauthorized, conflicting or over-quota streams without echoing the input. Idle uploads close after 60 seconds. Up to 32 simultaneous upload sessions and 4,096 streams per device are supported by the current limits.
5. Wait for an acknowledgement after each committed frame. Sequence and sample offsets start at zero. Adjacent chunks must meet exactly. The replay window includes the next 4,096 sequences starting at the first hole. A duplicate with identical bytes and range is safe and consumes no extra quota.

```json
{"ack":{"stream_id":"example","highest":2,"contiguous":0,"missing":[[1,2]]}}
```

Here 0 and 2 are stored. Send only 1 to fill the half-open interval [1, 2). Both counters are inclusive and may be null. After filling the gaps, send newer frames beyond `highest`. Keep a separate encrypted spool and key per client with a queue per stream. The Rust spool helper enforces a caller-selected byte budget and 4,096 entries. It rejects overflow and reports unavailable ranges. The future UI must show these gaps and start a fresh stream after unrecoverable loss. Never manufacture silence.

## Encryption and recovery boundaries

- SQLCipher protects `data/capture.db`, its indexes, grants, capture metadata and PCM. One transaction updates bytes, timing, quota and replay progress. Acknowledgements follow commit. The [SQLCipher key format](https://www.zetetic.net/sqlcipher/sqlcipher-api/) uses a separately generated 32-byte key encoded in hex.
- The original `data/omni.db` is a separate, unencrypted development schema. This ingest path never writes recordings or device grants there. Configuration, process files, filesystem sizes and paths remain visible. Use encrypted volumes for the profile, host logs and backups. Future transcript and vector indexes need equivalent protection.
- The upload handler does not log headers, content, bearer tokens or database errors. Keep proxy and diagnostic logs free of these fields. Follow the [OWASP WebSocket logging guidance](https://cheatsheetseries.owasp.org/cheatsheets/WebSocket_Security_Cheat_Sheet.html).
- Stop the server and run `omni backup /private/backup/capture.db`. The destination must be new. Only the encrypted capture database is copied. Keep the storage key in separate protected recovery storage. The backup uses the same key. Losing it makes the snapshot unreadable.
- To recover, provision the original key via `OMNI_KEY_FILE` and run `omni --home /private/restored restore /private/backup/capture.db --policy /private/ledger/latest.db` with a fresh profile. Restore checks integrity, refuses overwrite and disables all copied grants. Reconfigure TLS and pair new device IDs before serving. Restores also invalidate worker grants. See [live retention and deletion](deployment.md#retention-and-deletion). Use the latest [recovery policy](recovery.md) to replay later deletions.
