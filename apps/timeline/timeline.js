const el = (id) => document.getElementById(id);
const input = (id) => el(id);
const btn = (id) => el(id);
const seek = input("seek"), play = btn("play"), list = el("list"), notice = el("status"), transcript = el("transcript");
let token = "", current, view = 0, request = 0, playId = 0, context, source, timer = 0;
function clock(i, rate) {
    const s = Math.floor(i / rate);
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
}
async function api(path, data) {
    const res = await fetch("/api/" + path, {
        method: data === undefined ? "GET" : "POST",
        headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer " + token,
        },
        body: JSON.stringify(data),
        cache: "no-store",
    });
    if (!res.ok)
        throw Error("Unavailable");
    return res;
}
function stop() {
    playId++;
    clearInterval(timer);
    source?.stop();
    source = undefined;
    play.textContent = "Play";
}
function clearRecording() {
    request++;
    stop();
    clearImages();
    current = undefined;
    transcript.replaceChildren();
    el("transport").hidden = true;
    el("title").textContent = "Choose a recording";
}
function exit() {
    view++;
    clearRecording();
    list.replaceChildren();
    resetEvidence();
    input("query").value = "";
    watched = [];
    token = "";
    el("login").hidden = false;
    el("workspace").hidden = btn("logout").hidden = true;
    input("phrase").value = input("speaker").value = "";
    notice.textContent = "Sign in to continue.";
    input("account").focus();
}
function position(frame) {
    seek.value = String(frame);
    if (current) {
        el("position").textContent =
            clock(frame, current.sample_rate_hz) +
                " / " +
                clock(+seek.max, current.sample_rate_hz);
        seek.setAttribute("aria-valuetext", el("position").textContent);
        play.disabled = !current.committed.some(([a, b]) => frame >= a && frame < b);
    }
}
async function listen() {
    const s = current;
    if (!s)
        return;
    stop();
    const serial = playId;
    const start = +seek.value, range = s.committed.find(([a, b]) => start >= a && start < b);
    if (!range)
        return;
    const rate = s.sample_rate_hz, end = Math.min(range[1], start + rate * 20, start + Math.floor(2097152 / s.channels));
    play.textContent = "Pause";
    try {
        const ctx = (context ??= new AudioContext());
        await ctx.resume();
        const pcm = new DataView(await (await api("recordings/" + encodeURIComponent(s.recording) + "/play", {
            start,
            end,
        })).arrayBuffer());
        if (serial !== playId)
            return;
        const buffer = ctx.createBuffer(s.channels, end - start, rate);
        for (let c = 0; c < s.channels; c++) {
            const out = buffer.getChannelData(c);
            for (let i = 0; i < out.length; i++)
                out[i] = pcm.getInt16(2 * (i * s.channels + c), true) / 32768;
        }
        source = ctx.createBufferSource();
        source.buffer = buffer;
        source.connect(ctx.destination);
        const began = ctx.currentTime;
        source.onended = () => {
            if (serial !== playId)
                return;
            clearInterval(timer);
            source = undefined;
            position(end);
            play.textContent = "Play";
            if (end < range[1])
                void listen();
        };
        source.start();
        timer = window.setInterval(() => position(Math.min(end - 1, start + Math.floor((ctx.currentTime - began) * rate))), 125);
    }
    catch {
        if (serial === playId) {
            stop();
            notice.textContent = "Playback unavailable. Select another range.";
        }
    }
}
play.onclick = () => (play.textContent === "Pause" ? stop() : void listen());
seek.oninput = () => {
    stop();
    position(+seek.value);
};
function row(title, text) {
    const b = document.createElement("button"), label = document.createElement("small");
    label.textContent = title;
    b.append(label, text);
    return b;
}
function render(s, frame) {
    current = s;
    showImages(s);
    el("title").textContent = "Recording · " + s.recording.slice(0, 12);
    transcript.replaceChildren();
    el("transport").hidden = !s.audio_available || !s.committed.length;
    seek.max = String(s.committed.at(-1)?.[1] ?? 0);
    position(frame);
    const rate = s.sample_rate_hz;
    const note = (text) => {
        const p = document.createElement("p");
        p.textContent = text;
        transcript.append(p);
    };
    if (!s.audio_available)
        note("Audio expired or removed");
    let last = 0;
    for (const [a, b] of s.committed) {
        if (a > last)
            note("Recording gap · " + clock(last, rate) + " – " + clock(a, rate));
        last = b;
    }
    const finals = new Map();
    for (const j of s.jobs)
        if (j.result)
            finals.set([j.operation, j.start, j.end].join("/"), j);
    const jobs = [...finals.values()].sort((a, b) => a.start - b.start);
    const turns = jobs.flatMap((j) => j.result?.output.turns ?? []);
    if (s.jobs.some((j) => j.state === "leased" || j.state === "queued"))
        note("Processing · Updates automatically");
    const lines = jobs.filter((j) => j.operation === "transcribe");
    if (!lines.length)
        note("No transcript yet");
    for (const line of lines) {
        const overlap = (t) => t.end > line.start && t.start < line.end;
        const speakers = turns.filter(overlap);
        const names = [
            ...new Set(s.voice_names.filter(overlap).map((n) => n.name)),
        ];
        const overlapping = speakers.some((a) => speakers.some((b) => a.speaker !== b.speaker && a.start < b.end && b.start < a.end));
        const label = names.join(", ") ||
            [...new Set(speakers.map((t) => "Speaker " + t.speaker))].join(", ") ||
            "Unknown speaker";
        const out = line.result.output;
        const b = row([
            clock(line.start, rate),
            label,
            overlapping ? "Overlapping speech" : "",
            out.revision ? "Rev " + out.revision : "",
        ]
            .filter(Boolean)
            .join(" · "), out.text ?? "");
        b.className = "line";
        b.dataset.range = String(line.start);
        b.disabled = !s.committed.some(([a, b]) => a <= line.start && line.start < b);
        b.onclick = () => {
            position(line.start);
            void listen();
        };
        if (line.start <= frame && frame < line.end)
            b.setAttribute("aria-current", "true");
        transcript.append(b);
    }
}
async function openItem(item, refresh = false) {
    if (!refresh)
        clearRecording();
    const id = ++request;
    try {
        const snap = await (await api("recordings/" + encodeURIComponent(item.recording))).json();
        if (id !== request)
            return;
        if (refresh && JSON.stringify(current) === JSON.stringify(snap))
            return;
        if (refresh && !snap.audio_available)
            stop();
        const focused = transcript.contains(document.activeElement)
            ? document.activeElement.dataset.range
            : undefined;
        render(snap, refresh ? +seek.value : (item.start ?? snap.committed[0]?.[0] ?? 0));
        if (!refresh) {
            (play.disabled || el("transport").hidden ? el("title") : play).focus();
            notice.textContent = snap.audio_available
                ? "Recording loaded."
                : "Recording loaded. Audio unavailable.";
        }
        else if (focused) {
            const replacement = Array.from(transcript.querySelectorAll(".line")).find((b) => b.dataset.range === focused && !b.disabled);
            (replacement ?? el("title")).focus({ preventScroll: true });
        }
        if (!refresh && item.start !== undefined && !play.disabled)
            await listen();
    }
    catch {
        if (id === request) {
            clearRecording();
            notice.textContent = "Recording unavailable.";
            void load();
        }
    }
}
let watched = [];
async function validateVisible() {
    if (!token || document.hidden)
        return;
    const id = view;
    try {
        for (const entry of watched) {
            const data = await (await api(entry.path, entry.body)).json();
            if (id !== view)
                return;
            if (JSON.stringify(data) !== entry.value) {
                await load(entry.path === "search");
                return;
            }
        }
        await validateSources();
        if (current && view === id)
            await openItem(current, true);
    }
    catch {
        if (view === id)
            exit();
    }
}
document.addEventListener("visibilitychange", () => {
    if (document.hidden)
        stop();
    else
        void validateVisible();
});
async function load(search = false, after) {
    const id = ++view;
    if (!after) {
        watched = [];
        list.replaceChildren();
        clearRecording();
    }
    btn("more").hidden = true;
    notice.textContent = "";
    try {
        const path = search ? "search" : "recordings";
        const body = search
            ? {
                query: input("phrase").value,
                speaker: input("speaker").value.trim() || undefined,
            }
            : { after };
        const data = await (await api(path, body)).json();
        if (id !== view)
            return;
        watched.push({ path, body, value: JSON.stringify(data) });
        el("heading").textContent = search ? "Matches" : "Recordings";
        const items = search ? data : data.items;
        for (const item of items) {
            const b = row(item.created
                ? new Date(item.created * 1000).toLocaleString()
                : item.recording.slice(0, 12), item.image
                ? "Image · " + item.text
                : (item.text ?? "Recording · " + item.recording.slice(0, 12)));
            b.onclick = () => {
                for (const other of Array.from(list.children))
                    other.removeAttribute("aria-current");
                b.setAttribute("aria-current", "true");
                void openItem(item);
            };
            list.append(b);
        }
        notice.textContent =
            list.children.length +
                " " +
                (search ? "matches" : "recordings") +
                " shown.";
        if (!list.children.length)
            list.textContent = search ? "No matches" : "No recordings";
        if (data.next) {
            btn("more").hidden = false;
            btn("more").onclick = () => void load(false, data.next);
        }
    }
    catch {
        if (id === view)
            exit();
    }
}
el("login").onsubmit = async (e) => {
    e.preventDefault();
    try {
        const data = await (await api("login", {
            id: input("account").value,
            secret: input("secret").value.trim(),
        })).json();
        token = data.token;
        el("login").hidden = true;
        el("workspace").hidden = btn("logout").hidden = false;
        await load();
        if (token)
            input("phrase").focus();
    }
    catch {
        notice.textContent = "Check the reader ID and key.";
    }
    finally {
        input("secret").value = "";
    }
};
btn("logout").onclick = () => {
    void api("logout", {}).catch(() => { });
    exit();
};
el("search").onsubmit = (e) => {
    e.preventDefault();
    void load(true);
};
btn("clear").onclick = () => {
    input("phrase").value = input("speaker").value = "";
    void load();
};
setInterval(() => {
    void validateVisible();
}, 5000);
document.addEventListener("keydown", (event) => {
    if (!token || event.isComposing)
        return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        input("phrase").focus();
        input("phrase").select();
        return;
    }
    if (event.target !== seek || !current)
        return;
    if (event.key === " ") {
        event.preventDefault();
        if (!event.repeat)
            play.click();
        return;
    }
    const direction = event.key === "ArrowRight" || event.key === "ArrowUp"
        ? 1
        : event.key === "ArrowLeft" || event.key === "ArrowDown"
            ? -1
            : 0;
    if (direction) {
        event.preventDefault();
        stop();
        position(Math.min(+seek.max, Math.max(0, +seek.value + direction * current.sample_rate_hz)));
    }
});
let sources = [], memoryRequest = 0;
function resetEvidence() {
    memoryRequest++;
    sources = [];
    el("answer").textContent = "";
    el("evidence").replaceChildren();
}
async function validateSources() {
    const serial = memoryRequest;
    for (const id of new Set(sources.map((s) => s.recording))) {
        try {
            const snap = await (await api("recordings/" + encodeURIComponent(id))).json();
            if (serial !== memoryRequest)
                return;
            for (const c of sources.filter((s) => s.recording === id)) {
                const active = snap.jobs
                    .filter((j) => j.operation === "transcribe" &&
                    j.result &&
                    j.start === c.start &&
                    j.end === c.end)
                    .at(-1);
                if (active?.id !== c.job)
                    throw Error();
            }
        }
        catch {
            if (serial === memoryRequest)
                resetEvidence();
            return;
        }
    }
}
async function memory(summary) {
    resetEvidence();
    const serial = memoryRequest;
    if (summary && !current) {
        el("answer").textContent = "Choose a recording first.";
        return;
    }
    el("answer").textContent = "Checking sources…";
    try {
        const data = await (await api(summary
            ? "recordings/" + encodeURIComponent(current.recording) + "/summary"
            : "ask", summary ? {} : { query: input("query").value })).json();
        if (serial !== memoryRequest)
            return;
        sources = data.excerpts ?? data.claims;
        el("answer").textContent = !sources.length
            ? "Insufficient evidence in the available recordings."
            : data.compare_sources
                ? "Compare these accounts. They may disagree."
                : summary
                    ? "Summary · source excerpts"
                    : "Answer · source excerpt";
        for (const item of sources) {
            const b = row("Open source · " +
                item.recording.slice(0, 12) +
                " · frames " +
                item.start +
                "–" +
                item.end, item.text);
            b.onclick = async () => {
                await validateSources();
                if (sources.includes(item)) {
                    await openItem(item);
                    el("title").scrollIntoView({ block: "center" });
                }
            };
            el("evidence").append(b);
        }
    }
    catch {
        if (serial === memoryRequest)
            el("answer").textContent =
                "Memory unavailable. Check the session and local model pack.";
    }
}
el("question").onsubmit = (e) => {
    e.preventDefault();
    void memory(false);
};
btn("summary").onclick = () => void memory(true);
let imageUrls = [];
function clearImages() {
    for (const url of imageUrls)
        URL.revokeObjectURL(url);
    imageUrls = [];
    el("images").replaceChildren();
}
function showImages(s) {
    clearImages();
    for (const item of s.images) {
        const b = row("Image · " + clock(item.start, s.sample_rate_hz), item.text || "No recognized text");
        const img = document.createElement("img");
        img.alt = "Attached image at " + clock(item.start, s.sample_rate_hz);
        b.append(img);
        b.onclick = () => {
            position(item.start);
            void listen();
        };
        el("images").append(b);
        const observer = new IntersectionObserver((entries) => {
            if (!entries.some((e) => e.isIntersecting))
                return;
            observer.disconnect();
            void api("images/" + encodeURIComponent(item.image))
                .then((res) => res.blob())
                .then((blob) => {
                if (current !== s || !b.isConnected)
                    return;
                img.src = URL.createObjectURL(blob);
                imageUrls.push(img.src);
            })
                .catch(() => b.remove());
        });
        observer.observe(b);
    }
}
export {};
