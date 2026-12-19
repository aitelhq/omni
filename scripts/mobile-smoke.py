"""Use disposable simulators only. Neither application opens an input device."""

import sys, subprocess as sp, json, time, tempfile, os, re, uuid, ssl, http.client
from pathlib import Path

bundle = "io.aitelecom.omni.capture"
platform, device = sys.argv[1:]
if platform not in ("ios", "android"):
    raise SystemExit("Pass ios or android and a disposable virtual device ID")
ios = platform == "ios"
if not ios and not re.fullmatch("emulator-[0-9]+", device):
    raise SystemExit("Android smoke tests only run on an emulator")


def run(*args, **kwargs):
    return sp.check_output(args, timeout=120, **kwargs).decode().strip()


def sim(*args):
    return run("xcrun", "simctl", args[0], device, *args[1:])


def adb(*args, **kwargs):
    return run("adb", "-s", device, *args, **kwargs)


def private(*args, **kwargs):
    return adb("shell", "run-as", bundle, *args, **kwargs)


if ios:
    sim("bootstatus")
    sim("install", "target/xcode/Build/Products/Debug-iphonesimulator/OmniRecorder.app")
    docs = Path(sim("get_app_container", bundle, "data")) / "Documents"
else:
    adb("install", "-r", "apps/android/build/outputs/apk/debug/OmniCapture-debug.apk")
    private("mkdir", "-p", "files")
server = Path("target/debug/omni").resolve()
with tempfile.TemporaryDirectory(prefix="omni-fixture-") as wd:
    r = Path(wd)
    home = r / "profile"
    env = dict(os.environ, OMNI_HOME=str(home), OMNI_KEY_FILE=str(r / "key"))

    def cli(*args):
        return sp.run(
            [server, *args], env=env, check=True, capture_output=True, text=True
        ).stdout

    cli("init")
    cli("keygen", r / "key")
    cli("pair", "local-test", "--library", "temp", "--token-file", r / "token")
    for name in ("cert", "untrusted"):
        sp.run(
            [
                "openssl",
                "req",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-x509",
                "-not_before",
                time.strftime("%Y%m%d%H%M%SZ", time.gmtime(time.time() - 600)),
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-keyout",
                r / (name + ".key"),
                "-out",
                r / (name + ".pem"),
            ],
            check=True,
            stderr=sp.DEVNULL,
        )
    (home / "config.json").write_text(
        json.dumps(
            dict(
                listen="127.0.0.1:0",
                tls=dict(
                    certificate=str(r / "cert.pem"), private_key=str(r / "cert.key")
                ),
            )
        )
    )
    proc = sp.Popen([server, "server"], env=env)
    try:
        for _ in range(100):
            if (home / "address").exists():
                break
            time.sleep(0.05)
        url = "wss://" + (home / "address").read_text() + "/v1/upload"
        run_id = str(uuid.uuid4())
        if not ios:
            port = "tcp:" + url.split(":")[2].split("/")[0]
            adb("reverse", port, port)

        def launch(phase):
            params = dict(run=run_id, phase=phase)
            if ios or phase == "offline":
                params.update(
                    url=url,
                    token=(r / "token").read_text().strip(),
                    pem=(
                        r / ("untrusted.pem" if phase == "offline" else "cert.pem")
                    ).read_text(),
                )
            if not ios and phase == "offline":
                params["trusted"] = (r / "cert.pem").read_text()
            config = json.dumps(params)
            if ios:
                (docs / "receipt").unlink(missing_ok=True)
                (docs / "fixture.json").write_text(config)
                run(
                    "xcrun",
                    "simctl",
                    "launch",
                    "--terminate-running-process",
                    device,
                    bundle,
                )
            else:
                adb("shell", "am", "force-stop", bundle)
                private("rm", "-f", "files/receipt")
                private("tee", "files/fixture.json", input=config.encode())
                adb(
                    "shell",
                    "am",
                    "start",
                    "-n",
                    bundle + "/io.aitelecom.omni.MainActivity",
                )
            for _ in range(120):
                time.sleep(0.25)
                try:
                    rec = (
                        (docs / "receipt").read_text()
                        if ios
                        else private("cat", "files/receipt", stderr=sp.DEVNULL)
                    )
                    pattern = phase if phase != "replay" else "[0-9a-f]{64}"
                    if re.fullmatch(pattern, rec):
                        return rec
                except (FileNotFoundError, sp.CalledProcessError):
                    pass
            else:
                raise RuntimeError("Missing receipt")

        # A valid, unrelated trust anchor must leave every packet queued.
        launch("offline")
        # Cold-start with valid trust while the actual TLS listener is down.
        # Preserve the endpoint because it also binds the encrypted queue.
        host = (home / "address").read_text().strip()
        proc.kill()
        proc.wait(timeout=10)
        launch("stranded")
        if ios:
            sim("terminate", bundle)
        else:
            adb("shell", "input", "keyevent", "KEYCODE_HOME")
            if os.environ.get("OMNI_AVD_REVOCATION") == "1":
                # Only on a disposable, audio-disabled AVD. The debug activity
                # has no microphone service and the uploader is still offline.
                permission = "android.permission.RECORD_AUDIO"
                adb("shell", "pm", "grant", bundle, permission)
                try:
                    if permission + ": granted=true" not in adb("shell", "dumpsys", "package", bundle):
                        raise RuntimeError("No permission to withdraw")
                    adb("shell", "input", "keyevent", "KEYCODE_SLEEP")
                    for _ in range(30):
                        if "mWakefulness=Asleep" in adb("shell", "dumpsys", "power"):
                            break
                        time.sleep(0.2)
                    else:
                        raise RuntimeError("Emulator did not sleep")
                finally:
                    adb("shell", "pm", "revoke", bundle, permission)
                    adb("shell", "input", "keyevent", "KEYCODE_WAKEUP")
                    adb("shell", "wm", "dismiss-keyguard")
                if permission + ": granted=false" not in adb("shell", "dumpsys", "package", bundle):
                    raise RuntimeError("Microphone permission retained")
                print("PASS sleeping emulator, permission revoked with backlog")
            adb("shell", "am", "force-stop", bundle)
            if sp.run(["adb", "-s", device, "shell", "pidof", bundle],
                      timeout=10, stdout=sp.DEVNULL).returncode != 1:
                raise RuntimeError("App still running")
        config_path = home / "config.json"
        config = json.loads(config_path.read_text())
        config["listen"] = host
        config_path.write_text(json.dumps(config))
        (home / "address").unlink(missing_ok=True)
        proc = sp.Popen([server, "server"], env=env)
        for _ in range(100):
            if (home / "address").exists():
                break
            if proc.poll() is not None:
                raise RuntimeError("Listener restart failed")
            time.sleep(0.05)
        if (home / "address").read_text().strip() != host:
            raise RuntimeError("Listener changed address")
        rec = launch("replay")
        binary = Path("target/debug/examples/fixture")
        reference = run(binary, url, r / "rust", r / "token", r / "cert.pem")
        rust_rec = re.fullmatch(
            r"acknowledged=12 pending=0 recording=([a-f0-9]{64})", reference
        )
        if not rust_rec:
            raise RuntimeError("Reference upload failed")
        host = (home / "address").read_text().strip()
        context = ssl.create_default_context(cafile=str(r / "cert.pem"))

        def read_range(recording, start, end):
            spec = dict(
                library="temp",
                recording=recording,
                start=start,
                end=end,
                operation="checksum",
                model="fixture-v1",
                config_digest="0" * 64,
            )
            (r / "job").write_text(json.dumps(spec))
            cli("enqueue", r / "job")
            grant_path = r / str(uuid.uuid4())
            cli(
                "lease",
                "--library",
                "temp",
                "--operation",
                "checksum",
                "--ttl",
                "120",
                "--out",
                grant_path,
            )
            grant = json.loads(grant_path.read_text())
            if grant["job"]["recording"] != recording:
                raise RuntimeError("Wrong recording leased")
            conn = http.client.HTTPSConnection(host, context=context, timeout=10)
            try:
                conn.request(
                    "GET",
                    "/v1/jobs/" + grant["id"] + "/input",
                    headers={"Authorization": "Bearer " + grant["token"]},
                )
                response = conn.getresponse()
                if response.status != 200:
                    raise RuntimeError("Range read failed")
                return response.read()
            finally:
                conn.close()

        expected = b"".join(bytes([n]) * 960 for n in range(12))
        for recording in (rust_rec[1], rec):
            report = json.loads(cli("preview", "--library", "temp", recording))
            if (report["chunks"], report["pcm_bytes"]) != (12, len(expected)):
                raise RuntimeError("Missing or duplicate chunks")
            # Check full coverage plus chunk boundaries with scoped grants.
            full = read_range(recording, 0, 5760)
            partial = read_range(recording, 479, 481)
            if full != expected or partial != expected[958:962]:
                raise RuntimeError("PCM range mismatch")
            if "Archived 12 chunks" not in cli(
                "archive", "--library", "temp", recording
            ):
                raise RuntimeError("Archive incomplete")
            if (
                read_range(recording, 1, 5759) != expected[2:-2]
                or read_range(recording, 0, 480) != expected[:960]
                or read_range(recording, 5280, 5760) != expected[-960:]
            ):
                raise RuntimeError("FLAC range mismatch")
        print(
            platform,
            "PASS untrusted TLS, offline relaunch, forced stop, server restart, 12 acknowledgements, exact PCM and FLAC ranges vs Rust",
        )
    finally:
        proc.terminate()
        proc.wait(timeout=10)
        if not ios and "port" in locals():
            adb("reverse", "--remove", port)
