"""Small deterministic retrieval check with two distractors per query."""
from pathlib import Path
import sys

from worker import Encoder

model = Encoder(Path(sys.argv[1]))
ko = ["도서관 회의는 금요일입니다.", "기차 출발 시간이 바뀌었습니다.", "새 암호로 계정을 보호하세요."]
en = ["The library meeting is on Friday.", "The train departure time changed.", "Protect the account with a new password."]
kq = ["회의 날짜는 언제인가요?", "열차 시간 변경", "계정 비밀번호"]
eq = ["When is the meeting?", "Train schedule update", "Account security"]
for label, passages, queries in [
    ("ko", ko, kq), ("en", en, eq), ("ko-en", en, kq), ("en-ko", ko, eq)
]:
    vectors = [model.encode(p) for p in passages]
    hits = 0
    for i, query in enumerate(queries):
        q = model.encode(query, True)
        scores = [float(v @ q) for v in vectors]
        hits += scores.index(max(scores)) == i
    print(label, hits, "/", len(queries))
