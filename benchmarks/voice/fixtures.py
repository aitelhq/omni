"""Synthetic sessions only. Send vectors to the Rust evaluator over a private pipe."""

import concurrent.futures
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import wave

from deploy.voice.worker import clean, extract

DIGEST = "d51abcf31717ef28162f26acb9d44dd4127c3d44c9b8624f699f3425daca8e77"
# A voice is a specific macOS voice and locale, never a human identity.
SETS = {
    "calibration": ("Eddy", "Flo", "Grandma", "Grandpa"),
    "held_out": ("Reed", "Rocko", "Sandy", "Shelley", "Samantha", "Yuna"),
}
TEXTS = {
    "ko_KR": [
        "동네 도서관에서 빌린 책은 이번 주 금요일까지 반납하면 됩니다.",
        "오늘 저녁에는 친구들과 강변을 걷다가 맛있는 국수를 먹을 예정입니다.",
        "회의가 끝나면 달력에 다음 일정을 표시하고 자료를 정리해주세요.",
        "지난주에 주문한 소포가 도착했다는 문자를 받고 현관으로 나갔습니다.",
        "기차를 타고 바다를 보러 가는 길에 작은 마을에서 잠시 쉬었습니다.",
        "새로운 앱을 열고 프로젝트 이름을 입력한 뒤 화면을 확인했습니다.",
    ],
    "en_US": [
        "Please return the books you borrowed from the library by Friday afternoon.",
        "We plan to meet our friends for dinner after a short walk along the river.",
        "When the meeting ends, mark the next date on your calendar and organize your notes.",
        "I walked to the front door after receiving a message about our delivery.",
        "On the way to the coast we left the train and stopped at a quiet village.",
        "I opened the new application and checked the screen after entering the project name.",
    ],
}


def voices():
    names = {}
    for row in subprocess.check_output(["say", "-v", "?"], text=True).splitlines():
        name, locale = row.split("#")[0].rsplit(None, 1)
        names[name.split()[0], locale] = name.strip()
    return names


def generate(root, split, locale, identity, name, index):
    prompt = TEXTS[locale][index + (3 if split == "held_out" else 0)]
    key = f"{locale}-{identity}-{index}"
    wav = root / (key + ".wav")
    if not wav.exists():
        aiff = root / (key + ".aiff")
        subprocess.run(
            ["say", "-v", name, "-r", str([165, 180, 155][index]), "-o", aiff, prompt],
            check=True,
        )
        subprocess.run(
            ["afconvert", "-f", "WAVE", "-d", "LEI16@16000", aiff, wav], check=True
        )
        aiff.unlink()
    return split, locale, identity, index, wav


def build(root, model):
    import numpy as np

    names = voices()
    tasks = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        for split, ids in SETS.items():
            for locale in TEXTS:
                for identity in ids:
                    if (identity == "Samantha" and locale != "en_US") or (
                        identity == "Yuna" and locale != "ko_KR"
                    ):
                        continue
                    for index in range(3):
                        tasks.append(
                            pool.submit(
                                generate,
                                root,
                                split,
                                locale,
                                identity,
                                names[identity, locale],
                                index,
                            )
                        )
    rows = []
    hashes = set()
    for task in tasks:
        split, locale, identity, index, path = task.result()
        with wave.open(str(path)) as f:
            assert (f.getnchannels(), f.getframerate(), f.getsampwidth()) == (
                1,
                16000,
                2,
            )
            pcm = f.readframes(f.getnframes())
        fingerprint = hashlib.sha256(pcm).digest()
        if fingerprint in hashes:
            raise ValueError("Duplicate session audio")
        hashes.add(fingerprint)
        try:
            audio = clean(pcm, 16000, 1)
        except ValueError:
            vector = None
        else:
            vector = np.frombuffer(extract(model, DIGEST, audio), dtype="<f4").tolist()
        rows.append(
            dict(
                split=split,
                language=locale,
                voice=identity + "-" + locale,
                session=index,
                vector=vector,
            )
        )
    return rows


if __name__ == "__main__":
    if sys.stdout.isatty():
        sys.exit("Run through the Rust evaluator")
    with tempfile.TemporaryDirectory() as tmp:
        print(json.dumps(build(Path(tmp), Path(sys.argv[1]))))
