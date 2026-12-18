# Privacy regression checks

Use disposable fixtures. These checks require no microphone, real
participants, external account or production service.

```sh
cargo build --locked -p omni-cli
cargo test --workspace --locked
python3 -m venv /tmp/omni-private-check
/tmp/omni-private-check/bin/python -m pip install websockets==17.4
/tmp/omni-private-check/bin/python -m deploy.test_privacy
```

The HTTP check requires OpenSSL on PATH. It starts an isolated loopback
TLS upload server and timeline with temporary credentials. A synthetic
Korean and English transcript is submitted through a real worker lease.

| Surface | Assertions |
| --- | --- |
| Device and worker | A lost device cannot upload again. An unrelated or cancelled lease cannot read or publish results. |
| Reader and integration | Out-of-library recording and segment requests return the same empty response as missing objects. Search results are empty. Export requires its own scope. |
| Voice consent | Withdrawal removes reusable profiles, matches, corrections and names. The recording remains subject to independent retention. |
| Media and derived data | Source deletion removes PCM, visual previews, OCR, jobs, text indexes, vectors and summaries. |
| Recovery | Replaying a later policy onto a pre-deletion backup does not reintroduce content. Old sessions and credentials remain invalid. |

Run the [MCP check](integrations.md) separately with its optional SDK.
Run the [managed profile test](managed.md) on an isolated PostgreSQL
instance. These are regression checks, not a production security audit.
