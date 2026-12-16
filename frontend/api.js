/* Native Tauri v2 IPC bridge (`window.__TAURI__.core.invoke`). */

export const isTauri = () => Boolean(window.__TAURI__?.core?.invoke);

function invoke(cmd, args = {}) {
  return window.__TAURI__.core.invoke(cmd, args);
}

export const api = {
  bootstrap: () => invoke("get_bootstrap"),

  updateSettings: (payload) => invoke("update_settings", { payload }),

  resetSession: () => invoke("reset_session"),

  clearSessionReset: () => invoke("clear_session_reset"),

  searchPlayers: (query) => invoke("search_players", { query }),

  getSession: (accountId, window = "session", forceRefetch = false) =>
    invoke("get_session", { accountId, window, forceRefetch }),

  syncMatch: (accountId, matchId) => invoke("sync_match", { accountId, matchId }),

  getLiveScout: (accountId, forceRefresh = false) =>
    invoke("get_live_scout", { accountId, forceRefresh }),

  scoutLobbyText: (accountId, rawText) => invoke("scout_lobby_text", { accountId, rawText }),

  scoutLiveMatchId: (matchId, accountId) => invoke("scout_live_match_id", { matchId, accountId }),

  evaluateLiveCheckin: (input) => invoke("evaluate_live_checkin", { input }),

  parseScoreboardImage: (imageBase64, playerName = null) =>
    invoke("parse_scoreboard_image", { imageBase64, playerName: playerName ?? undefined }),

  getFeaturedLive: () => invoke("get_featured_live"),

  getImprovement: (accountId, { heroId = null, currentTier = null, targetTier = null } = {}) =>
    invoke("get_improvement", {
      accountId,
      heroId: heroId ?? undefined,
      currentTier: currentTier ?? undefined,
      targetTier: targetTier ?? undefined,
    }),

  getSimilarPeers: (accountId, { heroId = 0, radius = 3 } = {}) =>
    invoke("get_similar_peers", {
      accountId,
      heroId: heroId > 0 ? heroId : undefined,
      radius,
    }),

  comparePlayers: (accountA, accountB, { heroId = null } = {}) =>
    invoke("compare_players", {
      accountA,
      accountB,
      heroId: heroId && heroId > 0 ? heroId : undefined,
    }),

  getMatchDetail: (matchId, focusAccountId = null) =>
    invoke("get_match_detail", { matchId, focusAccountId: focusAccountId ?? undefined }),

  getMetaTierList: ({ minTier = null, maxTier = null, days = 14 } = {}) =>
    invoke("get_meta_tier_list", {
      minTier: minTier ?? undefined,
      maxTier: maxTier ?? undefined,
      days,
    }),

  getHeroMeta: (heroId, { minTier = null, maxTier = null, sameLane = false, days = 14 } = {}) =>
    invoke("get_hero_meta", {
      heroId,
      minTier: minTier ?? undefined,
      maxTier: maxTier ?? undefined,
      sameLane,
      days,
    }),

  getSocialReport: (accountId, minMatches = 2) =>
    invoke("get_social_report", { accountId, minMatches }),

  getLeaderboard: (region = "Europe", heroId = null) =>
    invoke("get_leaderboard", {
      region,
      heroId: heroId && heroId > 0 ? heroId : undefined,
    }),

  saveMatchNote: (matchId, note, tags) => invoke("save_match_note", { matchId, note, tags }),

  addBookmark: (accountId, label, tag = "rival", avatarUrl = null) =>
    invoke("add_bookmark", { accountId, label, tag, avatarUrl }),

  removeBookmark: (accountId) => invoke("remove_bookmark", { accountId }),

  scanIngest: () => invoke("trigger_ingest_scan"),

  clearCache: () => invoke("clear_cache"),

  openOverlay: () => invoke("toggle_overlay"),

  focusMain: () => invoke("focus_main_window"),

  closeOverlay: () => invoke("close_overlay"),

  setTheme: (theme) => invoke("set_app_theme", { theme }),

  quitApp: () => invoke("quit_app"),
};
