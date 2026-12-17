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
    parser.add_argument("--ca", required=True)
    parser.add_argument("--check-isolation", action="store_true")
    parser.add_argument("--other-job")
    parser.add_argument("--expect-denied", action="store_true")
    args = parser.parse_args()
    grant = json.load(sys.stdin)
    context = ssl.create_default_context(cafile=args.ca)
    job = grant["job"]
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
    status, data = request(args.host, context, grant, "GET")
    if args.expect_denied:
        require(status == 403)
        print("Access denied as expected")
        return
    require(status == 200 and len(data) == (job["end"] - job["start"]) * 2 * grant["channels"])
    result = {key: job[key] for key in ("recording", "library", "start", "end")}
    result["output"] = {"type": "checksum", "sha256": hashlib.sha256(data).hexdigest()}
    for _ in range(2):
        require(request(args.host, context, grant, "POST", json.dumps(result))[0] == 204)
    require(request(args.host, context, grant, "GET")[0] == 403)
    print("Scoped input and idempotent result verified")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit("Worker failed. Check the trusted server, grant scope and expiry.")
