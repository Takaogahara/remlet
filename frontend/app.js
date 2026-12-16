import { api } from "./api.js";
import { escapeHtml, renderPersonalSoulsChart, renderRadarChart, renderReadinessRing, renderSoulsTimeline } from "./charts.js";

document.addEventListener(
  "error",
  (e) => {
    const img = e.target;
    if (img && img.tagName === "IMG") {
      if (img.classList.contains("live-item-icon")) {
        img.style.display = "none";
      } else {
        img.style.visibility = "hidden";
      }
    }
  },
  true
);

const state = {
  tab: "session",
  returnTab: "session",
  accountId: null,
  bootstrap: null,
  sessionWindow: "session",
  sessionData: null,
  liveData: null,
  liveFeatured: [],
  liveMatchIdInput: "",
  liveSubTab: "lineup",
  liveScoreFocusId: null,
  pinnedLiveMatchId: null,
  liveLookupBusy: false,
  liveRetryTimer: null,
  liveCheckInForm: {
    minutes: "15",
    kills: "4",
    deaths: "3",
    assists: "6",
    souls: "16k",
    hero_damage: "12k",
    obj_damage: "2.2k",
    last_hits: "75",
    denies: "4",
    unspent_souls: "1.2k",
  },
  liveCheckInResult: null,
  liveCheckInHistory: [],
  customScoutPlayers: null,
  manualAllyIds: new Set(),
  liveTimer: null,
  liveClockTimer: null,
  liveAutoRefresh: true,
  liveFetchedAtMs: 0,
  improveData: null,
  improveHeroId: null,
  improveCurrentTier: null,
  improveTargetTier: null,
  compareMode: "peers",
  peerHeroId: 0,
  peerRadius: 3,
  peerData: null,
  compareAccountB: null,
  compareHeroId: null,
  compareData: null,
  socialData: null,
  metaBracket: "all",
  metaData: null,
  metaSelectedHeroId: null,
  metaHeroSameLane: false,
  metaHeroData: null,
  lbRegion: "Europe",
  lbHeroId: 0,
  lbData: null,
  activeMatchDetail: null,
  drawerTab: "overview",
  drawerFocusAccountId: null,
  drawerEventFilter: "all",
};

function errMsg(err) {
  let raw = typeof err === "string" ? err : err?.message || String(err);
  // Clean up embedded JSON payloads like: Deadlock API HTTP 404: {"status":404,"error":"..."}
  const jsonStart = raw.indexOf("{");
  if (jsonStart !== -1 && raw.endsWith("}")) {
    try {
      const parsed = JSON.parse(raw.slice(jsonStart));
      const inner = parsed.error || parsed.message || parsed.detail;
      if (inner) {
        const prefix = raw.slice(0, jsonStart).replace(/:\s*$/, "").trim();
        return prefix ? `${prefix}: ${inner}` : String(inner);
      }
    } catch {
      // keep raw string
    }
  }
  return raw;
}

function fmtDuration(sec) {
  const s = Math.max(0, Number(sec) || 0);
  const m = Math.floor(s / 60);
  const r = Math.floor(s % 60);
  return `${m}:${String(r).padStart(2, "0")}`;
}

function fmtTimeAgo(unixSec) {
  if (!unixSec) return "—";
  const diff = Math.max(0, Math.floor(Date.now() / 1000 - unixSec));
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

function fmtSouls(n) {
  const v = Number(n) || 0;
  return v >= 1000 ? `${(v / 1000).toFixed(1)}k` : `${Math.round(v)}`;
}

function fmtRankMmr(rank, { short = false } = {}) {
  if (!rank) return "Unranked";
  const lbl = rank.label || "Unranked";
  const r = rank.rating;
  if (!r || r <= 0) return lbl;
  const num = Number(r).toLocaleString();
  if (short) {
    return `${lbl} · ${rank.is_estimated ? "~" : ""}${num} MMR`;
  }
  const suffix = rank.is_estimated ? "Est. MMR" : "SR";
  const delta = rank.rating_delta ? ` (${rank.rating_delta > 0 ? "+" : ""}${rank.rating_delta})` : "";
  return `${lbl} · ${num} ${suffix}${delta}`;
}

function fmtDelta(val, { invert = false, suffix = "" } = {}) {
  const n = Number(val) || 0;
  if (Math.abs(n) < 0.05) return `<span class="delta-neu">0${suffix}</span>`;
  const good = invert ? n < 0 : n > 0;
  const sign = n > 0 ? "+" : "";
  return `<span class="${good ? "delta-pos" : "delta-neg"}">${sign}${n}${suffix}</span>`;
}

function toast(msg, tone = "amber") {
  const el = document.getElementById("toast");
  if (!el) return;
  const clean = errMsg(msg);
  const label =
    tone === "danger" ? "Error" : tone === "warn" ? "Notice" : tone === "good" ? "Done" : "Status";
  el.className = `toast-popup toast-${tone}`;
  el.innerHTML = `
    <div style="min-width:0;flex:1;">
      <div class="toast-title">${label}</div>
      <div>${escapeHtml(clean)}</div>
    </div>
    <button type="button" class="toast-close" aria-label="Dismiss">✕</button>
  `;
  el.querySelector(".toast-close")?.addEventListener("click", () => {
    clearTimeout(el._t);
    el.classList.add("hidden");
  });
  clearTimeout(el._t);
  const durationMs = tone === "danger" || tone === "warn" ? 7000 : 3800;
  el._t = setTimeout(() => {
    el.classList.add("hidden");
  }, durationMs);
}

function renderSkeleton(label) {
  return `
    <div class="card skeleton-card">
      <div class="kpi-label">${escapeHtml(label)}</div>
      <div class="skel" style="width:42%;height:20px;"></div>
      <div class="skel" style="width:100%;height:14px;"></div>
      <div class="skel" style="width:88%;height:14px;"></div>
      <div class="skel" style="width:72%;height:14px;"></div>
    </div>
  `;
}

// -- Theme Management (Dark / Light + Synced Icons) ----------------------

const THEME_KEY = "remlet-theme";

function getSavedTheme() {
  try {
    return localStorage.getItem(THEME_KEY) === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}

function applyTheme(theme, { persist = true, notifyNative = true } = {}) {
  const mode = theme === "light" ? "light" : "dark";
  document.documentElement.dataset.theme = mode;
  const iconSrc = mode === "light" ? "./remlet-light.svg" : "./remlet-dark.svg";
  document.querySelectorAll(".remlet-logo").forEach((img) => {
    img.src = iconSrc;
  });
  const fav = document.getElementById("app-favicon");
  if (fav) fav.href = iconSrc;

  const sun = document.getElementById("theme-icon-sun");
  const moon = document.getElementById("theme-icon-moon");
  const btn = document.getElementById("toggle-theme-btn");
  if (sun && moon) {
    sun.classList.toggle("hidden", mode === "light");
    moon.classList.toggle("hidden", mode !== "light");
  }
  if (btn) {
    btn.title = mode === "light" ? "Switch to Dark Mode" : "Switch to Light Mode";
  }
  if (persist) {
    try {
      localStorage.setItem(THEME_KEY, mode);
    } catch {}
  }
  if (notifyNative && typeof api.setTheme === "function") {
    api.setTheme(mode).catch(() => {});
  }
}

// -- Bootstrap & Navigation -----------------------------------------------

async function init() {
  applyTheme(getSavedTheme(), { persist: false, notifyNative: true });
  state.bootstrap = await api.bootstrap();
  state.accountId = state.bootstrap.settings.account_id;
  renderSidebarStatus();
  bindNavigation();

  if (!state.accountId) {
    renderOnboarding();
  } else {
    await switchTab("session");
    startLivePoller();
  }
}

function bindNavigation() {
  document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
    btn.addEventListener("click", () => switchTab(btn.dataset.tab));
  });
  document.getElementById("open-overlay-btn")?.addEventListener("click", () => {
    api.openOverlay().catch((e) => toast(errMsg(e), "danger"));
  });
  document.getElementById("toggle-theme-btn")?.addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
    applyTheme(next);
  });
  window.addEventListener("storage", (e) => {
    if (e.key === THEME_KEY && e.newValue) {
      applyTheme(e.newValue, { persist: false, notifyNative: false });
    }
  });
  document.getElementById("drawer-close-btn")?.addEventListener("click", closeDrawer);
  document.getElementById("match-drawer")?.addEventListener("click", (e) => {
    if (e.target.id === "match-drawer") closeDrawer();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      const tag = document.activeElement?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      closeDrawer();
    }
  });

  // Sticky Command Bar controls
  document.getElementById("cmd-rank-btn")?.addEventListener("click", () => switchTab("improve"));
  document.getElementById("cmd-live-btn")?.addEventListener("click", () => switchTab("live"));
  const getCmdMatch = () => (document.getElementById("cmd-match-input")?.value || "").replace(/\D/g, "");
  document.getElementById("cmd-match-post")?.addEventListener("click", () => {
    const id = getCmdMatch();
    if (!id) {
      toast("Enter a Match # in the top search bar", "warn");
      return;
    }
    openMatchDrawer(Number(id));
  });
  document.getElementById("cmd-match-live")?.addEventListener("click", () => {
    const id = getCmdMatch();
    if (!id) {
      switchTab("live");
      return;
    }
    state.tab = "live";
    document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.tab === "live");
    });
    updateCommandCrumb("live");
    loadLiveByMatchId(Number(id));
  });
  document.getElementById("cmd-match-input")?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      const id = getCmdMatch();
      if (id) openMatchDrawer(Number(id));
    }
  });
}

const TAB_TITLES = {
  session: "Play Session",
  live: "Live Scout",
  improve: "Improve & Ranks",
  meta: "Meta & Builds",
  compare: "Compare & Duos",
  leaderboard: "Leaderboards",
  settings: "Settings",
  match: "Post-Match Analysis",
};

function updateCommandCrumb(tab, customLabel = null) {
  const el = document.getElementById("cmd-view-label");
  if (el) el.textContent = customLabel || TAB_TITLES[tab] || "Dashboard";
}

function updateLiveIndicators(inMatch, label = null) {
  const dot = document.getElementById("nav-live-dot");
  if (dot) dot.classList.toggle("on", Boolean(inMatch));
  const cdot = document.getElementById("cmd-live-dot");
  if (cdot) cdot.classList.toggle("on", Boolean(inMatch));
  const cbtn = document.getElementById("cmd-live-btn");
  if (cbtn) cbtn.classList.toggle("live", Boolean(inMatch));
  const ctxt = document.getElementById("cmd-live-text");
  if (ctxt) ctxt.textContent = inMatch ? label || "In Match" : "Idle";
}

function renderSidebarStatus() {
  const b = state.bootstrap;
  const ingestEl = document.getElementById("sidebar-ingest");
  if (ingestEl && b?.ingest) {
    const ing = b.ingest;
    const statusLabel = !ing.enabled
      ? "Paused"
      : ing.httpcache_found
      ? `${ing.total_ingested} synced`
      : "No Steam cache";
    ingestEl.innerHTML = `<span>Steam Ingest</span><strong style="color:${ing.httpcache_found && ing.enabled ? "var(--good)" : "var(--text-2)"}">${escapeHtml(statusLabel)}</strong>`;
  }

  const pill = document.getElementById("sidebar-profile");
  if (!pill) return;
  const prof = state.sessionData?.profile;
  if (prof) {
    const rk = prof.rank;
    const mmrText = rk?.rating
      ? `${rk.is_estimated ? "~" : ""}${Number(rk.rating).toLocaleString()} ${rk.is_estimated ? "Est. MMR" : "SR"}`
      : "";
    pill.innerHTML = `
      <img class="avatar" src="${escapeHtml(prof.avatar || "")}" alt="" />
      <div class="meta">
        <div class="name">${escapeHtml(prof.personaname)}</div>
        <div class="rank-line" title="${escapeHtml(rk?.description || "")}">
          ${rk?.image_url ? `<img class="rank-icon" src="${escapeHtml(rk.image_url)}" alt="" />` : ""}
          <span style="color:${escapeHtml(rk?.color || "var(--amber-bright)")}">${escapeHtml(rk?.label || "Unranked")}</span>
        </div>
        ${mmrText ? `<div class="mmr-sub mono">${escapeHtml(mmrText)}</div>` : ""}
      </div>
    `;
  } else if (state.accountId) {
    pill.innerHTML = `
      <div class="meta">
        <div class="name">Account #${state.accountId}</div>
        <div class="rank-line">Loading profile...</div>
      </div>
    `;
  } else {
    pill.innerHTML = `
      <div class="meta">
        <div class="name">Not Connected</div>
        <div class="rank-line" style="color:var(--text-2);">Select Steam account</div>
      </div>
    `;
  }
  renderRankPopover();
}

function renderRankPopover() {
  const el = document.getElementById("cmd-rank-popover");
  if (!el) return;
  const tiers = state.bootstrap?.rank_tiers || [];
  const curRank = state.sessionData?.profile?.rank;
  const curTier = curRank?.tier || 0;

  if (!tiers.length) {
    el.innerHTML = `<div class="muted" style="font-size:12px;">Rank progression loading...</div>`;
    return;
  }

  const fmtSrRange = (tier) => {
    const lo = (tier - 1) * 6.5;
    if (tier >= 11) return "65k+ SR";
    const hi = tier * 6.5;
    const f = (n) => (Number.isInteger(n) ? `${n}k` : `${n.toFixed(1)}k`);
    return `${lo === 0 ? "0" : f(lo)}–${f(hi)}`;
  };

  el.innerHTML = `
    <div class="between" style="margin-bottom:8px;">
      <div>
        <div class="kpi-label" style="color:var(--amber-bright);">Deadlock Rank Progression</div>
        <div class="muted" style="font-size:11px;margin-top:1px;">11 tiers · Subranks I–VI · 6,500 SR per tier</div>
      </div>
      ${
        curRank?.rating
          ? `<span class="pill ${curRank.is_estimated ? "pill-sapphire" : "pill-amber"}" style="font-size:10.5px;">${escapeHtml(fmtRankMmr(curRank, { short: true }))}</span>`
          : ""
      }
    </div>
    <div>
      ${tiers
        .map((t) => {
          const isCur = t.tier === curTier;
          const shortDesc = (t.description || "").replace(/^Tier \d+ of 11\s*·\s*/i, "");
          return `
            <div class="rank-pop-row ${isCur ? "current" : ""}">
              <span class="mono muted" style="font-size:10.5px;font-weight:700;">T${t.tier}</span>
              <div class="flex" style="gap:0;min-width:0;">
                <span class="rank-swatch" style="background:${escapeHtml(t.color || "#e6aa3e")};"></span>
                <strong style="color:${escapeHtml(t.color || "#e6aa3e")};white-space:nowrap;">${escapeHtml(t.name)}</strong>
              </div>
              <span class="mono muted" style="font-size:10.5px;">${fmtSrRange(t.tier)}</span>
              <div style="min-width:0;display:flex;align-items:center;justify-content:space-between;gap:6px;">
                <span class="muted" style="font-size:11px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;" title="${escapeHtml(shortDesc)}">${escapeHtml(shortDesc)}</span>
                ${isCur ? `<span class="pill pill-amber" style="padding:1px 6px;font-size:9.5px;">YOU</span>` : ""}
              </div>
            </div>
          `;
        })
        .join("")}
    </div>
    <div class="muted" style="font-size:10.5px;margin-top:8px;padding-top:7px;border-top:1px solid var(--border-subtle);display:flex;justify-content:space-between;">
      <span>Subranks I–V = 1,000 SR · VI = 1,500 SR</span>
      <span style="color:var(--amber);">Click Ranks for benchmarks →</span>
    </div>
  `;
}

async function switchTab(tab) {
  state.tab = tab;
  document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.tab === tab);
  });
  updateCommandCrumb(tab);

  if (!state.accountId && tab !== "settings") {
    renderOnboarding();
    return;
  }

  if (tab === "session") await loadSessionTab();
  else if (tab === "live") await loadLiveTab();
  else if (tab === "improve") await loadImproveTab();
  else if (tab === "meta") await loadMetaTab();
  else if (tab === "compare") await loadCompareTab();
  else if (tab === "leaderboard") await loadLeaderboardTab();
  else if (tab === "settings") await loadSettingsTab();
}

function startLivePoller() {
  if (state.liveTimer) clearInterval(state.liveTimer);
  const pollMs = Math.max(15, Number(state.bootstrap?.settings?.poll_interval_s || 22)) * 1000;
  const check = async () => {
    if (!state.accountId || state.liveLookupBusy) return;
    const activeTag = document.activeElement?.tagName;
    const userTyping = activeTag === "INPUT" || activeTag === "TEXTAREA";

    // If actively scouting a live Match # on the Live tab and Auto-Refresh is ON, refresh that live match silently!
    if (
      state.tab === "live" &&
      state.liveAutoRefresh &&
      state.liveData?.in_match &&
      state.liveData?.match_id &&
      (state.liveData?.detection_source === "match_id_broadcast" ||
        state.liveData?.detection_source === "sourcetv_direct")
    ) {
      try {
        const updated = await api.scoutLiveMatchId(Number(state.liveData.match_id), state.accountId);
        state.liveData = updated;
        state.liveFetchedAtMs = Date.now();
        updateLiveIndicators(Boolean(updated.in_match), `LIVE #${updated.match_id}`);
        if (state.tab === "live" && !userTyping) renderLiveTab();
      } catch {
        // silent background live-match poll error
      }
      return;
    }
    // Never overwrite a pinned/manual Match # lookup (or waiting-for-relay screen) with local_console!
    if (
      state.pinnedLiveMatchId ||
      state.liveData?.detection_source === "match_id_broadcast" ||
      state.liveData?.detection_source === "sourcetv_direct"
    ) {
      return;
    }
    try {
      const live = await api.getLiveScout(state.accountId);
      // Re-check in case user started a manual Match # lookup while getLiveScout was in flight
      if (state.liveLookupBusy || state.pinnedLiveMatchId) return;
      state.liveData = live;
      state.liveFetchedAtMs = Date.now();
      updateLiveIndicators(Boolean(live.in_match), live.match_id ? `LIVE #${live.match_id}` : "LIVE Match");
      const nowTag = document.activeElement?.tagName;
      if (state.tab === "live" && nowTag !== "INPUT" && nowTag !== "TEXTAREA") renderLiveTab();
    } catch {
      // silent background poll error
    }
  };
  check();
  state.liveTimer = setInterval(check, pollMs);

  if (state.liveClockTimer) clearInterval(state.liveClockTimer);
  state.liveClockTimer = setInterval(() => {
    if (state.tab !== "live" || !state.liveData?.in_match) return;
    const baseDur = Number(state.liveData.duration_s || 0);
    const deltaS = state.liveFetchedAtMs ? Math.max(0, Math.floor((Date.now() - state.liveFetchedAtMs) / 1000)) : 0;
    const liveDur = fmtDuration(baseDur + deltaS);
    const el1 = document.getElementById("live-clock-elapsed");
    if (el1) el1.textContent = liveDur;
    const el2 = document.getElementById("live-clock-pill");
    if (el2) el2.textContent = `LIVE · ${liveDur}`;
    const el3 = document.getElementById("live-updated-ago");
    if (el3) el3.textContent = deltaS < 3 ? "Updated just now" : `Updated ${deltaS}s ago`;
  }, 1000);
}

// -- Onboarding -----------------------------------------------------------

function renderOnboarding() {
  const root = document.getElementById("view-root");
  const localUsers = state.bootstrap?.local_steam_users || [];

  root.innerHTML = `
    <div class="setup-card">
      <h1 class="page-title">Connect Your Deadlock Account</h1>
      <p class="page-sub">Search by Steam persona name, SteamID64, SteamID3, or pick your local Steam login to start live scouting and session tracking.</p>

      ${
        localUsers.length
          ? `
          <div class="mt-16">
            <div class="kpi-label" style="margin-bottom:8px;">Detected Local Steam Accounts</div>
            <div class="search-results">
              ${localUsers
                .map(
                  (u) => `
                  <div class="search-item">
                    <div>
                      <strong>${escapeHtml(u.personaname)}</strong>
                      <div class="muted mono" style="font-size:11px;">ID3: ${u.account_id} · Steam64: ${u.steam_id64}</div>
                    </div>
                    <button class="btn btn-primary btn-sm" data-pick-account="${u.account_id}">Use Account</button>
                  </div>
                `
                )
                .join("")}
            </div>
          </div>`
          : ""
      }

      <div class="mt-16">
        <div class="kpi-label" style="margin-bottom:8px;">Search Any Steam Player</div>
        <div class="flex">
          <input id="onboard-search-input" class="input" style="flex:1" placeholder="Steam name, SteamID64 (7656119...), SteamID3, or profile URL" />
          <button id="onboard-search-btn" class="btn btn-primary">Search</button>
        </div>
        <div id="onboard-results" class="search-results"></div>
      </div>
    </div>
  `;

  root.querySelectorAll("[data-pick-account]").forEach((btn) => {
    btn.addEventListener("click", () => selectMainAccount(Number(btn.dataset.pickAccount)));
  });

  const doSearch = async () => {
    const q = document.getElementById("onboard-search-input").value.trim();
    if (!q) return;
    const box = document.getElementById("onboard-results");
    box.innerHTML = `<div class="muted">Searching Deadlock API...</div>`;
    try {
      const res = await api.searchPlayers(q);
      if (!res.results?.length) {
        box.innerHTML = `<div class="muted">No players found. Try pasting your exact SteamID64 or SteamID3.</div>`;
        return;
      }
      box.innerHTML = res.results
        .map(
          (p) => `
          <div class="search-item">
            <div class="flex">
              <img class="hero-icon" src="${escapeHtml(p.avatarmedium || p.avatar || "")}" alt="" />
              <div>
                <strong>${escapeHtml(p.personaname || `Player ${p.account_id}`)}</strong>
                <div class="muted mono" style="font-size:11px;">ID3: ${p.account_id} · ${p.matches_played_last_30d ?? 0} matches (30d)</div>
              </div>
            </div>
            <button class="btn btn-primary btn-sm" data-pick-account="${p.account_id}">Track</button>
          </div>
        `
        )
        .join("");
      box.querySelectorAll("[data-pick-account]").forEach((btn) => {
        btn.addEventListener("click", () => selectMainAccount(Number(btn.dataset.pickAccount)));
      });
    } catch (err) {
      box.innerHTML = `<div class="delta-neg">${escapeHtml(errMsg(err))}</div>`;
    }
  };

  document.getElementById("onboard-search-btn").addEventListener("click", doSearch);
  document.getElementById("onboard-search-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter") doSearch();
  });
}

async function selectMainAccount(accountId) {
  await api.updateSettings({ account_id: accountId });
  state.accountId = accountId;
  state.bootstrap = await api.bootstrap();
  state.sessionData = null;
  state.improveData = null;
  state.improveHeroId = null;
  toast(`Tracking account ${accountId}`, "good");
  await switchTab("session");
  startLivePoller();
}

// -- 1. Play Session Tab --------------------------------------------------

async function loadSessionTab({ forceRefetch = false } = {}) {
  const root = document.getElementById("view-root");
  root.innerHTML = renderSkeleton("Loading play-session telemetry...");
  try {
    state.sessionData = await api.getSession(state.accountId, state.sessionWindow, forceRefetch);
    renderSidebarStatus();
    renderSessionTab();
  } catch (err) {
    root.innerHTML = `<div class="card"><strong class="delta-neg">Failed to load session:</strong> ${escapeHtml(errMsg(err))}</div>`;
  }
}

function renderSessionTab() {
  const d = state.sessionData;
  if (!d) return;
  const s = d.session;
  const b = d.baseline;
  const del = d.deltas;

  const root = document.getElementById("view-root");
  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Play Session & Telemetry</h1>
        <div class="page-sub">Comparing active window (${s.matches} matches) against your 30-game personal baseline (${b.matches} matches).</div>
      </div>
      <div class="toolbar">
        <div class="segmented" id="window-seg">
          ${[
            ["session", "Session"],
            ["24h", "24h"],
            ["7d", "7d"],
            ["30d", "30d"],
            ["all", "All"],
          ]
            .map(([k, lbl]) => `<button class="${state.sessionWindow === k ? "active" : ""}" data-win="${k}">${lbl}</button>`)
            .join("")}
        </div>
        <button id="btn-reset-session" class="btn btn-sm">New Session</button>
        ${d.session_start_ts ? `<button id="btn-clear-reset" class="btn btn-ghost btn-sm">Auto Window</button>` : ""}
        <button id="btn-refresh-session" class="btn btn-primary btn-sm">Refresh</button>
      </div>
    </div>

    ${
      d.alerts?.length
        ? `<div class="alert-list">
            ${d.alerts
              .map((a) => `<div class="alert-banner ${escapeHtml(a.tone)}"><strong>${escapeHtml(a.title)}</strong><span>${escapeHtml(a.detail)}</span></div>`)
              .join("")}
          </div>`
        : ""
    }

    <div class="hero-banner">
      <div class="flex" style="gap:14px;">
        <img class="hero-banner-avatar" src="${escapeHtml(d.profile.avatar || "")}" alt="" />
        <div>
          <div class="flex" style="gap:8px;flex-wrap:wrap;">
            <span class="hero-banner-name">${escapeHtml(d.profile.personaname)}</span>
            <span class="pill ${d.profile.rank?.is_estimated ? "pill-sapphire" : "pill-amber"}" title="${escapeHtml(d.profile.rank?.description || "")}">
              ${d.profile.rank?.image_url ? `<img class="rank-icon" style="width:15px;height:15px;" src="${escapeHtml(d.profile.rank.image_url)}" alt="" />` : ""}
              ${escapeHtml(fmtRankMmr(d.profile.rank, { short: true }))}
            </span>
            ${s.streak_count ? `<span class="pill ${s.streak_type === "W" ? "pill-good" : "pill-danger"}">${s.streak_count}${s.streak_type} Streak</span>` : ""}
          </div>
          <div class="muted" style="font-size:12px;margin-top:4px;">
            ${d.profile.matches_played_last_30d || 0} matches in 30d · Baseline: <strong class="mono" style="color:var(--text-1);">${b.win_rate}% WR</strong> · <strong class="mono" style="color:var(--text-1);">${b.kda} KDA</strong> · <strong class="mono" style="color:var(--text-1);">${Math.round(b.avg_souls_per_min)}/m</strong>
          </div>
        </div>
      </div>
      <div style="display:flex;flex-direction:column;align-items:flex-end;gap:5px;">
        <span class="kpi-label">Recent 14-Game Form</span>
        <div class="form-strip" title="Recent form (newest left)">
          ${d.matches
            .slice(0, 14)
            .map((m) => `<span class="form-pip ${m.win ? "win" : "loss"}" title="${escapeHtml(m.hero_name)} — ${m.win ? "Win" : "Loss"} (${m.kills}/${m.deaths}/${m.assists})"></span>`)
            .join("")}
        </div>
      </div>
    </div>

    <div class="kpi-grid">
      <div class="kpi-card">
        <div class="kpi-label">Record & Streak</div>
        <div class="kpi-value">${s.wins}W – ${s.losses}L</div>
        <div class="kpi-sub">
          <span>${s.win_rate}% WR</span>
          ${s.streak_count ? `<span class="pill ${s.streak_type === "W" ? "pill-good" : "pill-danger"}">${s.streak_count}${s.streak_type}</span>` : ""}
        </div>
      </div>
      <div class="kpi-card">
        <div class="kpi-label">KDA Ratio</div>
        <div class="kpi-value">${s.kda}</div>
        <div class="kpi-sub">${s.avg_kills}/${s.avg_deaths}/${s.avg_assists} · vs base ${fmtDelta(del.kda)}</div>
      </div>
      <div class="kpi-card">
        <div class="kpi-label">Souls / Min</div>
        <div class="kpi-value">${Math.round(s.avg_souls_per_min)}</div>
        <div class="kpi-sub">Avg ${fmtSouls(s.avg_net_worth)} · vs base ${fmtDelta(del.souls_per_min)}</div>
      </div>
      <div class="kpi-card">
        <div class="kpi-label">Avg Deaths</div>
        <div class="kpi-value">${s.avg_deaths}</div>
        <div class="kpi-sub">vs baseline ${fmtDelta(del.deaths, { invert: true })}</div>
      </div>
      <div class="kpi-card">
        <div class="kpi-label">Last Hits / 10m</div>
        <div class="kpi-value">${s.avg_last_hits_per_10m}</div>
        <div class="kpi-sub">Denies/10m: ${s.avg_denies_per_10m} · ${fmtDelta(del.last_hits_per_10m)}</div>
      </div>
      <div class="kpi-card">
        <div class="kpi-label">${d.profile.rank?.is_estimated ? "Estimated Rating (MMR)" : "Current Rank & SR"}</div>
        <div class="kpi-value" style="font-size:17px;color:${escapeHtml(d.profile.rank?.color || "#e6a93c")}" title="${escapeHtml(d.profile.rank?.description || "")}">
          ${escapeHtml(d.profile.rank?.label || "Unranked")}
        </div>
        <div class="kpi-sub">
          ${d.profile.rank?.rating ? `<span class="pill ${d.profile.rank.is_estimated ? "pill-sapphire" : "pill-amber"} mono">${d.profile.rank.is_estimated ? "~" : ""}${Number(d.profile.rank.rating).toLocaleString()} ${d.profile.rank.is_estimated ? "MMR" : "SR"}</span>` : ""}
          <span>Delta: ${fmtDelta(s.ranked_delta_net)}</span>
        </div>
        ${d.profile.rank?.description ? `<div class="muted" style="font-size:11px;margin-top:4px;line-height:1.35;">${escapeHtml(d.profile.rank.description)}</div>` : ""}
      </div>
    </div>

    <div class="grid-asymmetric">
      <div class="card">
        <div class="card-header">
          <div>
            <h2 class="card-title">Recent Matches</h2>
            <div class="muted" style="font-size:11.5px;margin-top:2px;">Click any match for scoreboard, build, timeline & notes</div>
          </div>
          <div class="flex">
            <div class="form-strip" title="Recent form (newest left)">
              ${d.matches
                .slice(0, 14)
                .map((m) => `<span class="form-pip ${m.win ? "win" : "loss"}" title="${escapeHtml(m.hero_name)} — ${m.win ? "Win" : "Loss"} (${m.kills}/${m.deaths}/${m.assists})"></span>`)
                .join("")}
            </div>
          </div>
        </div>
        <div class="between sync-toolbar">
          <div class="muted" style="font-size:11.5px;flex:1;min-width:220px;">
            Missing a match you just played? Open your <strong>Match History</strong> inside Deadlock (caches it for Steam Auto-Ingest) or paste its <strong>Match #</strong> to sync now:
          </div>
          <div class="flex" style="gap:6px;">
            <input id="session-sync-match-input" class="input mono" style="width:155px;padding:6px 10px;font-size:12px;" placeholder="Match # (e.g. 1551...)" />
            <button id="btn-sync-match" class="btn btn-sm btn-primary">Sync Match</button>
            <button id="btn-scan-steam-session" class="btn btn-sm" title="Scan Steam HTTP cache for newly played matches">Scan Steam</button>
          </div>
        </div>
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr><th>Hero</th><th>Result</th><th>Grade</th><th>K / D / A</th><th>Souls/m</th><th>LH / Den</th><th>Dur</th><th>When</th></tr>
            </thead>
            <tbody>
              ${d.matches
                .map(
                  (m) => `
                  <tr class="clickable ${m.win ? "match-win" : "match-loss"}" data-match-id="${m.match_id}" style="${m.in_window ? "" : "opacity:0.58"}">
                    <td>
                      <div class="hero-cell">
                        <img class="hero-icon" src="${escapeHtml(m.hero_icon || "")}" alt="" />
                        <div>
                          <strong>${escapeHtml(m.hero_name)}</strong>
                          ${m.note?.note ? `<div class="muted" style="font-size:11px;">📝 ${escapeHtml(m.note.note.slice(0, 32))}</div>` : ""}
                        </div>
                      </div>
                    </td>
                    <td><span class="pill ${m.win ? "pill-good" : "pill-danger"}">${m.win ? "WIN" : "LOSS"}</span></td>
                    <td>${m.performance ? `<span class="pill pill-${escapeHtml(m.performance.tone)}" title="Performance Score ${m.performance.score}/100">${escapeHtml(m.performance.grade)} · ${m.performance.score}</span>` : "—"}</td>
                    <td class="mono">${m.kills}/${m.deaths}/${m.assists}</td>
                    <td class="mono">${Math.round(m.souls_per_min)}</td>
                    <td class="mono">${m.last_hits} / ${m.denies}</td>
                    <td class="mono">${fmtDuration(m.duration_s)}</td>
                    <td class="muted">${fmtTimeAgo(m.start_time)}</td>
                  </tr>
                `
                )
                .join("")}
            </tbody>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-header">
          <h2 class="card-title">Hero Breakdown</h2>
          <span class="muted" style="font-size:12px;">Click hero to benchmark</span>
        </div>
        <div class="table-wrap">
          <table class="data-table">
            <thead><tr><th>Hero</th><th>G</th><th>WR%</th><th>KDA</th><th>Souls/m</th></tr></thead>
            <tbody>
              ${d.hero_breakdown
                .slice(0, 12)
                .map(
                  (h) => `
                  <tr class="clickable" data-bench-hero="${h.hero_id}">
                    <td><div class="hero-cell"><img class="hero-icon" src="${escapeHtml(h.hero_icon || "")}" alt="" /><strong>${escapeHtml(h.hero_name)}</strong></div></td>
                    <td class="mono">${h.matches}</td>
                    <td class="mono" style="color:${h.win_rate >= 52 ? "var(--good)" : h.win_rate <= 46 ? "var(--danger)" : "var(--text-0)"}">${h.win_rate}%</td>
                    <td class="mono">${h.kda}</td>
                    <td class="mono">${Math.round(h.avg_souls_per_min)}</td>
                  </tr>
                `
                )
                .join("")}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  `;

  root.querySelectorAll("#window-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.sessionWindow = btn.dataset.win;
      loadSessionTab();
    });
  });

  document.getElementById("btn-reset-session")?.addEventListener("click", async () => {
    await api.resetSession();
    state.sessionWindow = "session";
    toast("New play session started!", "good");
    await loadSessionTab();
  });

  document.getElementById("btn-clear-reset")?.addEventListener("click", async () => {
    await api.clearSessionReset();
    toast("Switched back to automatic session window", "amber");
    await loadSessionTab();
  });

  document.getElementById("btn-refresh-session")?.addEventListener("click", async () => {
    try {
      const scan = await api.scanIngest();
      const uploaded = scan?.result?.ingested ?? 0;
      if (uploaded > 0) {
        toast(`Synced ${uploaded} new match salt(s) from Steam cache — refreshing...`, "good");
        await new Promise((r) => setTimeout(r, 2500));
      }
      state.bootstrap = await api.bootstrap();
    } catch {
      // continue to session refetch even if steam cache not present
    }
    loadSessionTab({ forceRefetch: true });
  });

  document.getElementById("btn-scan-steam-session")?.addEventListener("click", async () => {
    toast("Scanning Steam HTTP cache for recent matches...", "amber");
    try {
      const res = await api.scanIngest();
      const n = res?.result?.ingested ?? 0;
      const err = res?.result?.error;
      if (n > 0) {
        toast(`Uploaded ${n} new match(es) to Deadlock API — refreshing...`, "good");
        await new Promise((r) => setTimeout(r, 3000));
        state.bootstrap = await api.bootstrap();
        await loadSessionTab({ forceRefetch: true });
      } else if (err) {
        toast(`Steam scan error: ${err}`, "danger");
      } else {
        toast("No new cached matches found yet — view your Match History in Deadlock first, or paste a Match #.", "amber");
      }
    } catch (err) {
      toast(errMsg(err), "danger");
    }
  });

  const doSyncMatch = async () => {
    const clean = (document.getElementById("session-sync-match-input")?.value || "").replace(/\D/g, "");
    if (!clean) {
      toast("Enter a numeric Match # first", "warn");
      return;
    }
    toast(`Syncing Match #${clean}...`, "amber");
    try {
      const res = await api.syncMatch(state.accountId, Number(clean));
      if (res.found_self) {
        toast(`Match #${clean} synced to your Play Session!`, "good");
      } else {
        toast(`Match #${clean} fetched (your account wasn't listed in that match).`, "warn");
      }
      await loadSessionTab({ forceRefetch: false });
    } catch (err) {
      toast(`Could not sync Match #${clean}: ${errMsg(err)}`, "danger");
    }
  };
  document.getElementById("btn-sync-match")?.addEventListener("click", doSyncMatch);
  document.getElementById("session-sync-match-input")?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") doSyncMatch();
  });

  root.querySelectorAll("tr[data-match-id]").forEach((row) => {
    row.addEventListener("click", () => openMatchDrawer(Number(row.dataset.matchId)));
  });

  root.querySelectorAll("tr[data-bench-hero]").forEach((row) => {
    row.addEventListener("click", () => {
      state.improveHeroId = Number(row.dataset.benchHero);
      switchTab("improve");
    });
  });
}

// -- 2. Live Match Scouting Tab -------------------------------------------

async function loadLiveTab(overrideAccountId = null, forceRefresh = false) {
  const root = document.getElementById("view-root");
  const targetId = overrideAccountId || state.accountId;
  root.innerHTML = renderSkeleton("Checking Deadlock API and local console.log...");
  try {
    state.liveData = await api.getLiveScout(targetId, forceRefresh);
    if (!state.liveData.in_match) {
      const feat = await api.getFeaturedLive().catch(() => ({ matches: [] }));
      state.liveFeatured = feat.matches || [];
    }
    renderLiveTab();
  } catch (err) {
    root.innerHTML = `<div class="card"><strong class="delta-neg">Live scout error:</strong> ${escapeHtml(errMsg(err))}</div>`;
  }
}

function clearLiveRetry() {
  if (state.liveRetryTimer) {
    clearTimeout(state.liveRetryTimer);
    state.liveRetryTimer = null;
  }
}

async function loadLiveByMatchId(matchId, { attempt = 1 } = {}) {
  const clean = String(matchId || "").replace(/\D/g, "");
  if (!clean) {
    toast("Enter a valid numeric match number", "warn");
    return;
  }
  clearLiveRetry();
  const numId = Number(clean);
  state.liveMatchIdInput = clean;
  state.pinnedLiveMatchId = numId;
  state.liveLookupBusy = true;

  const root = document.getElementById("view-root");
  if (state.tab === "live" && attempt === 1) {
    root.innerHTML = renderSkeleton(`Connecting to Valve live broadcast for Match #${numId}...`);
  }
  try {
    const res = await api.scoutLiveMatchId(numId, state.accountId);
    state.liveLookupBusy = false;
    if (state.pinnedLiveMatchId !== numId) return;
    state.liveData = res;
    state.liveFetchedAtMs = Date.now();
    updateLiveIndicators(Boolean(state.liveData?.in_match), `LIVE #${numId}`);
    if (state.tab === "live") renderLiveTab();
  } catch (err) {
    state.liveLookupBusy = false;
    if (state.pinnedLiveMatchId !== numId) return;
    const msg = errMsg(err);
    const lower = msg.toLowerCase();
    const isWarmingUp =
      lower.includes("not started") ||
      lower.includes("not ready") ||
      lower.includes("429") ||
      lower.includes("503") ||
      lower.includes("404") ||
      lower.includes("202");

    const MAX_AUTO_RETRIES = 5;
    const willAutoRetry = isWarmingUp && attempt < MAX_AUTO_RETRIES;

    if (attempt === 1) {
      toast(
        willAutoRetry ? `Match #${numId}: checking Valve broadcast relay...` : msg,
        willAutoRetry ? "amber" : "danger"
      );
    }

    if (state.tab === "live") {
      root.innerHTML = `
        <div class="topbar">
          <div>
            <h1 class="page-title">Match #${numId}</h1>
            <div class="page-sub">${
              willAutoRetry
                ? `Waiting for Valve broadcast relay · Attempt ${attempt} of ${MAX_AUTO_RETRIES}`
                : isWarmingUp
                ? `Valve broadcast relay not streaming for this server`
                : "Live broadcast lookup"
            }</div>
          </div>
          <div class="toolbar">
            <button id="btn-back-live" class="btn btn-sm">Back to Local Scout</button>
            <button id="btn-retry-live" class="btn btn-sm">Retry Now</button>
            <button id="btn-try-postmatch" class="btn btn-primary btn-sm">Open Post-Match Analysis</button>
          </div>
        </div>
        <div class="card">
          <div class="alert-banner ${willAutoRetry ? "warn" : "danger"}">
            <strong>${
              willAutoRetry
                ? `Waiting for Valve Live Broadcast — Match #${numId}`
                : isWarmingUp
                ? `Valve SourceTV Broadcast Not Available for Match #${numId}`
                : `Could not connect to live broadcast for Match #${numId}`
            }</strong>
            <span>${escapeHtml(msg)}</span>
          </div>
          <p class="muted mt-12" style="margin-bottom:0;font-size:12.5px;line-height:1.55;">
            ${
              willAutoRetry
                ? `Valve's SourceTV broadcast has a ~2-minute delay at match start (and some non-Watch-tab Valve servers do not publish a live stream at all). <strong>Auto-retrying in 15 seconds</strong> (${attempt}/${MAX_AUTO_RETRIES})...`
                : isWarmingUp
                ? `Valve's Steam CDN is returning <code>Broadcast has not started yet</code> for this match server. Valve only publishes live SourceTV streams for Watch-tab matches and select regional servers.<br/>• Click <strong>Back to Local Scout</strong> and run <code class="mono">F7 → status</code> in-game to scout lobby ranks &amp; threats right now.<br/>• Once this match finishes, click <strong>Open Post-Match Analysis</strong> above for the full breakdown &amp; Match Coach.`
                : `If the match just started (first ~2 minutes), Valve's broadcast relay may still be spinning up — click <strong>Retry Now</strong> in a moment. If the match already ended, click <strong>Open Post-Match Analysis</strong> above.`
            }
          </p>
        </div>
      `;
      document.getElementById("btn-back-live")?.addEventListener("click", () => {
        clearLiveRetry();
        state.pinnedLiveMatchId = null;
        state.liveMatchIdInput = "";
        loadLiveTab(state.accountId, true);
      });
      document.getElementById("btn-retry-live")?.addEventListener("click", () => loadLiveByMatchId(numId, { attempt: 1 }));
      document.getElementById("btn-try-postmatch")?.addEventListener("click", () => {
        clearLiveRetry();
        openMatchDrawer(numId);
      });
    }

    if (willAutoRetry) {
      state.liveRetryTimer = setTimeout(() => {
        if (state.pinnedLiveMatchId === numId && state.tab === "live") {
          loadLiveByMatchId(numId, { attempt: attempt + 1 });
        }
      }, 15000);
    }
  }
}

function renderMatchNumberBar() {
  return `
    <div class="card" style="margin-bottom:16px;">
      <div class="between" style="flex-wrap:wrap;gap:10px;">
        <div>
          <div class="kpi-label">Scout Any Match by Match Number (Works at Any Rank)</div>
          <div class="muted" style="font-size:12px;margin-top:2px;">Find your match number in the bottom-right corner of Deadlock's ESC / Scoreboard screen.</div>
        </div>
        <div class="flex" style="flex:1;min-width:290px;max-width:480px;">
          <input id="live-match-id-input" class="input mono" style="flex:1;" value="${escapeHtml(state.liveMatchIdInput || "")}" placeholder="Match Number (e.g. 155094548)" />
          <button id="btn-scout-match-id" class="btn btn-primary btn-sm">Scout Live</button>
          <button id="btn-post-match-id" class="btn btn-sm" title="View post-match scoreboard if game already ended">Post-Match</button>
        </div>
      </div>
    </div>
  `;
}

function bindMatchNumberBar() {
  const triggerLive = () => {
    const val = document.getElementById("live-match-id-input")?.value.trim();
    if (val) loadLiveByMatchId(val);
  };
  document.getElementById("btn-scout-match-id")?.addEventListener("click", triggerLive);
  document.getElementById("live-match-id-input")?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") triggerLive();
  });
  document.getElementById("btn-post-match-id")?.addEventListener("click", () => {
    const clean = (document.getElementById("live-match-id-input")?.value || "").replace(/\D/g, "");
    if (!clean) {
      toast("Enter a match number first", "warn");
      return;
    }
    state.liveMatchIdInput = clean;
    openMatchDrawer(Number(clean));
  });
}

function renderServerBotsNote(serverBots) {
  if (!serverBots || !serverBots.length) return "";
  return `
    <div class="alert-list mt-12">
      <div class="alert-banner warn">
        <strong>Bots in server status (${serverBots.length})</strong>
        <span>${serverBots
          .map((b) => `<strong style="color:var(--warn)">${escapeHtml(b.name)}</strong> (slot ${b.slot} — ${escapeHtml(b.role)})`)
          .join(" · ")}</span>
      </div>
    </div>
  `;
}

function computeTeamSummaryFromPlayers(players, { team, name, isAlly }) {
  const humans = players.filter((p) => !p.is_bot && !p.is_unmatched);
  const ratings = humans.map((p) => p.rank?.rating || 0).filter((r) => r > 0);
  const avgMmr = ratings.length ? Math.round(ratings.reduce((a, b) => a + b, 0) / ratings.length) : 0;
  const ranked = humans.map((p) => p.rank?.badge || 0).filter((b) => b > 0);
  const avgBadge = ranked.length ? Math.round(ranked.reduce((a, b) => a + b, 0) / ranked.length) : 0;
  const anyOfficial = humans.some((p) => p.rank?.badge > 0 && !p.rank?.is_estimated);
  const rankMap = Object.fromEntries((state.bootstrap?.rank_tiers || []).map((t) => [t.tier, t]));
  const avgTier = Math.floor(avgBadge / 10);
  const avgSub = avgBadge % 10;
  const romans = ["", "I", "II", "III", "IV", "V", "VI"];
  const avgRank = avgBadge
    ? {
        badge: avgBadge,
        rating: avgMmr || null,
        is_estimated: !anyOfficial,
        label: `${anyOfficial ? "" : "~"}${rankMap[avgTier]?.name || `Tier ${avgTier}`} ${romans[avgSub] || ""}`.trim(),
        color: rankMap[avgTier]?.color || "#eab044",
      }
    : { badge: 0, rating: null, is_estimated: false, label: "Unranked", color: "#7b849b" };

  const wrs = humans.filter((p) => (p.overall?.matches_played || 0) >= 5).map((p) => p.overall.win_rate);
  const avgWr = wrs.length ? Math.round((wrs.reduce((a, b) => a + b, 0) / wrs.length) * 10) / 10 : 50.0;

  const sorted = [...players].sort((a, b) => {
    if (a.is_self !== b.is_self) return a.is_self ? -1 : 1;
    if (Boolean(a.is_bot) !== Boolean(b.is_bot)) return a.is_bot ? 1 : -1;
    return (b.threat_score || 0) - (a.threat_score || 0);
  });

  return {
    team,
    name,
    is_ally: isAlly,
    net_worth: 0,
    avg_rank: avgRank,
    avg_win_rate: avgWr,
    players: sorted,
  };
}

function buildInteractiveTeams(allPlayers) {
  const allies = [];
  const others = [];
  for (const p of allPlayers || []) {
    if (p.is_self || state.manualAllyIds.has(p.account_id)) {
      allies.push(p);
    } else {
      others.push(p);
    }
  }
  const hasPickedAllies = allies.length > 1;
  const allyTeam = computeTeamSummaryFromPlayers(allies, {
    team: 0,
    name: "Your Team",
    isAlly: true,
  });
  const enemyTeam = computeTeamSummaryFromPlayers(others, {
    team: 1,
    name: hasPickedAllies ? "Enemy Team" : "Lobby Players (Click ← Ally on teammates)",
    isAlly: false,
  });
  const enemyHumans = others.filter((p) => !p.is_bot && !p.is_unmatched);
  const top = enemyHumans.reduce(
    (best, cur) => (!best || (cur.threat_score || 0) > (best.threat_score || 0) ? cur : best),
    null
  );
  const topThreat = top
    ? {
        personaname: top.personaname,
        hero_name: top.hero_name,
        threat_score: top.threat_score,
        win_rate: top.overall?.win_rate ?? 50,
      }
    : null;
  return { allyTeam, enemyTeam, topThreat, hasPickedAllies };
}

function renderScoutPlayerRow(p, { allowTeamToggle = false, inAllyColumn = false, topThreatName = null } = {}) {
  const ls = p.live_stats;
  const isBot = Boolean(p.is_bot);
  const isUnmatched = Boolean(p.is_unmatched);
  const isTopThreat = Boolean(topThreatName && !inAllyColumn && p.personaname === topThreatName);
  const heroKnown = p.hero_known !== false;
  const primaryImg = isBot || isUnmatched ? "" : heroKnown ? p.hero_icon || p.avatar || "" : p.avatar || "";
  const toggleBtn =
    allowTeamToggle && !p.is_self
      ? `<button class="btn btn-sm ${inAllyColumn ? "btn-ghost" : ""}" data-toggle-ally="${p.account_id}" title="${inAllyColumn ? "Move to Enemies" : "Mark as your teammate"}">${inAllyColumn ? "Enemy →" : "← Ally"}</button>`
      : "";
  const liveItems = ls?.items || [];
  const maxHp = Number(ls?.max_hp || 0);
  const hp = Number(ls?.hp || 0);
  const hpPct = maxHp > 0 ? Math.max(0, Math.min(100, Math.round((hp / maxHp) * 100))) : 0;
  const hpColor = !ls?.alive ? "var(--danger)" : hpPct > 55 ? "var(--good)" : hpPct > 25 ? "var(--amber)" : "var(--danger)";

  return `
    <div class="scout-card-wrap ${p.is_self ? "self" : ""} ${isTopThreat ? "threat" : ""}">
      <div class="scout-row-inner">
        <img class="hero-icon" style="width:34px;height:34px;" src="${escapeHtml(primaryImg)}" alt="" />
        <div style="min-width:0;">
          <div class="flex" style="gap:5px;flex-wrap:wrap;">
            <strong style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${escapeHtml(p.personaname)}</strong>
            ${p.is_self ? `<span class="pill pill-amber" style="padding:1.5px 6px;font-size:10px;">YOU</span>` : ""}
            ${isTopThreat ? `<span class="pill pill-danger" style="padding:1.5px 6px;font-size:10px;" title="Highest Threat Score on enemy team">TOP THREAT</span>` : ""}
            ${isBot ? `<span class="pill pill-warn" style="padding:1.5px 6px;font-size:10px;">BOT</span>` : ""}
            ${ls?.level ? `<span class="pill pill-muted mono" style="padding:1.5px 6px;font-size:10px;">Lv ${ls.level}</span>` : ""}
            ${ls && !ls.alive ? `<span class="pill pill-danger" style="padding:1.5px 6px;font-size:10px;">DEAD</span>` : ""}
            ${ls?.has_rejuv ? `<span class="pill pill-good" style="padding:1.5px 6px;font-size:10px;">REJUV</span>` : ""}
            ${ls?.kill_streak >= 3 ? `<span class="pill pill-amber" style="padding:1.5px 6px;font-size:10px;">🔥 ${ls.kill_streak}</span>` : ""}
          </div>
          <div class="muted" style="font-size:11.5px;">
            ${isUnmatched ? `Steam name not in API index yet` : heroKnown ? escapeHtml(p.hero_name || "—") : `<span title="In-game status does not report current-match hero picks">In-match hero hidden</span>`} ·
            <span style="color:${escapeHtml(p.rank.color)};font-weight:600;" title="${escapeHtml(p.rank.description || "")}">${escapeHtml(fmtRankMmr(p.rank, { short: true }))}</span>
          </div>
          ${
            ls && maxHp > 0
              ? `<div class="live-hp-wrap" title="Live HP: ${hp.toLocaleString()} / ${maxHp.toLocaleString()}">
                   <div class="live-hp-track"><div class="live-hp-fill" style="width:${ls.alive ? hpPct : 0}%;background:${hpColor};"></div></div>
                   <span class="mono muted" style="font-size:10px;">${ls.alive ? `${hp.toLocaleString()}/${maxHp.toLocaleString()} HP` : "Respawning"}</span>
                 </div>`
              : `<div class="scout-tags">
                   ${(p.tags || []).map((t) => `<span class="pill pill-${escapeHtml(t.tone)}">${escapeHtml(t.label)}</span>`).join("")}
                 </div>`
          }
        </div>
        <div style="font-size:12px;">
          ${
            isBot
              ? `<div class="kpi-label" style="font-size:10px;">Type</div><div class="muted">AI Controlled</div>`
              : isUnmatched
              ? `<div class="kpi-label" style="font-size:10px;">Stats</div><div class="muted">Use Match # above</div>`
              : ls
              ? `<div class="flex" style="gap:5px;margin-bottom:2px;">
                   <span class="kpi-label" style="font-size:10px;color:var(--good);">Live Now</span>
                   ${
                     ls.performance
                       ? `<button class="pill pill-${escapeHtml(ls.performance.tone)}" style="padding:1px 7px;font-size:10px;cursor:pointer;" data-live-breakdown="${p.account_id}" title="Click for Live Score & Souls Breakdown">${escapeHtml(ls.performance.grade)} · ${ls.performance.score}</button>`
                       : ""
                   }
                 </div>
                 <div class="mono"><strong>${ls.kills}/${ls.deaths}/${ls.assists}</strong> · ${fmtSouls(ls.net_worth)}</div>
                 <div class="muted mono" style="font-size:10.5px;">Dmg ${fmtSouls(ls.hero_damage)} · Obj ${fmtSouls(ls.obj_damage || 0)} · CS ${ls.last_hits || 0}/${ls.denies || 0}</div>`
              : `<div class="kpi-label" style="font-size:10px;">${heroKnown ? "Hero Mastery" : "Most Played (60d)"}</div>
                 ${
                   p.current_hero
                     ? `<div class="flex" style="gap:5px;">
                          ${!heroKnown && p.current_hero.hero_icon ? `<img class="item-icon" style="width:18px;height:18px;" src="${escapeHtml(p.current_hero.hero_icon)}" alt="" />` : ""}
                          <div class="mono"><strong>${!heroKnown ? `${escapeHtml(p.current_hero.hero_name)} · ` : ""}${p.current_hero.win_rate}%</strong> (${p.current_hero.matches_played}g)</div>
                        </div>
                        <div class="muted mono" style="font-size:11px;">KDA ${p.current_hero.kda}</div>`
                     : `<div class="muted">No recent games</div>`
                 }`
          }
        </div>
        <div style="font-size:12px;">
          ${
            isBot || isUnmatched
              ? `<div class="muted">—</div>`
              : `<div class="kpi-label" style="font-size:10px;">Overall (60d)</div>
                 <div class="mono"><strong>${p.overall.win_rate}%</strong> · ${p.overall.kda} KDA</div>
                 <div class="muted mono" style="font-size:11px;">${Math.round(p.overall.networth_per_min)}/m · ${p.overall.deaths_per_match}D</div>`
          }
        </div>
        <div class="flex" style="gap:5px;justify-content:flex-end;">
          ${toggleBtn}
          ${
            isBot
              ? `<span class="pill pill-muted">Slot ${p.slot ?? "?"}</span>`
              : isUnmatched
              ? `<span class="pill pill-muted">Renamed</span>`
              : !p.is_self
              ? `<button class="btn btn-sm" data-compare-id="${p.account_id}" title="Head-to-head comparison">Vs</button>`
              : `<span class="pill pill-muted">Threat ${p.threat_score}</span>`
          }
        </div>
      </div>
      ${
        ls
          ? `<div class="scout-live-footer">
               <div class="live-items-bar">
                 ${
                   liveItems.length
                     ? liveItems
                         .map(
                           (it) =>
                             `<img class="live-item-icon slot-${escapeHtml(it.slot || "weapon")}" src="${escapeHtml(it.image || "")}" title="${escapeHtml(it.name || "Item")}${it.tier ? ` (Tier ${escapeHtml(it.tier)} · ${escapeHtml(it.slot || "")})` : ""}" alt="" />`
                         )
                         .join("")
                     : `<span class="muted" style="font-size:11px;">No upgrades equipped yet</span>`
                 }
               </div>
               <div class="muted mono" style="font-size:10.5px;white-space:nowrap;">
                 ${liveItems.length} items${ls.healing ? ` · Heal ${fmtSouls(ls.healing)}` : ""}${ls.unspent_souls ? ` · Bag ${fmtSouls(ls.unspent_souls)}` : ""}
               </div>
             </div>`
          : ""
      }
    </div>
  `;
}

function renderTeamColumn(team, { allowTeamToggle = false, isSpectating = false, topThreatName = null } = {}) {
  if (!team) return "";
  const isAmber = team.team === 0;
  const nwLine = team.net_worth > 0 ? ` · Team Souls: <strong class="mono">${fmtSouls(team.net_worth)}</strong>` : "";
  const suffix = allowTeamToggle || isSpectating ? "" : team.is_ally ? " (Your Team)" : " (Enemies)";
  return `
    <div class="card team-card ${isAmber ? "amber" : "sapphire"}" style="padding:13px 15px;">
      <div class="card-header" style="margin-bottom:10px;">
        <div>
          <h2 class="card-title" style="color:${isAmber ? "var(--amber)" : "var(--sapphire)"}">
            ${escapeHtml(team.name)}${suffix}
          </h2>
          <div class="muted" style="font-size:11.5px;margin-top:2px;">
            Avg Rating: <strong style="color:${escapeHtml(team.avg_rank?.color || "#eab044")}">${escapeHtml(fmtRankMmr(team.avg_rank, { short: true }))}</strong>
            · Avg WR: <strong>${team.avg_win_rate}%</strong>${nwLine}
          </div>
        </div>
        <span class="pill ${isAmber ? "pill-amber" : "pill-sapphire"}">${(team.players || []).length} players</span>
      </div>
      ${(team.players || [])
        .map((p) => renderScoutPlayerRow(p, { allowTeamToggle, inAllyColumn: Boolean(team.is_ally), topThreatName }))
        .join("")}
    </div>
  `;
}

function renderInteractiveLobbySplit(allPlayers, serverBots) {
  const { allyTeam, enemyTeam, topThreat, hasPickedAllies } = buildInteractiveTeams(allPlayers);
  return `
    <div class="alert-list mt-12">
      <div class="alert-banner ${hasPickedAllies ? "good" : "warn"}">
        <strong>${hasPickedAllies ? `Teams Assigned (${allyTeam.players.length} vs ${enemyTeam.players.length})` : "Source 2 status does not expose teams or current-match hero picks"}</strong>
        <span>Click <strong>← Ally</strong> on your 5 teammates to calculate exact Team Avg Rank & Top Threat. Each row shows their <strong>Steam avatar</strong> and <strong>Most Played (60d)</strong> hero (not their current match pick) — enter your <strong>Match Number</strong> above for exact live heroes, teams & K/D/A.</span>
      </div>
    </div>
    ${renderServerBotsNote(serverBots)}
    ${
      topThreat && hasPickedAllies
        ? `<div class="alert-list">
            <div class="alert-banner danger">
              <strong>Top Enemy Threat: ${escapeHtml(topThreat.personaname)} (${escapeHtml(topThreat.hero_name)})</strong>
              <span>Threat score ${topThreat.threat_score}/100 · ${topThreat.win_rate}% recent win rate.</span>
            </div>
          </div>`
        : ""
    }
    <div class="teams-grid mt-12">
      ${renderTeamColumn(allyTeam, { allowTeamToggle: true })}
      ${renderTeamColumn(enemyTeam, { allowTeamToggle: true })}
    </div>
  `;
}

function renderQuickScoutCard() {
  const res = state.customScoutPlayers;
  const players = res?.players || [];
  return `
    <div class="card mt-16">
      <div class="card-header">
        <div>
          <h2 class="card-title">Quick Lobby Scout (Any Rank)</h2>
          <div class="muted" style="font-size:12px;margin-top:2px;">Paste in-game <code>F7 → status</code> console output, SteamIDs, or comma-separated player names to scout the lobby side by side.</div>
        </div>
      </div>
      <textarea id="quick-scout-input" class="textarea" rows="3" style="width:100%;" placeholder="Paste F7 'status' output or player names (e.g. PlayerOne, PlayerTwo, [U:1:123456])..."></textarea>
      <div class="flex mt-12">
        <button id="btn-quick-scout" class="btn btn-primary btn-sm">Scout Players</button>
        ${res ? `<button id="btn-clear-scout" class="btn btn-ghost btn-sm">Clear</button>` : ""}
      </div>
      ${
        res
          ? players.length
            ? renderInteractiveLobbySplit(players, res.server_bots)
            : `<div class="muted mt-12">No matching players could be resolved from that input.</div>`
          : ""
      }
    </div>
  `;
}

function bindQuickScoutEvents(root) {
  document.getElementById("btn-quick-scout")?.addEventListener("click", async () => {
    const text = document.getElementById("quick-scout-input")?.value.trim();
    if (!text) return;
    toast("Scouting lobby players...", "amber");
    try {
      const res = await api.scoutLobbyText(state.accountId, text);
      state.customScoutPlayers = res;
      state.manualAllyIds = new Set(state.accountId ? [state.accountId] : []);
      renderLiveTab();
    } catch (err) {
      toast(errMsg(err), "danger");
    }
  });
  document.getElementById("btn-clear-scout")?.addEventListener("click", () => {
    state.customScoutPlayers = null;
    state.manualAllyIds = new Set(state.accountId ? [state.accountId] : []);
    renderLiveTab();
  });
  root.querySelectorAll("[data-toggle-ally]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = Number(btn.dataset.toggleAlly);
      if (state.manualAllyIds.has(id)) state.manualAllyIds.delete(id);
      else state.manualAllyIds.add(id);
      renderLiveTab();
    });
  });
  root.querySelectorAll("[data-compare-id]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.compareMode = "player";
      state.compareAccountB = Number(btn.dataset.compareId);
      switchTab("compare");
    });
  });
}

function parseCompactStatInput(raw) {
  const s = String(raw || "")
    .trim()
    .replace(/,/g, "")
    .toLowerCase();
  if (!s) return 0;
  if (s.endsWith("k")) {
    const n = parseFloat(s.slice(0, -1));
    return Number.isFinite(n) ? Math.round(n * 1000) : 0;
  }
  const n = parseFloat(s);
  return Number.isFinite(n) ? Math.round(n) : 0;
}

function renderLocalScoreCoachTab() {
  const f = state.liveCheckInForm;
  const res = state.liveCheckInResult;
  const perf = res?.performance;
  const comps = perf?.components || [];
  const hist = state.liveCheckInHistory || [];

  const renderCheckInAnalysis = () => {
    if (!res || !perf) {
      return `
        <div class="card mt-12">
          <div class="alert-banner warn" style="margin:0;">
            <strong>Ready for Live Score &amp; Real-Time Coach (Works on 100% of Matches)</strong>
            <span>Enter your current TAB stats above (takes ~3 seconds during a death timer) or paste a <strong>TAB scoreboard screenshot (Ctrl+V)</strong> to get your exact <strong>0–100 score</strong>, category audit, and real-time coaching tips.</span>
          </div>
        </div>
      `;
    }

    const mins = Math.max(1, Number(res.minutes || 1));
    const phase =
      mins < 10
        ? { label: "Early Laning (0–10m)", tone: "pill-sapphire" }
        : mins < 22
        ? { label: "Mid-Game Skirmishes (10–22m)", tone: "pill-amber" }
        : { label: "Late Game & Mid-Boss (22m+)", tone: "pill-danger" };

    const curScore = Number(perf.score ?? 50);
    const nextThreshold =
      curScore < 55
        ? { grade: "C+", pts: 55 }
        : curScore < 60
        ? { grade: "B", pts: 60 }
        : curScore < 72
        ? { grade: "A", pts: 72 }
        : curScore < 82
        ? { grade: "S", pts: 82 }
        : { grade: "S+", pts: 90 };
    const ptsNeeded = Math.max(0, nextThreshold.pts - curScore);

    const actions = [];
    const strengths = [];

    if ((res.unspent_souls || 0) >= 2800) {
      const spike = res.unspent_souls >= 6400 ? "a Tier 4 (6,400) powerspike" : res.unspent_souls >= 3200 ? "a Tier 3 (3,200) item" : "a 1,600+ upgrade";
      actions.push({
        tone: res.unspent_souls >= 4500 ? "danger" : "warn",
        tag: "IMMEDIATE SHOP",
        title: `Spend ${fmtSouls(res.unspent_souls)} unspent souls before your next fight`,
        metric: `Bag: ${res.unspent_souls.toLocaleString()}`,
        advice: `You're holding enough for ${spike}. Hit a lane shop before contesting the next fight so you don't fight down an item slot.`,
      });
    }
    const deathsPer10 = (res.deaths / mins) * 10;
    if (res.deaths >= 4 && deathsPer10 >= 2.2) {
      actions.push({
        tone: deathsPer10 >= 3.0 ? "danger" : "warn",
        tag: "SURVIVABILITY",
        title: `Cut deaths (${res.deaths} in ${Math.round(mins)}m · ${deathsPer10.toFixed(1)}/10m)`,
        metric: `Target: ≤ 5 total deaths`,
        advice: "Play one stamina bar safer and slot a defensive Barrier, Bullet/Spirit Armor, or Debuff Remover before taking another mid skirmish.",
      });
    } else if (res.deaths <= 3 && mins >= 10) {
      strengths.push(`Low deaths (${res.deaths}D)`);
    }
    if (res.souls_per_min < 980) {
      actions.push({
        tone: "warn",
        tag: "ECONOMY PACE",
        title: `Raise farm pace (${Math.round(res.souls_per_min)}/m vs 1,050+/m target)`,
        metric: `${fmtSouls(res.souls)} at ${res.minutes}m`,
        advice:
          mins < 10
            ? "Focus on securing every lane trooper orb and denying enemy orbs — avoid roaming before waves are pushed."
            : "Catch unattended sidelane waves and clear nearby neutral camps / Sinner's Sacrifice between fights.",
      });
    } else if (res.souls_per_min >= 1100) {
      strengths.push(`Strong economy (${Math.round(res.souls_per_min)}/m)`);
    }
    if (res.obj_damage > 0 && res.obj_damage_per_min < 160 && mins >= 7) {
      actions.push({
        tone: "amber",
        tag: "OBJECTIVES",
        title: `Push objective damage (${Math.round(res.obj_damage_per_min)}/m vs 180+/m baseline)`,
        metric: `Total Obj: ${fmtSouls(res.obj_damage)}`,
        advice: "Convert picks and pushed lanes into Guardian/Walker chip damage before backing to shop.",
      });
    } else if (res.obj_damage_per_min >= 220) {
      strengths.push(`High Obj Pressure (${Math.round(res.obj_damage_per_min)}/m)`);
    }
    if (res.hero_damage > 0 && res.damage_per_min < 760 && mins >= 8) {
      actions.push({
        tone: "amber",
        tag: "FIGHT IMPACT",
        title: `Increase hero damage (${Math.round(res.damage_per_min)}/m vs 820/m baseline)`,
        metric: `Hero Dmg: ${fmtSouls(res.hero_damage)}`,
        advice: "Rotate to Soul Urn deliveries and Walker fights, or buy your next core Weapon/Spirit damage upgrade.",
      });
    } else if (res.damage_per_min >= 950) {
      strengths.push(`High Hero Dmg (${Math.round(res.damage_per_min)}/m)`);
    }
    if (!actions.length) {
      actions.push({
        tone: "good",
        tag: "ON PACE",
        title: `Great live pace (${perf.grade} · ${curScore}/100)`,
        metric: `${Math.round(res.souls_per_min)}/m Souls · ${res.kda} KDA`,
        advice: "Protect your lead: spend souls before Mid-Boss fights, avoid solo overextensions, and convert every pick into Walkers/Shrines.",
      });
    }

    const basePts = perf.base ?? 48;
    const missingTo100 = perf.missing_to_100 ?? Math.max(0, 100 - curScore);
    const totalGained = Number(perf.total_gained ?? 0).toFixed(1);
    const totalPenalties = Number(perf.total_penalties ?? 0).toFixed(1);

    return `
      <div class="grid-asymmetric mt-12">
        <div class="card">
          <div class="card-header" style="margin-bottom:10px;">
            <div class="flex" style="gap:12px;">
              ${renderReadinessRing(curScore)}
              <div>
                <div class="flex" style="gap:6px;flex-wrap:wrap;">
                  <h3 class="card-title" style="font-size:14px;">Real-Time Live Coach</h3>
                  <span class="pill ${phase.tone}">${phase.label}</span>
                  <span class="pill pill-${escapeHtml(perf.tone)}">${escapeHtml(perf.grade)} · ${curScore}/100</span>
                </div>
                <div class="muted" style="font-size:12px;margin-top:3px;">
                  <span class="mono">${res.kills}/${res.deaths}/${res.assists} (${res.kda} KDA)</span> · ${Math.round(res.souls_per_min)}/m Souls
                  ${ptsNeeded > 0 ? ` · <strong style="color:var(--amber-bright);">+${ptsNeeded} pts to reach ${nextThreshold.grade}</strong>` : ` · <strong style="color:var(--good);">S+ Pace!</strong>`}
                </div>
              </div>
            </div>
          </div>
          <div style="display:flex;flex-direction:column;gap:8px;">
            ${actions
              .map(
                (a) => `
                <div class="live-coach-action ${a.tone}">
                  <div class="between" style="flex-wrap:wrap;gap:6px;">
                    <div class="flex" style="gap:6px;">
                      <span class="pill pill-${a.tone === "good" ? "good" : a.tone === "danger" ? "danger" : a.tone === "warn" ? "warn" : "amber"}" style="padding:1px 7px;font-size:9.5px;">${escapeHtml(a.tag)}</span>
                      <strong style="font-size:12.5px;">${escapeHtml(a.title)}</strong>
                    </div>
                    <span class="muted mono" style="font-size:11px;">${escapeHtml(a.metric)}</span>
                  </div>
                  <div class="muted" style="font-size:12px;line-height:1.4;">${escapeHtml(a.advice)}</div>
                </div>
              `
              )
              .join("")}
          </div>
          ${
            strengths.length
              ? `<div class="flex mt-12" style="flex-wrap:wrap;gap:6px;">
                   <span class="kpi-label">Working Well:</span>
                   ${strengths.map((s) => `<span class="pill pill-good">${escapeHtml(s)}</span>`).join("")}
                 </div>`
              : ""
          }
        </div>

        <div class="card">
          <div class="card-header">
            <div>
              <h3 class="card-title">Where Your ${curScore}/100 Came From</h3>
              <div class="muted mono" style="font-size:11px;margin-top:2px;">${basePts} base + ${totalGained} gains − ${totalPenalties} pen = ${curScore} (${missingTo100} to 100)</div>
            </div>
          </div>
          ${comps
            .map((c) => {
              const sign = c.delta > 0 ? "+" : "";
              const col = c.delta > 0 ? "var(--good)" : c.delta < 0 ? "var(--danger)" : "var(--text-2)";
              const barCol = c.pct >= 62 ? "var(--good)" : c.pct >= 42 ? "var(--amber)" : "var(--danger)";
              return `
                <div class="pm-score-row" title="${escapeHtml(c.why || "")}">
                  <div>
                    <strong>${escapeHtml(c.label)}</strong>
                    <div class="muted mono" style="font-size:10.5px;">${escapeHtml(c.value)}${c.missed > 0 ? ` · −${Number(c.missed).toFixed(1)} missed` : ""}</div>
                  </div>
                  <div class="pm-mini-track">
                    <div class="pm-mini-fill" style="width:${Math.max(5, Math.min(100, c.pct || 0))}%;background:${barCol};"></div>
                  </div>
                  <div class="mono" style="text-align:right;font-weight:700;color:${col};">${sign}${Number(c.delta).toFixed(1)}</div>
                </div>
              `;
            })
            .join("")}
        </div>
      </div>

      ${
        hist.length > 1
          ? `<div class="card mt-12">
               <div class="card-header">
                 <h3 class="card-title">Live Match Progression (${hist.length} check-ins)</h3>
                 <button id="btn-checkin-clear-hist" class="btn btn-ghost btn-sm">Clear Timeline</button>
               </div>
               <div class="flex" style="flex-wrap:wrap;gap:8px;">
                 ${hist
                   .map((h, i) => {
                     const prev = i > 0 ? hist[i - 1].performance?.score : null;
                     const diff = prev != null ? h.performance.score - prev : null;
                     const diffTxt = diff != null && diff !== 0 ? ` (${diff > 0 ? "+" : ""}${diff})` : "";
                     return `<span class="pill pill-${escapeHtml(h.performance.tone)} mono">${h.minutes}m · ${escapeHtml(h.performance.grade)} ${h.performance.score}${diffTxt} · ${h.kills}/${h.deaths}/${h.assists} · ${fmtSouls(h.souls)}</span>`;
                   })
                   .join(`<span class="muted">→</span>`)}
               </div>
             </div>`
          : ""
      }
    `;
  };

  return `
    <div class="card">
      <div class="card-header" style="margin-bottom:10px;">
        <div>
          <h3 class="card-title">Live Score Check-In &amp; TAB Screenshot Reader (100% VAC-Safe)</h3>
          <div class="muted" style="font-size:12px;margin-top:2px;">Works on every match at any rank — even when Valve's SourceTV broadcast is offline. Supports <code class="mono">k</code> shorthand (e.g. <code class="mono">18.5k</code>).</div>
        </div>
        <div class="flex">
          <label class="btn btn-sm" style="cursor:pointer;">
            Upload TAB Screenshot
            <input id="checkin-ocr-file" type="file" accept="image/*" style="display:none;" />
          </label>
          <button id="btn-checkin-submit" class="btn btn-primary btn-sm">Update Live Score</button>
        </div>
      </div>

      <div class="ocr-paste-zone">
        <span><strong>Tip:</strong> Press <code class="mono">TAB</code> in Deadlock, copy a screenshot (<code class="mono">Win+Shift+S</code> on Windows / <code class="mono">PrtSc</code> on Ubuntu), then press <strong class="mono">Ctrl+V</strong> anywhere on this tab to auto-fill stats!</span>
        <span class="muted" style="font-size:11px;">Windows uses built-in WinRT OCR · Linux uses optional <code class="mono">tesseract-ocr</code></span>
      </div>

      <div class="checkin-grid" id="checkin-inputs">
        <div class="checkin-field"><label>Minute</label><input id="ci-min" class="input mono" value="${escapeHtml(f.minutes)}" placeholder="15" /></div>
        <div class="checkin-field"><label>Kills</label><input id="ci-k" class="input mono" value="${escapeHtml(f.kills)}" placeholder="4" /></div>
        <div class="checkin-field"><label>Deaths</label><input id="ci-d" class="input mono" value="${escapeHtml(f.deaths)}" placeholder="3" /></div>
        <div class="checkin-field"><label>Assists</label><input id="ci-a" class="input mono" value="${escapeHtml(f.assists)}" placeholder="6" /></div>
        <div class="checkin-field"><label>Souls</label><input id="ci-souls" class="input mono" value="${escapeHtml(f.souls)}" placeholder="16k" /></div>
        <div class="checkin-field"><label>Hero Dmg</label><input id="ci-dmg" class="input mono" value="${escapeHtml(f.hero_damage)}" placeholder="12k" /></div>
        <div class="checkin-field"><label>Obj Dmg</label><input id="ci-obj" class="input mono" value="${escapeHtml(f.obj_damage)}" placeholder="2.2k" /></div>
        <div class="checkin-field"><label>CS (LH)</label><input id="ci-lh" class="input mono" value="${escapeHtml(f.last_hits)}" placeholder="75" /></div>
        <div class="checkin-field"><label>Denies</label><input id="ci-den" class="input mono" value="${escapeHtml(f.denies)}" placeholder="4" /></div>
        <div class="checkin-field"><label>Bag (Unspent)</label><input id="ci-bag" class="input mono" value="${escapeHtml(f.unspent_souls)}" placeholder="1.2k" /></div>
      </div>
    </div>

    ${renderCheckInAnalysis()}
  `;
}

function bindLocalScoreCoachEvents(root) {
  const runEval = async () => {
    const f = {
      minutes: document.getElementById("ci-min")?.value.trim() || "10",
      kills: document.getElementById("ci-k")?.value.trim() || "0",
      deaths: document.getElementById("ci-d")?.value.trim() || "0",
      assists: document.getElementById("ci-a")?.value.trim() || "0",
      souls: document.getElementById("ci-souls")?.value.trim() || "0",
      hero_damage: document.getElementById("ci-dmg")?.value.trim() || "0",
      obj_damage: document.getElementById("ci-obj")?.value.trim() || "0",
      last_hits: document.getElementById("ci-lh")?.value.trim() || "0",
      denies: document.getElementById("ci-den")?.value.trim() || "0",
      unspent_souls: document.getElementById("ci-bag")?.value.trim() || "0",
    };
    state.liveCheckInForm = f;
    try {
      const payload = {
        minutes: Math.max(1, parseFloat(f.minutes) || 1),
        kills: parseCompactStatInput(f.kills),
        deaths: parseCompactStatInput(f.deaths),
        assists: parseCompactStatInput(f.assists),
        souls: parseCompactStatInput(f.souls),
        hero_damage: parseCompactStatInput(f.hero_damage),
        obj_damage: parseCompactStatInput(f.obj_damage),
        last_hits: parseCompactStatInput(f.last_hits),
        denies: parseCompactStatInput(f.denies),
        unspent_souls: parseCompactStatInput(f.unspent_souls),
      };
      const res = await api.evaluateLiveCheckin(payload);
      state.liveCheckInResult = res;
      const last = state.liveCheckInHistory[state.liveCheckInHistory.length - 1];
      if (!last || last.minutes !== res.minutes || last.souls !== res.souls || last.kills !== res.kills || last.deaths !== res.deaths) {
        state.liveCheckInHistory.push(res);
        if (state.liveCheckInHistory.length > 10) state.liveCheckInHistory.shift();
      }
      renderLiveTab();
    } catch (err) {
      toast(errMsg(err), "danger");
    }
  };

  const processScreenshotBlob = (blob) => {
    if (!blob) return;
    toast("Scanning TAB scoreboard screenshot...", "amber");
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const myName = state.sessionData?.profile?.personaname || null;
        const parsed = await api.parseScoreboardImage(String(reader.result || ""), myName);
        if (parsed.souls != null || parsed.kills != null) {
          state.liveCheckInForm = {
            ...state.liveCheckInForm,
            minutes: parsed.minutes != null ? String(parsed.minutes) : state.liveCheckInForm.minutes,
            kills: parsed.kills != null ? String(parsed.kills) : state.liveCheckInForm.kills,
            deaths: parsed.deaths != null ? String(parsed.deaths) : state.liveCheckInForm.deaths,
            assists: parsed.assists != null ? String(parsed.assists) : state.liveCheckInForm.assists,
            souls: parsed.souls != null ? fmtSouls(parsed.souls) : state.liveCheckInForm.souls,
            hero_damage: parsed.hero_damage != null ? fmtSouls(parsed.hero_damage) : state.liveCheckInForm.hero_damage,
            obj_damage: parsed.obj_damage != null ? fmtSouls(parsed.obj_damage) : state.liveCheckInForm.obj_damage,
          };
          renderLiveTab();
          toast(`Parsed TAB scoreboard via ${parsed.ocr_engine}! Calculating live score...`, "good");
          setTimeout(runEval, 60);
        } else {
          toast("OCR ran, but could not match your stat row — adjust values above manually.", "warn");
        }
      } catch (err) {
        toast(errMsg(err), "warn");
      }
    };
    reader.readAsDataURL(blob);
  };

  document.getElementById("btn-checkin-submit")?.addEventListener("click", runEval);
  root.querySelectorAll("#checkin-inputs input").forEach((inp) => {
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Enter") runEval();
    });
  });
  document.getElementById("checkin-ocr-file")?.addEventListener("change", (e) => {
    const file = e.target.files?.[0];
    if (file) processScreenshotBlob(file);
  });
  document.getElementById("btn-checkin-clear-hist")?.addEventListener("click", () => {
    state.liveCheckInHistory = state.liveCheckInResult ? [state.liveCheckInResult] : [];
    renderLiveTab();
  });

  // Register Ctrl+V screenshot paste handler (deduplicated on window)
  if (window._dlPasteHandler) {
    window.removeEventListener("paste", window._dlPasteHandler);
  }
  window._dlPasteHandler = (e) => {
    if (state.tab !== "live" || state.liveSubTab !== "score") return;
    const items = e.clipboardData?.items || [];
    for (const item of items) {
      if (item.type && item.type.startsWith("image/")) {
        e.preventDefault();
        processScreenshotBlob(item.getAsFile());
        return;
      }
    }
  };
  window.addEventListener("paste", window._dlPasteHandler);
}

function renderLiveTab() {
  const root = document.getElementById("view-root");
  const d = state.liveData;
  if (!d) return;

  const lg = d.local_game || {};
  const ciPerf = state.liveCheckInResult?.performance;

  // Case A0: Direct Valve SourceTV CDN live match roster (immune to API 429!)
  if (d.in_match && d.detection_source === "sourcetv_direct") {
    const players = d.local_players || [];
    root.innerHTML = `
      <div class="topbar">
        <div>
          <h1 class="page-title">Live Match #${d.match_id}</h1>
          <div class="page-sub">
            Elapsed <span class="mono">${fmtDuration(d.duration_s)}</span>
            · Lobby Avg: <strong style="color:${escapeHtml(d.avg_rank?.color || "#eab044")}">${escapeHtml(d.avg_rank?.label || "Unranked")}</strong>
            · ${players.length} players scouted directly from Valve SourceTV
          </div>
        </div>
        <div class="toolbar">
          <div class="segmented" id="live-subtab-seg">
            <button class="${state.liveSubTab !== "score" ? "active" : ""}" data-live-sub="lineup">Team Lineup</button>
            <button class="${state.liveSubTab === "score" ? "active" : ""}" data-live-sub="score">Score &amp; Coach${ciPerf ? ` · ${escapeHtml(ciPerf.grade)} ${ciPerf.score}` : ""}</button>
          </div>
          <button id="btn-live-clear" class="btn btn-sm">Clear Match</button>
          <button id="btn-live-refresh" class="btn btn-primary btn-sm">Refresh / Live KDA</button>
        </div>
      </div>

      ${
        state.liveSubTab === "score"
          ? renderLocalScoreCoachTab()
          : `${renderMatchNumberBar()}${renderInteractiveLobbySplit(players, d.server_bots)}`
      }
    `;

    root.querySelectorAll("#live-subtab-seg button").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.liveSubTab = btn.dataset.liveSub;
        renderLiveTab();
      });
    });
    document.getElementById("btn-live-refresh")?.addEventListener("click", () => loadLiveByMatchId(d.match_id));
    document.getElementById("btn-live-clear")?.addEventListener("click", () => {
      clearLiveRetry();
      state.pinnedLiveMatchId = null;
      state.liveMatchIdInput = "";
      loadLiveTab(state.accountId, true);
    });
    if (state.liveSubTab === "score") bindLocalScoreCoachEvents(root);
    else {
      bindMatchNumberBar();
      bindQuickScoutEvents(root);
    }
    return;
  }

  // Case A: Active match detected locally via Deadlock console.log (-condebug)
  if (d.in_match && d.detection_source === "local_console") {
    const players = d.local_players || [];
    root.innerHTML = `
      <div class="topbar">
        <div>
          <h1 class="page-title">In Match ${d.match_id ? `#${d.match_id}` : ""}</h1>
          <div class="page-sub">Detected locally via Deadlock console.log · Map: <span class="mono">${escapeHtml(d.map_name || "dl_midtown")}</span></div>
        </div>
        <div class="toolbar">
          <div class="segmented" id="live-subtab-seg">
            <button class="${state.liveSubTab !== "score" ? "active" : ""}" data-live-sub="lineup">Team Lineup</button>
            <button class="${state.liveSubTab === "score" ? "active" : ""}" data-live-sub="score">Score &amp; Coach${ciPerf ? ` · ${escapeHtml(ciPerf.grade)} ${ciPerf.score}` : ""}</button>
          </div>
          <span class="pill pill-good">LIVE (Local Log)</span>
          <button id="btn-live-refresh" class="btn btn-primary btn-sm">Refresh</button>
        </div>
      </div>

      ${
        state.liveSubTab === "score"
          ? renderLocalScoreCoachTab()
          : `
            ${renderMatchNumberBar()}

            <div class="alert-list">
              <div class="alert-banner warn">
                <strong>Your match was detected locally (outside Valve's Top-200 Watch tab)</strong>
                <span>Use the <strong>Score &amp; Coach</strong> tab above anytime for instant live score &amp; coaching (via 3s check-in or <code class="mono">Ctrl+V</code> TAB screenshot), press <code class="mono">F7</code> → <code class="mono">status</code> + <strong>Refresh</strong> for lobby ranks, or enter your <strong>Match Number</strong> above after ~10m to try Valve's SourceTV broadcast.</span>
              </div>
            </div>

            ${players.length ? renderInteractiveLobbySplit(players, d.server_bots) : ""}

            ${renderQuickScoutCard()}
          `
      }
    `;

    root.querySelectorAll("#live-subtab-seg button").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.liveSubTab = btn.dataset.liveSub;
        renderLiveTab();
      });
    });
    document.getElementById("btn-live-refresh")?.addEventListener("click", () => loadLiveTab(state.accountId, true));
    if (state.liveSubTab === "score") bindLocalScoreCoachEvents(root);
    else {
      bindMatchNumberBar();
      bindQuickScoutEvents(root);
    }
    return;
  }

  // Case B: Not detected via Watch API or local console.log
  if (!d.in_match) {
    root.innerHTML = `
      <div class="topbar">
        <div>
          <h1 class="page-title">Live Match Scout</h1>
          <div class="page-sub">Enter any Match Number, use <code>-condebug</code> local detection, or open <strong>Score &amp; Coach</strong> for live check-ins anytime.</div>
        </div>
        <div class="toolbar">
          <div class="segmented" id="live-subtab-seg">
            <button class="${state.liveSubTab !== "score" ? "active" : ""}" data-live-sub="lineup">Lobby Scout</button>
            <button class="${state.liveSubTab === "score" ? "active" : ""}" data-live-sub="score">Score &amp; Coach${ciPerf ? ` · ${escapeHtml(ciPerf.grade)} ${ciPerf.score}` : ""}</button>
          </div>
          <button id="btn-live-refresh" class="btn btn-primary btn-sm">Check Now</button>
        </div>
      </div>

      ${
        state.liveSubTab === "score"
          ? renderLocalScoreCoachTab()
          : `
            ${renderMatchNumberBar()}

            <div class="grid-2">
              <div class="card">
                <div class="card-header">
                  <h2 class="card-title">Local Match Detection (-condebug)</h2>
                  <span class="pill ${lg.console_log_found ? "pill-good" : "pill-warn"}">${lg.console_log_found ? "Enabled" : "Setup Needed"}</span>
                </div>
                ${
                  lg.console_log_found
                    ? `<p class="muted" style="margin:0 0 8px;">Watching <code class="mono" style="font-size:11.5px;">${escapeHtml(lg.console_log_path || "")}</code></p>
                       <div class="muted" style="font-size:12.5px;">Status: <strong style="color:var(--text-0);">${escapeHtml(lg.state_label || "Idle")}</strong>. Once you load into a match, this switches to LIVE automatically. Press <code class="mono">F7</code> → <code class="mono">status</code> in-game to pull lobby SteamIDs.</div>`
                    : `<div class="alert-banner warn" style="margin-bottom:10px;">
                         <strong>Why wasn't my live match detected?</strong>
                         <span>Valve's public Deadlock Watch API only lists the <strong>top 200 highest-MMR matches worldwide</strong>. To detect <em>all</em> of your matches locally (100% VAC-safe):</span>
                       </div>
                       <ol class="muted" style="margin:0;padding-left:18px;font-size:12.5px;display:flex;flex-direction:column;gap:5px;">
                         <li>Open <strong>Steam</strong> → right-click <strong>Deadlock</strong> → <strong>Properties</strong></li>
                         <li>In <strong>Launch Options</strong>, add: <code class="mono" style="color:var(--amber);font-weight:700;">-condebug</code></li>
                         <li>Restart Deadlock — this app will auto-detect every match at any rank!</li>
                       </ol>`
                }
              </div>

              <div class="card">
                <div class="card-header">
                  <h2 class="card-title">Preview Live Watch-Tab Matches</h2>
                  <span class="pill pill-muted">Top 200 API</span>
                </div>
                ${
                  state.liveFeatured.length
                    ? `<div class="search-results" style="margin-top:0;">
                        ${state.liveFeatured
                          .filter((m) => m.sample_account_id)
                          .slice(0, 5)
                          .map(
                            (m) => `
                            <div class="search-item">
                              <div>
                                <strong>Match #${m.match_id}</strong>
                                <span class="pill pill-muted" style="margin-left:6px;">${escapeHtml(m.region || "Live")}</span>
                                ${m.game_mode ? `<span class="pill pill-sapphire" style="margin-left:4px;">${escapeHtml(m.game_mode)}</span>` : ""}
                                <div class="muted mono" style="font-size:11px;">Elapsed ${fmtDuration(m.duration_s)} · Spectators: ${m.spectators}</div>
                              </div>
                              <button class="btn btn-sm btn-primary" data-preview-match="${m.match_id}">Scout Live</button>
                            </div>
                          `
                          )
                          .join("")}
                      </div>`
                    : `<div class="muted">No featured Watch-tab matches loaded yet.</div>`
                }
              </div>
            </div>

            ${renderQuickScoutCard()}
          `
      }
    `;
    root.querySelectorAll("#live-subtab-seg button").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.liveSubTab = btn.dataset.liveSub;
        renderLiveTab();
      });
    });
    document.getElementById("btn-live-refresh")?.addEventListener("click", () => loadLiveTab(state.accountId, true));
    if (state.liveSubTab === "score") {
      bindLocalScoreCoachEvents(root);
    } else {
      root.querySelectorAll("[data-preview-match]").forEach((btn) => {
        btn.addEventListener("click", () => loadLiveByMatchId(Number(btn.dataset.previewMatch)));
      });
      bindMatchNumberBar();
      bindQuickScoutEvents(root);
    }
    return;
  }

  // Case C: Full Watch-tab Top-200 or Match-ID Live Broadcast match detected
  const nwAlly = Number(d.ally_team?.net_worth || 0);
  const nwEnemy = Number(d.enemy_team?.net_worth || 0);
  const nwTotal = Math.max(1, nwAlly + nwEnemy);
  const allyPct = Math.round((nwAlly / nwTotal) * 100);
  const isSpectating = Boolean(d.is_spectating);
  const allyIsAmber = d.ally_team?.team === 0;
  const enemyIsAmber = d.enemy_team?.team === 0;
  const regLbl = d.region || "Live";
  const modeLbl = d.game_mode || d.match_mode || "Standard";
  const metaSub = regLbl === modeLbl ? regLbl : `${regLbl} · ${modeLbl}`;
  const topThreatName = d.top_threat?.personaname || null;

  const allLivePlayers = [...(d.ally_team?.players || []), ...(d.enemy_team?.players || [])].filter(
    (p) => p.live_stats
  );
  const canShowScoreTab = Boolean(d.has_live_stats && allLivePlayers.length);
  if (!canShowScoreTab && state.liveSubTab === "score") {
    state.liveSubTab = "lineup";
  }
  const selfLive = allLivePlayers.find((p) => p.is_self) || allLivePlayers[0] || null;
  const selfLivePerf = selfLive?.live_stats?.performance;

  root.innerHTML = `
    <div class="topbar" style="margin-bottom:12px;">
      <div>
        <h1 class="page-title" style="font-size:21px;">Live Match #${d.match_id}</h1>
        <div class="page-sub" style="font-size:12px;">
          Elapsed <span id="live-clock-elapsed" class="mono">${fmtDuration(d.duration_s)}</span>
          · ${escapeHtml(metaSub)}
          · <span id="live-updated-ago" class="mono">Updated just now</span>
        </div>
      </div>
      <div class="toolbar">
        ${
          canShowScoreTab
            ? `<div class="segmented" id="live-subtab-seg">
                 <button class="${state.liveSubTab !== "score" ? "active" : ""}" data-live-sub="lineup">Team Lineup</button>
                 <button class="${state.liveSubTab === "score" ? "active" : ""}" data-live-sub="score">
                   Score &amp; Coach${selfLivePerf ? ` · ${escapeHtml(selfLivePerf.grade)} ${selfLivePerf.score}` : ""}
                 </button>
               </div>`
            : ""
        }
        <button id="btn-live-auto" class="btn btn-sm ${state.liveAutoRefresh ? "btn-primary" : ""}" title="Auto-refresh live K/D/A, Items & Souls every 20 seconds">
          ${state.liveAutoRefresh ? "Auto 20s: ON" : "Auto 20s: OFF"}
        </button>
        <button id="btn-live-postmatch" class="btn btn-sm" title="Open Full-Page Post-Match Analysis once game ends">Post-Match</button>
        ${isSpectating || d.detection_source === "match_id_broadcast" ? `<button id="btn-live-mine" class="btn btn-sm">Clear</button>` : ""}
        <button id="btn-live-refresh" class="btn btn-primary btn-sm">Refresh</button>
      </div>
    </div>

    ${
      d.live_note
        ? `<div class="alert-list" style="margin-bottom:10px;"><div class="alert-banner warn" style="padding:8px 12px;"><strong>Partial Live Feed</strong><span>${escapeHtml(d.live_note)}</span></div></div>`
        : ""
    }

    <div class="match-banner" style="padding:11px 16px;margin-bottom:12px;gap:8px;">
      <div class="between" style="flex-wrap:wrap;gap:10px;">
        <div>
          <strong style="color:${allyIsAmber ? "var(--amber)" : "var(--sapphire)"};font-size:13.5px;">${escapeHtml(d.ally_team.name)}${isSpectating ? "" : " (Your Team)"}</strong>
          <div class="muted mono" style="font-size:11.5px;">${escapeHtml(fmtRankMmr(d.ally_team.avg_rank, { short: true }))} · ${d.ally_team.avg_win_rate}% WR · ${fmtSouls(nwAlly)} souls</div>
        </div>
        <div class="flex" style="gap:8px;flex-wrap:wrap;justify-content:center;">
          ${
            d.has_live_stats
              ? `<span class="mono" style="font-size:15px;font-weight:800;"><span style="color:${allyIsAmber ? "var(--amber)" : "var(--sapphire)"}">${d.ally_team.live_kills ?? 0}</span> <span class="muted">—</span> <span style="color:${enemyIsAmber ? "var(--amber)" : "var(--sapphire)"}">${d.enemy_team.live_kills ?? 0}</span></span>`
              : ""
          }
          <span id="live-clock-pill" class="pill pill-good">LIVE · ${fmtDuration(d.duration_s)}</span>
          ${
            d.top_threat
              ? `<span class="pill pill-danger" title="Threat score ${d.top_threat.threat_score}/100 · ${d.top_threat.win_rate}% recent WR — Track their rotations and build counter-items early.">⚠ Top Threat: ${escapeHtml(d.top_threat.personaname)} (${escapeHtml(d.top_threat.hero_name)}) · ${d.top_threat.threat_score}</span>`
              : ""
          }
        </div>
        <div style="text-align:right;">
          <strong style="color:${enemyIsAmber ? "var(--amber)" : "var(--sapphire)"};font-size:13.5px;">${escapeHtml(d.enemy_team.name)}${isSpectating ? "" : " (Enemies)"}</strong>
          <div class="muted mono" style="font-size:11.5px;">${escapeHtml(fmtRankMmr(d.enemy_team.avg_rank, { short: true }))} · ${d.enemy_team.avg_win_rate}% WR · ${fmtSouls(nwEnemy)} souls</div>
        </div>
      </div>
      <div class="tug-bar" style="background:${enemyIsAmber ? "var(--amber)" : "var(--sapphire)"};" title="Team net-worth share (${allyPct}% vs ${100 - allyPct}%)">
        <div class="tug-fill" style="width:${allyPct}%;background:${allyIsAmber ? "var(--amber)" : "var(--sapphire)"};"></div>
      </div>
    </div>

    ${
      state.liveSubTab === "score" && canShowScoreTab
        ? renderLiveScoreTab(d, allLivePlayers)
        : `<div class="teams-grid" style="gap:12px;">
             ${renderTeamColumn(d.ally_team, { isSpectating })}
             ${renderTeamColumn(d.enemy_team, { isSpectating, topThreatName })}
           </div>`
    }
  `;

  root.querySelectorAll("#live-subtab-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.liveSubTab = btn.dataset.liveSub;
      renderLiveTab();
    });
  });
  document.getElementById("btn-live-auto")?.addEventListener("click", () => {
    state.liveAutoRefresh = !state.liveAutoRefresh;
    toast(`Live auto-refresh ${state.liveAutoRefresh ? "enabled (every 20s)" : "paused"}`, "amber");
    renderLiveTab();
  });
  root.querySelectorAll("[data-live-breakdown]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.liveScoreFocusId = Number(btn.dataset.liveBreakdown);
      state.liveSubTab = "score";
      renderLiveTab();
    });
  });
  document.getElementById("live-score-player")?.addEventListener("change", (e) => {
    state.liveScoreFocusId = Number(e.target.value);
    renderLiveTab();
  });
  root.querySelectorAll("tr[data-live-pick]").forEach((row) => {
    row.addEventListener("click", () => {
      state.liveScoreFocusId = Number(row.dataset.livePick);
      renderLiveTab();
    });
  });
  document.getElementById("btn-live-postmatch")?.addEventListener("click", () => {
    if (d.match_id) openMatchDrawer(Number(d.match_id));
  });
  document.getElementById("btn-live-refresh")?.addEventListener("click", () => {
    if (d.detection_source === "match_id_broadcast" && d.match_id) {
      loadLiveByMatchId(d.match_id);
    } else {
      loadLiveTab(d.account_id, true);
    }
  });
  document.getElementById("btn-live-mine")?.addEventListener("click", () => {
    clearLiveRetry();
    state.pinnedLiveMatchId = null;
    state.liveMatchIdInput = "";
    state.liveSubTab = "lineup";
    state.liveScoreFocusId = null;
    loadLiveTab(state.accountId, true);
  });
  bindMatchNumberBar();
  root.querySelectorAll("[data-compare-id]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.compareMode = "player";
      state.compareAccountB = Number(btn.dataset.compareId);
      switchTab("compare");
    });
  });
}

// -- 3. Improve & Rank Benchmarks Tab -------------------------------------

async function loadImproveTab() {
  const root = document.getElementById("view-root");
  root.innerHTML = renderSkeleton("Computing global rank-bracket percentiles...");
  try {
    state.improveData = await api.getImprovement(state.accountId, {
      heroId: state.improveHeroId,
      currentTier: null,
      targetTier: state.improveTargetTier,
    });
    renderImproveTab();
  } catch (err) {
    root.innerHTML = `<div class="card"><strong class="delta-neg">Benchmark error:</strong> ${escapeHtml(errMsg(err))}</div>`;
  }
}

function renderImproveTab() {
  const d = state.improveData;
  if (!d) return;
  const tiers = state.bootstrap?.rank_tiers || [];
  const root = document.getElementById("view-root");

  const detected = d.detected_rank;
  const detectedTier = detected?.tier || 0;

  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Improve & Rank Benchmarks</h1>
        <div class="page-sub">
          Auto-detected rating:
          <strong style="color:${escapeHtml(detected?.color || "#eab044")}" title="${escapeHtml(detected?.description || "")}">${escapeHtml(fmtRankMmr(detected, { short: true }))}</strong>
          · Benchmarking against <strong>${escapeHtml(d.current_tier.name)}</strong> → <strong>${escapeHtml(d.target_tier.name)}</strong>.
        </div>
      </div>
      <div class="toolbar">
        <span class="pill ${detected?.is_estimated ? "pill-sapphire" : "pill-amber"}" style="padding:6px 12px;font-size:12px;" title="${escapeHtml(detected?.description || "")}">
          Your Rank: ${escapeHtml(fmtRankMmr(detected, { short: true }))}
        </span>
        <select id="imp-hero" class="select">
          <option value="0" ${d.selected_hero?.id === 0 ? "selected" : ""}>All Heroes</option>
          ${d.available_heroes
            .map((h) => `<option value="${h.hero_id}" ${d.selected_hero?.id === h.hero_id ? "selected" : ""}>${escapeHtml(h.hero_name)} (${h.matches_played}g)</option>`)
            .join("")}
        </select>
        <select id="imp-tgt-tier" class="select">
          ${tiers.map((t) => `<option value="${t.tier}" ${d.target_tier.tier === t.tier ? "selected" : ""}>Target: ${escapeHtml(t.name)}</option>`).join("")}
        </select>
      </div>
    </div>

    <div class="grid-asymmetric" style="margin-bottom:16px;">
      <div class="card">
        <div class="flex" style="gap:18px;align-items:center;">
          <div>${renderReadinessRing(d.climb_readiness_score)}</div>
          <div>
            <div class="flex" style="flex-wrap:wrap;gap:6px;">
              <span class="kpi-label">Climb Readiness vs ${escapeHtml(d.target_tier.name)}</span>
              ${detected?.rating ? `<span class="pill ${detected.is_estimated ? "pill-sapphire" : "pill-amber"}" title="${escapeHtml(detected.description || "")}">${escapeHtml(fmtRankMmr(detected, { short: true }))}</span>` : ""}
            </div>
            <h2 style="margin:4px 0 6px;font-size:20px;">${escapeHtml(d.selected_hero?.name || "All Heroes")} · ${d.matches_sample} recent matches (${d.win_rate}% WR)</h2>
            <p class="muted" style="margin:0;font-size:13px;">Composite percentile across economy, combat impact, objective pressure, survivability, and aim compared to ${escapeHtml(d.target_tier.name)} players.</p>
            <div class="muted" style="margin-top:8px;font-size:12px;display:flex;flex-direction:column;gap:3px;">
              <div><strong style="color:var(--text-1);">${escapeHtml(d.current_tier.name)}:</strong> ${escapeHtml(d.current_tier.description || "")}</div>
              <div><strong style="color:var(--amber);">${escapeHtml(d.target_tier.name)}:</strong> ${escapeHtml(d.target_tier.description || "")}</div>
            </div>
          </div>
        </div>
      </div>

      <div class="card">
        <div class="card-header"><h2 class="card-title">Actionable Focus Plan</h2></div>
        ${
          d.priority_gaps.length
            ? d.priority_gaps
                .map(
                  (g) => `
                  <div class="alert-banner warn" style="margin-bottom:8px;">
                    <strong>Fix: ${escapeHtml(g.label)} (${g.player_value}${g.unit} vs ${g.target_rank_median ?? "—"}${g.unit} ${escapeHtml(d.target_tier.name)} median · P${Math.round(g.target_rank_percentile || 0)})</strong>
                    <span>${escapeHtml(g.tip)}</span>
                  </div>
                `
                )
                .join("")
            : `<div class="alert-banner good"><strong>No major statistical gaps!</strong><span>You are matching or exceeding ${escapeHtml(d.target_tier.name)} medians across key metrics.</span></div>`
        }
        ${
          d.top_strengths.length
            ? `<div class="mt-12"><span class="kpi-label">Your Edge:</span> ${d.top_strengths
                .map((s) => `<span class="pill pill-good" style="margin-left:4px;">${escapeHtml(s.label)} P${Math.round(s.target_rank_percentile)}</span>`)
                .join("")}</div>`
            : ""
        }
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <h2 class="card-title">Percentile Breakdown vs ${escapeHtml(d.target_tier.name)}</h2>
        <span class="muted" style="font-size:12px;">White tick = ${escapeHtml(d.target_tier.name)} median (50th)</span>
      </div>
      ${d.metrics
        .map((m) => {
          const p = m.target_rank_percentile ?? 50;
          const barColor = p >= 62 ? "var(--good)" : p >= 42 ? "var(--amber)" : "var(--danger)";
          return `
            <div class="bench-row">
              <div><strong>${escapeHtml(m.label)}</strong><div class="muted" style="font-size:11px;">${m.lower_is_better ? "Lower is better" : "Higher is better"}</div></div>
              <div class="mono" style="font-size:16px;font-weight:800;">${m.player_value}${m.unit}</div>
              <div>
                <div class="bench-bar-track">
                  <div class="bench-bar-fill" style="width:${Math.max(4, Math.min(100, p))}%;background:${barColor};"></div>
                  <div class="bench-marker" style="left:50%;"></div>
                </div>
                <div class="between muted" style="font-size:11px;margin-top:4px;">
                  <span>${escapeHtml(d.current_tier.name)} Med: <strong style="color:var(--text-1)">${m.current_rank_median ?? "—"}${m.unit}</strong></span>
                  <span>${escapeHtml(d.target_tier.name)} Med: <strong style="color:var(--text-0)">${m.target_rank_median ?? "—"}${m.unit}</strong> (Top 25%: ${m.target_rank_p75 ?? "—"}${m.unit})</span>
                </div>
              </div>
              <div style="text-align:right;"><span class="pill ${p >= 62 ? "pill-good" : p >= 42 ? "pill-amber" : "pill-danger"}">P${Math.round(p)} in ${escapeHtml(d.target_tier.name)}</span></div>
            </div>
          `;
        })
        .join("")}
    </div>

    <div class="card mt-16">
      <div class="card-header">
        <h2 class="card-title">Deadlock Rank Ladder Guide (Tiers 1–11 · Subranks I–VI)</h2>
        <span class="muted" style="font-size:12px;">Each tier has 6 subranks (I lowest → VI highest)</span>
      </div>
      <div class="table-wrap">
        <table class="data-table">
          <thead><tr><th>Tier</th><th>Rank</th><th>Description</th><th></th></tr></thead>
          <tbody>
            ${tiers
              .map((t) => {
                const isCur = t.tier === d.current_tier.tier;
                const isTgt = t.tier === d.target_tier.tier;
                const isAuto = t.tier === detectedTier;
                return `
                  <tr class="${isCur ? "row-self" : ""}">
                    <td class="mono muted">${t.tier} / 11</td>
                    <td><strong style="color:${escapeHtml(t.color || "#eab044")}">${escapeHtml(t.name)}</strong> <span class="muted" style="font-size:11px;">I–VI</span></td>
                    <td class="muted" style="font-size:12.5px;">${escapeHtml(t.description || "")}</td>
                    <td style="text-align:right;">
                      ${isAuto && detected?.rating ? `<span class="pill ${detected.is_estimated ? "pill-sapphire" : "pill-amber"}">${detected.is_estimated ? "Your Est. Rank" : "Your Rank"}</span>` : isCur ? `<span class="pill pill-amber">Current</span>` : ""}
                      ${isTgt && !isCur ? `<span class="pill pill-good">Target</span>` : ""}
                    </td>
                  </tr>
                `;
              })
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;

  document.getElementById("imp-hero")?.addEventListener("change", (e) => {
    state.improveHeroId = Number(e.target.value);
    loadImproveTab();
  });
  document.getElementById("imp-tgt-tier")?.addEventListener("change", (e) => {
    state.improveTargetTier = Number(e.target.value);
    loadImproveTab();
  });
}

// -- 4. Compare Players, Similar-Rating Peers & Teammates/Nemesis Tab -----

async function loadCompareTab() {
  const root = document.getElementById("view-root");
  if (state.compareMode === "peers") {
    root.innerHTML = renderSkeleton("Comparing your stats against players at your rating...");
    try {
      state.peerData = await api.getSimilarPeers(state.accountId, {
        heroId: state.peerHeroId,
        radius: state.peerRadius,
      });
    } catch (err) {
      toast(`Similar-rating comparison error: ${errMsg(err)}`, "danger");
      state.peerData = null;
    }
    renderCompareTab();
    return;
  }

  if (state.compareMode === "social") {
    root.innerHTML = renderSkeleton("Loading your best duo teammates and recurring opponents...");
    try {
      state.socialData = await api.getSocialReport(state.accountId, 2);
    } catch (err) {
      toast(`Teammates error: ${errMsg(err)}`, "danger");
      state.socialData = null;
    }
    renderCompareTab();
    return;
  }

  if (state.compareAccountB) {
    root.innerHTML = `<div class="card"><div class="muted">Comparing player profiles...</div></div>`;
    try {
      state.compareData = await api.comparePlayers(state.accountId, state.compareAccountB, {
        heroId: state.compareHeroId,
      });
    } catch (err) {
      toast(`Compare error: ${errMsg(err)}`, "danger");
      state.compareData = null;
    }
  }
  renderCompareTab();
}

function renderPeerSection() {
  const p = state.peerData;
  if (!p) return `<div class="card"><div class="muted">Could not load similar-rating benchmark data.</div></div>`;

  return `
    <div class="card" style="margin-bottom:16px;">
      <div class="between" style="flex-wrap:wrap;gap:12px;margin-bottom:14px;">
        <div class="flex" style="gap:14px;">
          <div>${renderReadinessRing(p.overall_percentile)}</div>
          <div>
            <div class="kpi-label">vs. Similar-Rating Players (${escapeHtml(p.peer_range.label)})</div>
            <h2 style="margin:4px 0 4px;font-size:19px;">
              ${escapeHtml(p.profile.personaname)}
              <span class="pill pill-amber" style="margin-left:6px;" title="${escapeHtml(p.profile.rank?.description || "")}">${escapeHtml(fmtRankMmr(p.profile.rank, { short: true }))}</span>
            </h2>
            <div class="muted" style="font-size:12.5px;">
              ${escapeHtml(p.selected_hero.name)} · ${p.matches_sample} recent matches (${p.win_rate}% WR) · Players within ±${p.radius_subranks} subranks
            </div>
          </div>
        </div>

        <div class="toolbar">
          <select id="peer-hero-select" class="select">
            <option value="0" ${p.selected_hero.id === 0 ? "selected" : ""}>All Heroes</option>
            ${p.available_heroes
              .map((h) => `<option value="${h.hero_id}" ${p.selected_hero.id === h.hero_id ? "selected" : ""}>${escapeHtml(h.hero_name)} (${h.matches_played}g)</option>`)
              .join("")}
          </select>
          <select id="peer-radius-select" class="select">
            <option value="2" ${state.peerRadius === 2 ? "selected" : ""}>Tight (±2 subranks)</option>
            <option value="3" ${state.peerRadius === 3 ? "selected" : ""}>Similar (±3 subranks)</option>
            <option value="6" ${state.peerRadius === 6 ? "selected" : ""}>Broad (±6 subranks)</option>
          </select>
        </div>
      </div>

      <div class="grid-2" style="margin-bottom:14px;">
        <div class="alert-banner good">
          <strong>Outperforming Your Rating</strong>
          <span>${p.ahead_of_peers.length ? p.ahead_of_peers.map((m) => `${escapeHtml(m.label)} (P${Math.round(m.percentile)})`).join(" · ") : "Balanced right around your rating median."}</span>
        </div>
        <div class="alert-banner warn">
          <strong>Trailing Similar-Rating Players</strong>
          <span>${p.behind_peers.length ? p.behind_peers.map((m) => `${escapeHtml(m.label)} (P${Math.round(m.percentile)})`).join(" · ") : "No metrics significantly below your rating median!"}</span>
        </div>
      </div>

      <div class="grid-asymmetric">
        <div class="table-wrap">
          <table class="data-table">
            <thead><tr><th>Metric</th><th>You</th><th>Peer Median</th><th>Top 25%</th><th>vs Peers</th><th>Percentile</th></tr></thead>
            <tbody>
              ${p.metrics
                .map((m) => {
                  const pct = m.percentile ?? 50;
                  const tone = pct >= 60 ? "pill-good" : pct >= 42 ? "pill-amber" : "pill-danger";
                  return `
                    <tr>
                      <td><strong>${escapeHtml(m.label)}</strong>${m.lower_is_better ? `<div class="muted" style="font-size:10px;">Lower is better</div>` : ""}</td>
                      <td class="mono" style="font-weight:800;">${m.player_value}${m.unit}</td>
                      <td class="mono muted">${m.peer_median ?? "—"}${m.unit}</td>
                      <td class="mono muted">${m.peer_top25 ?? "—"}${m.unit}</td>
                      <td class="mono">${m.delta_pct !== null ? fmtDelta(m.delta_pct, { invert: m.lower_is_better, suffix: "%" }) : "—"}</td>
                      <td><span class="pill ${tone}">P${Math.round(pct)}</span></td>
                    </tr>
                  `;
                })
                .join("")}
            </tbody>
          </table>
        </div>

        <div style="display:flex;align-items:center;justify-content:center;">
          ${renderRadarChart(p.metrics, `${p.profile.personaname} (You)`, `Similar Rating (${p.peer_range.label})`)}
        </div>
      </div>
    </div>
  `;
}

function renderSocialSection() {
  const s = state.socialData;
  if (!s) return `<div class="card"><div class="muted">No recurring teammates or opponents found yet (requires 2+ shared matches).</div></div>`;

  const renderTable = (title, subtitle, rows, emptyText) => `
    <div class="card">
      <div class="card-header">
        <div>
          <h2 class="card-title">${title}</h2>
          <div class="muted" style="font-size:12px;margin-top:2px;">${subtitle}</div>
        </div>
      </div>
      ${
        rows.length
          ? `<div class="table-wrap">
              <table class="data-table">
                <thead><tr><th>Player</th><th>Rank</th><th>Games</th><th>W–L</th><th>WR%</th><th></th></tr></thead>
                <tbody>
                  ${rows
                    .map(
                      (p) => `
                      <tr>
                        <td>
                          <div class="hero-cell">
                            <img class="hero-icon" src="${escapeHtml(p.avatar || "")}" alt="" />
                            <strong>${escapeHtml(p.personaname)}</strong>
                          </div>
                        </td>
                        <td><span style="color:${escapeHtml(p.rank.color)};font-weight:600;" title="${escapeHtml(p.rank.description || "")}">${escapeHtml(p.rank.label)}</span></td>
                        <td class="mono">${p.matches_played}</td>
                        <td class="mono">${p.wins}–${p.losses}</td>
                        <td class="mono" style="color:${p.win_rate >= 55 ? "var(--good)" : p.win_rate <= 45 ? "var(--danger)" : "var(--text-0)"};font-weight:700;">${p.win_rate}%</td>
                        <td><button class="btn btn-sm" data-pick-cmp="${p.account_id}">Vs</button></td>
                      </tr>
                    `
                    )
                    .join("")}
                </tbody>
              </table>
            </div>`
          : `<div class="muted">${emptyText}</div>`
      }
    </div>
  `;

  return `
    <div class="grid-2">
      ${renderTable("Frequent Teammates & Duos", "Players you queue with or team up with most often", s.teammates || [], "No teammates with 2+ shared games yet.")}
      ${renderTable("Recurring Opponents & Nemeses", "Players you face most frequently — sorted by games played", s.opponents || [], "No recurring opponents with 2+ shared games yet.")}
    </div>
  `;
}

function renderCompareTab() {
  const root = document.getElementById("view-root");
  const bookmarks = state.bootstrap?.bookmarks || [];
  const d = state.compareData;

  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Compare Players, Peers & Duos</h1>
        <div class="page-sub">Benchmark against similar-rating peers, compare 1-on-1, or check your best teammates & recurring opponents.</div>
      </div>
      <div class="toolbar">
        <div class="segmented" id="cmp-mode-seg">
          <button class="${state.compareMode === "peers" ? "active" : ""}" data-cmp-mode="peers">vs. Similar Rating</button>
          <button class="${state.compareMode === "player" ? "active" : ""}" data-cmp-mode="player">vs. Specific Player</button>
          <button class="${state.compareMode === "social" ? "active" : ""}" data-cmp-mode="social">Teammates & Nemesis</button>
        </div>
      </div>
    </div>

    ${
      state.compareMode === "peers"
        ? renderPeerSection()
        : state.compareMode === "social"
        ? renderSocialSection()
        : `
    <div class="card" style="margin-bottom:16px;">
      <div class="flex" style="flex-wrap:wrap;">
        <input id="cmp-search-input" class="input" style="flex:1;min-width:240px;" placeholder="Search player name, SteamID64, or SteamID3 to compare..." />
        <button id="cmp-search-btn" class="btn btn-primary">Search Player</button>
      </div>
      <div id="cmp-search-results" class="search-results"></div>
      ${
        bookmarks.length
          ? `<div class="mt-12 flex" style="flex-wrap:wrap;">
              <span class="kpi-label">Saved Players:</span>
              ${bookmarks.map((bm) => `<button class="btn btn-sm ${state.compareAccountB === bm.account_id ? "btn-primary" : ""}" data-pick-cmp="${bm.account_id}">${escapeHtml(bm.label)} <span class="muted" style="font-size:10px;">(${escapeHtml(bm.tag)})</span></button>`).join("")}
            </div>`
          : ""
      }
    </div>

    ${
      d
        ? `
        <div class="card" style="margin-bottom:16px;">
          <div class="between" style="flex-wrap:wrap;margin-bottom:14px;">
            <div class="flex">
              <img class="hero-icon" style="width:40px;height:40px;" src="${escapeHtml(d.player_a.avatar || "")}" alt="" />
              <div>
                <strong style="color:var(--amber);font-size:15px;">${escapeHtml(d.player_a.personaname)} (You)</strong>
                <div class="muted" style="font-size:12px;">${escapeHtml(fmtRankMmr(d.player_a.rank, { short: true }))} · ${d.player_a.summary.matches_played}g (${d.days}d)</div>
              </div>
            </div>

            <div class="flex">
              <span class="pill pill-amber">${d.score.a}</span>
              <strong class="muted">VS</strong>
              <span class="pill pill-sapphire">${d.score.b}</span>
              ${
                d.shared_heroes.length
                  ? `<select id="cmp-hero-select" class="select">
                      <option value="0" ${!d.hero_filter ? "selected" : ""}>All Heroes</option>
                      ${d.shared_heroes.map((h) => `<option value="${h.hero_id}" ${d.hero_filter?.id === h.hero_id ? "selected" : ""}>Shared: ${escapeHtml(h.hero_name)}</option>`).join("")}
                    </select>`
                  : ""
              }
            </div>

            <div class="flex">
              <div style="text-align:right;">
                <strong style="color:var(--sapphire);font-size:15px;">${escapeHtml(d.player_b.personaname)}</strong>
                <div class="muted" style="font-size:12px;">${escapeHtml(fmtRankMmr(d.player_b.rank, { short: true }))} · ${d.player_b.summary.matches_played}g (${d.days}d)</div>
              </div>
              <img class="hero-icon" style="width:40px;height:40px;" src="${escapeHtml(d.player_b.avatar || "")}" alt="" />
              <button id="btn-bookmark-b" class="btn btn-sm">★ Save</button>
            </div>
          </div>

          <div class="grid-asymmetric">
            <div class="table-wrap">
              <table class="data-table">
                <thead><tr><th>Metric</th><th>${escapeHtml(d.player_a.personaname)}</th><th>${escapeHtml(d.player_b.personaname)}</th><th>Diff</th></tr></thead>
                <tbody>
                  ${d.metrics
                    .map(
                      (m) => `
                      <tr>
                        <td><strong>${escapeHtml(m.label)}</strong></td>
                        <td class="mono" style="color:${m.winner === "a" ? "var(--good)" : "var(--text-0)"};font-weight:${m.winner === "a" ? "800" : "400"}">${m.value_a}${m.unit}</td>
                        <td class="mono" style="color:${m.winner === "b" ? "var(--sapphire)" : "var(--text-0)"};font-weight:${m.winner === "b" ? "800" : "400"}">${m.value_b}${m.unit}</td>
                        <td class="mono">${fmtDelta(m.delta, { invert: m.lower_is_better, suffix: m.unit })}</td>
                      </tr>
                    `
                    )
                    .join("")}
                </tbody>
              </table>
            </div>
            <div style="display:flex;align-items:center;justify-content:center;">${renderRadarChart(d.metrics, d.player_a.personaname, d.player_b.personaname)}</div>
          </div>
        </div>
      `
        : `<div class="card"><div class="muted">Search for a friend, rival, or click <strong>Vs</strong> next to any player in Live Scout or Match Deep Dive.</div></div>`
    }
    `
    }
  `;

  root.querySelectorAll("#cmp-mode-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.compareMode = btn.dataset.cmpMode;
      loadCompareTab();
    });
  });

  document.getElementById("peer-hero-select")?.addEventListener("change", (e) => {
    state.peerHeroId = Number(e.target.value);
    loadCompareTab();
  });
  document.getElementById("peer-radius-select")?.addEventListener("change", (e) => {
    state.peerRadius = Number(e.target.value);
    loadCompareTab();
  });

  const runSearch = async () => {
    const q = document.getElementById("cmp-search-input")?.value.trim();
    if (!q) return;
    const box = document.getElementById("cmp-search-results");
    box.innerHTML = `<div class="muted">Searching...</div>`;
    try {
      const res = await api.searchPlayers(q);
      if (!res.results?.length) {
        box.innerHTML = `<div class="muted">No matching players found.</div>`;
        return;
      }
      box.innerHTML = res.results
        .map(
          (p) => `
          <div class="search-item">
            <div class="flex">
              <img class="hero-icon" src="${escapeHtml(p.avatarmedium || p.avatar || "")}" alt="" />
              <div>
                <strong>${escapeHtml(p.personaname || `Player ${p.account_id}`)}</strong>
                <div class="muted mono" style="font-size:11px;">ID3: ${p.account_id} · ${p.matches_played_last_30d ?? 0}g (30d)</div>
              </div>
            </div>
            <button class="btn btn-primary btn-sm" data-pick-cmp="${p.account_id}">Compare</button>
          </div>
        `
        )
        .join("");
      box.querySelectorAll("[data-pick-cmp]").forEach((btn) => {
        btn.addEventListener("click", () => {
          state.compareAccountB = Number(btn.dataset.pickCmp);
          state.compareHeroId = null;
          loadCompareTab();
        });
      });
    } catch (err) {
      box.innerHTML = `<div class="delta-neg">${escapeHtml(errMsg(err))}</div>`;
    }
  };

  document.getElementById("cmp-search-btn")?.addEventListener("click", runSearch);
  document.getElementById("cmp-search-input")?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") runSearch();
  });
  root.querySelectorAll("[data-pick-cmp]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.compareMode = "player";
      state.compareAccountB = Number(btn.dataset.pickCmp);
      state.compareHeroId = null;
      loadCompareTab();
    });
  });
  document.getElementById("cmp-hero-select")?.addEventListener("change", (e) => {
    const val = Number(e.target.value);
    state.compareHeroId = val > 0 ? val : null;
    loadCompareTab();
  });
  document.getElementById("btn-bookmark-b")?.addEventListener("click", async () => {
    if (!d?.player_b) return;
    await api.addBookmark(d.player_b.account_id, d.player_b.personaname, "rival", d.player_b.avatar);
    state.bootstrap = await api.bootstrap();
    toast(`Saved ${d.player_b.personaname} to bookmarks`, "good");
    renderCompareTab();
  });
}

// -- 5. Full-Page Post-Match Analysis & Coach -----------------------------

async function openMatchDrawer(matchId) {
  document.getElementById("match-drawer")?.classList.add("hidden");
  if (state.tab !== "match") {
    state.returnTab = state.tab || "session";
  }
  state.tab = "match";
  document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
    btn.classList.remove("active");
  });
  updateCommandCrumb("match", `Post-Match #${matchId}`);

  const root = document.getElementById("view-root");
  if (!root) return;
  const backLabel = TAB_TITLES[state.returnTab] || "Play Session";
  root.innerHTML = `
    <div class="topbar">
      <div class="flex" style="gap:12px;">
        <button id="btn-pm-back" class="btn btn-sm">← Back to ${escapeHtml(backLabel)}</button>
        <div>
          <h1 class="page-title" style="font-size:21px;">Match #${matchId}</h1>
          <div class="page-sub">Loading full post-match analysis &amp; coach...</div>
        </div>
      </div>
    </div>
    ${renderSkeleton("Loading full match metadata, souls breakdown, damage matrix & timeline...")}
  `;
  document.getElementById("btn-pm-back")?.addEventListener("click", () => closeDrawer());

  try {
    const d = await api.getMatchDetail(matchId, state.accountId);
    state.activeMatchDetail = d;
    state.drawerTab = "overview";
    state.drawerEventFilter = "all";
    const allPlayers = [...(d.team0_players || []), ...(d.team1_players || [])];
    const selfP = allPlayers.find((p) => p.account_id === state.accountId) || allPlayers[0];
    state.drawerFocusAccountId = selfP?.account_id ?? null;
    if (state.tab === "match") renderMatchDrawer();
  } catch (err) {
    if (state.tab !== "match") return;
    root.innerHTML = `
      <div class="topbar">
        <div class="flex" style="gap:12px;">
          <button id="btn-pm-back" class="btn btn-sm">← Back to ${escapeHtml(backLabel)}</button>
          <div>
            <h1 class="page-title" style="font-size:21px;">Match #${matchId}</h1>
            <div class="page-sub">Post-Match Analysis</div>
          </div>
        </div>
      </div>
      <div class="card"><strong class="delta-neg">Could not load match metadata:</strong> ${escapeHtml(errMsg(err))}</div>
    `;
    document.getElementById("btn-pm-back")?.addEventListener("click", () => closeDrawer());
  }
}

function renderMatchDrawer() {
  const d = state.activeMatchDetail;
  const body = document.getElementById("view-root");
  if (!d || !body) return;
  updateCommandCrumb("match", `Post-Match #${d.match_id}`);

  const allPlayers = [...(d.team0_players || []), ...(d.team1_players || [])];
  const fp = allPlayers.find((p) => p.account_id === state.drawerFocusAccountId) || allPlayers[0];
  const t0 = d.team0_totals || {};
  const t1 = d.team1_totals || {};
  const lr = d.lobby_ranks || {};
  const perf = fp?.performance || {};
  const sb = fp?.souls_breakdown;
  const dbk = fp?.damage_breakdown;
  const cx = fp?.combat_extras || {};

  const renderScoreBreakdownCard = () => {
    if (!fp) return "";
    const comps = perf.components || [];
    return `
      <div class="card">
        <div class="card-header">
          <div>
            <h3 class="card-title">Performance Score Breakdown</h3>
            <div class="muted" style="font-size:11.5px;margin-top:2px;">${escapeHtml(fp.personaname)} (${escapeHtml(fp.hero_name)}) · Base ${perf.base ?? 48} pts + category modifiers</div>
          </div>
          <span class="pill pill-${escapeHtml(perf.tone || "muted")}" style="font-size:13px;padding:4px 11px;">${escapeHtml(perf.grade || "—")} · ${perf.score ?? 0}/100</span>
        </div>
        ${comps
          .map((c) => {
            const sign = c.delta > 0 ? "+" : "";
            const col = c.delta > 0 ? "var(--good)" : c.delta < 0 ? "var(--danger)" : "var(--text-2)";
            const barCol = c.pct >= 62 ? "var(--good)" : c.pct >= 42 ? "var(--amber)" : "var(--danger)";
            return `
              <div class="pm-score-row">
                <div>
                  <strong>${escapeHtml(c.label)}</strong>
                  <div class="muted mono" style="font-size:10.5px;">${escapeHtml(c.value)}</div>
                </div>
                <div class="pm-mini-track">
                  <div class="pm-mini-fill" style="width:${Math.max(5, Math.min(100, c.pct || 0))}%;background:${barCol};"></div>
                </div>
                <div class="mono" style="text-align:right;font-weight:700;color:${col};">${sign}${c.delta}</div>
              </div>
            `;
          })
          .join("")}
        <div class="flex mt-12" style="flex-wrap:wrap;font-size:11.5px;">
          ${fp.level ? `<span class="pill pill-muted">Level ${fp.level}</span>` : ""}
          ${cx.bullet_kills || cx.ability_kills || cx.melee_kills ? `<span class="pill pill-muted">Kills: ${cx.bullet_kills || 0} Gun · ${cx.ability_kills || 0} Ability · ${cx.melee_kills || 0} Melee</span>` : ""}
          ${cx.max_health ? `<span class="pill pill-muted">Max HP ${cx.max_health.toLocaleString()}</span>` : ""}
          ${cx.tech_power ? `<span class="pill pill-muted">Spirit ${cx.tech_power}</span>` : ""}
        </div>
      </div>
    `;
  };

  const renderSoulsBreakdownCard = () => {
    if (!sb) {
      return `<div class="card"><div class="card-header"><h3 class="card-title">Souls Breakdown</h3></div><div class="muted">Detailed soul source breakdown not available for this match.</div></div>`;
    }
    const segs = (sb.segments || []).filter((s) => s.amount > 0);
    const laneEff = sb.possible_creeps > 0 ? Math.round((sb.creep_kills / sb.possible_creeps) * 100) : null;
    return `
      <div class="card">
        <div class="card-header">
          <div>
            <h3 class="card-title">Souls Breakdown</h3>
            <div class="muted" style="font-size:11.5px;margin-top:2px;">Total Net Worth: <strong class="mono" style="color:var(--amber-bright);">${sb.total_net_worth.toLocaleString()}</strong> (${Math.round(fp.souls_per_min)}/min)</div>
          </div>
          ${sb.death_loss > 0 ? `<span class="pill pill-danger" title="Unsecured souls dropped on death">−${fmtSouls(sb.death_loss)} lost on death</span>` : `<span class="pill pill-good">0 souls dropped</span>`}
        </div>
        <div class="pm-stacked-bar">
          ${segs.map((s) => `<div style="width:${Math.max(1, s.pct)}%;background:${s.color};" title="${escapeHtml(s.label)}: ${s.amount.toLocaleString()} (${s.pct}%)"></div>`).join("")}
        </div>
        <div class="pm-souls-grid">
          ${(sb.segments || [])
            .map(
              (s) => `
              <div class="pm-souls-chip">
                <div class="between" style="font-size:11px;">
                  <span style="color:${s.color};font-weight:700;">● ${escapeHtml(s.label)}</span>
                  <span class="muted mono">${s.pct}%</span>
                </div>
                <strong class="mono" style="font-size:14px;">${s.amount.toLocaleString()}</strong>
              </div>
            `
            )
            .join("")}
        </div>
        <div class="flex mt-12 muted" style="flex-wrap:wrap;font-size:11.5px;gap:12px;">
          <span>Lane Creeps: <strong class="mono" style="color:var(--text-0);">${sb.creep_kills}</strong>${laneEff !== null ? ` (${laneEff}% of ${sb.possible_creeps} waves)` : ""}</span>
          <span>Jungle Camps: <strong class="mono" style="color:var(--text-0);">${sb.neutral_kills}</strong></span>
          ${sb.kills_gold || sb.assists_gold ? `<span>Kill Bounty: <strong class="mono" style="color:var(--text-0);">${fmtSouls(sb.kills_gold)}</strong> · Assists: <strong class="mono" style="color:var(--text-0);">${fmtSouls(sb.assists_gold)}</strong></span>` : ""}
          ${sb.denies_gold ? `<span>Denies: <strong class="mono" style="color:var(--good);">+${sb.denies_gold.toLocaleString()}</strong></span>` : ""}
        </div>
      </div>
    `;
  };

  const renderCombatMatrixCard = () => {
    const topSrc = dbk?.top_sources || [];
    const maxSrcDmg = Math.max(1, ...topSrc.map((s) => s.damage || 0));
    const ccList = dbk?.cc_breakdown || [];
    const mitList = dbk?.mitigation_breakdown || [];
    const healSrc = dbk?.healing_sources || [];

    return `
      <div class="grid-2 mt-12">
        <div class="card">
          <div class="card-header">
            <h3 class="card-title">Hero Damage Sources</h3>
            <span class="mono" style="font-size:12px;color:var(--amber-bright);font-weight:700;">${fmtSouls(fp?.player_damage || 0)} total</span>
          </div>
          ${
            dbk && dbk.total > 0
              ? `
                <div class="between" style="font-size:11.5px;margin-bottom:6px;flex-wrap:wrap;">
                  <span style="color:#eab044;">● Gun ${dbk.bullet_pct}% (${fmtSouls(dbk.bullet)})</span>
                  <span style="color:#a855f7;">● Ability ${dbk.ability_pct}% (${fmtSouls(dbk.ability)})</span>
                  <span style="color:#34d399;">● Melee ${dbk.melee_pct}% (${fmtSouls(dbk.melee)})</span>
                </div>
                <div class="dmg-bar" style="margin-bottom:12px;">
                  <div class="dmg-seg-bullet" style="width:${dbk.bullet_pct}%;"></div>
                  <div class="dmg-seg-ability" style="width:${dbk.ability_pct}%;"></div>
                  <div class="dmg-seg-melee" style="width:${dbk.melee_pct}%;"></div>
                </div>
              `
              : ""
          }
          ${
            topSrc.length
              ? topSrc
                  .map(
                    (s) => `
                    <div class="pm-source-row">
                      ${s.image ? `<img class="item-icon" style="width:22px;height:22px;" src="${escapeHtml(s.image)}" alt="" />` : `<span class="pill pill-muted" style="padding:2px 5px;font-size:9px;">DMG</span>`}
                      <div>
                        <div class="between" style="font-size:11.5px;margin-bottom:3px;">
                          <strong>${escapeHtml(s.name)}</strong>
                          <span class="mono">${s.damage.toLocaleString()} <span class="muted">(${s.pct}%)</span></span>
                        </div>
                        <div class="pm-mini-track">
                          <div class="pm-mini-fill" style="width:${Math.max(4, Math.round((s.damage / maxSrcDmg) * 100))}%;background:#a855f7;"></div>
                        </div>
                      </div>
                      <span></span>
                    </div>
                  `
                  )
                  .join("")
              : `<div class="muted" style="font-size:12px;">Per-ability breakdown unavailable for this match.</div>`
          }
        </div>

        <div class="card">
          <div class="card-header">
            <h3 class="card-title">Crowd Control, Healing & Tanking</h3>
            ${dbk?.cc_seconds ? `<span class="pill pill-sapphire">${dbk.cc_seconds}s CC</span>` : ""}
          </div>
          <div class="pm-souls-grid" style="margin-top:0;margin-bottom:12px;">
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Dmg Taken</span><strong class="mono">${fmtSouls(cx.damage_taken || fp?.damage_taken || 0)}</strong></div>
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Mitigated</span><strong class="mono" style="color:var(--good);">${fmtSouls(cx.damage_mitigated || dbk?.mitigated_total || 0)}</strong></div>
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Healing</span><strong class="mono" style="color:var(--good);">${fmtSouls(fp?.healing || 0)}</strong></div>
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Anti-Heal</span><strong class="mono" style="color:var(--amber);">${fmtSouls(cx.heal_prevented || 0)}</strong></div>
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Creep Dmg</span><strong class="mono">${fmtSouls(cx.creep_damage || 0)}</strong></div>
            <div class="pm-souls-chip"><span class="kpi-label" style="font-size:9.5px;">Obj Dmg</span><strong class="mono" style="color:var(--amber);">${fmtSouls(fp?.boss_damage || 0)}</strong></div>
          </div>
          ${
            ccList.length
              ? `<div class="kpi-label" style="margin-bottom:5px;">Crowd Control Applied</div>
                 <div class="flex" style="flex-wrap:wrap;margin-bottom:10px;">
                   ${ccList.map((c) => `<span class="pill pill-sapphire">${escapeHtml(c.kind)}: ${c.seconds}s</span>`).join("")}
                 </div>`
              : ""
          }
          ${
            mitList.length
              ? `<div class="kpi-label" style="margin-bottom:5px;">Damage Mitigated By</div>
                 <div class="flex" style="flex-wrap:wrap;margin-bottom:10px;">
                   ${mitList.map((m) => `<span class="pill pill-muted">${escapeHtml(m.kind)}: ${fmtSouls(m.amount)}</span>`).join("")}
                 </div>`
              : ""
          }
          ${
            healSrc.length
              ? `<div class="kpi-label" style="margin-bottom:5px;">Top Healing Sources</div>
                 <div class="flex" style="flex-wrap:wrap;">
                   ${healSrc.map((h) => `<span class="pill pill-good">${escapeHtml(h.name)}: ${fmtSouls(h.healing)}</span>`).join("")}
                 </div>`
              : ""
          }
        </div>
      </div>
    `;
  };

  const renderTimelineSection = () => {
    const rawEvents = [];
    for (const ev of d.events || []) {
      rawEvents.push({
        time_s: ev.time_s,
        cat: "obj",
        tone: ev.team === 0 ? "ev-amber" : "ev-sapphire",
        badge: ev.kind === "mid_boss" ? "MID-BOSS" : "OBJECTIVE",
        badgeTone: ev.kind === "mid_boss" ? "pill-amber" : ev.team === 0 ? "pill-amber" : "pill-sapphire",
        title: ev.title,
        detail: ev.detail,
      });
    }
    for (const dl of fp?.death_log || []) {
      rawEvents.push({
        time_s: dl.game_time_s,
        cat: "deaths",
        tone: "ev-danger",
        badge: "DEATH",
        badgeTone: "pill-danger",
        title: `${fp.personaname} killed by ${dl.killer_hero} (${dl.killer_name})`,
        detail: `TTK ${dl.time_to_kill_s}s · Respawn ${dl.death_duration_s}s`,
      });
    }
    for (const it of fp?.item_timeline || []) {
      rawEvents.push({
        time_s: it.game_time_s,
        cat: "items",
        tone: "ev-good",
        badge: it.tier ? `T${it.tier} BUY` : "ITEM",
        badgeTone: "pill-good",
        title: `${fp.personaname} bought ${it.name}`,
        detail: it.sold_time_s > 0 ? `Sold at ${fmtDuration(it.sold_time_s)}` : `${it.slot || "upgrade"}`,
      });
    }
    rawEvents.sort((a, b) => a.time_s - b.time_s);
    const filtered = state.drawerEventFilter === "all" ? rawEvents : rawEvents.filter((e) => e.cat === state.drawerEventFilter);

    return `
      <div class="card mt-12">
        <div class="card-header">
          <div>
            <h3 class="card-title">Team Souls Lead & Key Events</h3>
            <div class="muted" style="font-size:11px;margin-top:2px;">Hidden King (+) vs Archmother (−) · Top dots = Mid-Boss · Red bottom dots = ${escapeHtml(fp?.personaname || "Player")} deaths</div>
          </div>
        </div>
        ${renderSoulsTimeline(d.timeline, d.events, fp?.death_log || [])}
      </div>

      <div class="card mt-12">
        <div class="card-header">
          <div>
            <h3 class="card-title">Personal Soul Curve vs. Lobby Average</h3>
            <div class="muted" style="font-size:11px;margin-top:2px;">Green line = ${escapeHtml(fp?.personaname || "Player")} · Dashed gray = 12-player lobby average</div>
          </div>
        </div>
        ${renderPersonalSoulsChart(fp?.nw_series || [], d.timeline, fp?.personaname || "Player")}
      </div>

      ${
        (fp?.item_timeline || []).length
          ? `<div class="card mt-12">
              <div class="card-header">
                <h3 class="card-title">Item Purchase Order (${escapeHtml(fp.personaname)})</h3>
                <span class="muted" style="font-size:11.5px;">Chronological build timings (crossed-out = later sold)</span>
              </div>
              <div class="pm-item-buy-strip">
                ${fp.item_timeline
                  .map(
                    (it) => `
                    <div class="pm-item-buy-chip ${it.sold_time_s > 0 ? "sold" : ""}" title="${escapeHtml(it.name)} bought at ${fmtDuration(it.game_time_s)}${it.sold_time_s > 0 ? ` · sold at ${fmtDuration(it.sold_time_s)}` : ""}">
                      <img class="item-icon" style="width:22px;height:22px;" src="${escapeHtml(it.image || "")}" alt="" />
                      <div>
                        <div style="font-weight:600;line-height:1.15;">${escapeHtml(it.name)}</div>
                        <div class="muted mono" style="font-size:10px;">${fmtDuration(it.game_time_s)}</div>
                      </div>
                    </div>
                  `
                  )
                  .join("")}
              </div>
            </div>`
          : ""
      }

      <div class="card mt-12">
        <div class="card-header" style="flex-wrap:wrap;">
          <h3 class="card-title">Chronological Match Log (${filtered.length})</h3>
          <div class="segmented" id="pm-ev-filter">
            ${[
              ["all", "All"],
              ["obj", "Objectives & Boss"],
              ["deaths", `Deaths (${(fp?.death_log || []).length})`],
              ["items", "Item Buys"],
            ]
              .map(([k, lbl]) => `<button class="${state.drawerEventFilter === k ? "active" : ""}" data-ev-cat="${k}">${lbl}</button>`)
              .join("")}
          </div>
        </div>
        ${
          filtered.length
            ? `<div class="pm-timeline-list">
                ${filtered
                  .map(
                    (e) => `
                    <div class="pm-event-item ${e.tone}">
                      <span class="mono muted" style="font-weight:700;">${fmtDuration(e.time_s)}</span>
                      <div>
                        <strong>${escapeHtml(e.title)}</strong>
                        ${e.detail ? `<span class="muted" style="margin-left:6px;font-size:11px;">${escapeHtml(e.detail)}</span>` : ""}
                      </div>
                      <span class="pill ${e.badgeTone}">${e.badge}</span>
                    </div>
                  `
                  )
                  .join("")}
              </div>`
            : `<div class="muted" style="font-size:12px;">No events recorded in this category.</div>`
        }
      </div>
    `;
  };

  const renderCoachSection = () => {
    const c = fp?.coach;
    if (!c) {
      return `<div class="card mt-12"><div class="muted">Match coach data is not available for this player.</div></div>`;
    }
    const gainPts = Math.max(0, (c.potential_score || 0) - (c.current_score || 0));
    const phases = c.phases || [];
    const imps = c.improvements || [];
    const strs = c.strengths || [];
    const comps = perf.components || [];
    const basePts = perf.base ?? 48;
    const scoreVal = perf.score ?? c.current_score ?? 0;
    const missingTo100 = perf.missing_to_100 ?? Math.max(0, 100 - scoreVal);
    const totalGained = Number(perf.total_gained ?? comps.filter((x) => x.delta > 0).reduce((a, x) => a + x.delta, 0)).toFixed(1);
    const totalPenalties = Number(perf.total_penalties ?? comps.filter((x) => x.delta < 0).reduce((a, x) => a + Math.abs(x.delta), 0)).toFixed(1);
    const totalMissed = Number(perf.total_missed ?? comps.reduce((a, x) => a + Number(x.missed || 0), 0)).toFixed(1);
    const penBarPct = Math.min(missingTo100, Math.round(Number(totalPenalties)));
    const headroomBarPct = Math.max(0, 100 - scoreVal - penBarPct);

    const renderScoreAuditCard = () => {
      if (!comps.length) return "";
      return `
        <div class="card mt-12">
          <div class="card-header" style="flex-wrap:wrap;gap:10px;">
            <div>
              <h3 class="card-title">Why You Got ${scoreVal}/100 (And Where the Other ${missingTo100} Points Went)</h3>
              <div class="muted" style="font-size:12px;margin-top:2px;">
                Exact score math: <strong class="mono" style="color:var(--text-0);">${basePts} base</strong>
                + <strong class="mono" style="color:var(--good);">+${totalGained} gains</strong>
                − <strong class="mono" style="color:var(--danger);">${totalPenalties} penalties</strong>
                = <strong class="mono" style="color:var(--amber-bright);">${scoreVal}/100</strong>
                <span style="margin-left:6px;">(${missingTo100} pts away from 100)</span>
              </div>
            </div>
            <div class="flex" style="flex-wrap:wrap;gap:6px;">
              <span class="pill pill-good">Earned: ${scoreVal} pts</span>
              ${Number(totalPenalties) > 0 ? `<span class="pill pill-danger">Lost to Penalties: −${totalPenalties} pts</span>` : `<span class="pill pill-good">0 Penalties</span>`}
              <span class="pill pill-amber">Missing to 100: ${missingTo100} pts</span>
            </div>
          </div>

          <div class="pm-stacked-bar" style="height:12px;margin-bottom:10px;" title="Earned ${scoreVal} · Penalties ${totalPenalties} · Remaining headroom to 100">
            <div style="width:${Math.max(2, scoreVal)}%;background:var(--good);" title="Your Score: ${scoreVal}/100"></div>
            ${penBarPct > 0 ? `<div style="width:${penBarPct}%;background:var(--danger);" title="Direct Penalties below baseline: −${totalPenalties} pts"></div>` : ""}
            ${headroomBarPct > 0 ? `<div style="width:${headroomBarPct}%;background:var(--border-default);" title="Unclaimed bonus headroom: ${headroomBarPct} pts"></div>` : ""}
          </div>
          <div class="flex muted" style="font-size:11px;margin-bottom:12px;flex-wrap:wrap;gap:14px;">
            <span><strong style="color:var(--good);">● Earned (${scoreVal} pts)</strong>: Base ${basePts} + above-baseline gains</span>
            <span><strong style="color:var(--danger);">● Penalties (−${totalPenalties} pts)</strong>: Stats below baseline that subtracted points</span>
            <span><strong style="color:var(--text-1);">● Unclaimed Headroom</strong>: Bonus points available up to each stat's max cap</span>
          </div>

          <div class="table-wrap">
            <table class="data-table">
              <thead>
                <tr>
                  <th>Category</th>
                  <th>Your Stat</th>
                  <th>Why You Got This Score</th>
                  <th style="text-align:right;">Pts Earned</th>
                  <th style="text-align:right;">Pts Missed</th>
                  <th>Max Cap Target</th>
                </tr>
              </thead>
              <tbody>
                <tr style="background:var(--surface-2);">
                  <td><strong>Starting Baseline</strong></td>
                  <td class="mono muted">Match Played</td>
                  <td class="muted" style="font-size:12px;">Every player starts at 48/100 (average baseline across all categories)</td>
                  <td class="mono" style="text-align:right;font-weight:700;color:var(--text-0);">+${basePts}</td>
                  <td class="mono muted" style="text-align:right;">—</td>
                  <td class="muted" style="font-size:11.5px;">Fixed base</td>
                </tr>
                ${comps
                  .map((comp) => {
                    const delta = Number(comp.delta || 0);
                    const missed = Number(comp.missed || 0);
                    const maxD = Number(comp.max_delta ?? 0);
                    const sign = delta > 0 ? "+" : "";
                    const dCol = delta > 0 ? "var(--good)" : delta < 0 ? "var(--danger)" : "var(--text-2)";
                    const statusBadge =
                      delta < 0
                        ? `<span class="pill pill-danger" style="padding:1px 6px;font-size:9.5px;margin-left:5px;">Penalty</span>`
                        : missed <= 0.5
                        ? `<span class="pill pill-good" style="padding:1px 6px;font-size:9.5px;margin-left:5px;">Maxed</span>`
                        : "";
                    return `
                      <tr>
                        <td><strong>${escapeHtml(comp.label)}</strong>${statusBadge}</td>
                        <td class="mono" style="white-space:nowrap;">${escapeHtml(comp.value || "—")}</td>
                        <td class="muted" style="font-size:12px;">${escapeHtml(comp.why || `Baseline: ${comp.baseline || "—"}`)}</td>
                        <td class="mono" style="text-align:right;font-weight:800;color:${dCol};">${sign}${delta.toFixed(1)}</td>
                        <td class="mono" style="text-align:right;color:${missed > 0 ? "var(--amber-bright)" : "var(--good)"};">${missed > 0 ? `−${missed.toFixed(1)}` : "0.0"} <span class="muted" style="font-size:10px;">/ ${maxD > 0 ? `+${maxD}` : "0"}</span></td>
                        <td class="mono muted" style="font-size:11.5px;white-space:nowrap;">${escapeHtml(comp.max_target || "—")}</td>
                      </tr>
                    `;
                  })
                  .join("")}
              </tbody>
            </table>
          </div>
          <div class="muted" style="font-size:11.5px;margin-top:10px;line-height:1.45;">
            <strong>How the cap works:</strong> Categories offer up to <strong>+77 total bonus points</strong> above the 48 base (capped at 99/100). You had <strong>${totalMissed} pts</strong> of total unclaimed headroom across all categories (only <strong>${missingTo100} pts</strong> are needed to reach 100), so you don't need to max every single row — fixing your biggest red penalties and top 2 amber rows is enough to jump into A / S tier.
          </div>
        </div>
      `;
    };

    return `
      <div class="card mt-12">
        <div class="between" style="flex-wrap:wrap;gap:14px;">
          <div class="flex" style="gap:14px;">
            <img class="hero-icon" style="width:46px;height:46px;" src="${escapeHtml(fp.hero_icon || "")}" alt="" />
            <div>
              <div class="kpi-label">Post-Match Coach · ${escapeHtml(fp.personaname)} (${escapeHtml(fp.hero_name)})</div>
              <div style="font-size:15px;font-weight:700;margin-top:3px;line-height:1.35;">${escapeHtml(c.headline)}</div>
              <div class="flex mt-12" style="flex-wrap:wrap;gap:6px;margin-top:8px;">
                <span class="pill pill-muted" title="${escapeHtml(fp.rank?.description || "")}">Profile Rating: <strong style="color:${escapeHtml(fp.rank?.color || "#eab044")};margin-left:3px;">${escapeHtml(fmtRankMmr(fp.rank, { short: true }))}</strong></span>
                <span class="pill pill-amber">This Match Played Like: <strong style="margin-left:3px;">~${escapeHtml(c.match_performance_rank)} (${Number(c.match_performance_mmr || 0).toLocaleString()} MMR)</strong></span>
                <span class="pill pill-sapphire">KP ${c.kp_pct}% · Dmg Share ${c.dmg_share_pct}% · Obj ${c.obj_share_pct}%</span>
              </div>
            </div>
          </div>
          <div style="text-align:right;min-width:170px;">
            <div class="kpi-label">Score Potential</div>
            <div class="mono" style="font-size:20px;font-weight:800;margin-top:3px;">
              <span>${escapeHtml(perf.grade || "—")} (${c.current_score})</span>
              <span class="muted" style="margin:0 4px;">→</span>
              <span style="color:var(--good);">${escapeHtml(c.potential_grade)} (${c.potential_score})</span>
            </div>
            ${gainPts > 0 ? `<div class="muted" style="font-size:11px;">+${gainPts} score pts recoverable</div>` : `<div class="delta-pos" style="font-size:11px;">Near optimal ceiling</div>`}
          </div>
        </div>
      </div>

      ${renderScoreAuditCard()}

      <div class="pm-phase-grid mt-12">
        ${phases
          .map(
            (ph) => `
            <div class="card" style="padding:14px 16px;">
              <div class="between">
                <div>
                  <div class="kpi-label">${escapeHtml(ph.window)}</div>
                  <strong style="font-size:14px;">${escapeHtml(ph.phase)}</strong>
                </div>
                <span class="pill pill-${escapeHtml(ph.tone)}">${escapeHtml(ph.verdict)}</span>
              </div>
              <div class="muted" style="font-size:12px;margin-top:8px;line-height:1.45;">${escapeHtml(ph.summary)}</div>
            </div>
          `
          )
          .join("")}
      </div>

      <div class="grid-asymmetric mt-12">
        <div class="card">
          <div class="card-header">
            <div>
              <h3 class="card-title">How to Improve Your Score & MMR</h3>
              <div class="muted" style="font-size:11.5px;margin-top:2px;">Ranked by rating impact based on this match's telemetry</div>
            </div>
            <button id="btn-copy-coach-note" class="btn btn-sm">Copy to Note</button>
          </div>
          ${
            imps.length
              ? `<div style="display:flex;flex-direction:column;gap:9px;">
                  ${imps
                    .map(
                      (im) => `
                      <div class="alert-banner ${escapeHtml(im.tone)}">
                        <div class="between" style="flex-wrap:wrap;">
                          <strong>${escapeHtml(im.title)}</strong>
                          <span class="pill pill-${escapeHtml(im.tone)}">${escapeHtml(im.priority)} · +${im.est_pts} pts</span>
                        </div>
                        <span>${escapeHtml(im.detail)}</span>
                      </div>
                    `
                    )
                    .join("")}
                </div>`
              : `<div class="alert-banner good"><strong>No major leaks detected!</strong><span>You outperformed benchmark targets across deaths, souls, objectives, and teamfights.</span></div>`
          }
        </div>

        <div class="card">
          <div class="card-header"><h3 class="card-title">What You Did Well</h3></div>
          ${
            strs.length
              ? `<div style="display:flex;flex-direction:column;gap:8px;">
                  ${strs
                    .map(
                      (st) => `
                      <div class="alert-banner good">
                        <strong>${escapeHtml(st.label)}</strong>
                        <span>${escapeHtml(st.detail)}</span>
                      </div>
                    `
                    )
                    .join("")}
                </div>`
              : `<div class="muted" style="font-size:12px;">Focus on the priority action items on the left to build a repeatable win condition.</div>`
          }
          ${
            c.nemesis
              ? `<div class="alert-banner danger mt-12">
                   <strong>Match Nemesis: ${escapeHtml(c.nemesis.hero)}</strong>
                   <span>Killed ${escapeHtml(fp.personaname)} ${c.nemesis.count} times (avg TTK ${c.nemesis.avg_ttk}s). Review their deaths in the Timeline tab and plan an earlier counter-item.</span>
                 </div>`
              : ""
          }
        </div>
      </div>
    `;
  };

  const renderTeamTable = (title, color, players, won) => `
    <div class="card mt-12" style="border-top:3px solid ${color};">
      <div class="card-header">
        <h3 class="card-title" style="color:${color}">${title} ${won ? "— VICTORY" : ""}</h3>
        <span class="muted" style="font-size:11.5px;">Click any row to inspect & coach that player</span>
      </div>
      <div class="table-wrap">
        <table class="data-table">
          <thead><tr><th>Player / Hero</th><th>Rating / MMR</th><th>Grade</th><th>K/D/A</th><th>Souls</th><th>Dmg</th><th>Obj</th><th>Items</th><th></th></tr></thead>
          <tbody>
            ${players
              .map(
                (p) => `
                <tr class="clickable ${p.account_id === state.drawerFocusAccountId ? "row-self" : ""}" data-drawer-focus="${p.account_id}">
                  <td><div class="hero-cell"><img class="hero-icon" src="${escapeHtml(p.hero_icon || "")}" alt="" /><div><strong>${escapeHtml(p.personaname)}</strong><div class="muted" style="font-size:11px;">${escapeHtml(p.hero_name)}${p.level ? ` · Lv${p.level}` : ""}</div></div></div></td>
                  <td><span style="color:${escapeHtml(p.rank?.color || "#7b849b")};font-weight:600;font-size:11.5px;" title="${escapeHtml(p.rank?.description || "")}">${escapeHtml(fmtRankMmr(p.rank, { short: true }))}</span></td>
                  <td>${p.performance ? `<span class="pill pill-${escapeHtml(p.performance.tone)}" title="Score ${p.performance.score}/100">${escapeHtml(p.performance.grade)} · ${p.performance.score}</span>` : "—"}</td>
                  <td class="mono">${p.kills}/${p.deaths}/${p.assists}</td>
                  <td class="mono">${fmtSouls(p.net_worth)} <span class="muted">(${Math.round(p.souls_per_min)}/m)</span></td>
                  <td class="mono">${fmtSouls(p.player_damage)}</td>
                  <td class="mono">${fmtSouls(p.boss_damage)}</td>
                  <td><div class="item-strip">${(p.items || []).map((it) => `<img class="item-icon" src="${escapeHtml(it.image || "")}" title="${escapeHtml(it.name)}" alt="" />`).join("")}</div></td>
                  <td>${!p.is_self ? `<button class="btn btn-sm" data-drawer-cmp="${p.account_id}">Vs</button>` : ""}</td>
                </tr>
              `
              )
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;

  const backLabel = TAB_TITLES[state.returnTab] || "Play Session";
  body.innerHTML = `
    <div class="topbar" style="margin-bottom:14px;">
      <div class="flex" style="gap:12px;flex-wrap:wrap;">
        <button id="btn-pm-back" class="btn btn-sm">← Back to ${escapeHtml(backLabel)}</button>
        <div>
          <h1 class="page-title" style="font-size:21px;">Match #${d.match_id}</h1>
          <div class="page-sub" style="font-size:12.5px;">Duration ${fmtDuration(d.duration_s)} · ${fmtTimeAgo(d.start_time)}${d.team0_avg_rank ? ` · Avg Rating: ${escapeHtml(fmtRankMmr(d.team0_avg_rank, { short: true }))} vs ${escapeHtml(fmtRankMmr(d.team1_avg_rank, { short: true }))}` : ""}</div>
        </div>
      </div>
      <div class="toolbar">
        ${lr.souls_rank ? `<span class="pill pill-amber">#${lr.souls_rank} Souls</span>` : ""}
        ${lr.damage_rank ? `<span class="pill pill-sapphire">#${lr.damage_rank} Hero Dmg</span>` : ""}
        ${lr.objective_rank ? `<span class="pill pill-good">#${lr.objective_rank} Obj Dmg</span>` : ""}
        ${lr.kda_rank ? `<span class="pill pill-muted">#${lr.kda_rank} KDA</span>` : ""}
      </div>
    </div>

    <div class="pm-team-summary mt-12">
      <div>
        <div style="font-weight:800;color:var(--amber);font-size:14px;">Hidden King ${d.winning_team === 0 ? "★ VICTORY" : ""}</div>
        <div class="muted mono" style="font-size:11.5px;margin-top:3px;">
          ${t0.kills ?? 0} Kills · ${fmtSouls(t0.net_worth ?? 0)} Souls · ${fmtSouls(t0.player_damage ?? 0)} Dmg · ${t0.objectives ?? 0} Obj${t0.mid_bosses ? ` · ${t0.mid_bosses} Mid-Boss` : ""}
        </div>
      </div>
      <div class="mono" style="font-size:18px;font-weight:800;text-align:center;">
        <span style="color:var(--amber);">${t0.kills ?? 0}</span>
        <span class="muted" style="margin:0 6px;">—</span>
        <span style="color:var(--sapphire);">${t1.kills ?? 0}</span>
      </div>
      <div style="text-align:right;">
        <div style="font-weight:800;color:var(--sapphire);font-size:14px;">${d.winning_team === 1 ? "VICTORY ★ " : ""}Archmother</div>
        <div class="muted mono" style="font-size:11.5px;margin-top:3px;">
          ${t1.kills ?? 0} Kills · ${fmtSouls(t1.net_worth ?? 0)} Souls · ${fmtSouls(t1.player_damage ?? 0)} Dmg · ${t1.objectives ?? 0} Obj${t1.mid_bosses ? ` · ${t1.mid_bosses} Mid-Boss` : ""}
        </div>
      </div>
    </div>

    <div class="between mt-12" style="flex-wrap:wrap;gap:10px;">
      <div class="segmented" id="pm-tab-seg">
        ${[
          ["overview", "Overview & Breakdowns"],
          ["coach", "Match Coach"],
          ["timeline", "Timeline & Item Order"],
          ["scoreboard", "Full Scoreboard"],
        ]
          .map(([k, lbl]) => `<button class="${state.drawerTab === k ? "active" : ""}" data-pm-tab="${k}">${lbl}</button>`)
          .join("")}
      </div>
      <div class="flex">
        <span class="kpi-label">Inspect Player:</span>
        <select id="pm-focus-select" class="select" style="padding:5px 30px 5px 10px;font-size:12px;">
          ${allPlayers
            .map(
              (p) => `<option value="${p.account_id}" ${p.account_id === state.drawerFocusAccountId ? "selected" : ""}>${p.is_self ? "★ " : ""}${escapeHtml(p.personaname)} (${escapeHtml(p.hero_name)})</option>`
            )
            .join("")}
        </select>
      </div>
    </div>

    ${
      state.drawerTab === "overview"
        ? `
          <div class="grid-2 mt-12">
            ${renderScoreBreakdownCard()}
            ${renderSoulsBreakdownCard()}
          </div>
          ${renderCombatMatrixCard()}
          <div class="card mt-12">
            <div class="card-header">
              <h3 class="card-title">Team Souls Lead Over Time (Hidden King + / Archmother −)</h3>
              <button id="btn-pm-goto-timeline" class="btn btn-sm">Full Timeline & Item Order →</button>
            </div>
            ${renderSoulsTimeline(d.timeline, d.events, fp?.death_log || [])}
          </div>
        `
        : state.drawerTab === "coach"
        ? renderCoachSection()
        : state.drawerTab === "timeline"
        ? renderTimelineSection()
        : `
          ${renderTeamTable("Hidden King", "var(--amber)", d.team0_players || [], d.winning_team === 0)}
          ${renderTeamTable("Archmother", "var(--sapphire)", d.team1_players || [], d.winning_team === 1)}
        `
    }

    <div class="card mt-16">
      <div class="card-header"><h3 class="card-title">Personal Coaching Note</h3><span class="muted" style="font-size:12px;">Saved locally in SQLite</span></div>
      <textarea id="match-note-text" class="textarea" rows="3" style="width:100%;" placeholder="What went well? What caused deaths or missed timings?">${escapeHtml(d.note?.note || "")}</textarea>
      <div class="between mt-12">
        <input id="match-note-tags" class="input" style="flex:1;" placeholder="Tags (comma-separated)" value="${escapeHtml((d.note?.tags || []).join(", "))}" />
        <button id="btn-save-note" class="btn btn-primary btn-sm">Save Note</button>
      </div>
    </div>
  `;

  document.getElementById("btn-pm-back")?.addEventListener("click", () => closeDrawer());

  body.querySelectorAll("#pm-tab-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.drawerTab = btn.dataset.pmTab;
      renderMatchDrawer();
    });
  });

  document.getElementById("pm-focus-select")?.addEventListener("change", (e) => {
    state.drawerFocusAccountId = Number(e.target.value);
    renderMatchDrawer();
  });

  document.getElementById("btn-pm-goto-timeline")?.addEventListener("click", () => {
    state.drawerTab = "timeline";
    renderMatchDrawer();
  });

  document.getElementById("btn-copy-coach-note")?.addEventListener("click", async () => {
    const c = fp?.coach;
    if (!c) return;
    const bullets = (c.improvements || []).slice(0, 3).map((im) => `• ${im.title}`).join("\n");
    const text = `${c.headline}${bullets ? `\n${bullets}` : ""}`;
    const noteEl = document.getElementById("match-note-text");
    if (noteEl) noteEl.value = text;
    const saved = await api.saveMatchNote(d.match_id, text, ["coach"]);
    d.note = saved?.note || { note: text, tags: ["coach"] };
    toast("Coach takeaways saved to match note!", "good");
    if (state.tab === "session") loadSessionTab();
  });

  body.querySelectorAll("#pm-ev-filter button").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.drawerEventFilter = btn.dataset.evCat;
      renderMatchDrawer();
    });
  });

  body.querySelectorAll("tr[data-drawer-focus]").forEach((row) => {
    row.addEventListener("click", (e) => {
      if (e.target.closest("[data-drawer-cmp]")) return;
      state.drawerFocusAccountId = Number(row.dataset.drawerFocus);
      state.drawerTab = "overview";
      renderMatchDrawer();
    });
  });

  body.querySelectorAll("[data-drawer-cmp]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.getElementById("match-drawer")?.classList.add("hidden");
      state.compareMode = "player";
      state.compareAccountB = Number(btn.dataset.drawerCmp);
      switchTab("compare");
    });
  });

  document.getElementById("btn-save-note")?.addEventListener("click", async () => {
    const note = document.getElementById("match-note-text").value;
    const tags = document.getElementById("match-note-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
    const saved = await api.saveMatchNote(d.match_id, note, tags);
    d.note = saved?.note || { note, tags };
    toast("Coaching note saved", "good");
  });
}

function buildLiveRealTimeCoach(liveData, player, allPlayers) {
  const ls = player.live_stats || {};
  const perf = ls.performance || {};
  const sb = ls.souls_breakdown || {};
  const elapsedS = Math.max(60, Number(liveData.duration_s || 60));
  const mins = elapsedS / 60;

  const phase =
    mins < 10
      ? { label: "Early Laning (0–10m)", tone: "pill-sapphire" }
      : mins < 22
      ? { label: "Mid-Game Skirmishes (10–22m)", tone: "pill-amber" }
      : { label: "Late Game & Mid-Boss (22m+)", tone: "pill-danger" };

  const curScore = Number(perf.score ?? 50);
  const nextThreshold =
    curScore < 55
      ? { grade: "B-", pts: 55 }
      : curScore < 65
      ? { grade: "B+", pts: 65 }
      : curScore < 75
      ? { grade: "A", pts: 75 }
      : curScore < 85
      ? { grade: "S", pts: 85 }
      : { grade: "S+", pts: 92 };
  const ptsNeeded = Math.max(0, nextThreshold.pts - curScore);

  const isOnAlly = (liveData.ally_team?.players || []).some((x) => x.account_id === player.account_id);
  const enemies = (isOnAlly ? liveData.enemy_team?.players : liveData.ally_team?.players) || [];
  const enemyLive = enemies.filter((e) => e.live_stats);

  const rankOf = (getter) => {
    const sorted = [...allPlayers].sort((a, b) => (getter(b) || 0) - (getter(a) || 0));
    return sorted.findIndex((x) => x.account_id === player.account_id) + 1;
  };
  const rScore = rankOf((x) => x.live_stats?.performance?.score);
  const rSouls = rankOf((x) => x.live_stats?.net_worth);
  const rDmg = rankOf((x) => x.live_stats?.hero_damage);
  const rObj = rankOf((x) => x.live_stats?.obj_damage);

  const lobbyAvgSpm =
    allPlayers.reduce((a, x) => a + Number(x.live_stats?.souls_per_min || 0), 0) / Math.max(1, allPlayers.length);
  const lobbyAvgDpm =
    allPlayers.reduce((a, x) => a + Number(x.live_stats?.damage_per_min || 0), 0) / Math.max(1, allPlayers.length);

  const actions = [];
  const strengths = [];

  // 1. Unspent Souls Spike (most immediate real-time win lever!)
  const bag = Number(ls.unspent_souls || 0);
  if (bag >= 2800) {
    const spike = bag >= 6400 ? "a Tier 4 (6,400) powerspike" : bag >= 3200 ? "a Tier 3 (3,200) item" : "a 1,600+ upgrade";
    actions.push({
      priority: 100,
      tone: bag >= 4500 ? "danger" : "warn",
      tag: "IMMEDIATE SHOP",
      title: `Spend ${fmtSouls(bag)} unspent souls before your next fight`,
      metric: `Bag: ${bag.toLocaleString()} souls`,
      advice: `You're sitting on enough souls for ${spike}. Dip to a lane shop before contesting the next skirmish so you don't fight down an item slot.`,
    });
  } else if (mins >= 6) {
    strengths.push("Efficient spending (low idle bag)");
  }

  // 2. Survivability & Feeding Control
  const deathsPer10 = (Number(ls.deaths || 0) / mins) * 10;
  if ((ls.deaths || 0) >= 3 && deathsPer10 >= 2.2) {
    const topEnemyKiller = [...enemyLive].sort(
      (a, b) => (b.live_stats?.hero_damage || 0) - (a.live_stats?.hero_damage || 0)
    )[0];
    const threatText = topEnemyKiller
      ? ` Watch out for ${topEnemyKiller.personaname} (${topEnemyKiller.hero_name}, ${topEnemyKiller.live_stats.kills}/${topEnemyKiller.live_stats.deaths} · ${fmtSouls(topEnemyKiller.live_stats.hero_damage)} Dmg).`
      : "";
    actions.push({
      priority: 92,
      tone: deathsPer10 >= 3.0 ? "danger" : "warn",
      tag: "SURVIVABILITY",
      title: `Cut deaths (${ls.deaths} in ${Math.round(mins)}m · ${deathsPer10.toFixed(1)}/10m pace)`,
      metric: `Target: < 1.8 deaths / 10m`,
      advice: `Play one stamina bar safer and pick up a defensive Barrier, Bullet/Spirit Armor, or Debuff Remover.${threatText}`,
    });
  } else if ((ls.deaths || 0) <= 2 && mins >= 10) {
    strengths.push(`Low deaths (${ls.deaths}D in ${Math.round(mins)}m)`);
  }

  // 3. Anti-Heal Counter Check against high-healing enemies
  const topEnemyHealer = [...enemyLive].sort((a, b) => (b.live_stats?.healing || 0) - (a.live_stats?.healing || 0))[0];
  const equippedNames = (ls.items || []).map((it) => (it.name || "").toLowerCase());
  const hasAntiHeal = equippedNames.some(
    (n) => n.includes("healbane") || n.includes("toxic") || n.includes("decay") || n.includes("inhibitor") || n.includes("crippling")
  );
  if (topEnemyHealer && (topEnemyHealer.live_stats?.healing || 0) >= 7500 && mins >= 10 && !hasAntiHeal) {
    actions.push({
      priority: 86,
      tone: "warn",
      tag: "COUNTER-BUILD",
      title: `Buy anti-heal vs ${topEnemyHealer.hero_name} (${fmtSouls(topEnemyHealer.live_stats.healing)} healing)`,
      metric: `No anti-heal item equipped`,
      advice: `${topEnemyHealer.personaname} (${topEnemyHealer.hero_name}) is sustaining fights. Adding Healbane, Toxic Bullets, or Decay will cut their sustain immediately.`,
    });
  }

  // 4. Economy & Soul Source Breakdown Coaching
  const spm = Number(ls.souls_per_min || 0);
  const targetSpm = Math.max(1050, Math.round(lobbyAvgSpm * 1.05));
  const segs = sb.segments || [];
  const jungleSeg = segs.find((s) => (s.label || "").toLowerCase().includes("jungle"));
  const deniesSeg = segs.find((s) => (s.label || "").toLowerCase().includes("den"));
  if (spm < targetSpm * 0.92 && mins >= 5) {
    let farmTip = "Catch unattended side-lane trooper waves instead of hovering mid.";
    if (mins >= 8 && (jungleSeg?.pct || 0) < 6) {
      farmTip = `Jungle camps are only ${jungleSeg?.pct || 0}% of your souls — clear nearby neutral camps & Sinner's Sacrifice between waves.`;
    } else if (mins < 10 && (ls.denies || 0) <= 1) {
      farmTip = "Secure your own soul orbs and contest enemy orbs in lane — even 3–4 denies creates an early 1k lead.";
    }
    actions.push({
      priority: 82,
      tone: "warn",
      tag: "ECONOMY PACE",
      title: `Boost farm pace (${Math.round(spm)}/m vs ${targetSpm}/m target)`,
      metric: `#${rSouls} in lobby · CS ${ls.last_hits || 0}/${ls.denies || 0}`,
      advice: farmTip,
    });
  } else if (rSouls <= 3) {
    strengths.push(`#${rSouls} Souls (${Math.round(spm)}/m)`);
  }

  // 5. Objective Pressure
  const objDpm = Number(ls.obj_damage_per_min || 0);
  const targetObjDpm = mins < 10 ? 90 : 150;
  if (mins >= 7 && objDpm < targetObjDpm) {
    actions.push({
      priority: 76,
      tone: "amber",
      tag: "OBJECTIVES",
      title: `Increase objective pressure (${Math.round(objDpm)}/m vs ${targetObjDpm}/m target)`,
      metric: `Total Obj Dmg: ${fmtSouls(ls.obj_damage || 0)} (#${rObj})`,
      advice:
        mins < 12
          ? "After forcing an enemy back or getting a lane kill, put magazine damage into the Guardian before backing."
          : "Convert every pick or pushed wave into Walker/Shrine chip damage — objective damage is one of the fastest score boosters.",
    });
  } else if (rObj <= 3 && (ls.obj_damage || 0) >= 1500) {
    strengths.push(`#${rObj} Objective Damage (${fmtSouls(ls.obj_damage)})`);
  }

  // 6. Combat / Hero Damage Participation
  const dpm = Number(ls.damage_per_min || 0);
  const targetDpm = Math.max(700, Math.round(lobbyAvgDpm));
  if (mins >= 8 && dpm < targetDpm * 0.8) {
    actions.push({
      priority: 72,
      tone: "amber",
      tag: "FIGHT IMPACT",
      title: `Raise hero damage impact (${Math.round(dpm)}/m vs ${targetDpm}/m lobby avg)`,
      metric: `Hero Dmg: ${fmtSouls(ls.hero_damage || 0)} (#${rDmg})`,
      advice: "Rotate to Soul Urn deliveries and Walker defenses with your team, or slot your next core Weapon/Spirit damage upgrade.",
    });
  } else if (rDmg <= 3 && (ls.hero_damage || 0) >= 5000) {
    strengths.push(`#${rDmg} Hero Damage (${fmtSouls(ls.hero_damage)})`);
  }

  if ((deniesSeg?.amount || 0) >= 400 || (ls.denies || 0) >= 5) {
    strengths.push(`Strong orb control (${ls.denies || 0} denies)`);
  }
  if (rScore <= 2) {
    strengths.push(`#${rScore} Live Score in lobby`);
  }

  actions.sort((a, b) => b.priority - a.priority);

  if (!actions.length) {
    actions.push({
      priority: 50,
      tone: "good",
      tag: "ON PACE",
      title: `Strong live pace (${perf.grade || "A"} · ${curScore}/100, #${rScore} in lobby)`,
      metric: `${Math.round(spm)}/m Souls · ${Math.round(dpm)}/m Dmg`,
      advice:
        mins >= 20
          ? "Protect your lead: don't overextend solo without vision, spend souls before Mid-Boss fights, and push objectives with your team."
          : "Keep pressing your advantage — shove waves into Walkers, steal enemy jungle camps, and run the Soul Urn.",
    });
  }

  return {
    phase,
    curScore,
    nextThreshold,
    ptsNeeded,
    ranks: { score: rScore, souls: rSouls, dmg: rDmg, obj: rObj },
    actions: actions.slice(0, 4),
    strengths: strengths.slice(0, 5),
  };
}

function renderLiveScoreTab(liveData, allPlayers) {
  const focusId =
    allPlayers.find((p) => p.account_id === state.liveScoreFocusId)?.account_id ||
    allPlayers.find((p) => p.is_self)?.account_id ||
    allPlayers[0]?.account_id;
  state.liveScoreFocusId = focusId;

  const p = allPlayers.find((x) => x.account_id === focusId) || allPlayers[0];
  const ls = p.live_stats || {};
  const perf = ls.performance || {};
  const sb = ls.souls_breakdown || {};
  const segs = (sb.segments || []).filter((s) => s.amount > 0);
  const comps = perf.components || [];
  const coach = buildLiveRealTimeCoach(liveData, p, allPlayers);

  const aTeam = liveData.ally_team || {};
  const eTeam = liveData.enemy_team || {};
  const aCol = aTeam.team === 0 ? "var(--amber)" : "var(--sapphire)";
  const eCol = eTeam.team === 0 ? "var(--amber)" : "var(--sapphire)";

  const teamMetrics = [
    { label: "Kills", a: Number(aTeam.live_kills || 0), e: Number(eTeam.live_kills || 0), fmt: (v) => String(v) },
    { label: "Souls", a: Number(aTeam.net_worth || 0), e: Number(eTeam.net_worth || 0), fmt: fmtSouls },
    { label: "Hero Dmg", a: Number(aTeam.live_damage || 0), e: Number(eTeam.live_damage || 0), fmt: fmtSouls },
    { label: "Obj Dmg", a: Number(aTeam.live_obj_damage || 0), e: Number(eTeam.live_obj_damage || 0), fmt: fmtSouls },
    { label: "Healing", a: Number(aTeam.live_healing || 0), e: Number(eTeam.live_healing || 0), fmt: fmtSouls },
  ];

  return `
    <div class="between" style="flex-wrap:wrap;gap:10px;margin-bottom:12px;">
      <div class="flex" style="flex-wrap:wrap;gap:8px;">
        <span class="pill ${coach.phase.tone}">${escapeHtml(coach.phase.label)}</span>
        <span class="pill pill-good">#${coach.ranks.score} Live Score</span>
        <span class="pill pill-amber">#${coach.ranks.souls} Souls (${Math.round(ls.souls_per_min || 0)}/m)</span>
        <span class="pill pill-sapphire">#${coach.ranks.dmg} Hero Dmg (${Math.round(ls.damage_per_min || 0)}/m)</span>
        <span class="pill pill-muted">#${coach.ranks.obj} Obj Dmg (${Math.round(ls.obj_damage_per_min || 0)}/m)</span>
        ${ls.unspent_souls ? `<span class="pill ${ls.unspent_souls >= 2800 ? "pill-warn" : "pill-muted"}">Bag: ${fmtSouls(ls.unspent_souls)} unspent</span>` : ""}
      </div>
      <div class="flex">
        <span class="kpi-label">Coaching Player:</span>
        <select id="live-score-player" class="select" style="padding:5px 30px 5px 10px;font-size:12px;">
          ${allPlayers
            .map(
              (pl) =>
                `<option value="${pl.account_id}" ${pl.account_id === focusId ? "selected" : ""}>${pl.is_self ? "★ " : ""}${escapeHtml(pl.personaname)} (${escapeHtml(pl.hero_name)}) · ${escapeHtml(pl.live_stats?.performance?.grade || "—")} ${pl.live_stats?.performance?.score ?? 0}</option>`
            )
            .join("")}
        </select>
      </div>
    </div>

    <div class="grid-asymmetric" style="margin-bottom:14px;">
      <div class="card">
        <div class="card-header" style="margin-bottom:10px;">
          <div class="flex" style="gap:12px;">
            ${renderReadinessRing(coach.curScore)}
            <div>
              <div class="flex" style="gap:6px;flex-wrap:wrap;">
                <h3 class="card-title" style="font-size:14px;">Real-Time Coach · ${escapeHtml(p.personaname)}</h3>
                <span class="pill pill-${escapeHtml(perf.tone || "muted")}" style="font-size:12px;">${escapeHtml(perf.grade || "—")} · ${coach.curScore}/100</span>
              </div>
              <div class="muted" style="font-size:12px;margin-top:3px;">
                ${escapeHtml(p.hero_name)} · Lv ${ls.level || 0} · <span class="mono">${ls.kills}/${ls.deaths}/${ls.assists}</span>
                ${coach.ptsNeeded > 0 ? ` · <strong style="color:var(--amber-bright);">+${coach.ptsNeeded} pts to reach ${coach.nextThreshold.grade}</strong>` : ` · <strong style="color:var(--good);">Peak S+ Pace!</strong>`}
              </div>
            </div>
          </div>
          <span class="pill pill-muted" style="font-size:10.5px;">Updates every 20s</span>
        </div>

        <div style="display:flex;flex-direction:column;gap:8px;">
          ${coach.actions
            .map(
              (a) => `
              <div class="live-coach-action ${a.tone}">
                <div class="between" style="flex-wrap:wrap;gap:6px;">
                  <div class="flex" style="gap:6px;">
                    <span class="pill pill-${a.tone === "good" ? "good" : a.tone === "danger" ? "danger" : a.tone === "warn" ? "warn" : "amber"}" style="padding:1px 7px;font-size:9.5px;">${escapeHtml(a.tag)}</span>
                    <strong style="font-size:12.5px;">${escapeHtml(a.title)}</strong>
                  </div>
                  <span class="muted mono" style="font-size:11px;">${escapeHtml(a.metric)}</span>
                </div>
                <div class="muted" style="font-size:12px;line-height:1.4;">${escapeHtml(a.advice)}</div>
              </div>
            `
            )
            .join("")}
        </div>

        ${
          coach.strengths.length
            ? `<div class="flex mt-12" style="flex-wrap:wrap;gap:6px;">
                 <span class="kpi-label">Working Well:</span>
                 ${coach.strengths.map((s) => `<span class="pill pill-good">${escapeHtml(s)}</span>`).join("")}
               </div>`
            : ""
        }
      </div>

      <div class="card">
        <div class="card-header" style="margin-bottom:10px;">
          <h3 class="card-title">Live Team Totals</h3>
          <span class="muted mono" style="font-size:11.5px;">
            <span style="color:${aCol};font-weight:700;">${escapeHtml(aTeam.name || "Team A")}</span>
            vs
            <span style="color:${eCol};font-weight:700;">${escapeHtml(eTeam.name || "Team B")}</span>
          </span>
        </div>
        ${teamMetrics
          .map((m) => {
            const maxV = Math.max(1, m.a, m.e);
            const aPct = Math.round((m.a / maxV) * 100);
            const ePct = Math.round((m.e / maxV) * 100);
            return `
              <div class="live-stat-compare">
                <strong class="mono" style="color:${m.a >= m.e ? aCol : "var(--text-1)"};">${m.fmt(m.a)}</strong>
                <div class="live-cmp-track right"><div class="live-cmp-fill" style="width:${aPct}%;background:${aCol};"></div></div>
                <span class="muted" style="text-align:center;font-size:11px;font-weight:600;">${m.label}</span>
                <div class="live-cmp-track"><div class="live-cmp-fill" style="width:${ePct}%;background:${eCol};"></div></div>
                <strong class="mono" style="text-align:right;color:${m.e >= m.a ? eCol : "var(--text-1)"};">${m.fmt(m.e)}</strong>
              </div>
            `;
          })
          .join("")}
        <div class="mt-12" style="padding-top:10px;border-top:1px solid var(--border-subtle);">
          <div class="kpi-label" style="margin-bottom:6px;">Equipped Upgrades (${(ls.items || []).length})</div>
          <div class="live-items-bar">
            ${
              (ls.items || []).length
                ? ls.items
                    .map(
                      (it) =>
                        `<img class="live-item-icon slot-${escapeHtml(it.slot || "weapon")}" style="width:26px;height:26px;" src="${escapeHtml(it.image || "")}" title="${escapeHtml(it.name || "Item")}${it.tier ? ` (Tier ${escapeHtml(it.tier)} · ${escapeHtml(it.slot || "")})` : ""}" alt="" />`
                    )
                    .join("")
                : `<span class="muted" style="font-size:11.5px;">No items purchased yet</span>`
            }
          </div>
        </div>
      </div>
    </div>

    <div class="grid-2" style="margin-bottom:14px;">
      <div class="card">
        <div class="card-header">
          <div>
            <h3 class="card-title">Live Performance Score Breakdown</h3>
            <div class="muted" style="font-size:11.5px;margin-top:2px;">Base ${perf.base ?? 48} pts + live category modifiers</div>
          </div>
          <span class="pill pill-${escapeHtml(perf.tone || "muted")}" style="font-size:12.5px;">${escapeHtml(perf.grade || "—")} · ${perf.score ?? 0}/100</span>
        </div>
        ${comps
          .map((c) => {
            const sign = c.delta > 0 ? "+" : "";
            const col = c.delta > 0 ? "var(--good)" : c.delta < 0 ? "var(--danger)" : "var(--text-2)";
            const barCol = c.pct >= 62 ? "var(--good)" : c.pct >= 42 ? "var(--amber)" : "var(--danger)";
            return `
              <div class="pm-score-row">
                <div>
                  <strong>${escapeHtml(c.label)}</strong>
                  <div class="muted mono" style="font-size:10.5px;">${escapeHtml(c.value)}</div>
                </div>
                <div class="pm-mini-track">
                  <div class="pm-mini-fill" style="width:${Math.max(5, Math.min(100, c.pct || 0))}%;background:${barCol};"></div>
                </div>
                <div class="mono" style="text-align:right;font-weight:700;color:${col};">${sign}${c.delta}</div>
              </div>
            `;
          })
          .join("")}
      </div>

      <div class="card">
        <div class="card-header">
          <div>
            <h3 class="card-title">Live Souls Breakdown</h3>
            <div class="muted" style="font-size:11.5px;margin-top:2px;">Net Worth: <strong class="mono" style="color:var(--amber-bright);">${Number(ls.net_worth || 0).toLocaleString()}</strong> (${Math.round(ls.souls_per_min || 0)}/m)</div>
          </div>
          <span class="pill pill-muted mono">CS ${ls.last_hits || 0} / ${ls.denies || 0}</span>
        </div>
        <div class="pm-stacked-bar">
          ${segs.map((s) => `<div style="width:${Math.max(1, s.pct)}%;background:${s.color};" title="${escapeHtml(s.label)}: ${s.amount.toLocaleString()} (${s.pct}%)"></div>`).join("")}
        </div>
        <div class="pm-souls-grid">
          ${(sb.segments || [])
            .map(
              (s) => `
              <div class="pm-souls-chip">
                <div class="between" style="font-size:11px;">
                  <span style="color:${s.color};font-weight:700;">● ${escapeHtml(s.label)}</span>
                  <span class="muted mono">${s.pct}%</span>
                </div>
                <strong class="mono" style="font-size:14px;">${Number(s.amount || 0).toLocaleString()}</strong>
              </div>
            `
            )
            .join("")}
        </div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <h3 class="card-title">Live Lobby Score Leaderboard</h3>
        <span class="muted" style="font-size:11.5px;">Click any row to switch Real-Time Coach &amp; Breakdown to that player</span>
      </div>
      <div class="table-wrap">
        <table class="data-table">
          <thead><tr><th>#</th><th>Player / Hero</th><th>Live Score</th><th>K/D/A</th><th>Souls</th><th>Hero Dmg</th><th>Obj Dmg</th><th>Heal</th><th>CS/Den</th><th>Items</th></tr></thead>
          <tbody>
            ${[...allPlayers]
              .sort((a, b) => (b.live_stats?.performance?.score || 0) - (a.live_stats?.performance?.score || 0))
              .map((pl, idx) => {
                const s = pl.live_stats;
                const pf = s.performance || {};
                return `
                  <tr class="clickable ${pl.account_id === focusId ? "row-self" : ""}" data-live-pick="${pl.account_id}">
                    <td class="mono muted" style="font-weight:700;">#${idx + 1}</td>
                    <td><div class="hero-cell"><img class="hero-icon" style="width:28px;height:28px;" src="${escapeHtml(pl.hero_icon || "")}" alt="" /><div><strong>${escapeHtml(pl.personaname)}${pl.is_self ? ` <span class="pill pill-amber" style="padding:0 5px;font-size:9px;">YOU</span>` : ""}</strong><div class="muted" style="font-size:10.5px;">${escapeHtml(pl.hero_name)} · Lv ${s.level || 0}</div></div></div></td>
                    <td><span class="pill pill-${escapeHtml(pf.tone || "muted")}">${escapeHtml(pf.grade || "—")} · ${pf.score ?? 0}</span></td>
                    <td class="mono">${s.kills}/${s.deaths}/${s.assists}</td>
                    <td class="mono">${fmtSouls(s.net_worth)} <span class="muted">(${Math.round(s.souls_per_min || 0)}/m)</span></td>
                    <td class="mono">${fmtSouls(s.hero_damage)}</td>
                    <td class="mono">${fmtSouls(s.obj_damage || 0)}</td>
                    <td class="mono">${fmtSouls(s.healing || 0)}</td>
                    <td class="mono">${s.last_hits || 0}/${s.denies || 0}</td>
                    <td><div class="item-strip">${(s.items || []).slice(0, 8).map((it) => `<img class="live-item-icon slot-${escapeHtml(it.slot || "weapon")}" style="width:20px;height:20px;" src="${escapeHtml(it.image || "")}" title="${escapeHtml(it.name || "")}" alt="" />`).join("")}</div></td>
                  </tr>
                `;
              })
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;
}

function closeDrawer() {
  document.getElementById("match-drawer")?.classList.add("hidden");
  if (state.tab === "match") {
    const target = state.returnTab && state.returnTab !== "match" ? state.returnTab : "session";
    if (target === "live" && state.liveData) {
      state.tab = "live";
      document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
        btn.classList.toggle("active", btn.dataset.tab === "live");
      });
      updateCommandCrumb("live");
      renderLiveTab();
    } else {
      switchTab(target);
    }
  }
}

// -- 6. Meta Tier List & Hero Guide (Builds, WPA Items, Matchups) ---------

function metaBracketBounds(code) {
  if (code === "high") return { minTier: 9, maxTier: 11 };
  if (code === "midhigh") return { minTier: 7, maxTier: 11 };
  if (code === "mid") return { minTier: 4, maxTier: 6 };
  return { minTier: null, maxTier: null };
}

async function loadMetaTab() {
  const root = document.getElementById("view-root");
  const { minTier, maxTier } = metaBracketBounds(state.metaBracket);
  if (state.metaSelectedHeroId) {
    root.innerHTML = renderSkeleton("Loading hero meta items (WPA), matchups, synergies & builds...");
    try {
      state.metaHeroData = await api.getHeroMeta(state.metaSelectedHeroId, {
        minTier,
        maxTier,
        sameLane: state.metaHeroSameLane,
        days: 14,
      });
      renderHeroMetaDetail();
    } catch (err) {
      root.innerHTML = `<div class="card"><strong class="delta-neg">Hero meta error:</strong> ${escapeHtml(errMsg(err))}</div>`;
    }
    return;
  }

  root.innerHTML = renderSkeleton("Loading Deadlock hero meta tier list...");
  try {
    state.metaData = await api.getMetaTierList({ minTier, maxTier, days: 14 });
    renderMetaTierList();
  } catch (err) {
    root.innerHTML = `<div class="card"><strong class="delta-neg">Tier list error:</strong> ${escapeHtml(errMsg(err))}</div>`;
  }
}

function renderMetaTierList() {
  const root = document.getElementById("view-root");
  const d = state.metaData;
  if (!d) return;

  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Meta Tier List & Hero Guides</h1>
        <div class="page-sub">Last ${d.days} days · Click any hero for Best Items (WPA), Ability Order, Counters, Synergies & Trending Builds.</div>
      </div>
      <div class="toolbar">
        <select id="meta-bracket" class="select">
          <option value="all" ${state.metaBracket === "all" ? "selected" : ""}>All Ranks</option>
          <option value="mid" ${state.metaBracket === "mid" ? "selected" : ""}>Sentinel – Ritualist</option>
          <option value="midhigh" ${state.metaBracket === "midhigh" ? "selected" : ""}>Emissary+</option>
          <option value="high" ${state.metaBracket === "high" ? "selected" : ""}>Phantom – Eternus</option>
        </select>
      </div>
    </div>

    <div class="card">
      <div class="table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>Tier</th>
              <th>Hero</th>
              <th>Win Rate</th>
              <th>Pick Rate</th>
              <th>KDA</th>
              <th>Avg Souls</th>
              <th>Avg Dmg</th>
              <th>Avg Obj</th>
              <th>Matches</th>
            </tr>
          </thead>
          <tbody>
            ${(d.heroes || [])
              .map(
                (h) => `
                <tr class="clickable" data-open-hero="${h.hero_id}">
                  <td><span class="tier-badge tier-${escapeHtml(h.tier)}">${escapeHtml(h.tier)}</span></td>
                  <td>
                    <div class="hero-cell">
                      <img class="hero-icon" src="${escapeHtml(h.hero_icon || "")}" alt="" />
                      <strong>${escapeHtml(h.hero_name)}</strong>
                    </div>
                  </td>
                  <td class="mono" style="color:${h.win_rate >= 52 ? "var(--good)" : h.win_rate <= 48 ? "var(--danger)" : "var(--text-0)"};font-weight:700;">${h.win_rate}%</td>
                  <td class="mono">${h.pick_rate}%</td>
                  <td class="mono">${h.kda}</td>
                  <td class="mono">${fmtSouls(h.avg_net_worth)}</td>
                  <td class="mono">${fmtSouls(h.avg_damage)}</td>
                  <td class="mono">${fmtSouls(h.avg_obj_damage)}</td>
                  <td class="mono muted">${h.matches.toLocaleString()}</td>
                </tr>
              `
              )
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;

  document.getElementById("meta-bracket")?.addEventListener("change", (e) => {
    state.metaBracket = e.target.value;
    loadMetaTab();
  });
  root.querySelectorAll("tr[data-open-hero]").forEach((row) => {
    row.addEventListener("click", () => {
      state.metaSelectedHeroId = Number(row.dataset.openHero);
      loadMetaTab();
    });
  });
}

function renderHeroMetaDetail() {
  const root = document.getElementById("view-root");
  const d = state.metaHeroData;
  if (!d) return;

  const wpaBadge = (it) => {
    const v = it.wpa_pct;
    if (v === null || v === undefined) return `<span class="pill pill-muted">—</span>`;
    const tone = it.wpa_grade === "clearly_better" || v >= 1.0 ? "pill-good" : v >= 0 ? "pill-amber" : "pill-danger";
    return `<span class="pill ${tone}" title="Win Probability Added (${escapeHtml(it.wpa_grade)})">${v > 0 ? "+" : ""}${v}% WPA</span>`;
  };

  root.innerHTML = `
    <div class="topbar">
      <div class="flex" style="gap:12px;">
        <img class="hero-icon" style="width:46px;height:46px;" src="${escapeHtml(d.hero?.icon || "")}" alt="" />
        <div>
          <h1 class="page-title">${escapeHtml(d.hero?.name || "Hero")} — Meta Guide</h1>
          <div class="page-sub">Win-Probability-Added items, ability max order, lane counters, synergies & community builds (last ${d.days}d).</div>
        </div>
      </div>
      <div class="toolbar">
        <button id="btn-meta-back" class="btn btn-sm">← Tier List</button>
        <label class="btn btn-sm" style="cursor:pointer;">
          <input id="meta-same-lane" type="checkbox" ${state.metaHeroSameLane ? "checked" : ""} />
          <span>Same-Lane Matchups</span>
        </label>
        <select id="meta-bracket" class="select">
          <option value="all" ${state.metaBracket === "all" ? "selected" : ""}>All Ranks</option>
          <option value="mid" ${state.metaBracket === "mid" ? "selected" : ""}>Sentinel – Ritualist</option>
          <option value="midhigh" ${state.metaBracket === "midhigh" ? "selected" : ""}>Emissary+</option>
          <option value="high" ${state.metaBracket === "high" ? "selected" : ""}>Phantom – Eternus</option>
        </select>
      </div>
    </div>

    <div class="grid-2" style="margin-bottom:16px;">
      <div class="card">
        <div class="card-header">
          <h2 class="card-title">Highest Impact Items (Win Probability Added)</h2>
          <span class="muted" style="font-size:11.5px;">Items that swing win odds most</span>
        </div>
        <div class="table-wrap">
          <table class="data-table">
            <thead><tr><th>Item</th><th>Impact</th><th>WR%</th><th>Buy Time</th></tr></thead>
            <tbody>
              ${(d.best_wpa_items || [])
                .slice(0, 10)
                .map(
                  (it) => `
                  <tr>
                    <td>
                      <div class="hero-cell">
                        <img class="item-icon" style="width:28px;height:28px;" src="${escapeHtml(it.image || "")}" alt="" />
                        <div><strong>${escapeHtml(it.name)}</strong><div class="muted" style="font-size:10.5px;">${escapeHtml(it.slot || "")} ${it.tier ? `· T${it.tier}` : ""}</div></div>
                      </div>
                    </td>
                    <td>${wpaBadge(it)}</td>
                    <td class="mono">${it.win_rate}%</td>
                    <td class="mono muted">${it.avg_buy_min}m</td>
                  </tr>
                `
                )
                .join("")}
            </tbody>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-header">
          <h2 class="card-title">Most Popular Core Items</h2>
          <span class="muted" style="font-size:11.5px;">Highest purchase volume</span>
        </div>
        <div class="table-wrap">
          <table class="data-table">
            <thead><tr><th>Item</th><th>Matches</th><th>WR%</th><th>Impact</th></tr></thead>
            <tbody>
              ${(d.core_items || [])
                .slice(0, 10)
                .map(
                  (it) => `
                  <tr>
                    <td>
                      <div class="hero-cell">
                        <img class="item-icon" style="width:28px;height:28px;" src="${escapeHtml(it.image || "")}" alt="" />
                        <strong>${escapeHtml(it.name)}</strong>
                      </div>
                    </td>
                    <td class="mono muted">${it.matches.toLocaleString()}</td>
                    <td class="mono">${it.win_rate}%</td>
                    <td>${wpaBadge(it)}</td>
                  </tr>
                `
                )
                .join("")}
            </tbody>
          </table>
        </div>
      </div>
    </div>

    <div class="grid-2" style="margin-bottom:16px;">
      <div class="card">
        <div class="card-header"><h2 class="card-title">Hardest Counters ${d.same_lane ? "(Same Lane)" : "(Match)"}</h2></div>
        <div class="table-wrap">
          <table class="data-table">
            <thead><tr><th>Enemy</th><th>Your WR%</th><th>Soul Diff</th><th>Games</th></tr></thead>
            <tbody>
              ${(d.hardest_counters || [])
                .map(
                  (c) => `
                  <tr class="clickable" data-open-hero="${c.enemy_hero_id}">
                    <td><div class="hero-cell"><img class="hero-icon" src="${escapeHtml(c.hero_icon || "")}" alt="" /><strong>${escapeHtml(c.hero_name)}</strong></div></td>
                    <td class="mono delta-neg">${c.win_rate}%</td>
                    <td class="mono">${fmtDelta(c.soul_diff)}</td>
                    <td class="mono muted">${c.matches.toLocaleString()}</td>
                  </tr>
                `
                )
                .join("")}
            </tbody>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-header"><h2 class="card-title">Best Matchups & Duo Synergies</h2></div>
        <div class="kpi-label" style="margin-bottom:6px;">You Counter (Best Matchups)</div>
        <div class="flex" style="flex-wrap:wrap;margin-bottom:14px;">
          ${(d.best_matchups || [])
            .slice(0, 6)
            .map(
              (m) => `<button class="btn btn-sm" data-open-hero="${m.enemy_hero_id}"><img class="item-icon" style="width:20px;height:20px;" src="${escapeHtml(m.hero_icon || "")}" alt="" /><span>${escapeHtml(m.hero_name)}</span><strong class="delta-pos">${m.win_rate}%</strong></button>`
            )
            .join("")}
        </div>
        <div class="kpi-label" style="margin-bottom:6px;">Best Teammate Synergies</div>
        <div class="flex" style="flex-wrap:wrap;margin-bottom:14px;">
          ${(d.best_synergies || [])
            .slice(0, 6)
            .map(
              (s) => `<button class="btn btn-sm" data-open-hero="${s.partner_hero_id}"><img class="item-icon" style="width:20px;height:20px;" src="${escapeHtml(s.hero_icon || "")}" alt="" /><span>${escapeHtml(s.hero_name)}</span><strong class="pill-amber" style="border:none;background:none;padding:0;">${s.win_rate}%</strong></button>`
            )
            .join("")}
        </div>
        ${
          (d.ability_max_first || []).length
            ? `<div class="kpi-label" style="margin-bottom:6px;">Best Ability to Max First</div>
               <div class="flex" style="flex-wrap:wrap;">
                 ${d.ability_max_first
                   .slice(0, 4)
                   .map(
                     (a) => `<span class="pill ${a.win_rate >= 51 ? "pill-good" : "pill-muted"}">${escapeHtml(a.name)} · ${a.win_rate}% WR (${a.pick_pct}% pick)</span>`
                   )
                   .join("")}
               </div>`
            : ""
        }
      </div>
    </div>

    ${
      (d.top_builds || []).length
        ? `<div class="card">
            <div class="card-header">
              <h2 class="card-title">Trending Community Builds</h2>
              <span class="muted" style="font-size:12px;">Search the Build ID inside Deadlock's in-game Build Browser</span>
            </div>
            <div class="grid-2">
              ${d.top_builds
                .map(
                  (b) => `
                  <div class="build-card">
                    <div class="between">
                      <strong>${escapeHtml(b.name)}</strong>
                      <span class="pill pill-amber mono">ID #${b.build_id}</span>
                    </div>
                    ${b.description ? `<div class="muted" style="font-size:12px;">${escapeHtml(b.description.slice(0, 140))}</div>` : ""}
                    <div class="muted" style="font-size:11.5px;">★ ${b.weekly_favorites.toLocaleString()} weekly favorites · ${b.favorites.toLocaleString()} total</div>
                  </div>
                `
                )
                .join("")}
            </div>
          </div>`
        : ""
    }
  `;

  document.getElementById("btn-meta-back")?.addEventListener("click", () => {
    state.metaSelectedHeroId = null;
    loadMetaTab();
  });
  document.getElementById("meta-same-lane")?.addEventListener("change", (e) => {
    state.metaHeroSameLane = e.target.checked;
    loadMetaTab();
  });
  document.getElementById("meta-bracket")?.addEventListener("change", (e) => {
    state.metaBracket = e.target.value;
    loadMetaTab();
  });
  root.querySelectorAll("[data-open-hero]").forEach((el) => {
    el.addEventListener("click", () => {
      state.metaSelectedHeroId = Number(el.dataset.openHero);
      loadMetaTab();
    });
  });
}

// -- 7. Regional & Hero Leaderboards Tab ----------------------------------

async function loadLeaderboardTab() {
  const root = document.getElementById("view-root");
  root.innerHTML = renderSkeleton(`Loading ${state.lbRegion} leaderboard...`);
  try {
    state.lbData = await api.getLeaderboard(state.lbRegion, state.lbHeroId > 0 ? state.lbHeroId : null);
    renderLeaderboardTab();
  } catch (err) {
    root.innerHTML = `<div class="card"><strong class="delta-neg">Leaderboard error:</strong> ${escapeHtml(errMsg(err))}</div>`;
  }
}

function renderLeaderboardTab() {
  const root = document.getElementById("view-root");
  const d = state.lbData;
  if (!d) return;

  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Regional & Hero Leaderboards</h1>
        <div class="page-sub">Top 100 players in ${escapeHtml(d.region)} — click <strong>Vs</strong> on any top player to benchmark yourself against them.</div>
      </div>
      <div class="toolbar">
        <select id="lb-region" class="select">
          ${["Europe", "NAmerica", "Asia", "SAmerica", "Oceania"]
            .map((r) => `<option value="${r}" ${state.lbRegion === r ? "selected" : ""}>${r}</option>`)
            .join("")}
        </select>
        <select id="lb-hero" class="select">
          <option value="0" ${state.lbHeroId === 0 ? "selected" : ""}>Overall Ladder</option>
          ${(d.heroes || [])
            .map((h) => `<option value="${h.id}" ${state.lbHeroId === h.id ? "selected" : ""}>Hero: ${escapeHtml(h.name)}</option>`)
            .join("")}
        </select>
      </div>
    </div>

    <div class="card">
      <div class="table-wrap">
        <table class="data-table">
          <thead><tr><th>#</th><th>Player</th><th>Top Heroes</th><th></th></tr></thead>
          <tbody>
            ${(d.entries || [])
              .map(
                (e) => `
                <tr>
                  <td class="mono" style="font-weight:800;color:${e.rank <= 3 ? "var(--amber-bright)" : "var(--text-1)"}">#${e.rank}</td>
                  <td><strong>${escapeHtml(e.account_name)}</strong></td>
                  <td>
                    <div class="flex">
                      ${(e.top_heroes || [])
                        .map((h) => `<img class="hero-icon" style="width:26px;height:26px;" src="${escapeHtml(h.icon || "")}" title="${escapeHtml(h.name)}" alt="" />`)
                        .join("")}
                    </div>
                  </td>
                  <td style="text-align:right;">
                    ${e.account_id ? `<button class="btn btn-sm" data-lb-cmp="${e.account_id}">Vs</button>` : `<span class="muted" style="font-size:11px;">Private</span>`}
                  </td>
                </tr>
              `
              )
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;

  document.getElementById("lb-region")?.addEventListener("change", (e) => {
    state.lbRegion = e.target.value;
    loadLeaderboardTab();
  });
  document.getElementById("lb-hero")?.addEventListener("change", (e) => {
    state.lbHeroId = Number(e.target.value);
    loadLeaderboardTab();
  });
  root.querySelectorAll("[data-lb-cmp]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.compareMode = "player";
      state.compareAccountB = Number(btn.dataset.lbCmp);
      state.compareHeroId = state.lbHeroId > 0 ? state.lbHeroId : null;
      switchTab("compare");
    });
  });
}

// -- 6. Settings & Steam Auto-Ingest Tab ----------------------------------

async function loadSettingsTab() {
  state.bootstrap = await api.bootstrap();
  renderSidebarStatus();
  const b = state.bootstrap;
  const s = b.settings;
  const ing = b.ingest;
  const root = document.getElementById("view-root");

  root.innerHTML = `
    <div class="topbar">
      <div>
        <h1 class="page-title">Settings & Steam Auto-Ingest</h1>
        <div class="page-sub">Configure your tracked Steam profile, local Steam HTTP cache watcher, and API preferences.</div>
      </div>
    </div>

    <div class="grid-2">
      <div class="card">
        <div class="card-header"><h2 class="card-title">Tracked Account & Polling</h2></div>
        <div style="display:flex;flex-direction:column;gap:12px;">
          <div>
            <label class="kpi-label">Active SteamID3 / Account ID</label>
            <div class="flex" style="margin-top:6px;">
              <input id="set-account-id" class="input mono" style="flex:1;" value="${s.account_id ?? ""}" placeholder="SteamID3 or SteamID64" />
              <button id="btn-switch-acct" class="btn btn-sm">Switch Wizard</button>
            </div>
          </div>
          <div>
            <label class="kpi-label">Live Scout Poll Interval (seconds)</label>
            <input id="set-poll-s" type="number" min="10" max="300" class="input mono" style="width:120px;display:block;margin-top:6px;" value="${s.poll_interval_s}" />
          </div>
          <div>
            <label class="kpi-label">Optional Deadlock API Key</label>
            <input id="set-api-key" type="password" class="input" style="width:100%;margin-top:6px;" placeholder="${s.has_api_key ? "•••••••• (saved)" : "Optional priority key from deadlock-api.com"}" />
          </div>
          <div class="flex">
            <button id="btn-save-settings" class="btn btn-primary">Save Settings</button>
            <button id="btn-clear-cache" class="btn btn-ghost">Clear Local Cache</button>
          </div>
        </div>
      </div>

      <div class="card">
        <div class="card-header">
          <h2 class="card-title">Steam HTTP Cache Auto-Ingest</h2>
          <span class="pill ${ing.httpcache_found && ing.enabled ? "pill-good" : "pill-muted"}">${ing.httpcache_found ? (ing.enabled ? "Active" : "Paused") : "Not Found"}</span>
        </div>
        <p class="muted" style="margin-top:0;font-size:12.5px;">Read-only scanner for Valve Deadlock replay salts inside Steam's <code>appcache/httpcache</code> folder (Ubuntu & Windows).</p>
        <div style="display:flex;flex-direction:column;gap:10px;">
          <label class="flex" style="cursor:pointer;">
            <input id="set-ingest-enabled" type="checkbox" ${s.auto_ingest_enabled ? "checked" : ""} />
            <span>Enable background auto-ingest watcher</span>
          </label>
          <div>
            <label class="kpi-label">Custom Steam Path Override (optional)</label>
            <input id="set-steam-path" class="input mono" style="width:100%;margin-top:6px;" value="${escapeHtml(s.steam_path || "")}" placeholder="${escapeHtml(ing.steam_dir || "Auto-detect Steam path")}" />
          </div>
          <div class="muted" style="font-size:12px;">
            Detected: <code class="mono">${escapeHtml(ing.steam_dir || "None")}</code> · Total ingested: <strong>${ing.total_ingested}</strong>
            ${ing.last_error ? `<div class="delta-neg">Last error: ${escapeHtml(ing.last_error)}</div>` : ""}
          </div>
          <div class="flex"><button id="btn-scan-now" class="btn btn-sm">Scan & Ingest Now</button></div>
        </div>
      </div>
    </div>

    ${
      b.bookmarks?.length
        ? `<div class="card mt-16">
            <div class="card-header"><h2 class="card-title">Saved Players / Rivals</h2></div>
            <div class="search-results">
              ${b.bookmarks
                .map((bm) => `<div class="search-item"><div><strong>${escapeHtml(bm.label)}</strong> <span class="pill pill-muted">${escapeHtml(bm.tag)}</span> <span class="muted mono" style="font-size:11px;">ID3: ${bm.account_id}</span></div><button class="btn btn-sm btn-ghost" data-del-bm="${bm.account_id}">Remove</button></div>`)
                .join("")}
            </div>
          </div>`
        : ""
    }
  `;

  document.getElementById("btn-switch-acct")?.addEventListener("click", renderOnboarding);
  document.getElementById("btn-save-settings")?.addEventListener("click", async () => {
    const rawId = document.getElementById("set-account-id").value.trim();
    const payload = {
      poll_interval_s: Number(document.getElementById("set-poll-s").value) || 25,
      steam_path: document.getElementById("set-steam-path").value.trim(),
      auto_ingest_enabled: document.getElementById("set-ingest-enabled").checked,
    };
    if (rawId && /^\d+$/.test(rawId)) payload.account_id = Number(rawId);
    const apiKey = document.getElementById("set-api-key").value.trim();
    if (apiKey) payload.api_key = apiKey;

    await api.updateSettings(payload);
    state.bootstrap = await api.bootstrap();
    state.accountId = state.bootstrap.settings.account_id;
    toast("Settings saved", "good");
    loadSettingsTab();
    startLivePoller();
  });

  document.getElementById("btn-scan-now")?.addEventListener("click", async () => {
    toast("Scanning Steam HTTP cache...", "amber");
    const res = await api.scanIngest();
    const count = res.result?.ingested ?? 0;
    toast(`Scan complete: ${count} new match salt(s) ingested`, count > 0 ? "good" : "amber");
    loadSettingsTab();
  });

  document.getElementById("btn-clear-cache")?.addEventListener("click", async () => {
    const res = await api.clearCache();
    toast(`Cleared ${res.removed} cached responses`, "good");
  });

  root.querySelectorAll("[data-del-bm]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      await api.removeBookmark(Number(btn.dataset.delBm));
      toast("Removed bookmark", "amber");
      loadSettingsTab();
    });
  });
}

init();
