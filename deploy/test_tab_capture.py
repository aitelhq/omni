"""Opt-in headed Chromium check. Select only a uniquely named synthetic tab or window."""

from contextlib import contextmanager
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import uuid

from playwright.sync_api import expect, sync_playwright

from deploy.test_server import recording


@contextmanager
def listener(root, *args):
    env = dict(os.environ, OMNI_HOME=str(root / "home"), OMNI_KEY_FILE=str(root / "key"))
    with subprocess.Popen(["target/debug/omni", *args], env=env,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            url = server.stdout.readline().strip()
            if not url.startswith("http://127.0.0.1:"):
                raise RuntimeError("Expected a local test listener")
            yield url
        finally:
            if server.poll() is None:
                server.send_signal(signal.SIGINT)
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
                raise


class NativeWindow:
    def __init__(self, executable, name):
        self.proc = subprocess.Popen([executable, name], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, text=True)
        message = self.proc.stdout.readline().split()
        if len(message) != 2 or message[0] != "ready":
            self.close()
            raise RuntimeError("Test window did not start")
        print("Excluded blue windows on", message[1], "displays")

    def close(self):
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
            raise


def run(browser, root, name, native):
    # Use an independent browser window with a color absent from the source.
    excluded = browser.new_page()
    excluded.set_content('<title>Excluded</title><body style="background:blue">')
    context = browser.new_context(viewport={"width": 900, "height": 600})
    review = context.new_page()
    uploads = []
    review.on("request", lambda req: uploads.append(req.url) if "/api/image/" in req.url else None)

    def share():
        if native:
            source = NativeWindow(native, name)
        else:
            source = context.new_page()
            source.set_content(f'<title>{name}</title><body style="background:red;margin:0">'
                               '<div style="width:420px;height:500px;background:lime"></div>')
        try:
            review.bring_to_front()
            review.locator("#window").click()
            expect(review.locator("#freeze")).to_be_visible(timeout=15000)
            expect(review.locator("#captureStatus")).to_contain_text("Sharing active")
            assert review.locator("#live").evaluate(
                "v => v.srcObject.getVideoTracks()[0].getSettings().displaySurface"
            ) == ("window" if native else "browser")
        except BaseException:
            source.close()
            raise
        return source

    with listener(root, "review", "--library", "demo", "--manage") as url:
        review.goto(url)
        review.locator("#privacy>summary").click()
        review.locator("#capture>summary").click()
        review.locator("#imageRecording").wait_for()
        save = review.locator("#saveImage")
        if os.environ.get("OMNI_MANUAL_REVOKE") == "1":
            source = share()
            try:
                print("Use Stop sharing in the browser now. Keep the source open.", flush=True)
                expect(review.locator("#captureStatus")).to_contain_text(
                    "Permission interrupted", timeout=120000)
                expect(save).to_be_disabled()
                assert review.locator("#live").evaluate("v => v.srcObject === null")
                assert not uploads
                print("Browser revocation passed", flush=True)
            finally:
                source.close()
        share().close()
        expect(review.locator("#captureStatus")).to_contain_text("Permission interrupted")
        expect(save).to_be_disabled()
        expect(review.locator("#live")).to_be_hidden()
        assert not uploads

        source = share()
        review.locator("#discard").click()
        assert review.locator("#live").evaluate("v => v.srcObject === null")
        expect(save).to_be_disabled()
        source.close()
        assert not uploads

        source = share()
        # Prove both colors were in the live source before taking a green crop.
        review.wait_for_function("""() => {
            const v = document.querySelector('#live');
            const g = document.createElement('canvas').getContext('2d');
            g.drawImage(v, 0, 0, 100, 50);
            return g.getImageData(10,10,1,1).data[1] > 190 &&
                   g.getImageData(93,10,1,1).data[0] > 190;
        }""")
        for field, value in (("left", 85), ("top", 150), ("width", 250),
                             ("height", 160), ("offset", 100)):
            review.locator("#" + field).fill(str(value))
        review.locator("#freeze").click()
        assert review.locator("#live").evaluate("v => v.srcObject === null")
        assert not uploads
        save.click()
        expect(review.locator("#captureStatus")).to_have_text("Image saved.")
        assert len(uploads) == 1 and uploads[0].endswith("/region")
        source.close()

        photo = excluded.screenshot(clip={"x": 0, "y": 0, "width": 64, "height": 64})
        review.locator("#photo").set_input_files(
            {"name": "blue.png", "mimeType": "image/png", "buffer": photo})
        expect(save).to_be_enabled()
        assert len(uploads) == 1
        review.locator("#offset").fill("200")
        save.click()
        expect(review.locator("#captureStatus")).to_have_text("Image saved.")
        assert len(uploads) == 2 and uploads[1].endswith("/photo")

    with listener(root, "timeline") as url:
        page = context.new_page()
        page.goto(url)
        page.locator("#account").fill("alex")
        page.locator("#secret").fill((root / "reader").read_text().strip())
        page.locator("#login button").click()
        page.locator("#list button").click()
        page.wait_for_function("""() => {
          const images = Array.from(document.querySelectorAll('#images img'));
          return images.length === 2 && images.every(i => i.naturalWidth);
        }""")
        pixels = page.locator("#images img").evaluate_all("""images => images.map(img => {
          const canvas = document.createElement('canvas');
          const w = canvas.width = img.naturalWidth, h = canvas.height = img.naturalHeight;
          const g = canvas.getContext('2d');
          g.drawImage(img, 0, 0);
          const data = g.getImageData(0, 0, w, h).data;
          let bad = 0;
          for (let i = 0; i < data.length; i += 4) {
            const [r, green, b, a] = data.subarray(i, i + 4);
            if (r > 20 || a !== 255 ||
                (w === 250 ? green < 230 || b > 20 : green > 20 || b < 230)) bad++;
          }
          return [w,h,bad];
        })""")
        assert sorted(pixels) == [[64, 64, 0], [250, 160, 0]], pixels
        print("PASS: source closed, discard, explicit save, crop and photo pixels verified")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions must be enabled")
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as temporary, sync_playwright() as driver:
        root = Path(temporary)
        with recording(root, [bytes(32000)], 16000, 1) as (cli, *_):
            cli("add-reader", "alex", "--library", "demo", "--out", root / "reader")
        title = "Omni-check-" + uuid.uuid4().hex
        native = os.environ.get("OMNI_TEST_WINDOW")
        selector = ("--auto-select-desktop-capture-source=" if native
                    else "--auto-select-tab-capture-source-by-title=")
        chromium = driver.chromium.launch(
            headless=False, executable_path=os.environ.get("OMNI_TEST_CHROMIUM"),
            ignore_default_args=["--disable-infobars"] if os.environ.get("OMNI_MANUAL_REVOKE") == "1" else [],
            args=["--mute-audio", selector + title])
        try:
            run(chromium, root, title, native)
        finally:
            chromium.close()
