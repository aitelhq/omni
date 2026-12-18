"""One-shot checksum worker. Read the short-lived grant only from stdin."""
import argparse
import hashlib
import http.client
import json
import os
import re
import socket
import ssl
import sys


def describe(adapter):
    return dict(version=1, id="checksum-" + adapter, operation="checksum",
                model="fixture-v1", input="audio/pcm;s16le", output="checksum.v1",
                hardware="cpu", languages=[], modes=["live"] if adapter == "stream" else ["backfill"])


def event(grant, end, revision, digest, final):
    print(json.dumps(dict(version=1, schema="checksum.v1", job_id=grant["id"],
                          start=grant["job"]["start"], end=end, revision=revision,
                          sha256=digest.hexdigest(), final=final)), flush=True)


def checksum(host, context, grant, live):
    """Emit provisional sample ranges as bytes arrive. Never publish credentials."""
    job = grant["job"]
    stride = 2 * grant["channels"]
    size = (job["end"] - job["start"]) * stride
    require(0 < size <= 4194304)
    digest = hashlib.sha256()
    revision = 0
    connection = http.client.HTTPSConnection(host, context=context, timeout=10)
    try:
        require(re.fullmatch("[0-9a-f]{64}", grant["id"]))
        connection.request("GET", "/v1/jobs/" + grant["id"] + "/input",
                           headers={"Authorization": "Bearer " + grant["token"]})
        reply = connection.getresponse()
        require(reply.status == 200)
        count = 0
        while count < size:
            chunk = reply.read(min(size - count, 256 * stride if live else size))
            require(chunk and len(chunk) % stride == 0)
            count += len(chunk)
            digest.update(chunk)
            if live and count < size:
                revision += 1
                event(grant, job["start"] + count // stride, revision, digest, False)
        require(not reply.read(1))
    finally:
        connection.close()
    return digest, revision + 1


def request(host, context, grant, method, body=None, job_id=None):
    connection = http.client.HTTPSConnection(host, context=context, timeout=10)
    try:
        job_id = job_id or grant["id"]
        if not re.fullmatch("[0-9a-f]{64}", job_id):
            raise ValueError("invalid job ID")
        path = "input" if method == "GET" else "result"
        headers = {"Authorization": "Bearer " + grant["token"], "Content-Type": "application/json"}
        connection.request(method, f"/v1/jobs/{job_id}/{path}", body=body, headers=headers)
        reply = connection.getresponse()
        return reply.status, reply.read(4194305)
    finally:
        connection.close()


def require(condition):
    if not condition:
        raise RuntimeError("worker check failed")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1:8787")
    parser.add_argument("--ca")
    parser.add_argument("--adapter", choices=["stream", "batch"], default="batch")
    parser.add_argument("--describe", action="store_true")
    parser.add_argument("--check-isolation", action="store_true")
    parser.add_argument("--other-job")
    parser.add_argument("--expect-denied", action="store_true")
    args = parser.parse_args()
    caps = describe(args.adapter)
    if args.describe:
        print(json.dumps(caps))
        return
    require(args.ca)
    grant = json.load(sys.stdin)
    job = grant["job"]
    selected = grant.get("dispatch")
    if selected is not None:
        require(selected == dict(version=1, adapter=caps["id"], mode=caps["modes"][0],
                                 languages=[], output=caps["output"], hardware=caps["hardware"]))
        require(job["model"] == caps["model"])
    else:
        require(args.adapter == "batch")
    context = ssl.create_default_context(cafile=args.ca)
    require(job["operation"] == "checksum" and grant["encoding"] == "s16le")
    if args.check_isolation:
        require(os.getuid() != 0 and not os.path.exists("/state") and not os.path.exists("/secrets"))
        require({name for _, name in socket.if_nameindex()} == {"lo"})
        try:
            socket.create_connection(("192.0.2.1", 443), timeout=1).close()
        except OSError:
            pass
        else:
            raise RuntimeError("unexpected outbound route")
    if args.other_job:
        require(request(args.host, context, grant, "GET", job_id=args.other_job)[0] == 403)
    if args.expect_denied:
        require(request(args.host, context, grant, "GET")[0] == 403)
        print("Access denied as expected")
        return
    digest, revision = checksum(args.host, context, grant, args.adapter == "stream")
    result = {key: job[key] for key in ("recording", "library", "start", "end")}
    result["output"] = {"type": "checksum", "sha256": digest.hexdigest()}
    for _ in range(2):
        require(request(args.host, context, grant, "POST", json.dumps(result))[0] == 204)
    require(request(args.host, context, grant, "GET")[0] == 403)
    if selected is None:
        print("Scoped input and idempotent result verified")
    else:
        event(grant, job["end"], revision, digest, True)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit("Worker failed. Check the trusted server, grant scope and expiry.")
