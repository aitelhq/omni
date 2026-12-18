FROM debian:13-slim
RUN apt-get update && apt-get install -y --no-install-recommends tesseract-ocr tesseract-ocr-kor && rm -rf /var/lib/apt/lists/*
USER 65532:65532
ENTRYPOINT ["tesseract","stdin","stdout","-l","eng+kor","--psm","6","tsv"]
