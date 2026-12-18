const token = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
const get = (selector, root = document) => root.querySelector(selector);
function el(tag, text = "", cls = "") {
    const node = document.createElement(tag);
    node.className = cls;
    node.textContent = text;
    return node;
}
function template(id) {
    return get(id).content.firstElementChild.cloneNode(true);
}
const detail = get("#detail"), list = get("#voices"), notice = get("#notice");
let groups = [], selected, confirmed = false, revision = "", epoch = 0;
let context, stop = () => { }, loading = false, saving = false;
const key = (g) => g.clips[0].id;
const recordings = (g) => new Set(g.clips.map((c) => c.recording)).size;
const count = (n, noun) => n + " " + noun + (n === 1 ? "" : "s");
const clock = (n) => Math.floor(n / 60) + ":" + String(Math.floor(n % 60)).padStart(2, "0");
const pad = (n) => String(n).padStart(2, "0");
const numbers = new Map();
function ordinal(g) {
    const id = key(g);
    if (!numbers.has(id))
        numbers.set(id, numbers.size + 1);
    return numbers.get(id);
}
const label = (g) => g.name ?? "Voice " + pad(ordinal(g));
async function api(path, body) {
    const response = await fetch("/api/" + path, {
        headers: {
            Authorization: "Bearer " + token,
            "Content-Type": "application/json",
        },
        method: body ? "POST" : "GET",
        body: body ? JSON.stringify(body) : undefined,
        cache: "no-store",
        redirect: "error",
    });
    if (!response.ok)
        throw Error(String(response.status));
    return response;
}
// The rosette is a visual identifier derived from a random profile ID, never from voice data.
function seal(group) {
    const canvas = document.createElement("canvas");
    canvas.className = "seal";
    canvas.width = canvas.height = 180;
    canvas.setAttribute("aria-hidden", "true");
    const ctx = canvas.getContext("2d");
    const n = group ? parseInt(key(group).slice(0, 6), 16) : 0;
    const colors = [
        ["#b6ead9", "#066452"],
        ["#dcd6fc", "#6141ab"],
        ["#ffdfc2", "#aa481f"],
        ["#c8e2ff", "#2258a3"],
        ["#f8cee2", "#a52967"],
    ];
    const [bg, ink] = colors[group ? (ordinal(group) - 1) % colors.length : 0];
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, 180, 180);
    ctx.strokeStyle = ink;
    ctx.lineWidth = 1.6;
    ctx.translate(90, 90);
    for (let i = 0; i < 22; i++) {
        ctx.beginPath();
        for (let k = 0; k <= 240; k++) {
            const t = (k * Math.PI) / 120;
            const r = 19 +
                i * 2 +
                Math.sin(t * (3 + (n % 5)) + i * 0.17) * 9 +
                Math.cos(2 * t + n) * 5;
            ctx.lineTo(Math.cos(t) * r, Math.sin(t) * r);
        }
        ctx.stroke();
    }
    return canvas;
}
function player(clip, index, recording, version) {
    const node = template("#player");
    get("strong", node).textContent =
        "Recording " + pad(recording) + " · " + clip.recording.slice(0, 8);
    get(".meta span", node).textContent =
        clock(clip.start / clip.rate) +
            " – " +
            clock(Math.ceil(clip.end / clip.rate));
    const button = get("button", node), time = get("time", node);
    const ctx = get("canvas", node).getContext("2d");
    let peaks = [], active = false;
    const duration = (clip.end - clip.start) / clip.rate;
    function paint(progress = 0) {
        time.textContent = clock(Math.ceil(duration * (1 - progress)));
        ctx.clearRect(0, 0, 960, 90);
        const max = Math.max(1, ...peaks);
        for (let i = 0; i < peaks.length; i++) {
            const h = 5 + Math.sqrt(peaks[i] / max) * 82;
            ctx.fillStyle = i / peaks.length < progress ? "#05715b" : "#96b6ae";
            ctx.beginPath();
            ctx.roundRect(i * 6, 45 - h / 2, 4, h, 2);
            ctx.fill();
        }
    }
    paint();
    const unavailable = () => {
        if (epoch !== version)
            return;
        stop();
        node.remove();
        void refresh();
        notice.textContent =
            "Clip unavailable. Refresh to check the current permissions.";
    };
    api("peaks/" + clip.id)
        .then((r) => r.json())
        .then((data) => {
        peaks = data;
        paint();
    })
        .catch(unavailable);
    button.setAttribute("aria-label", "Play clip " + (index + 1));
    button.onclick = async () => {
        if (active) {
            stop();
            return;
        }
        stop();
        active = true;
        let source, frame = 0;
        const cancel = () => {
            if (!active)
                return;
            active = false;
            cancelAnimationFrame(frame);
            if (source) {
                source.onended = null;
                source.stop();
                source.disconnect();
            }
            button.classList.remove("playing");
            button.setAttribute("aria-label", "Play clip " + (index + 1));
            paint();
        };
        stop = cancel;
        button.classList.add("playing");
        button.setAttribute("aria-label", "Stop clip " + (index + 1));
        try {
            const audio = (context ??= new AudioContext());
            await audio.resume();
            if (stop !== cancel || !active)
                return;
            const response = await api("clip/" + clip.id);
            const samples = new DataView(await response.arrayBuffer());
            if (stop !== cancel || !active)
                return;
            const channels = Number(response.headers.get("x-channels"));
            const rate = Number(response.headers.get("x-rate"));
            const buffer = audio.createBuffer(1, samples.byteLength / 2 / channels, Math.min(96000, Math.max(8000, rate)));
            const mono = buffer.getChannelData(0);
            for (let i = 0; i < mono.length; i++) {
                let sum = 0;
                for (let c = 0; c < channels; c++)
                    sum += samples.getInt16(2 * (channels * i + c), true);
                mono[i] = sum / (channels * 32768);
            }
            source = audio.createBufferSource();
            source.buffer = buffer;
            source.playbackRate.value = rate / buffer.sampleRate;
            source.connect(audio.destination);
            source.onended = cancel;
            const start = audio.currentTime;
            source.start();
            function tick() {
                paint(Math.min(1, (audio.currentTime - start) / duration));
                frame = requestAnimationFrame(tick);
            }
            tick();
        }
        catch {
            if (active && stop === cancel)
                unavailable();
        }
    };
    return node;
}
function render() {
    stop();
    epoch++;
    const visible = groups.filter((g) => Boolean(g.name) === confirmed);
    if (!selected || !visible.includes(selected))
        selected = visible[0];
    for (const mode of [false, true]) {
        const tab = get(mode ? "#confirmed" : "#suggested");
        tab.setAttribute("aria-pressed", String(confirmed === mode));
        get("span", tab).textContent = String(groups.filter((g) => Boolean(g.name) === mode).length);
        tab.onclick = () => {
            if (!saving && mode !== confirmed) {
                confirmed = mode;
                notice.textContent = "";
                render();
            }
        };
    }
    list.replaceChildren();
    detail.replaceChildren();
    for (const g of visible) {
        const button = el("button", "", "voice");
        button.setAttribute("aria-pressed", String(g === selected));
        const text = el("span");
        text.append(el("b", label(g)), el("small", count(recordings(g), "recording")));
        button.append(seal(g), text);
        button.onclick = () => {
            if (!saving && selected !== g) {
                selected = g;
                notice.textContent = "";
                render();
            }
        };
        list.append(button);
    }
    const group = selected;
    if (!group) {
        const empty = el("div", "", "empty");
        empty.append(seal(), el("h2", confirmed ? "No confirmed voices" : "No suggestions to review"), el("p", confirmed
            ? "Names you confirm will appear here."
            : "Suggestions need eligible clips from at least two recordings."));
        detail.append(empty);
        return;
    }
    get(".voice[aria-pressed=true]", list).scrollIntoView({
        block: "nearest",
        inline: "nearest",
    });
    const identity = el("div", "", "identity"), info = el("div"), title = el("div", "", "title");
    title.append(el("h2", label(group)), el("span", confirmed ? "✓ Confirmed" : "Suggested", confirmed ? "tag done" : "tag"));
    info.append(title, el("p", count(recordings(group), "recording") +
        " · " +
        count(group.clips.length, "clip")));
    identity.append(seal(group), info);
    const clips = el("div", "", "clips");
    clips.append(el("h3", "Voice clips"));
    const recordingIds = [...new Set(group.clips.map((c) => c.recording))];
    group.clips.forEach((c, i) => clips.append(player(c, i, recordingIds.indexOf(c.recording) + 1, epoch)));
    detail.append(identity, clips);
    if (confirmed)
        return;
    const form = template("#naming");
    const input = get("input", form), button = get("button", form);
    get("p", form).textContent =
        "Applies to the listed clips across " +
            count(recordingIds.length, "recording") +
            ".";
    input.oninput = () => {
        button.disabled = !input.value.trim() || saving;
    };
    form.onsubmit = async (e) => {
        e.preventDefault();
        if (saving || !input.value.trim())
            return;
        if (loading) {
            notice.textContent = "Refreshing clips. Try again in a moment.";
            return;
        }
        saving = true;
        button.disabled = true;
        stop();
        try {
            await api("confirm", {
                profiles: group.clips.map((c) => c.id),
                name: input.value.trim(),
            });
            confirmed = true;
            notice.textContent =
                "Name confirmed across " +
                    count(recordingIds.length, "recording") +
                    ".";
        }
        catch {
            notice.textContent =
                "Name not saved. Review the current clips and try again.";
        }
        finally {
            saving = false;
            await refresh(true);
        }
    };
    detail.append(form);
}
async function refresh(force = false) {
    if (loading || saving)
        return;
    loading = true;
    try {
        if (!token)
            throw Error();
        const data = await (await api("groups")).json();
        const next = JSON.stringify(data);
        if (!force && revision === next)
            return;
        const old = selected && key(selected);
        if (!revision)
            notice.textContent = "";
        groups = data.groups;
        groups.forEach(ordinal);
        selected = groups.find((g) => key(g) === old);
        revision = next;
        get("#library").textContent = data.library;
        get("#workspace").hidden = false;
        render();
    }
    catch {
        stop();
        epoch++;
        revision = "";
        detail.replaceChildren();
        list.replaceChildren();
        get("#workspace").hidden = true;
        notice.textContent =
            "Session unavailable. Open the private link printed by Omni to reconnect.";
    }
    finally {
        loading = false;
    }
}
get("#refresh").onclick = () => {
    notice.textContent = "";
    void refresh(true);
};
document.addEventListener("visibilitychange", () => {
    if (document.hidden)
        stop();
    else
        void refresh();
});
window.addEventListener("pagehide", () => stop());
setInterval(() => {
    if (!document.hidden)
        void refresh();
}, 15000);
void refresh(true);
export {};
