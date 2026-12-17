"""Synthetic WSS producer used only in the offline deployment test."""
import json
import ssl
import sys
import time
from websockets.sync.client import connect

context = ssl.create_default_context(cafile="/ca.pem")
auth = {"Authorization": "Bearer " + sys.stdin.read().strip()}
for attempt in range(50):
    try:
        ws = connect("wss://127.0.0.1:8787/v1/upload", ssl=context, additional_headers=auth, proxy=None)
        break
    except ConnectionRefusedError:
        if attempt == 49:
            raise
        time.sleep(0.1)
with ws:
    fmt = dict(version=1, encoding="s16le", sample_rate_hz=48000, channels=1, max_payload_bytes=9600)
    ws.send(json.dumps(dict(format=fmt, conversion="none", resume=None)))
    session = json.loads(ws.recv(timeout=5))["session"]
    for seq in range(2):
        header = dict(version=1, recording_id=session["recording_id"], stream_id=session["stream_id"],
                      media_type="audio/pcm", encoding="s16le", sample_rate_hz=48000, channels=1,
                      sequence=seq, start_sample=seq*4800, sample_count=4800, payload_bytes=9600)
        raw = json.dumps(header).encode()
        ws.send(len(raw).to_bytes(4, "big") + raw + bytes(range(256))*37 + bytes(range(128)))
        assert json.loads(ws.recv(timeout=5))["ack"]["contiguous"] == seq
    print(session["recording_id"])
