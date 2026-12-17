"""Use disposable simulators only. Neither application opens an input device."""

import sys, subprocess as sp, json, time, tempfile, os, re
from pathlib import Path

bundle = "io.aitelecom.omni.capture"
platform, device = sys.argv[1:]
assert platform in ("ios", "android")
ios = platform == "ios"
assert ios or re.fullmatch("emulator-[0-9]+", device)


def run(*args, **kwargs):
    return sp.check_output(args, timeout=45, **kwargs).decode().strip()


def sim(*args):
    return run("xcrun", "simctl", args[0], device, *args[1:])


def adb(*args, **kwargs):
    return run("adb", "-s", device, *args, **kwargs)


def private(*args, **kwargs):
    return adb("shell", "run-as", bundle, *args, **kwargs)


if ios:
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
            r / "tls.key",
            "-out",
            r / "cert.pem",
        ],
        check=True,
        stderr=sp.DEVNULL,
    )
    (home / "config.json").write_text(
        json.dumps(
            dict(
                listen="127.0.0.1:0",
                tls=dict(
                    certificate=str(r / "cert.pem"), private_key=str(r / "tls.key")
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
        config = json.dumps(
            dict(
                url=url,
                token=(r / "token").read_text().strip(),
                pem=(r / "cert.pem").read_text(),
            )
        )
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
            port = "tcp:" + url.split(":")[2].split("/")[0]
            adb("reverse", port, port)
            adb("shell", "am", "force-stop", bundle)
            private("rm", "-f", "files/receipt")
            private("tee", "files/fixture.json", input=config.encode())
            adb(
                "shell", "am", "start", "-n", bundle + "/io.aitelecom.omni.MainActivity"
            )
        for _ in range(60):
            time.sleep(0.25)
            try:
                rec = (
                    (docs / "receipt").read_text()
                    if ios
                    else private("cat", "files/receipt", stderr=sp.DEVNULL)
                )
                if re.fullmatch("[0-9a-f]{64}", rec):
                    break
            except (FileNotFoundError, sp.CalledProcessError):
                pass
        else:
            raise RuntimeError("Missing receipt")
        cli("archive", "--library", "temp", rec)
        report = json.loads(cli("preview", "--library", "temp", rec))
        assert (report["chunks"], report["pcm_bytes"]) == (12, 11520)
        print(platform, "PASS 12 acknowledged packets, 11520 decoded bytes")
    finally:
        proc.terminate()
        proc.wait(timeout=10)
        if not ios and "port" in locals():
            adb("reverse", "--remove", port)
