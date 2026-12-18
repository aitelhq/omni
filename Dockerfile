FROM rust:1.98-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps/review/index.html apps/review/review.js apps/review/review.css ./apps/review/
COPY apps/timeline/index.html apps/timeline/timeline.js apps/timeline/timeline.css ./apps/timeline/
COPY deploy/voice/worker.py deploy/voice/requirements.txt ./deploy/voice/
COPY deploy/memory/worker.py ./deploy/memory/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p omni-cli && cp target/release/omni /usr/local/bin/omni

FROM python:3.13-slim AS worker
COPY deploy/worker.py /worker.py
USER 65532:65532
ENTRYPOINT ["python","-IB","/worker.py"]

FROM debian:13-slim AS server
COPY --from=build /usr/local/bin/omni /usr/local/bin/omni
RUN install -d -m 700 -o 65532 -g 65532 /state /secrets
ENV OMNI_HOME=/state
STOPSIGNAL SIGINT
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/omni"]
CMD ["server"]
