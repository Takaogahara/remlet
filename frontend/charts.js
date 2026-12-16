/* Modern SVG visualizations (Readiness Ring, 8-Axis Radar, Souls Timeline) */

export function renderReadinessRing(score) {
  const clamped = Math.max(0, Math.min(100, Number(score) || 0));
  const r = 44;
  const circ = 2 * Math.PI * r;
  const offset = circ * (1 - clamped / 100);
  const stroke = clamped >= 60 ? "var(--good)" : clamped >= 42 ? "var(--amber)" : "var(--danger)";

  return `
    <svg width="112" height="112" viewBox="0 0 112 112" aria-label="Percentile ${clamped}">
      <circle cx="56" cy="56" r="${r}" fill="var(--surface-2)" stroke="var(--border-default)" stroke-width="8.5" />
      <circle cx="56" cy="56" r="${r}" fill="none" stroke="${stroke}" stroke-width="8.5"
              stroke-linecap="round" stroke-dasharray="${circ.toFixed(1)}"
              stroke-dashoffset="${offset.toFixed(1)}" transform="rotate(-90 56 56)" />
      <text x="56" y="54" text-anchor="middle" fill="var(--text-0)" font-size="25" font-weight="800" font-family="'Space Grotesk', ui-monospace, monospace">${Math.round(clamped)}</text>
      <text x="56" y="71" text-anchor="middle" fill="var(--text-2)" font-size="9.5" font-weight="700" letter-spacing="0.08em">PERCENTILE</text>
    </svg>
  `;
}

export function renderRadarChart(metrics, labelA, labelB) {
  if (!metrics || metrics.length < 3) return "";
  const size = 326;
  const cx = size / 2;
  const cy = size / 2;
  const radius = 104;
  const n = metrics.length;

  const pt = (idx, pct) => {
    const angle = (Math.PI * 2 * idx) / n - Math.PI / 2;
    const r = (Math.max(0, Math.min(100, pct)) / 100) * radius;
    return [cx + r * Math.cos(angle), cy + r * Math.sin(angle)];
  };

  const rings = [25, 50, 75, 100]
    .map((lvl) => {
      const pts = metrics.map((_, i) => pt(i, lvl).map((v) => v.toFixed(1)).join(",")).join(" ");
      const stroke = lvl === 50 ? "var(--border-strong)" : "var(--border-default)";
      const dash = lvl === 50 ? 'stroke-dasharray="3 3"' : "";
      return `<polygon points="${pts}" fill="none" stroke="${stroke}" stroke-width="1" ${dash} />`;
    })
    .join("");

  const axes = metrics
    .map((m, i) => {
      const [x, y] = pt(i, 100);
      const [lx, ly] = pt(i, 124);
      const shortLabel = m.label.replace(" / Min", "/m").replace(" / Match", "");
      return `
        <line x1="${cx}" y1="${cy}" x2="${x.toFixed(1)}" y2="${y.toFixed(1)}" stroke="var(--border-default)" stroke-width="1" />
        <text x="${lx.toFixed(1)}" y="${ly.toFixed(1)}" text-anchor="middle" dominant-baseline="middle"
              fill="var(--text-1)" font-size="10.5" font-weight="600">${escapeHtml(shortLabel)}</text>
      `;
    })
    .join("");

  const coordsA = metrics.map((m, i) => pt(i, m.radar_a));
  const polyA = coordsA.map((p) => p.map((v) => v.toFixed(1)).join(",")).join(" ");
  const polyB = metrics.map((m, i) => pt(i, m.radar_b).map((v) => v.toFixed(1)).join(",")).join(" ");
  const dotsA = coordsA
    .map(([x, y]) => `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="3.2" fill="var(--amber)" stroke="var(--surface-1)" stroke-width="1.5" />`)
    .join("");

  return `
    <div style="display:flex;flex-direction:column;align-items:center;gap:10px;">
      <svg width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">
        ${rings}
        ${axes}
        <polygon points="${polyB}" fill="var(--sapphire-dim)" stroke="var(--sapphire)" stroke-width="1.8" stroke-linejoin="round" />
        <polygon points="${polyA}" fill="var(--amber-dim)" stroke="var(--amber)" stroke-width="2.2" stroke-linejoin="round" />
        ${dotsA}
      </svg>
      <div class="flex" style="font-size:12px;flex-wrap:wrap;justify-content:center;">
        <span class="pill pill-amber">${escapeHtml(labelA)}</span>
        <span class="pill pill-sapphire">${escapeHtml(labelB)}</span>
      </div>
    </div>
  `;
}

export function renderSoulsTimeline(timeline, events = [], deathLog = []) {
  if (!timeline || timeline.length < 2) {
    return `<div class="muted" style="font-size:12px;">No net-worth timeline samples available for this match.</div>`;
  }
  const w = 700;
  const h = 172;
  const padX = 46;
  const padY = 22;
  const maxAbs = Math.max(2000, ...timeline.map((p) => Math.abs(p.diff)));
  const maxMin = Math.max(1, timeline[timeline.length - 1].minute);

  const sx = (m) => padX + (Math.min(maxMin, Math.max(0, m)) / maxMin) * (w - padX * 2);
  const sy = (d) => h / 2 - (d / maxAbs) * (h / 2 - padY);

  const linePts = timeline.map((p) => `${sx(p.minute).toFixed(1)},${sy(p.diff).toFixed(1)}`).join(" ");
  const areaPts = `${sx(timeline[0].minute).toFixed(1)},${(h / 2).toFixed(1)} ${linePts} ${sx(timeline[timeline.length - 1].minute).toFixed(1)},${(h / 2).toFixed(1)}`;
  const maxK = (maxAbs / 1000).toFixed(1);

  const midBossMarkers = (events || [])
    .filter((e) => e.kind === "mid_boss")
    .map((e) => {
      const x = sx((e.time_s || 0) / 60);
      const col = e.team === 0 ? "var(--amber)" : "var(--sapphire)";
      return `
        <line x1="${x.toFixed(1)}" y1="${padY}" x2="${x.toFixed(1)}" y2="${h - padY}" stroke="${col}" stroke-opacity="0.45" stroke-dasharray="3 3" />
        <circle cx="${x.toFixed(1)}" cy="${padY + 2}" r="4.5" fill="${col}" stroke="var(--surface-1)" stroke-width="1.4"><title>${escapeHtml(e.title)} (${Math.floor((e.time_s || 0) / 60)}m)</title></circle>
      `;
    })
    .join("");

  const deathMarkers = (deathLog || [])
    .map((d) => {
      const x = sx((d.game_time_s || 0) / 60);
      const y = h - 10;
      return `<circle cx="${x.toFixed(1)}" cy="${y}" r="3.2" fill="var(--danger)" stroke="var(--surface-1)" stroke-width="1.2"><title>Died at ${Math.floor((d.game_time_s || 0) / 60)}:${String((d.game_time_s || 0) % 60).padStart(2, "0")} to ${escapeHtml(d.killer_hero)} (${escapeHtml(d.killer_name)})</title></circle>`;
    })
    .join("");

  const tickStep = maxMin > 35 ? 10 : 5;
  const xTicks = [];
  for (let m = tickStep; m < maxMin; m += tickStep) {
    const x = sx(m);
    xTicks.push(`<text x="${x.toFixed(1)}" y="${h - 4}" text-anchor="middle" fill="var(--text-2)" font-size="9.5" font-family="ui-monospace, monospace">${m}m</text>`);
  }

  return `
    <svg viewBox="0 0 ${w} ${h}" style="width:100%;height:auto;display:block;background:var(--surface-2);border-radius:10px;border:1px solid var(--border-subtle);">
      <line x1="${padX}" y1="${padY}" x2="${w - padX}" y2="${padY}" stroke="var(--border-subtle)" />
      <line x1="${padX}" y1="${h - padY}" x2="${w - padX}" y2="${h - padY}" stroke="var(--border-subtle)" />
      <line x1="${padX}" y1="${h / 2}" x2="${w - padX}" y2="${h / 2}" stroke="var(--border-strong)" stroke-dasharray="4 4" />
      <text x="6" y="${padY + 4}" fill="var(--amber)" font-size="10" font-family="ui-monospace, monospace">+${maxK}k</text>
      <text x="6" y="${h / 2 + 3}" fill="var(--text-2)" font-size="10" font-family="ui-monospace, monospace">0</text>
      <text x="6" y="${h - padY + 4}" fill="var(--sapphire)" font-size="10" font-family="ui-monospace, monospace">-${maxK}k</text>
      ${midBossMarkers}
      <polygon points="${areaPts}" fill="var(--amber-dim)" />
      <polyline points="${linePts}" fill="none" stroke="var(--amber)" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round" />
      ${deathMarkers}
      ${xTicks.join("")}
      <text x="${w - padX}" y="${h - 4}" text-anchor="end" fill="var(--text-2)" font-size="9.5" font-family="ui-monospace, monospace">${maxMin}m</text>
    </svg>
  `;
}

export function renderPersonalSoulsChart(nwSeries, timeline, playerLabel = "Player") {
  if (!nwSeries || nwSeries.length < 2) {
    return `<div class="muted" style="font-size:12px;">No personal soul progression samples available.</div>`;
  }
  const w = 700;
  const h = 158;
  const padX = 46;
  const padY = 18;
  const avgByMin = new Map((timeline || []).map((t) => [t.minute, t.lobby_avg_nw || 0]));
  const maxMin = Math.max(1, nwSeries[nwSeries.length - 1].minute);
  const maxNw = Math.max(
    5000,
    ...nwSeries.map((p) => p.net_worth || 0),
    ...nwSeries.map((p) => avgByMin.get(p.minute) || 0)
  );

  const sx = (m) => padX + (m / maxMin) * (w - padX * 2);
  const sy = (v) => h - padY - (v / maxNw) * (h - padY * 2);

  const playerPts = nwSeries.map((p) => `${sx(p.minute).toFixed(1)},${sy(p.net_worth).toFixed(1)}`).join(" ");
  const areaPts = `${sx(nwSeries[0].minute).toFixed(1)},${(h - padY).toFixed(1)} ${playerPts} ${sx(nwSeries[nwSeries.length - 1].minute).toFixed(1)},${(h - padY).toFixed(1)}`;
  const avgPts = nwSeries
    .filter((p) => avgByMin.has(p.minute))
    .map((p) => `${sx(p.minute).toFixed(1)},${sy(avgByMin.get(p.minute)).toFixed(1)}`)
    .join(" ");

  const dots = nwSeries
    .map(
      (p) =>
        `<circle cx="${sx(p.minute).toFixed(1)}" cy="${sy(p.net_worth).toFixed(1)}" r="2.8" fill="var(--good)" stroke="var(--surface-1)" stroke-width="1"><title>${p.minute}m · ${escapeHtml(playerLabel)}: ${(p.net_worth / 1000).toFixed(1)}k souls (${p.kills}/${p.deaths})</title></circle>`
    )
    .join("");

  return `
    <svg viewBox="0 0 ${w} ${h}" style="width:100%;height:auto;display:block;background:var(--surface-2);border-radius:10px;border:1px solid var(--border-subtle);">
      <line x1="${padX}" y1="${padY}" x2="${w - padX}" y2="${padY}" stroke="var(--border-subtle)" />
      <line x1="${padX}" y1="${h / 2}" x2="${w - padX}" y2="${h / 2}" stroke="var(--border-default)" stroke-dasharray="3 3" />
      <line x1="${padX}" y1="${h - padY}" x2="${w - padX}" y2="${h - padY}" stroke="var(--border-strong)" />
      <text x="6" y="${padY + 4}" fill="var(--good)" font-size="10" font-family="ui-monospace, monospace">${(maxNw / 1000).toFixed(0)}k</text>
      <text x="6" y="${h / 2 + 3}" fill="var(--text-2)" font-size="10" font-family="ui-monospace, monospace">${(maxNw / 2000).toFixed(0)}k</text>
      <text x="6" y="${h - padY + 4}" fill="var(--text-2)" font-size="10" font-family="ui-monospace, monospace">0</text>
      <polygon points="${areaPts}" fill="var(--good-dim)" />
      ${avgPts ? `<polyline points="${avgPts}" fill="none" stroke="var(--text-2)" stroke-width="1.6" stroke-dasharray="4 3" />` : ""}
      <polyline points="${playerPts}" fill="none" stroke="var(--good)" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round" />
      ${dots}
      <text x="${w - padX}" y="${h - 4}" text-anchor="end" fill="var(--text-2)" font-size="9.5" font-family="ui-monospace, monospace">${maxMin}m</text>
    </svg>
  `;
}

export function escapeHtml(str) {
  return String(str ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}
