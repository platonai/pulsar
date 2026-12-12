"use strict";

const REFRESH_MS = clampRefresh(new URLSearchParams(location.search).get("refresh"));
const el = (id) => document.getElementById(id);

/** Max polls of the 202/in-progress loop before giving up (~45s at 1.5s). */
const MAX_POLLS = 30;

/**
 * Per-tab capture cache: guid -> {url, objectUrl}. Kept across grid rebuilds
 * so the auto-refresh does not re-fetch (or re-capture) screenshots.
 */
const shots = new Map();

function clampRefresh(raw) {
  const n = parseInt(raw, 10);
  if (!Number.isFinite(n) || n < 1000) return 5000;
  return Math.min(n, 60000);
}

function shortId(id) {
  if (!id) return "—";
  return id.length > 14 ? id.slice(0, 14) + "…" : id;
}

function fmtLocal(iso) {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d) ? iso : d.toLocaleTimeString() + " " + d.toLocaleDateString();
}

// Placeholder image: an inline SVG data URI so no backend round trip is needed.
function placeholderSvg(label) {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240">' +
    '<rect width="100%" height="100%" fill="#151c24"/>' +
    '<g fill="none" stroke="#2c3a48" stroke-width="2">' +
    '<rect x="90" y="70" width="140" height="95" rx="6"/>' +
    '<circle cx="110" cy="95" r="8"/><circle cx="150" cy="95" r="8"/><circle cx="190" cy="95" r="8"/>' +
    '<line x1="90" y1="150" x2="150" y2="105"/><line x1="150" y1="105" x2="210" y2="150"/>' +
    '</g>' +
    '<text x="160" y="190" text-anchor="middle" fill="#8ba0b0" font-size="13" font-family="monospace">' +
    label + '</text>' +
    '</svg>';
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}

const PH_INACTIVE = placeholderSvg("inactive tab — click to capture");
const PH_FAILED = placeholderSvg("capture failed — click to retry");
const PH_SWARM = placeholderSvg("swarm tab — placeholder only");

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Screenshot captures are asynchronous on the backend: a fresh cached PNG
 * returns 200, an in-flight capture returns 202 with Retry-After. Poll the
 * same URL (no cache-busting timestamp — the backend keys the cache per tab)
 * until the PNG is ready, then hand back a blob.
 */
async function fetchShot(item, force) {
  const baseUrl = item.screenshotUrl;
  let attempts = 0;
  while (attempts < MAX_POLLS) {
    attempts++;
    // The forced refresh only applies to the first request: every poll must
    // use the plain URL, otherwise each poll would drop the cache and the
    // capture would never finish.
    const url = (attempts === 1 && force) ? baseUrl + "?refresh=1" : baseUrl;
    let resp;
    try {
      resp = await fetch(url, { cache: "no-store" });
    } catch (e) {
      // Transient network error — a few quick retries.
      if (attempts >= 3) return { error: "network" };
      await sleep(1000);
      continue;
    }
    // 202 Accepted means the capture is still running. Response.ok is true for
    // every 2xx, so this branch must come first — otherwise the JSON
    // {"status":"capturing"} body is handed to <img> as if it were a PNG and the
    // card shows a broken image instead of polling until the capture finishes.
    if (resp.status === 202) {
      const retryAfter = parseInt(resp.headers.get("Retry-After") || "1", 10);
      await sleep(Math.min(3000, retryAfter * 1000));
      continue;
    }
    if (resp.ok) return { blob: await resp.blob() };
    return { status: resp.status };
  }
  return { error: "timeout" };
}

/**
 * Build the image area of a page card.
 * - swarm tabs: placeholder only, click is a no-op (hint via title)
 * - active tabs: screenshot loaded asynchronously; click re-captures
 * - inactive tabs: placeholder until the user clicks; the capture is then cached
 *   per tab and kept across auto-refresh rebuilds; click again re-captures
 *
 * Captures are cached per tab (`shots`), so the auto-refresh rebuild of the
 * grid reuses the last object URL instead of re-fetching — unless the tab
 * navigated to a different URL or the user clicked to refresh.
 */
function buildShot(item) {
  const box = document.createElement("div");
  box.className = "shot";

  if (item.placeholder) {
    const ph = document.createElement("div");
    ph.className = "ph";
    ph.innerHTML = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">' +
      '<rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="10" r="1.6"/>' +
      '<path d="M3 17l5-4 4 3 4-4 5 5"/></svg>' +
      '<div>' + (item.kind === "SWARM" ? "SWARM — placeholder only" : "Placeholder") + "</div>";
    box.appendChild(ph);
    box.style.cursor = item.kind === "SWARM" ? "not-allowed" : "pointer";
    box.title = item.kind === "SWARM"
      ? "Swarm sessions only show placeholder pages — screenshots are not available."
      : "Click to capture this tab";
    return box;
  }

  const overlay = document.createElement("div");
  overlay.className = "overlay";
  overlay.textContent = "capturing…";
  box.appendChild(overlay);

  const img = document.createElement("img");
  img.alt = "screenshot of " + (item.title || item.guid);

  function showPlaceholder(ph, title) {
    box.innerHTML = "";
    const p = document.createElement("div");
    p.className = "ph";
    // `ph` is a data URI, not markup — hand it to an <img>, otherwise the raw
    // "data:image/svg+xml;..." string is inserted as text and the panel shows
    // the URI itself instead of the placeholder graphic.
    const phImg = document.createElement("img");
    phImg.src = ph;
    phImg.alt = "";
    p.appendChild(phImg);
    box.appendChild(p);
    box.appendChild(overlay);
    box.title = title;
  }

  function adoptBlob(blob) {
    const prev = shots.get(item.guid);
    if (prev) URL.revokeObjectURL(prev.objectUrl);
    const objectUrl = URL.createObjectURL(blob);
    shots.set(item.guid, { url: item.url, objectUrl });
    img.onload = () => box.classList.remove("loading");
    img.src = objectUrl;
    if (!img.parentNode) box.insertBefore(img, overlay);
  }

  async function load(force) {
    const existingPh = box.querySelector(".ph");
    if (existingPh) existingPh.remove();
    box.classList.add("loading");
    const result = await fetchShot(item, force);
    // The grid may have been rebuilt (auto-refresh) while polling — drop the
    // result instead of mutating a detached card.
    if (!box.isConnected) return;
    box.classList.remove("loading");
    if (result.blob) {
      adoptBlob(result.blob);
      box.title = "Click to re-capture";
    } else {
      showPlaceholder(PH_FAILED, "Capture failed — click to retry");
    }
  }

  // Reuse the last capture when the tab is still on the same URL — the list
  // auto-refresh rebuilds cards every few seconds and must not re-fetch (or
  // re-capture) screenshots each time, nor drop a capture the user just took
  // on an inactive tab.
  const prev = shots.get(item.guid);
  if (prev && prev.url === item.url) {
    img.src = prev.objectUrl;
    if (!img.parentNode) box.insertBefore(img, overlay);
    box.title = item.active ? "Active tab — click to re-capture" : "Click to re-capture this tab";
  } else if (item.active) {
    box.title = "Active tab — click to re-capture";
    load(false);
  } else {
    showPlaceholder(PH_INACTIVE, "Click to capture this tab");
  }

  box.addEventListener("click", () => {
    load(true); // first capture or refresh — either way force a new capture
  });

  return box;
}

function render(items) {
  const grid = el("pagesGrid");
  grid.textContent = "";
  el("empty").style.display = items.length === 0 ? "" : "none";

  for (const it of items) {
    const card = document.createElement("div");
    card.className = "card";

    const h = document.createElement("h2");
    h.appendChild(document.createTextNode(shortId(it.sessionId)));
    const kind = document.createElement("span");
    kind.className = "badge " + (it.kind === "SWARM" ? "swarm" : "");
    kind.textContent = it.kind;
    h.appendChild(kind);
    if (it.placeholder) {
      const ph = document.createElement("span");
      ph.className = "badge off";
      ph.textContent = "placeholder";
      h.appendChild(ph);
    } else if (it.active) {
      const act = document.createElement("span");
      act.className = "badge on";
      act.textContent = "active";
      h.appendChild(act);
    } else {
      const inact = document.createElement("span");
      inact.className = "badge";
      inact.textContent = "tab #" + (it.tabIndex + 1);
      h.appendChild(inact);
    }
    card.appendChild(h);

    const meta = document.createElement("div");
    meta.className = "meta";
    meta.textContent = (it.title || "(untitled)") + (it.url ? " — " + it.url : "");
    meta.title = it.url || it.title || "";
    card.appendChild(meta);

    card.appendChild(buildShot(it));

    const hint = document.createElement("div");
    hint.className = "hint";
    hint.textContent = it.placeholder
      ? (it.kind === "SWARM" ? "swarm pages never capture screenshots" : "inactive tab — click placeholder to capture")
      : (it.active ? "active tab — auto-captured, click to refresh" : "inactive tab — click to capture, click again to refresh");
    card.appendChild(hint);

    grid.appendChild(card);
  }
}

function renderChips(data) {
  const chips = el("summaryChips");
  chips.textContent = "";
  for (const [label, n] of [["pages", data.total], ["live", data.live], ["placeholder", data.placeholder], ["sessions", data.sessions]]) {
    if (n === undefined) continue;
    const c = document.createElement("span");
    c.className = "chip";
    c.textContent = label + ": " + n;
    chips.appendChild(c);
  }
}

function setBanner(text) {
  const b = el("banner");
  if (text) {
    b.textContent = text;
    b.style.display = "block";
  } else {
    b.style.display = "none";
  }
}

async function refresh() {
  try {
    const resp = await fetch("/api/pages", { cache: "no-store" });
    if (!resp.ok) throw new Error("HTTP " + resp.status);
    const data = await resp.json();
    setBanner(null);
    el("statusPill").textContent = data.total + " pages";
    el("statusPill").className = "pill " + (data.total > 0 ? "ok" : "");
    el("serverTime").textContent = "server time: " + fmtLocal(new Date().toISOString());
    renderChips(data);
    render(data.items || []);
  } catch (e) {
    el("statusPill").textContent = "UNREACHABLE";
    el("statusPill").className = "pill";
    setBanner("Cannot reach /api/pages (" + e.message + "). Is the Browser4 backend running?");
  }
}

el("refreshNote").textContent = "Auto-refresh: " + (REFRESH_MS / 1000) + "s (set ?refresh=<ms> to change)";
refresh();
setInterval(refresh, REFRESH_MS);
