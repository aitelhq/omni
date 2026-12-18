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
function stateLabel(g) {
    return g.needs_review
        ? "Needs review"
        : g.clips.length === 1
            ? "Unlinked"
            : "Suggested";
}
function selection(g) {
    return { decision: g.decision, profiles: g.clips.map((c) => c.id) };
}
function editor(group, clips, action, targets) {
    const bar = el("div", "", "editbar");
    const switcher = el("div", "", "modes");
    const labels = {
        move: "Move clip",
        split: "Split group",
        merge: "Merge group",
    };
    for (const mode of Object.keys(labels)) {
        if (mode === "split"
            ? group.clips.length < 2
            : !targets.length || (mode === "merge" && group.clips.length === 1))
            continue;
        const button = el("button", labels[mode]);
        button.setAttribute("aria-pressed", String(mode === action));
        button.onclick = () => {
            if (!saving)
                render(mode);
        };
        switcher.append(button);
    }
    const instructions = {
        move: "Select one clip to move. Other clips keep their names.",
        split: "Select clips for a new speaker. Leave at least one here.",
        merge: "All listed clips will take the destination speaker’s name.",
    };
    bar.append(switcher, el("p", instructions[action]));
    const form = document.createElement("form");
    const submit = el("div", "", "submit");
    const select = document.createElement("select"), input = document.createElement("input");
    const field = action === "split" ? input : select;
    field.id = "destination";
    field.required = true;
    input.placeholder = "Enter a new name";
    input.maxLength = 80;
    input.autocomplete = "off";
    select.add(new Option("Choose a speaker", ""));
    targets.forEach((g, i) => select.add(new Option(label(g) +
        " · " +
        count(g.clips.length, "clip") +
        " · " +
        g.clips[0].recording.slice(0, 6), String(i))));
    const title = document.createElement("label");
    title.htmlFor = field.id;
    title.textContent =
        action === "split" ? "New speaker name" : "Destination speaker";
    const apply = document.createElement("button");
    apply.className = "primary";
    const summary = el("p");
    const chosen = new Set();
    function update() {
        const n = action === "merge" ? group.clips.length : chosen.size;
        const dest = action === "split"
            ? input.value.trim()
            : targets[Number(select.value)]?.name;
        apply.disabled =
            !field.value.trim() ||
                n === 0 ||
                (action === "split" && n === group.clips.length) ||
                saving;
        apply.textContent =
            action === "move"
                ? "Move clip"
                : action === "split"
                    ? "Create group"
                    : "Merge groups";
        summary.textContent =
            action === "split" && n === group.clips.length
                ? "Leave at least one clip in the original group."
                : count(n, "clip") +
                    (dest && field.value
                        ? " will be assigned to " + dest + "."
                        : " selected.");
    }
    if (action !== "merge") {
        clips.querySelectorAll("article").forEach((row, i) => {
            const pick = document.createElement("input");
            pick.type = action === "move" ? "radio" : "checkbox";
            pick.name = "pick";
            pick.setAttribute("aria-label", "Select clip " + (i + 1));
            const id = group.clips[i].id;
            pick.onchange = () => {
                if (action === "move")
                    chosen.clear();
                if (pick.checked)
                    chosen.add(id);
                else
                    chosen.delete(id);
                update();
            };
            const meta = get(".meta", row);
            const wrapper = document.createElement("label");
            wrapper.append(pick, get("strong", row));
            meta.prepend(wrapper);
        });
    }
    field.oninput = update;
    field.onchange = update;
    update();
    submit.append(field, apply);
    form.append(title, submit, summary);
    form.onsubmit = async (event) => {
        event.preventDefault();
        if (saving || apply.disabled)
            return;
        if (loading) {
            notice.textContent = "Refreshing clips. Try again in a moment.";
            return;
        }
        const target = targets[Number(select.value)];
        const body = action === "split"
            ? { clips: [...chosen], name: input.value.trim() }
            : {
                target: selection(target),
                ...(action === "move" ? { clip: [...chosen][0] } : {}),
            };
        saving = true;
        apply.disabled = true;
        stop();
        try {
            await api("correct", { action, source: selection(group), ...body });
            confirmed = true;
            const destination = action === "split" ? [...chosen][0] : key(target);
            notice.textContent = {
                move: "Clip moved.",
                split: "New speaker group created.",
                merge: "Speaker groups merged.",
            }[action];
            saving = false;
            await refresh(true, destination);
        }
        catch {
            notice.textContent =
                "Changes not saved. Check the current groups before trying again.";
            saving = false;
            await refresh(true);
        }
        finally {
            saving = false;
        }
    };
    detail.append(bar, clips, form);
}
function render(edit) {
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
        text.append(el("b", label(g)), el("small", g.needs_review
            ? "Needs review"
            : !g.name && g.clips.length === 1
                ? "Unlinked"
                : count(recordings(g), "recording")));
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
            : "No unconfirmed clips are available."));
        detail.append(empty);
        return;
    }
    get(".voice[aria-pressed=true]", list).scrollIntoView({
        block: "nearest",
        inline: "nearest",
    });
    const identity = el("div", "", "identity"), info = el("div"), title = el("div", "", "title");
    title.append(el("h2", label(group)), el("span", confirmed ? "✓ Confirmed" : stateLabel(group), confirmed ? "tag done" : "tag"));
    info.append(title, el("p", count(recordings(group), "recording") +
        " · " +
        count(group.clips.length, "clip")));
    identity.append(seal(group), info);
    const clips = el("div", "", "clips");
    clips.append(el("h3", "Voice clips"));
    const recordingIds = [...new Set(group.clips.map((c) => c.recording))];
    group.clips.forEach((c, i) => clips.append(player(c, i, recordingIds.indexOf(c.recording) + 1, epoch)));
    const targets = groups.filter((g) => g.name && g !== group);
    if (targets.length || group.clips.length > 1) {
        const control = el("button", edit ? "Cancel" : "Edit group", "outline edit");
        control.onclick = () => {
            if (!saving)
                render(edit ? undefined : targets.length ? "move" : "split");
        };
        identity.append(control);
    }
    detail.append(identity);
    if (group.needs_review)
        detail.append(el("p", "This clip overlaps an earlier decision. Listen before assigning a name.", "warning"));
    if (edit) {
        editor(group, clips, edit, targets);
        return;
    }
    detail.append(clips);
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
async function refresh(force = false, focus) {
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
        get("#privacy").hidden = !data.manage;
        groups = data.groups;
        groups.forEach(ordinal);
        selected = groups.find((g) => focus ? g.clips.some((c) => c.id === focus) : key(g) === old);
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
        get("#privacy").hidden = true;
        get("#settings").replaceChildren();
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
const privacy = get("#privacy"), settings = get("#settings"), outcome = get("#outcome");
async function manage(action, params = {}) {
    return (await api("privacy", { action, ...params })).json();
}
function control(title, items, action, run) {
    const row = el("div", "", "setting"), label = document.createElement("label"), select = document.createElement("select"), button = document.createElement("button");
    label.textContent = title;
    for (const item of items)
        select.add(new Option(item, item));
    if (!items.length)
        select.add(new Option("None available", ""));
    label.append(select);
    button.textContent = action;
    button.disabled = !items.length;
    button.className = "outline";
    button.onclick = async () => {
        button.disabled = true;
        try {
            await run(select.value);
        }
        catch {
            outcome.textContent =
                "Request failed. Refresh and check the current state.";
        }
        finally {
            button.disabled = !items.length;
        }
    };
    row.append(label, button);
    settings.append(row);
    return select;
}
async function change(action, data, message, done) {
    if (!confirm(message))
        return;
    stop();
    await manage(action, data);
    await inventory();
    await refresh(true);
    outcome.textContent = done;
}
async function inventory() {
    settings.replaceChildren();
    const data = await manage("inventory");
    control("Capture device", data.devices, "Revoke device", (device) => change("revoke", { device }, "Stop uploads from " + device + "? Existing recordings will remain.", "Device revoked."));
    control("Voice consent", data.grants.map((g) => g.participant), "Withdraw consent", (participant) => change("withdraw", {
        participant,
        grant: data.grants.find((g) => g.participant === participant).id,
    }, "Remove voice profiles and matches for " + participant + "?", "Consent withdrawn."));
    const details = el("div");
    const select = control("Recording", data.recordings, "Preview impact", async (recording) => {
        details.replaceChildren();
        const report = await manage("preview", { recording });
        if (select.value !== recording)
            return;
        details.append(el("p", recording), el("p", report.chunks +
            " chunks · " +
            report.pcm_bytes +
            " PCM bytes · " +
            report.active_jobs +
            " active jobs · " +
            report.artifacts +
            " artifacts · " +
            report.index_entries +
            " search entries · " +
            report.voice_profiles +
            " voice profiles · " +
            report.voice_matches +
            " matches"));
        const fields = el("div", "", "dates"), inputs = {};
        for (const name of ["audio", "text", "profile"]) {
            const key = name + "_until", input = document.createElement("input"), label = document.createElement("label");
            input.type = "datetime-local";
            inputs[key] = input;
            label.textContent =
                name +
                    " expiry · " +
                    (report.retention[key]
                        ? new Date(report.retention[key] * 1000).toLocaleString()
                        : "No deadline");
            label.append(input);
            fields.append(label);
        }
        details.append(fields, el("p", "Times use your local timezone. Blank fields keep the current deadlines. Expired data may be removed immediately."));
        const button = (title, fn) => {
            const b = document.createElement("button");
            b.className = "outline";
            b.textContent = title;
            b.onclick = async () => {
                b.disabled = true;
                try {
                    await fn();
                }
                catch {
                    outcome.textContent =
                        "Action failed. Preview the current impact again.";
                }
                finally {
                    b.disabled = false;
                }
            };
            details.append(b);
        };
        button("Save retention", async () => {
            const policy = Object.fromEntries(Object.entries(inputs)
                .filter(([, v]) => v.value)
                .map(([k, v]) => [
                k,
                Math.floor(new Date(v.value).getTime() / 1000),
            ]));
            if (!Object.keys(policy).length) {
                outcome.textContent = "Set an expiry first.";
                return;
            }
            await change("retention", { recording, policy }, "Apply these deadlines and purge expired data?", "Retention updated.");
        });
        button("Delete recording", () => change("delete", { recording, confirmation: report.confirmation }, "Permanently delete " + recording + " and its derived data?", "Recording deleted."));
    });
    select.onchange = () => details.replaceChildren();
    settings.append(details);
}
privacy.ontoggle = () => {
    if (privacy.open)
        void inventory().catch(() => (outcome.textContent = "Management unavailable."));
};
export {};
