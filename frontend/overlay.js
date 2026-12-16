import { api } from "./api.js";
import { escapeHtml } from "./charts.js";

document.addEventListener(
  "error",
  (e) => {
    const img = e.target;
    if (img && img.tagName === "IMG") {
      img.style.visibility = "hidden";
    }
  },
  true
);

let accountId = null;

function fmtDur(sec) {
  const m = Math.floor((sec || 0) / 60);
  const s = Math.floor((sec || 0) % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

async function refreshHud() {
  try {
    const boot = await api.bootstrap();
    accountId = boot.settings.account_id;
    if (!accountId) {
      document.getElementById("hud-session").innerHTML =
        `<strong>No account connected.</strong> Open Dashboard to select your Steam profile.`;
      document.getElementById("hud-main-card").innerHTML = "";
      return;
    }

    const [session, live] = await Promise.all([
      api.getSession(accountId, "session", false),
      api.getLiveScout(accountId),
    ]);

    const s = session.session;
    const prof = session.profile;
    document.getElementById("hud-title").textContent = `${prof.personaname} · ${prof.rank?.label || "Unranked"}`;
    document.getElementById("hud-live-dot").classList.toggle("on", Boolean(live.in_match));

    document.getElementById("hud-session").innerHTML = `
      <div class="between">
        <div>
          <div class="kpi-label">Session</div>
          <strong class="mono" style="font-size:16px;">${s.wins}W–${s.losses}L</strong>
          <span class="muted">(${s.win_rate}%)</span>
        </div>
        <div style="text-align:center;">
          <div class="kpi-label">KDA</div>
          <strong class="mono">${s.kda}</strong>
        </div>
        <div style="text-align:right;">
          <div class="kpi-label">Souls/m</div>
          <strong class="mono">${Math.round(s.avg_souls_per_min)}</strong>
        </div>
      </div>
    `;

    const mainEl = document.getElementById("hud-main-card");
    if (live.in_match && live.detection_source === "local_console") {
      const players = live.local_players || [];
      mainEl.innerHTML = `
        <div class="between" style="margin-bottom:6px;">
          <span class="pill pill-good">LIVE (Local)</span>
          <span class="muted mono">${escapeHtml(live.map_name || "Match")}</span>
        </div>
        ${
          players.length
            ? players
                .map(
                  (p) => `
                  <div class="hud-player ${p.is_self ? "self" : ""}">
                    <img class="hero-icon" style="width:24px;height:24px;" src="${escapeHtml(p.hero_known === false ? (p.avatar || "") : (p.hero_icon || ""))}" alt="" />
                    <div style="min-width:0;">
                      <div style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-weight:600;">${escapeHtml(p.personaname)}</div>
                      <div class="muted" style="font-size:11px;">${escapeHtml(p.rank.label)} · ${p.overall.win_rate}% WR</div>
                    </div>
                    <div style="text-align:right;">
                      ${p.tags[0] ? `<span class="pill pill-${escapeHtml(p.tags[0].tone)}">${escapeHtml(p.tags[0].label)}</span>` : `<span class="mono muted">${p.overall.kda}</span>`}
                    </div>
                  </div>
                `
                )
                .join("")
            : `<div class="muted" style="font-size:11.5px;">In match! Press <code>F7</code> → <code>status</code> in Deadlock to pull lobby ranks here.</div>`
        }
      `;
    } else if (live.in_match && live.enemy_team && live.ally_team) {
      const renderCompactTeam = (team) => `
        <div style="margin-top:8px;">
          <div class="between" style="margin-bottom:4px;">
            <strong style="color:${team.team === 0 ? "var(--amber)" : "var(--sapphire)"}">${escapeHtml(team.name)} ${team.is_ally ? "(ALLY)" : "(ENEMY)"}</strong>
            <span class="muted">${escapeHtml(team.avg_rank.label)} · ${team.avg_win_rate}% WR</span>
          </div>
          ${team.players
            .map(
              (p) => `
              <div class="hud-player ${p.is_self ? "self" : ""}">
                <img class="hero-icon" style="width:24px;height:24px;" src="${escapeHtml(p.hero_icon || "")}" alt="" />
                <div style="min-width:0;">
                  <div style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-weight:600;">${escapeHtml(p.personaname)}</div>
                  <div class="muted" style="font-size:11px;">${escapeHtml(p.rank.label)} · ${p.current_hero ? `${p.current_hero.win_rate}% (${p.current_hero.matches_played}g)` : "New"}</div>
                </div>
                <div style="text-align:right;">
                  ${p.tags[0] ? `<span class="pill pill-${escapeHtml(p.tags[0].tone)}">${escapeHtml(p.tags[0].label)}</span>` : `<span class="mono muted">${p.overall.win_rate}%</span>`}
                </div>
              </div>
            `
            )
            .join("")}
        </div>
      `;

      mainEl.innerHTML = `
        <div class="between">
          <span class="pill pill-good">LIVE · ${fmtDur(live.duration_s)}</span>
          ${live.top_threat ? `<span class="pill pill-danger">Threat: ${escapeHtml(live.top_threat.hero_name)}</span>` : ""}
        </div>
        ${renderCompactTeam(live.enemy_team)}
        ${renderCompactTeam(live.ally_team)}
      `;
    } else {
      const last6 = (session.matches || []).slice(0, 6);
      mainEl.innerHTML = `
        <div class="between" style="margin-bottom:8px;">
          <strong>Between Matches</strong>
          <span class="pill pill-muted">Waiting for Lobby</span>
        </div>
        ${last6
          .map(
            (m) => `
            <div class="hud-player">
              <img class="hero-icon" style="width:24px;height:24px;" src="${escapeHtml(m.hero_icon || "")}" alt="" />
              <div>
                <strong>${escapeHtml(m.hero_name)}</strong>
                <span class="muted mono" style="margin-left:6px;">${m.kills}/${m.deaths}/${m.assists} · ${Math.round(m.souls_per_min)}/m</span>
              </div>
              <span class="pill ${m.win ? "pill-good" : "pill-danger"}">${m.win ? "W" : "L"}</span>
            </div>
          `
          )
          .join("")}
      `;
    }

    const focusEl = document.getElementById("hud-focus");
    try {
      const imp = await api.getImprovement(accountId);
      const gap = imp.priority_gaps?.[0];
      if (gap) {
        focusEl.classList.remove("hidden");
        focusEl.innerHTML = `
          <div class="kpi-label" style="color:var(--warn);">Improvement Goal (${escapeHtml(imp.selected_hero?.name || "All")})</div>
          <div style="margin-top:4px;"><strong>${escapeHtml(gap.label)}:</strong> ${escapeHtml(gap.player_value)}${escapeHtml(gap.unit)} → target ${escapeHtml(gap.target_rank_median)}${escapeHtml(gap.unit)} (${escapeHtml(imp.target_tier.name)})</div>
          <div class="muted" style="font-size:11.5px;margin-top:3px;">${escapeHtml(gap.tip)}</div>
        `;
      } else {
        focusEl.classList.add("hidden");
      }
    } catch {
      focusEl.classList.add("hidden");
    }
  } catch (err) {
    document.getElementById("hud-main-card").innerHTML = `<div class="delta-neg">HUD error: ${escapeHtml(err.message || err)}</div>`;
  }
}

const THEME_KEY = "remlet-theme";

function applyHudTheme(theme) {
  const mode = theme === "light" ? "light" : "dark";
  document.documentElement.dataset.theme = mode;
  const iconSrc = mode === "light" ? "./remlet-light.svg" : "./remlet-dark.svg";
  document.querySelectorAll(".remlet-logo").forEach((img) => {
    img.src = iconSrc;
  });
  const fav = document.getElementById("app-favicon");
  if (fav) fav.href = iconSrc;
}

try {
  applyHudTheme(localStorage.getItem(THEME_KEY) || "dark");
} catch {
  applyHudTheme("dark");
}
window.addEventListener("storage", (e) => {
  if (e.key === THEME_KEY && e.newValue) applyHudTheme(e.newValue);
});

document.getElementById("hud-refresh").addEventListener("click", refreshHud);
document.getElementById("hud-main").addEventListener("click", () => api.focusMain());
document.getElementById("hud-close").addEventListener("click", () => api.closeOverlay());
refreshHud();
setInterval(refreshHud, 20000);
