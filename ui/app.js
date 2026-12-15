const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const listen = tauri?.event?.listen;

const KEY_TO_CUE = {
  Space: "flash",
  KeyF: "drop",
  KeyS: "strobe",
  KeyB: "blackout",
  KeyA: "left-hit",
  KeyD: "right-hit",
  KeyW: "buildup",
  KeyQ: "sweep-left",
  KeyE: "sweep-right",
  KeyR: "glitch",
};

const KEY_TO_SCENE = {
  Digit0: "off",
  Digit1: "wave",
  Digit2: "pulse",
  Digit3: "laser",
  Digit4: "horizon",
  Digit5: "chase",
  Digit6: "wash",
};

const ALL_SCENES = ["off", "wave", "pulse", "laser", "horizon", "chase", "wash"];
const ALL_CUES = [
  "flash",
  "drop",
  "strobe",
  "blackout",
  "left-hit",
  "right-hit",
  "buildup",
  "sweep-left",
  "sweep-right",
  "glitch",
];
const SUSTAINED_CUES = new Set(["strobe", "blackout", "buildup", "glitch"]);
const ROLE_OPTIONS = [
  { value: "", label: "Alle Geräte" },
  { value: "main", label: "LED-Bar (Main)" },
  { value: "laser", label: "Laser / Beams" },
  { value: "blinder", label: "White Blinder" },
  { value: "strobe", label: "Strobe" },
  { value: "wash", label: "Wash (Raum)" },
  { value: "accent", label: "Accent (Spots/PC)" },
  { value: "left-wing", label: "Left Wing" },
  { value: "right-wing", label: "Right Wing" },
];
const ROLE_BADGE_LABELS = {
  main: "LED-BAR",
  laser: "LASER",
  blinder: "BLINDER",
  strobe: "STROBE",
  wash: "WASH",
  accent: "ACCENT",
  "left-wing": "L-WING",
  "right-wing": "R-WING",
};
let rolePresets = {};
const KIND_DEFAULTS = {
  "govee-dream-view": { port: 4003, zones: 10, fps: 35, gap: 18, delay: 0, host: "192.168.1.100", spanX: 0.7 },
  "govee-single": { port: 4003, zones: 1, fps: 18, gap: 40, delay: 0, host: "192.168.1.80", spanX: 0.08 },
  "wled-ddp": { port: 4048, zones: 60, fps: 60, gap: 8, delay: 18, host: "192.168.1.90", spanX: 0.7 },
  "open-rgb": { port: 6742, zones: 20, fps: 60, gap: 8, delay: 20, host: "127.0.0.1", spanX: 0.4 },
  "art-net": { port: 6454, zones: 4, fps: 44, gap: 12, delay: 18, host: "192.168.1.100", spanX: 0.5 },
  "wiz-udp": { port: 38899, zones: 1, fps: 18, gap: 45, delay: 0, host: "192.168.1.95", spanX: 0.08 },
};
const KIND_LABELS = {
  "govee-dream-view": "Govee DreamView",
  "govee-single": "Govee 1-Zone",
  "wled-ddp": "WLED DDP",
  "open-rgb": "OpenRGB PC",
  "art-net": "Art-Net DMX",
  "wiz-udp": "WiZ UDP",
};

let stageDevices = [];
let selectedDeviceId = null;
let lastDeviceTelemetry = new Map();
let lastDeviceListSignature = "";

let config = {
  ip: "192.168.1.100",
  zoneCount: 10,
  blendSegments: false,
  targetFps: 35,
  minPacketGapMs: 18,
  masterDimmer: 1.0,
  strobeHz: 12.0,
};

let autoConfig = {
  enabled: false,
  style: "concert",
  sensitivity: 1.0,
  autoColorShift: true,
  strobeOnDrops: true,
  adaptiveSmooth: true,
};
let autoConfigGuardUntil = 0;
let wpConfig = {
  enabled: false,
  style: "concert-stage",
  brightness: 0.6,
  fps: 30,
  reactToBoom: true,
  pauseOnFullscreen: true,
  spanAllMonitors: true,
  oledSafe: true,
};
let wpConfigGuardUntil = 0;
let wpPersistTimer = null;
let wpStyleCards = [];
let lastWpQuickText = null;
let lastWpMasterEnabled = null;
let lastWpStatusText = null;
let lastWpError = null;
let lastWpMonitorsSig = "";

// Cached static DOM collections & previous UI values (avoids 30 FPS redundant DOM mutations)
let sceneBtns = [];
let styleCards = [];
let lastPlayBtnIsPlaying = null;
let lastRenderedScene = null;
let lastRenderedPaletteIdx = null;
let lastAutoPhase = null;
let lastAutoVibeKey = null;
let lastAutoBpm = null;
let lastAutoDrops = null;
let lastAutoDeviceText = null;
let lastAutoError = null;
let lastQuickAutoText = null;

let connected = false;
let palettes = [];
let shows = [];
let activeShow = null;
let selectedClip = null;
let mountedInspectorKey = null;
let lastPlayback = {
  source: "live",
  isPlaying: false,
  positionMs: 0,
  durationMs: 0,
  recording: false,
  overdub: true,
  loopEnabled: false,
  loopStartMs: 0,
  loopEndMs: 0,
  ytOffsetMs: 0,
  gsmtcEnabled: true,
  gsmtcFallback: "keep-scene",
};

const pressedKeys = new Set();
const activePadPointers = new Map();

// DOM elements
const setupModal = document.getElementById("setupModal");
const setupOpenRgbBadge = document.getElementById("setupOpenRgbBadge");
const setupPawnIoBadge = document.getElementById("setupPawnIoBadge");
const setupInstallOpenRgbBtn = document.getElementById("setupInstallOpenRgbBtn");
const setupLinkOpenRgbBtn = document.getElementById("setupLinkOpenRgbBtn");
const setupInstallPawnIoBtn = document.getElementById("setupInstallPawnIoBtn");
const setupLinkPawnIoBtn = document.getElementById("setupLinkPawnIoBtn");
const setupStatusBox = document.getElementById("setupStatusBox");
const setupSkipBtn = document.getElementById("setupSkipBtn");
const setupDoneBtn = document.getElementById("setupDoneBtn");
const stageSetupModalBtn = document.getElementById("stageSetupModalBtn");
const dropOverlay = document.getElementById("dropOverlay");
const statusDot = document.getElementById("statusDot");
const ipInput = document.getElementById("ipInput");
const scanBtn = document.getElementById("scanBtn");
const connectBtn = document.getElementById("connectBtn");
const discoveredBar = document.getElementById("discoveredBar");
const stripVisualizer = document.getElementById("stripVisualizer");

const tabLive = document.getElementById("tabLive");
const tabAuto = document.getElementById("tabAuto");
const tabTimeline = document.getElementById("tabTimeline");
const tabStage = document.getElementById("tabStage");
const viewLive = document.getElementById("viewLive");
const viewAuto = document.getElementById("viewAuto");
const viewTimeline = document.getElementById("viewTimeline");
const viewStage = document.getElementById("viewStage");
const quickWpBtn = document.getElementById("quickWpBtn");
const quickAutoBtn = document.getElementById("quickAutoBtn");

// Multi-Monitor Live Wallpaper DOM
const wpStatusText = document.getElementById("wpStatusText");
const wpMonitorBar = document.getElementById("wpMonitorBar");
const wpMasterBtn = document.getElementById("wpMasterBtn");
const wpBrightSlider = document.getElementById("wpBrightSlider");
const wpBrightVal = document.getElementById("wpBrightVal");
const wpFpsSlider = document.getElementById("wpFpsSlider");
const wpFpsVal = document.getElementById("wpFpsVal");
const wpSpanToggle = document.getElementById("wpSpanToggle");
const wpBoomToggle = document.getElementById("wpBoomToggle");
const wpFullscreenToggle = document.getElementById("wpFullscreenToggle");
const wpOledToggle = document.getElementById("wpOledToggle");
const wpErrorBox = document.getElementById("wpErrorBox");

// Stage & Multi-Device DOM
const stageCanvasEl = document.getElementById("stageCanvas");
const stageTestSweepBtn = document.getElementById("stageTestSweepBtn");
const stageTestDropBtn = document.getElementById("stageTestDropBtn");
const stageTestBoomBtn = document.getElementById("stageTestBoomBtn");
const stageScanGoveeBtn = document.getElementById("stageScanGoveeBtn");
const stageScanOpenRgbBtn = document.getElementById("stageScanOpenRgbBtn");
const stageAddDeviceBtn = document.getElementById("stageAddDeviceBtn");
const stageDiscoveryBox = document.getElementById("stageDiscoveryBox");
const stageDeviceList = document.getElementById("stageDeviceList");
const devStatusBadge = document.getElementById("devStatusBadge");
const devName = document.getElementById("devName");
const devKind = document.getElementById("devKind");
const devRole = document.getElementById("devRole");
const devHost = document.getElementById("devHost");
const devPort = document.getElementById("devPort");
const devZones = document.getElementById("devZones");
const devDelay = document.getElementById("devDelay");
const devSpan = document.getElementById("devSpan");
const devSpanVal = document.getElementById("devSpanVal");
const devBright = document.getElementById("devBright");
const devBrightVal = document.getElementById("devBrightVal");
const devFps = document.getElementById("devFps");
const devGap = document.getElementById("devGap");
const devOptGovee = document.getElementById("devOptGovee");
const devBlend = document.getElementById("devBlend");
const devOptOpenRgb = document.getElementById("devOptOpenRgb");
const devOpenRgbIdx = document.getElementById("devOpenRgbIdx");
const devOpenRgbZoneIdx = document.getElementById("devOpenRgbZoneIdx");
const devOptArtNet = document.getElementById("devOptArtNet");
const devArtUniverse = document.getElementById("devArtUniverse");
const devArtChannel = document.getElementById("devArtChannel");
const devReversed = document.getElementById("devReversed");
const devEnabled = document.getElementById("devEnabled");
const devErrorMsg = document.getElementById("devErrorMsg");
const devSaveBtn = document.getElementById("devSaveBtn");
const devDeleteBtn = document.getElementById("devDeleteBtn");

// Role Profile Controls
const rpResetBtn = document.getElementById("rpResetBtn");
const rpMotion = document.getElementById("rpMotion");
const rpColorMode = document.getElementById("rpColorMode");
const rpCustomColorRow = document.getElementById("rpCustomColorRow");
const rpCustomColor = document.getElementById("rpCustomColor");
const rpBase = document.getElementById("rpBase");
const rpBaseVal = document.getElementById("rpBaseVal");
const rpSpeed = document.getElementById("rpSpeed");
const rpSpeedVal = document.getElementById("rpSpeedVal");
const rpSub = document.getElementById("rpSub");
const rpSubVal = document.getElementById("rpSubVal");
const rpSnare = document.getElementById("rpSnare");
const rpSnareVal = document.getElementById("rpSnareVal");
const rpHat = document.getElementById("rpHat");
const rpHatVal = document.getElementById("rpHatVal");
const rpDrop = document.getElementById("rpDrop");
const rpDropVal = document.getElementById("rpDropVal");
const rpBoom = document.getElementById("rpBoom");
const rpBoomVal = document.getElementById("rpBoomVal");
const rpOnlyBig = document.getElementById("rpOnlyBig");
const rpDimBuildup = document.getElementById("rpDimBuildup");
const rpAllowStrobe = document.getElementById("rpAllowStrobe");
const rpSmoothWash = document.getElementById("rpSmoothWash");

// Auto Mode HUD DOM
const autoDeviceLabel = document.getElementById("autoDeviceLabel");
const phaseHero = document.getElementById("phaseHero");
const autoPhaseText = document.getElementById("autoPhaseText");
const autoVibe = document.getElementById("autoVibe");
const autoBpm = document.getElementById("autoBpm");
const autoDropCount = document.getElementById("autoDropCount");
const ledKick = document.getElementById("ledKick");
const ledSnare = document.getElementById("ledSnare");
const ledHat = document.getElementById("ledHat");
const ledDrop = document.getElementById("ledDrop");
const barSub = document.getElementById("barSub");
const barLowMid = document.getElementById("barLowMid");
const barSnare = document.getElementById("barSnare");
const barHat = document.getElementById("barHat");
const barTension = document.getElementById("barTension");
const autoErrorBox = document.getElementById("autoErrorBox");
const autoMasterBtn = document.getElementById("autoMasterBtn");
const autoSensSlider = document.getElementById("autoSensSlider");
const autoSensVal = document.getElementById("autoSensVal");
const autoColorToggle = document.getElementById("autoColorToggle");
const autoSmoothToggle = document.getElementById("autoSmoothToggle");
const autoStrobeToggle = document.getElementById("autoStrobeToggle");

const mediaBadge = document.getElementById("mediaBadge");
const mediaTrack = document.getElementById("mediaTrack");
const mediaMatch = document.getElementById("mediaMatch");
const offsetMinusBtn = document.getElementById("offsetMinusBtn");
const offsetPlusBtn = document.getElementById("offsetPlusBtn");
const offsetVal = document.getElementById("offsetVal");
const gsmtcToggle = document.getElementById("gsmtcToggle");
const gsmtcFallbackSelect = document.getElementById("gsmtcFallbackSelect");

const statSource = document.getElementById("statSource");
const statPps = document.getElementById("statPps");
const statBw = document.getElementById("statBw");
const statBytes = document.getElementById("statBytes");
const statRender = document.getElementById("statRender");
const statSkipped = document.getElementById("statSkipped");

const dimmerSlider = document.getElementById("dimmerSlider");
const dimmerVal = document.getElementById("dimmerVal");
const zoneSlider = document.getElementById("zoneSlider");
const zoneVal = document.getElementById("zoneVal");
const fpsSlider = document.getElementById("fpsSlider");
const fpsVal = document.getElementById("fpsVal");
const gapSlider = document.getElementById("gapSlider");
const gapVal = document.getElementById("gapVal");
const strobeSlider = document.getElementById("strobeSlider");
const strobeVal = document.getElementById("strobeVal");
const blendToggle = document.getElementById("blendToggle");
const blackoutPad = document.getElementById("blackoutPad");
const paletteList = document.getElementById("paletteList");
const cyclePaletteBtn = document.getElementById("cyclePaletteBtn");

// Studio DOM
const importAudioBtn = document.getElementById("importAudioBtn");
const createFromYtBtn = document.getElementById("createFromYtBtn");
const showListEl = document.getElementById("showList");
const playPauseBtn = document.getElementById("playPauseBtn");
const stopBtn = document.getElementById("stopBtn");
const recBtn = document.getElementById("recBtn");
const overdubToggle = document.getElementById("overdubToggle");
const loopBtn = document.getElementById("loopBtn");
const timeCurrent = document.getElementById("timeCurrent");
const timeDuration = document.getElementById("timeDuration");
const volumeSlider = document.getElementById("volumeSlider");
const zoomSlider = document.getElementById("zoomSlider");
const autoDropsBtn = document.getElementById("autoDropsBtn");
const saveShowBtn = document.getElementById("saveShowBtn");
const showArtistInput = document.getElementById("showArtistInput");
const showTitleInput = document.getElementById("showTitleInput");
const saveMetaBtn = document.getElementById("saveMetaBtn");
const studioStatus = document.getElementById("studioStatus");
const clipInspector = document.getElementById("clipInspector");

const timelineCanvas = document.getElementById("timelineCanvas");
const timelineScroll = document.getElementById("timelineScroll");

let zoneCells = [];
let statusTimer = null;

function setStatusMsg(msg, isError = false) {
  studioStatus.textContent = msg;
  studioStatus.style.color = isError ? "#ff6b81" : "#00e599";
  if (statusTimer) clearTimeout(statusTimer);
  statusTimer = setTimeout(() => {
    studioStatus.textContent = "";
  }, 4500);
}

function formatClock(ms) {
  const safe = Math.max(0, Math.floor(ms || 0));
  const min = Math.floor(safe / 60000);
  const sec = Math.floor((safe % 60000) / 1000);
  const tenths = Math.floor((safe % 1000) / 100);
  return `${String(min).padStart(2, "0")}:${String(sec).padStart(2, "0")}.${tenths}`;
}

function escapeHtml(str) {
  return String(str ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

// Timeline Editor instance
const timeline = new window.TimelineEditor(timelineCanvas, timelineScroll, {
  onSeek: (ms) => {
    invoke?.("transport_seek", { positionMs: ms });
  },
  onLoopChange: (enabled, startMs, endMs) => {
    invoke?.("set_loop_region", { enabled, startMs, endMs });
  },
  onSelect: (sel) => {
    selectedClip = sel;
    renderClipInspector(true);
  },
  onSceneEdited: async (clip) => {
    if (!invoke) return;
    activeShow = await invoke("upsert_scene_clip", { clip });
    timeline.setShow(activeShow);
    renderClipInspector(false);
  },
  onCueEdited: async (event) => {
    if (!invoke) return;
    activeShow = await invoke("upsert_cue_event", { event });
    timeline.setShow(activeShow);
    renderClipInspector(false);
  },
  onCreateSceneAt: async (ms) => {
    if (!invoke || !activeShow) return;
    const clip = {
      id: "",
      startMs: ms,
      endMs: Math.min(activeShow.durationMs, ms + 12000),
      scene: "pulse",
      paletteIndex: 0,
      dimmer: 1.0,
    };
    activeShow = await invoke("upsert_scene_clip", { clip });
    timeline.setShow(activeShow);
    setStatusMsg("Szene hinzugefügt");
  },
  onCreateCueAt: async (ms) => {
    if (!invoke || !activeShow) return;
    const event = {
      id: "",
      cue: "drop",
      startMs: ms,
      endMs: ms,
    };
    activeShow = await invoke("upsert_cue_event", { event });
    timeline.setShow(activeShow);
    setStatusMsg("Drop-Cue hinzugefügt");
  },
  onZoomChange: (z) => {
    zoomSlider.value = String(z.toFixed(1));
  },
});

const stageCanvas = new window.StageCanvas(stageCanvasEl, {
  onSelect: (id) => {
    selectStageDevice(id);
  },
  onMoveCommit: async (dev) => {
    if (!invoke) return;
    try {
      stageDevices = await invoke("upsert_device", { device: dev });
      stageCanvas.setDevices(stageDevices, selectedDeviceId);
      renderStageDeviceList(true);
      devErrorMsg.classList.add("hidden");
    } catch (err) {
      devErrorMsg.textContent = String(err);
      devErrorMsg.classList.remove("hidden");
    }
  },
});

function switchTab(tab) {
  tabLive.classList.toggle("active", tab === "live");
  tabAuto.classList.toggle("active", tab === "auto");
  tabTimeline.classList.toggle("active", tab === "timeline");
  tabStage.classList.toggle("active", tab === "stage");
  viewLive.classList.toggle("hidden", tab !== "live");
  viewAuto.classList.toggle("hidden", tab !== "auto");
  viewTimeline.classList.toggle("hidden", tab !== "timeline");
  viewStage.classList.toggle("hidden", tab !== "stage");
  if (tab === "timeline") {
    requestAnimationFrame(() => timeline.resize());
  } else if (tab === "stage") {
    refreshStageDevices().then(() => {
      requestAnimationFrame(() => stageCanvas.resize());
    });
  }
}

tabLive.addEventListener("click", () => {
  tabLive.blur();
  switchTab("live");
});
tabAuto.addEventListener("click", () => {
  tabAuto.blur();
  switchTab("auto");
});
tabTimeline.addEventListener("click", () => {
  tabTimeline.blur();
  switchTab("timeline");
});
tabStage.addEventListener("click", () => {
  tabStage.blur();
  switchTab("stage");
});

function ensureZoneCells(count) {
  stripVisualizer.classList.toggle("compact", count > 24);
  if (zoneCells.length === count) return;
  stripVisualizer.innerHTML = "";
  zoneCells = [];
  for (let i = 0; i < count; i++) {
    const cell = document.createElement("div");
    cell.className = "zone-cell";
    cell.textContent = String(i + 1);
    stripVisualizer.appendChild(cell);
    zoneCells.push(cell);
  }
}

function renderPalettes(activeIndex) {
  paletteList.innerHTML = "";
  palettes.forEach((p, idx) => {
    const btn = document.createElement("button");
    btn.className = `palette-chip${idx === activeIndex ? " active" : ""}`;
    const c1 = `rgb(${p.primary.r}, ${p.primary.g}, ${p.primary.b})`;
    const c2 = `rgb(${p.secondary.r}, ${p.secondary.g}, ${p.secondary.b})`;
    btn.innerHTML = `<span class="swatch" style="background: linear-gradient(135deg, ${c1}, ${c2});"></span>${escapeHtml(p.name)}`;
    btn.addEventListener("click", () => {
      btn.blur();
      invoke("set_palette", { index: idx });
    });
    paletteList.appendChild(btn);
  });
}

function setPadVisual(cue, isActive) {
  document.querySelectorAll(`[data-cue="${cue}"]`).forEach((el) => {
    el.classList.toggle("active", isActive);
  });
}

function updateConnectionUI(isConnected) {
  connected = isConnected;
  statusDot.classList.toggle("live", isConnected);
  connectBtn.classList.toggle("connected", isConnected);
  connectBtn.textContent = isConnected ? "Trennen" : "Verbinden";
}

function renderShowList() {
  showListEl.innerHTML = "";
  if (shows.length === 0) {
    showListEl.innerHTML =
      '<div class="library-hint" style="padding:10px 4px;">Noch keine Shows gespeichert. Ziehe eine MP3/FLAC rein oder klicke auf <strong>+ YT Song</strong>.</div>';
    return;
  }

  shows.forEach((s) => {
    const row = document.createElement("div");
    row.className = `show-item${activeShow?.id === s.id ? " active" : ""}`;
    const artist = s.artist ? `${s.artist} — ` : "";
    const audioBadge = s.hasAudio ? "Audio" : "YT";
    row.innerHTML = `
      <div class="show-item-info">
        <div class="show-item-title">${escapeHtml(artist + s.title)}</div>
        <div class="show-item-sub">${formatClock(s.durationMs)} &bull; ${audioBadge} &bull; ${s.sceneCount} Sz &bull; ${s.cueCount} Cues</div>
      </div>
      <button class="show-del-btn" title="Show löschen">&times;</button>
    `;
    row.addEventListener("click", async (e) => {
      if (e.target.closest(".show-del-btn")) return;
      try {
        activeShow = await invoke("load_show", { id: s.id });
        syncActiveShowUI(true);
      } catch (err) {
        setStatusMsg(String(err), true);
      }
    });
    row.querySelector(".show-del-btn").addEventListener("click", async (e) => {
      e.stopPropagation();
      try {
        await invoke("delete_show", { id: s.id });
        if (activeShow?.id === s.id) {
          activeShow = null;
          selectedClip = null;
          syncActiveShowUI(true);
        }
        await refreshShowList();
      } catch (err) {
        setStatusMsg(String(err), true);
      }
    });
    showListEl.appendChild(row);
  });
}

async function refreshShowList() {
  if (!invoke) return;
  shows = await invoke("list_shows");
  renderShowList();
}

function syncActiveShowUI(forceResetInputs = false) {
  timeline.setShow(activeShow);
  // Don't clobber tag text inputs while user is typing in them
  if (forceResetInputs || document.activeElement !== showArtistInput) {
    showArtistInput.value = activeShow?.artist || "";
  }
  if (forceResetInputs || document.activeElement !== showTitleInput) {
    showTitleInput.value = activeShow?.title || "";
  }
  const off = activeShow?.ytOffsetMs || 0;
  offsetVal.textContent = `${off >= 0 ? "+" : ""}${off} ms`;
  renderShowList();
  renderClipInspector(forceResetInputs);
}

function renderEmptyInspector() {
  mountedInspectorKey = null;
  clipInspector.innerHTML =
    '<span class="hint">Clip anklicken zum Bearbeiten — oder <strong>&#9679; REC</strong> + <strong>Play</strong> drücken und live mit <strong>SPACE, F, S, B, A, D, W, Q, E, R, 1-6, C</strong> aufnehmen!</span>';
}

function renderClipInspector(forceRebuild = false) {
  if (!activeShow || !selectedClip) {
    if (mountedInspectorKey !== null || clipInspector.innerHTML === "") {
      renderEmptyInspector();
    }
    return;
  }

  const key = `${selectedClip.kind}:${selectedClip.id}`;

  if (selectedClip.kind === "scene") {
    const clip = activeShow.scenes.find((s) => s.id === selectedClip.id);
    if (!clip) {
      selectedClip = null;
      renderEmptyInspector();
      return;
    }

    // If the same clip's inspector is already mounted (e.g. while dragging #inspDimmer),
    // update only the time readout instead of destroying the active input element!
    if (!forceRebuild && mountedInspectorKey === key) {
      const timeEl = document.getElementById("inspTime");
      if (timeEl) {
        timeEl.textContent = `${formatClock(clip.startMs)} → ${formatClock(clip.endMs)}`;
      }
      return;
    }

    mountedInspectorKey = key;
    clipInspector.innerHTML = `
      <span class="section-label">SZENE</span>
      <div class="inspector-field">
        <label>Effekt</label>
        <select id="inspScene" class="select-sm">
          ${ALL_SCENES.map((sc) => `<option value="${sc}"${sc === clip.scene ? " selected" : ""}>${sc}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label>Palette</label>
        <select id="inspPalette" class="select-sm">
          ${palettes.map((p, idx) => `<option value="${idx}"${idx === clip.paletteIndex ? " selected" : ""}>${escapeHtml(p.name)}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label>Dimmer</label>
        <input id="inspDimmer" type="range" min="0" max="100" value="${Math.round((clip.dimmer ?? 1) * 100)}" style="width:76px;" />
      </div>
      <div class="inspector-field">
        <label>Ziel</label>
        <select id="inspRole" class="select-sm">
          ${ROLE_OPTIONS.map((r) => `<option value="${r.value}"${(clip.targetRole || "") === r.value ? " selected" : ""}>${r.label}</option>`).join("")}
        </select>
      </div>
      <span id="inspTime" class="hint">${formatClock(clip.startMs)} &rarr; ${formatClock(clip.endMs)}</span>
      <button id="inspDelete" class="btn btn-danger btn-xs">Löschen</button>
    `;

    const commit = async () => {
      const liveClip = activeShow?.scenes.find((s) => s.id === clip.id);
      if (!liveClip) return;
      const roleVal = document.getElementById("inspRole").value;
      const updated = {
        ...liveClip,
        scene: document.getElementById("inspScene").value,
        paletteIndex: Number(document.getElementById("inspPalette").value),
        dimmer: Number(document.getElementById("inspDimmer").value) / 100,
        targetRole: roleVal || null,
      };
      activeShow = await invoke("upsert_scene_clip", { clip: updated });
      timeline.setShow(activeShow);
    };

    document.getElementById("inspScene").addEventListener("change", (e) => {
      e.target.blur();
      commit();
    });
    document.getElementById("inspPalette").addEventListener("change", (e) => {
      e.target.blur();
      commit();
    });
    document.getElementById("inspRole").addEventListener("change", (e) => {
      e.target.blur();
      commit();
    });
    document.getElementById("inspDimmer").addEventListener("input", commit);
    document.getElementById("inspDelete").addEventListener("click", async () => {
      activeShow = await invoke("delete_scene_clip", { clipId: clip.id });
      selectedClip = null;
      syncActiveShowUI(true);
    });
  } else if (selectedClip.kind === "cue") {
    const ev = activeShow.cues.find((c) => c.id === selectedClip.id);
    if (!ev) {
      selectedClip = null;
      renderEmptyInspector();
      return;
    }

    if (!forceRebuild && mountedInspectorKey === key) {
      const timeEl = document.getElementById("inspTime");
      if (timeEl) {
        timeEl.textContent = `${formatClock(ev.startMs)} → ${formatClock(ev.endMs)} (${ev.endMs - ev.startMs} ms)`;
      }
      return;
    }

    mountedInspectorKey = key;
    clipInspector.innerHTML = `
      <span class="section-label">CUE</span>
      <div class="inspector-field">
        <label>Typ</label>
        <select id="inspCue" class="select-sm">
          ${ALL_CUES.map((c) => `<option value="${c}"${c === ev.cue ? " selected" : ""}>${c}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label>Ziel</label>
        <select id="inspCueRole" class="select-sm">
          ${ROLE_OPTIONS.map((r) => `<option value="${r.value}"${(ev.targetRole || "") === r.value ? " selected" : ""}>${r.label}</option>`).join("")}
        </select>
      </div>
      <span id="inspTime" class="hint">${formatClock(ev.startMs)} &rarr; ${formatClock(ev.endMs)} (${ev.endMs - ev.startMs} ms)</span>
      <button id="inspDelete" class="btn btn-danger btn-xs">Löschen</button>
    `;

    const commitCue = async () => {
      const liveEv = activeShow?.cues.find((c) => c.id === ev.id);
      if (!liveEv) return;
      const nextCue = document.getElementById("inspCue").value;
      const roleVal = document.getElementById("inspCueRole").value;
      const nextEnd = SUSTAINED_CUES.has(nextCue)
        ? Math.max(liveEv.endMs, liveEv.startMs + 500)
        : liveEv.endMs;
      const updated = { ...liveEv, cue: nextCue, endMs: nextEnd, targetRole: roleVal || null };
      activeShow = await invoke("upsert_cue_event", { event: updated });
      timeline.setShow(activeShow);
      renderClipInspector(false);
    };

    document.getElementById("inspCue").addEventListener("change", (e) => {
      e.target.blur();
      commitCue();
    });
    document.getElementById("inspCueRole").addEventListener("change", (e) => {
      e.target.blur();
      commitCue();
    });

    document.getElementById("inspDelete").addEventListener("click", async () => {
      activeShow = await invoke("delete_cue_event", { cueId: ev.id });
      selectedClip = null;
      syncActiveShowUI(true);
    });
  }
}

function applyFrame(frame) {
  updateConnectionUI(frame.connected);
  statPps.textContent = frame.actualPps.toFixed(1);
  statBw.textContent = frame.bandwidthKbps.toFixed(2);
  statBytes.textContent = String(frame.lastPacketBytes);
  statRender.textContent = String(frame.renderUs);
  statSkipped.textContent = String(frame.skippedDuplicates);

  blackoutPad.classList.toggle("latched", frame.blackoutLatched);

  if (frame.activeScene !== lastRenderedScene) {
    lastRenderedScene = frame.activeScene;
    sceneBtns.forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.scene === frame.activeScene);
    });
  }
  if (frame.paletteIndex !== lastRenderedPaletteIdx) {
    lastRenderedPaletteIdx = frame.paletteIndex;
    paletteList.querySelectorAll(".palette-chip").forEach((chip, idx) => {
      chip.classList.toggle("active", idx === frame.paletteIndex);
    });
  }

  // Update LED strip visualizer
  const zones = frame.zones || [];
  ensureZoneCells(zones.length);
  for (let i = 0; i < zones.length; i++) {
    const [r, g, b] = zones[i];
    const cell = zoneCells[i];
    cell.style.backgroundColor = `rgb(${r}, ${g}, ${b})`;
    const brightness = (r + g + b) / 3;
    cell.style.boxShadow =
      brightness > 15 ? `0 0 16px rgba(${r}, ${g}, ${b}, 0.7)` : "none";
  }

  // Update playback & GSMTC media bar
  if (frame.playback) {
    const pb = frame.playback;
    lastPlayback = pb;
    statSource.textContent = pb.source;

    timeCurrent.textContent = formatClock(pb.positionMs);
    timeDuration.textContent = formatClock(pb.durationMs);
    const localPlayingNow = pb.source === "local-audio" && pb.isPlaying;
    if (localPlayingNow !== lastPlayBtnIsPlaying) {
      lastPlayBtnIsPlaying = localPlayingNow;
      playPauseBtn.innerHTML = localPlayingNow ? "&#10074;&#10074; Pause" : "&#9654; Play";
    }
    recBtn.classList.toggle("recording", pb.recording);
    loopBtn.classList.toggle("active", pb.loopEnabled);
    offsetVal.textContent = `${pb.ytOffsetMs >= 0 ? "+" : ""}${pb.ytOffsetMs} ms`;

    timeline.updatePlayback(
      pb.positionMs,
      pb.loopEnabled,
      pb.loopStartMs,
      pb.loopEndMs,
      pb.isPlaying
    );

    if (pb.mediaTitle) {
      const artist = pb.mediaArtist ? `${pb.mediaArtist} — ` : "";
      mediaTrack.textContent = `${artist}${pb.mediaTitle} (${pb.mediaSource || "Media"})`;
      if (pb.mediaMatchedShowId) {
        mediaBadge.textContent = pb.mediaStatus === "playing" ? "SYNCED" : "PAUSED";
        mediaBadge.className = "media-badge matched";
        mediaMatch.textContent = `Show aktiv: ${pb.activeShowTitle}`;
      } else {
        mediaBadge.textContent = pb.mediaStatus.toUpperCase();
        mediaBadge.className = `media-badge${pb.mediaStatus === "playing" ? " playing" : ""}`;
        mediaMatch.textContent = frame.auto?.active
          ? "Auto-Modus aktiv"
          : "Keine Show zugeordnet";
      }
    } else {
      mediaBadge.textContent = "IDLE";
      mediaBadge.className = "media-badge";
      mediaTrack.textContent = "Kein Hintergrund-Song erkannt (YT Music / Chrome / Spotify)";
      mediaMatch.textContent = "";
    }
  }

  // Update Auto Mode HUD
  if (frame.auto) {
    applyAutoTelemetry(frame.auto);
  }

  // Update 2D Stage Canvas & Per-Device live stats (only while Stage tab is visible)
  if (Array.isArray(frame.devices)) {
    lastDeviceTelemetry.clear();
    for (const d of frame.devices) {
      lastDeviceTelemetry.set(d.id, d);
    }
    if (!viewStage.classList.contains("hidden")) {
      stageCanvas.updateTelemetry(frame.devices);
      updateStageLiveStatus();
    }
  }

  // Update Multi-Monitor Live Wallpaper HUD
  if (frame.wallpaper) {
    applyWallpaperTelemetry(frame.wallpaper);
  }
}

function applyAutoTelemetry(a) {
  const nowMs = performance.now();
  // Sync local config from telemetry only when user hasn't just pushed a local change
  if (nowMs >= autoConfigGuardUntil) {
    autoConfig.enabled = a.enabled;
    autoConfig.style = a.style;
    autoConfig.sensitivity = a.sensitivity;
    autoConfig.autoColorShift = a.autoColorShift;
    autoConfig.strobeOnDrops = a.strobeOnDrops;
    autoConfig.adaptiveSmooth = a.adaptiveSmooth !== false;

    if (document.activeElement !== autoSensSlider) {
      const pct = Math.round((a.sensitivity || 1) * 100);
      autoSensSlider.value = String(pct);
      autoSensVal.textContent = `${pct}%`;
    }
    autoColorToggle.checked = Boolean(a.autoColorShift);
    autoSmoothToggle.checked = a.adaptiveSmooth !== false;
    autoStrobeToggle.checked = Boolean(a.strobeOnDrops);
  }

  const quickText = a.enabled
    ? a.active
      ? a.adaptiveSmooth !== false && a.vibe === "smooth" && a.phase !== "silence"
        ? "AUTO: SMOOTH"
        : a.vibe === "overdrive" && a.style !== "ambient" && a.phase !== "silence"
        ? "AUTO: RAVE!!"
        : `AUTO: ${String(a.phase || "AN").toUpperCase()}`
      : "AUTO: BEREIT"
    : "AUTO: AUS";
  if (quickText !== lastQuickAutoText) {
    lastQuickAutoText = quickText;
    quickAutoBtn.classList.toggle("active", a.enabled);
    quickAutoBtn.textContent = quickText;
  }

  // Skip heavy Auto-Show HUD DOM updates while the Auto-Show tab is hidden
  if (viewAuto.classList.contains("hidden")) {
    return;
  }

  autoMasterBtn.classList.toggle("active", a.enabled);
  autoMasterBtn.textContent = a.enabled ? "AUTO-MODUS STOPPEN (M)" : "AUTO-MODUS STARTEN (M)";

  styleCards.forEach((card) => {
    card.classList.toggle("active", card.dataset.style === a.style);
  });

  const errStr = a.captureError || "";
  if (errStr !== lastAutoError) {
    lastAutoError = errStr;
    if (errStr) {
      autoErrorBox.textContent = errStr;
      autoErrorBox.classList.remove("hidden");
    } else {
      autoErrorBox.classList.add("hidden");
    }
  }

  const devText = a.capturing
    ? `Capture aktiv: ${a.captureDevice || "Windows Loopback"}`
    : a.enabled
    ? "Verbinde Audio-Loopback..."
    : "Audio-Capture inaktiv";
  if (devText !== lastAutoDeviceText) {
    lastAutoDeviceText = devText;
    autoDeviceLabel.textContent = devText;
  }

  const phase = a.phase || "silence";
  if (phase !== lastAutoPhase) {
    lastAutoPhase = phase;
    const phaseLabels = {
      silence: "SILENCE",
      chill: "CHILL / INTRO",
      groove: "GROOVE / BEAT",
      buildup: "BUILD-UP!",
      drop: "DROP!!",
    };
    autoPhaseText.textContent = phaseLabels[phase] || phase.toUpperCase();
    phaseHero.className = `phase-hero phase-${phase}`;
  }

  const vibe = a.phase === "silence" ? "idle" : a.vibe || "balanced";
  const adaptiveOn = a.adaptiveSmooth !== false;
  const vibeKey = `${vibe}:${adaptiveOn}`;
  if (vibeKey !== lastAutoVibeKey) {
    lastAutoVibeKey = vibeKey;
    const vibeLabels = {
      idle: "--",
      smooth: "SMOOTH",
      balanced: "DYNAMIK",
      energetic: "ENERGY",
      overdrive: "HARDSTYLE",
    };
    autoVibe.textContent = vibeLabels[vibe] || "--";
    autoVibe.className = `phase-stat-val vibe-${vibe}${!adaptiveOn && vibe === "smooth" ? " vibe-bypassed" : ""}`;
  }

  const bpmStr = a.bpm > 0 ? String(Math.round(a.bpm)) : "--";
  if (bpmStr !== lastAutoBpm) {
    lastAutoBpm = bpmStr;
    autoBpm.textContent = bpmStr;
  }

  const dropsStr = String(a.dropCount || 0);
  if (dropsStr !== lastAutoDrops) {
    lastAutoDrops = dropsStr;
    autoDropCount.textContent = dropsStr;
  }

  ledKick.classList.toggle("lit", Boolean(a.kickFlash));
  ledSnare.classList.toggle("lit", Boolean(a.snareFlash));
  ledHat.classList.toggle("lit", Boolean(a.hatFlash));
  ledDrop.classList.toggle("lit", Boolean(a.dropFlash));
  ledDrop.classList.toggle("boom-lit", Boolean(a.boomFlash));

  // GPU-composited scaleX (zero layout reflow!)
  barSub.style.transform = `scaleX(${Math.min(1, Math.max(0, a.subLevel || 0))})`;
  barLowMid.style.transform = `scaleX(${Math.min(1, Math.max(0, a.lowMidLevel || 0))})`;
  barSnare.style.transform = `scaleX(${Math.min(1, Math.max(0, a.snareLevel || 0))})`;
  barHat.style.transform = `scaleX(${Math.min(1, Math.max(0, a.hatLevel || 0))})`;
  barTension.style.transform = `scaleX(${Math.min(1, Math.max(0, a.buildupTension || 0))})`;
}

function pushAutoConfig() {
  if (!invoke) return;
  autoConfigGuardUntil = performance.now() + 250;
  invoke("update_auto_config", { config: { ...autoConfig } }).catch(() => {});
}

async function handleToggleAutoMode() {
  if (!invoke) return;
  autoConfigGuardUntil = performance.now() + 250;
  try {
    const updated = await invoke("toggle_auto_mode");
    if (updated) autoConfig = { ...updated };
  } catch {}
}

function pushConfig() {
  if (!invoke) return;
  // Mirror Live-Tab edits immediately into primary StageDevice so Stage tab never holds stale values
  const primary = stageDevices[0];
  if (primary) {
    primary.host = config.ip;
    if (primary.kind !== "govee-single" && primary.kind !== "wiz-udp") {
      primary.zoneCount = config.zoneCount;
    }
    primary.blendSegments = config.blendSegments;
    primary.targetFps = config.targetFps;
    primary.minPacketGapMs = config.minPacketGapMs;
    renderStageDeviceList(true);
    if (
      selectedDeviceId === primary.id &&
      !document.getElementById("devInspectorForm")?.contains(document.activeElement)
    ) {
      populateDeviceInspector();
    }
  }
  // Fire-and-forget latest local config snapshot so out-of-order responses never clobber sliders
  invoke("update_config", { config: { ...config } }).catch(() => {});
}

function isTypingInTextField(event) {
  const el = event.target;
  if (!el) return false;
  const tag = el.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    const type = (el.type || "text").toLowerCase();
    return !["range", "checkbox", "radio", "button", "submit", "color"].includes(type);
  }
  return false;
}

function toggleLocalPlayPause() {
  if (lastPlayback.source === "gsmtc" && lastPlayback.isPlaying) {
    setStatusMsg("Wird gerade live von YT Music gesteuert — dort pausieren oder lokale MP3 laden.");
    return;
  }
  if (lastPlayback.source === "local-audio" && lastPlayback.isPlaying) {
    invoke("transport_pause");
  } else {
    invoke("transport_play").catch((err) => setStatusMsg(String(err), true));
  }
}

// Keyboard handling
window.addEventListener("keydown", async (e) => {
  if (setupModal && !setupModal.classList.contains("hidden")) {
    if (e.code === "Escape") {
      e.preventDefault();
      closeSetupModal(true);
    }
    return;
  }
  if (isTypingInTextField(e)) return;

  // Save show (Ctrl+S)
  if (e.ctrlKey && e.code === "KeyS") {
    e.preventDefault();
    if (activeShow) {
      try {
        await invoke("save_active_show");
        await refreshShowList();
        setStatusMsg("Show gespeichert!");
      } catch (err) {
        setStatusMsg(String(err), true);
      }
    }
    return;
  }

  // Never let system/browser shortcuts (Ctrl+C, Ctrl+F, Ctrl+A, Ctrl+R, Alt+F4) trigger cues
  if (e.ctrlKey || e.altKey || e.metaKey) return;

  // Delete selected clip on Timeline
  if (
    (e.code === "Delete" || e.code === "Backspace") &&
    selectedClip &&
    !viewTimeline.classList.contains("hidden")
  ) {
    e.preventDefault();
    if (selectedClip.kind === "scene") {
      activeShow = await invoke("delete_scene_clip", { clipId: selectedClip.id });
    } else {
      activeShow = await invoke("delete_cue_event", { cueId: selectedClip.id });
    }
    selectedClip = null;
    syncActiveShowUI(true);
    return;
  }

  // Toggle Automatic Beat/Drop Mode (M)
  if (e.code === "KeyM" && !e.repeat) {
    e.preventDefault();
    handleToggleAutoMode();
    return;
  }

  // Play / Pause local audio (P)
  if (e.code === "KeyP" && !e.repeat) {
    e.preventDefault();
    toggleLocalPlayPause();
    return;
  }

  // YT Music Sync Offset Nudge ([ and ])
  if (e.code === "BracketLeft" && !e.repeat) {
    e.preventDefault();
    invoke("nudge_yt_offset", { deltaMs: -50 }).catch(() => {});
    return;
  }
  if (e.code === "BracketRight" && !e.repeat) {
    e.preventDefault();
    invoke("nudge_yt_offset", { deltaMs: 50 }).catch(() => {});
    return;
  }

  if (e.code === "KeyC" && !e.repeat) {
    e.preventDefault();
    invoke("cycle_palette");
    return;
  }

  if (e.code === "KeyB" && e.shiftKey && !e.repeat) {
    e.preventDefault();
    invoke("toggle_blackout_latch");
    return;
  }

  const scene = KEY_TO_SCENE[e.code];
  if (scene && !e.repeat) {
    e.preventDefault();
    invoke("set_scene", { scene });
    return;
  }

  const cue = KEY_TO_CUE[e.code];
  if (!cue) return;
  e.preventDefault();

  if (e.repeat || pressedKeys.has(e.code)) return;
  pressedKeys.add(e.code);
  setPadVisual(cue, true);
  invoke("cue_down", { cue });
});

window.addEventListener("keyup", (e) => {
  const cue = KEY_TO_CUE[e.code];
  if (!cue) return;
  // Prevent Space keyup from clicking whichever button happens to have focus!
  if (!isTypingInTextField(e)) {
    e.preventDefault();
  }
  if (!pressedKeys.has(e.code)) return;
  pressedKeys.delete(e.code);
  setPadVisual(cue, false);
  invoke("cue_up", { cue });
});

window.addEventListener("blur", () => {
  if (pressedKeys.size > 0) {
    pressedKeys.forEach((code) => {
      const cue = KEY_TO_CUE[code];
      if (cue) setPadVisual(cue, false);
    });
    pressedKeys.clear();
    invoke?.("release_all_cues");
  }
});

// Pointer support on both Live pads & Mini Timeline pads (tracks active pointer per pad)
document.querySelectorAll(".pad, .mini-pad").forEach((pad) => {
  const cue = pad.dataset.cue;
  pad.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    pad.blur();
    pad.setPointerCapture(e.pointerId);
    activePadPointers.set(pad, e.pointerId);
    setPadVisual(cue, true);
    invoke("cue_down", { cue });
  });
  const release = (e) => {
    if (activePadPointers.get(pad) !== e.pointerId) return;
    activePadPointers.delete(pad);
    setPadVisual(cue, false);
    invoke("cue_up", { cue });
  };
  pad.addEventListener("pointerup", release);
  pad.addEventListener("pointercancel", release);
});

// Scenes & Palettes
document.querySelectorAll(".scene-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    btn.blur();
    invoke("set_scene", { scene: btn.dataset.scene });
  });
});
cyclePaletteBtn.addEventListener("click", () => {
  cyclePaletteBtn.blur();
  invoke("cycle_palette");
});

// Connection & LAN Scan
connectBtn.addEventListener("click", async () => {
  connectBtn.blur();
  config.ip = ipInput.value.trim();
  pushConfig();
  await invoke("set_connected", { connected: !connected });
});
ipInput.addEventListener("change", () => {
  config.ip = ipInput.value.trim();
  pushConfig();
});
scanBtn.addEventListener("click", async () => {
  scanBtn.blur();
  scanBtn.disabled = true;
  scanBtn.textContent = "Scanne...";
  try {
    const devices = await invoke("scan_devices");
    discoveredBar.classList.remove("hidden");
    if (!devices || devices.length === 0) {
      discoveredBar.innerHTML =
        "<span>Keine Govee-Geräte gefunden (LAN Control aktiv? Falls eine andere RGB-App läuft, ist Port 4002 evtl. belegt — IP einfach direkt oben eintragen).</span>";
    } else {
      discoveredBar.innerHTML = "<strong>Gefunden:</strong>";
      devices.forEach((d) => {
        const chip = document.createElement("button");
        chip.className = "device-chip";
        chip.textContent = `${d.sku} — ${d.ip}`;
        chip.addEventListener("click", async () => {
          chip.blur();
          ipInput.value = d.ip;
          config.ip = d.ip;
          pushConfig();
          await invoke("set_connected", { connected: true });
        });
        discoveredBar.appendChild(chip);
      });
    }
  } finally {
    scanBtn.disabled = false;
    scanBtn.textContent = "LAN Scan";
  }
});

// GSMTC Controls
function pushGsmtcSettings() {
  invoke?.("set_gsmtc_settings", {
    enabled: gsmtcToggle.checked,
    fallback: gsmtcFallbackSelect.value,
  });
}
gsmtcToggle.addEventListener("change", () => {
  gsmtcToggle.blur();
  pushGsmtcSettings();
});
gsmtcFallbackSelect.addEventListener("change", () => {
  gsmtcFallbackSelect.blur();
  pushGsmtcSettings();
});
offsetMinusBtn.addEventListener("click", () => {
  offsetMinusBtn.blur();
  invoke?.("nudge_yt_offset", { deltaMs: -50 }).catch(() => {});
});
offsetPlusBtn.addEventListener("click", () => {
  offsetPlusBtn.blur();
  invoke?.("nudge_yt_offset", { deltaMs: 50 }).catch(() => {});
});

// Device & Bandwidth Sliders
dimmerSlider.addEventListener("input", () => {
  const pct = Number(dimmerSlider.value);
  dimmerVal.textContent = `${pct}%`;
  config.masterDimmer = pct / 100;
  pushConfig();
});
zoneSlider.addEventListener("input", () => {
  const count = Number(zoneSlider.value);
  zoneVal.textContent = String(count);
  config.zoneCount = count;
  ensureZoneCells(count);
  pushConfig();
});
fpsSlider.addEventListener("input", () => {
  const fps = Number(fpsSlider.value);
  fpsVal.textContent = `${fps} FPS`;
  config.targetFps = fps;
  pushConfig();
});
gapSlider.addEventListener("input", () => {
  const gap = Number(gapSlider.value);
  gapVal.textContent = `${gap} ms`;
  config.minPacketGapMs = gap;
  pushConfig();
});
strobeSlider.addEventListener("input", () => {
  const hz = Number(strobeSlider.value);
  strobeVal.textContent = `${hz} Hz`;
  config.strobeHz = hz;
  pushConfig();
});
blendToggle.addEventListener("change", () => {
  blendToggle.blur();
  config.blendSegments = blendToggle.checked;
  pushConfig();
});

// Auto Mode UI Controls
quickAutoBtn.addEventListener("click", () => {
  quickAutoBtn.blur();
  handleToggleAutoMode();
});
autoMasterBtn.addEventListener("click", () => {
  autoMasterBtn.blur();
  handleToggleAutoMode();
});
document.querySelectorAll(".style-card").forEach((card) => {
  card.addEventListener("click", () => {
    card.blur();
    autoConfig.style = card.dataset.style;
    pushAutoConfig();
  });
});
autoSensSlider.addEventListener("input", () => {
  const pct = Number(autoSensSlider.value);
  autoSensVal.textContent = `${pct}%`;
  autoConfig.sensitivity = pct / 100;
  pushAutoConfig();
});
autoColorToggle.addEventListener("change", () => {
  autoColorToggle.blur();
  autoConfig.autoColorShift = autoColorToggle.checked;
  pushAutoConfig();
});
autoSmoothToggle.addEventListener("change", () => {
  autoSmoothToggle.blur();
  autoConfig.adaptiveSmooth = autoSmoothToggle.checked;
  pushAutoConfig();
});
autoStrobeToggle.addEventListener("change", () => {
  autoStrobeToggle.blur();
  autoConfig.strobeOnDrops = autoStrobeToggle.checked;
  pushAutoConfig();
});

// Studio: Audio Import, YT Create, Transport, REC, Save
async function handleAudioImport(filePath) {
  if (!filePath) return;
  switchTab("timeline");
  setStatusMsg("Analysiere Audio & Waveform...");
  try {
    activeShow = await invoke("import_audio_file", { path: filePath });
    syncActiveShowUI(true);
    await refreshShowList();
    setStatusMsg(
      `Importiert: ${activeShow.title} (${activeShow.autoMarkers?.length || 0} Drop-Vorschläge)`
    );
  } catch (err) {
    setStatusMsg(String(err), true);
  }
}

importAudioBtn.addEventListener("click", async () => {
  importAudioBtn.blur();
  try {
    const picked = await invoke("pick_audio_file");
    if (picked) await handleAudioImport(picked);
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

createFromYtBtn.addEventListener("click", async () => {
  createFromYtBtn.blur();
  try {
    activeShow = await invoke("create_show_from_media");
    syncActiveShowUI(true);
    await refreshShowList();
    setStatusMsg(`YT-Show angelegt: ${activeShow.title}`);
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

playPauseBtn.addEventListener("click", () => {
  playPauseBtn.blur();
  toggleLocalPlayPause();
});

stopBtn.addEventListener("click", async () => {
  stopBtn.blur();
  try {
    await invoke("transport_stop");
    await refreshShowList();
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

recBtn.addEventListener("click", async () => {
  recBtn.blur();
  try {
    const nextRec = !lastPlayback.recording;
    await invoke("set_recording", { recording: nextRec, overdub: overdubToggle.checked });
    if (!nextRec) {
      await refreshShowList();
      setStatusMsg("Aufnahme beendet & gespeichert!");
    } else {
      setStatusMsg("REC aktiv — drücke Play (P) & spiel live mit der Tastatur!");
    }
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

overdubToggle.addEventListener("change", () => {
  overdubToggle.blur();
  if (lastPlayback.recording) {
    invoke("set_recording", { recording: true, overdub: overdubToggle.checked }).catch(() => {});
  }
});

loopBtn.addEventListener("click", () => {
  loopBtn.blur();
  const next = !lastPlayback.loopEnabled;
  const dur = activeShow?.durationMs || 15000;
  let start = lastPlayback.loopStartMs;
  let end = lastPlayback.loopEndMs;
  if (end <= start + 200) {
    end = Math.min(dur, lastPlayback.positionMs + 10000);
    start = Math.max(0, end - 10000);
  }
  invoke("set_loop_region", { enabled: next, startMs: start, endMs: end });
});

volumeSlider.addEventListener("input", () => {
  invoke?.("set_audio_volume", { volume: Number(volumeSlider.value) / 100 });
});

zoomSlider.addEventListener("input", () => {
  timeline.setZoom(Number(zoomSlider.value));
});

autoDropsBtn.addEventListener("click", async () => {
  autoDropsBtn.blur();
  if (!activeShow) return;
  try {
    activeShow = await invoke("apply_auto_drop_markers");
    syncActiveShowUI(false);
    setStatusMsg("Auto-Drops (Pre-Drop Blackout + Drop) eingefügt!");
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

saveShowBtn.addEventListener("click", async () => {
  saveShowBtn.blur();
  if (!activeShow) return;
  try {
    await invoke("save_active_show");
    await refreshShowList();
    setStatusMsg("Show gespeichert!");
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

saveMetaBtn.addEventListener("click", async () => {
  saveMetaBtn.blur();
  if (!activeShow) return;
  try {
    activeShow = await invoke("update_show_meta", {
      title: showTitleInput.value,
      artist: showArtistInput.value,
      ytOffsetMs: activeShow.ytOffsetMs || 0,
      bpm: activeShow.bpm ?? null,
    });
    syncActiveShowUI(true);
    await refreshShowList();
    setStatusMsg("Song-Tags gespeichert (für YT-Erkennung aktualisiert)");
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

// ---------------------------------------------------------------------------
// Multi-Device 2D Stage & Device Manager
// ---------------------------------------------------------------------------

function parseIntClamped(raw, min, max, fallback) {
  const trimmed = String(raw ?? "").trim();
  if (trimmed === "") return fallback;
  const num = Number(trimmed);
  if (!Number.isFinite(num)) return fallback;
  return Math.max(min, Math.min(max, Math.round(num)));
}

function rgbToHex(rgb) {
  const [r = 0, g = 255, b = 110] = Array.isArray(rgb) ? rgb : [0, 255, 110];
  const hex = (v) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, "0");
  return `#${hex(r)}${hex(g)}${hex(b)}`;
}

function hexToRgb(hex) {
  const clean = String(hex || "").replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(clean)) return [0, 255, 110];
  return [
    parseInt(clean.slice(0, 2), 16),
    parseInt(clean.slice(2, 4), 16),
    parseInt(clean.slice(4, 6), 16),
  ];
}

function applyRoleProfileToForm(profile) {
  const p = profile || rolePresets.main || {
    baseLevel: 0.85,
    motionMode: "wave",
    motionSpeed: 1.0,
    subReact: 1.0,
    snareReact: 0.9,
    hatReact: 0.55,
    dropReact: 1.0,
    boomReact: 1.0,
    onlyBigMoments: false,
    dimOnBuildup: false,
    allowStrobe: true,
    smoothWash: false,
    colorMode: "palette",
    customColor: [0, 212, 255],
  };

  rpMotion.value = p.motionMode || "wave";
  rpColorMode.value = p.colorMode || "palette";
  rpCustomColor.value = rgbToHex(p.customColor);
  rpCustomColorRow.classList.toggle("hidden", rpColorMode.value !== "custom");

  const setPct = (slider, label, val) => {
    const pct = Math.max(0, Math.min(100, Math.round((val ?? 0) * 100)));
    slider.value = String(pct);
    label.textContent = `${pct}%`;
  };
  setPct(rpBase, rpBaseVal, p.baseLevel);
  const spdPct = Math.max(20, Math.min(300, Math.round((p.motionSpeed ?? 1) * 100)));
  rpSpeed.value = String(spdPct);
  rpSpeedVal.textContent = `${(spdPct / 100).toFixed(1)}x`;
  setPct(rpSub, rpSubVal, p.subReact);
  setPct(rpSnare, rpSnareVal, p.snareReact);
  setPct(rpHat, rpHatVal, p.hatReact);
  setPct(rpDrop, rpDropVal, p.dropReact);
  setPct(rpBoom, rpBoomVal, p.boomReact);

  rpOnlyBig.checked = Boolean(p.onlyBigMoments);
  rpDimBuildup.checked = Boolean(p.dimOnBuildup);
  rpAllowStrobe.checked = Boolean(p.allowStrobe);
  rpSmoothWash.checked = Boolean(p.smoothWash);
  syncRoleProfileControlStates();
}

function syncRoleProfileControlStates() {
  const bigOnly = rpOnlyBig.checked;
  if (bigOnly && rpDimBuildup.checked) {
    rpDimBuildup.checked = false;
  }
  const setCtrlDisabled = (el, disabled) => {
    el.disabled = disabled;
    el.closest(".rp-slider-row, .toggle-row, .dev-field")?.classList.toggle("is-disabled", disabled);
  };
  setCtrlDisabled(rpMotion, bigOnly);
  setCtrlDisabled(rpBase, bigOnly);
  setCtrlDisabled(rpSpeed, bigOnly);
  setCtrlDisabled(rpSnare, bigOnly);
  setCtrlDisabled(rpHat, bigOnly);
  setCtrlDisabled(rpDimBuildup, bigOnly);
  setCtrlDisabled(rpSmoothWash, bigOnly);
}

function profilesRoughlyEqual(a, b) {
  if (!a || !b) return false;
  const eq = (x, y) => Math.abs((x ?? 0) - (y ?? 0)) < 0.03;
  return (
    a.motionMode === b.motionMode &&
    a.colorMode === b.colorMode &&
    Boolean(a.onlyBigMoments) === Boolean(b.onlyBigMoments) &&
    Boolean(a.dimOnBuildup) === Boolean(b.dimOnBuildup) &&
    Boolean(a.allowStrobe) === Boolean(b.allowStrobe) &&
    Boolean(a.smoothWash) === Boolean(b.smoothWash) &&
    eq(a.baseLevel, b.baseLevel) &&
    eq(a.motionSpeed, b.motionSpeed) &&
    eq(a.subReact, b.subReact) &&
    eq(a.snareReact, b.snareReact) &&
    eq(a.hatReact, b.hatReact) &&
    eq(a.dropReact, b.dropReact) &&
    eq(a.boomReact, b.boomReact)
  );
}

let lastSelectedRoleValue = "main";

function readRoleProfileFromForm() {
  return {
    baseLevel: Number(rpBase.value) / 100,
    motionMode: rpMotion.value,
    motionSpeed: Number(rpSpeed.value) / 100,
    subReact: Number(rpSub.value) / 100,
    snareReact: Number(rpSnare.value) / 100,
    hatReact: Number(rpHat.value) / 100,
    dropReact: Number(rpDrop.value) / 100,
    boomReact: Number(rpBoom.value) / 100,
    onlyBigMoments: rpOnlyBig.checked,
    dimOnBuildup: rpDimBuildup.checked,
    allowStrobe: rpAllowStrobe.checked,
    smoothWash: rpSmoothWash.checked,
    colorMode: rpColorMode.value,
    customColor: hexToRgb(rpCustomColor.value),
  };
}

function syncDeviceProtocolOptions(kind) {
  devOptGovee.classList.toggle("hidden", kind !== "govee-dream-view");
  devOptOpenRgb.classList.toggle("hidden", kind !== "open-rgb");
  devOptArtNet.classList.toggle("hidden", kind !== "art-net");
  const isSingle = kind === "govee-single" || kind === "wiz-udp";
  devZones.disabled = isSingle;
  if (isSingle) {
    devZones.value = "1";
  }
  const zonesNow = parseIntClamped(devZones.value, 1, 300, 1);
  devSpan.disabled = isSingle || zonesNow <= 1;
}

function syncPrimaryControlsFromDevices() {
  const primary = stageDevices[0];
  if (!primary) return;
  config.ip = primary.host;
  config.zoneCount = primary.zoneCount;
  config.blendSegments = primary.blendSegments;
  config.targetFps = primary.targetFps;
  config.minPacketGapMs = primary.minPacketGapMs;
  if (document.activeElement !== ipInput) ipInput.value = config.ip;
  const isSingle = primary.kind === "govee-single" || primary.kind === "wiz-udp";
  zoneSlider.max = String(Math.max(30, config.zoneCount));
  zoneSlider.disabled = isSingle;
  zoneSlider.value = String(config.zoneCount);
  zoneVal.textContent = String(config.zoneCount);
  fpsSlider.value = String(Math.min(60, Math.max(10, config.targetFps)));
  fpsVal.textContent = `${config.targetFps} FPS`;
  gapSlider.value = String(Math.min(60, Math.max(4, config.minPacketGapMs)));
  gapVal.textContent = `${config.minPacketGapMs} ms`;
  blendToggle.checked = Boolean(config.blendSegments);
}

async function refreshStageDevices() {
  if (!invoke) return;
  stageDevices = await invoke("list_devices");
  if (!selectedDeviceId || !stageDevices.some((d) => d.id === selectedDeviceId)) {
    selectedDeviceId = stageDevices[0]?.id || null;
  }
  syncPrimaryControlsFromDevices();
  stageCanvas.setDevices(stageDevices, selectedDeviceId);
  renderStageDeviceList(true);
  populateDeviceInspector();
}

function selectStageDevice(id) {
  const changed = id !== selectedDeviceId;
  selectedDeviceId = id;
  stageCanvas.setSelected(id);
  renderStageDeviceList(true);
  // Only re-populate form when switching to a DIFFERENT device so unsaved edits aren't wiped on drag/click!
  if (changed) {
    populateDeviceInspector();
  }
}

function populateDeviceInspector() {
  const dev = stageDevices.find((d) => d.id === selectedDeviceId);
  if (!dev) return;

  devName.value = dev.name || "";
  devKind.value = dev.kind || "govee-dream-view";
  devRole.value = dev.role || "main";
  lastSelectedRoleValue = devRole.value;
  devHost.value = dev.host || "";
  devPort.value = String(dev.port || 4003);
  devZones.value = String(dev.zoneCount || 1);
  devDelay.value = String(dev.delayMs || 0);
  const spanPct = Math.round((dev.spanX ?? 0.5) * 100);
  devSpan.value = String(Math.max(5, Math.min(100, spanPct)));
  devSpanVal.textContent = `${Math.max(5, Math.min(100, spanPct))}%`;
  const briPct = Math.round((dev.brightness ?? 1) * 100);
  devBright.value = String(briPct);
  devBrightVal.textContent = `${briPct}%`;
  devFps.value = String(dev.targetFps || 35);
  devGap.value = String(dev.minPacketGapMs || 18);
  devBlend.checked = Boolean(dev.blendSegments);
  devOpenRgbIdx.value =
    dev.openrgbDeviceIndex !== null && dev.openrgbDeviceIndex !== undefined
      ? String(dev.openrgbDeviceIndex)
      : "";
  devOpenRgbZoneIdx.value =
    dev.openrgbZoneIndex !== null && dev.openrgbZoneIndex !== undefined
      ? String(dev.openrgbZoneIndex)
      : "";
  devArtUniverse.value = String(dev.artnetUniverse || 0);
  devArtChannel.value = String(dev.artnetStartChannel || 1);
  devReversed.checked = Boolean(dev.reversed);
  devEnabled.checked = Boolean(dev.enabled);
  devDeleteBtn.disabled = stageDevices.length <= 1;

  applyRoleProfileToForm(dev.roleProfile || rolePresets[dev.role]);
  syncDeviceProtocolOptions(dev.kind);
  updateStageLiveStatus();
}

function renderStageDeviceList(force = false) {
  const sig = stageDevices
    .map(
      (d) =>
        `${d.id}:${d.name}:${d.kind}:${d.role}:${d.host}:${d.port}:${d.zoneCount}:${d.enabled}:${d.delayMs}:${d.openrgbDeviceIndex ?? ""}:${d.openrgbZoneIndex ?? ""}:${d.id === selectedDeviceId}`
    )
    .join("|");
  if (!force && sig === lastDeviceListSignature) return;
  lastDeviceListSignature = sig;

  stageDeviceList.innerHTML = "";
  stageDevices.forEach((dev) => {
    const tel = lastDeviceTelemetry.get(dev.id);
    const row = document.createElement("div");
    row.className = `device-row${dev.id === selectedDeviceId ? " active" : ""}${dev.enabled ? "" : " disabled"}`;
    row.dataset.devId = dev.id;

    const dotClass = !dev.enabled
      ? ""
      : tel?.lastError
      ? " error"
      : tel?.connected
      ? " online"
      : "";
    const kindLabel = KIND_LABELS[dev.kind] || dev.kind;
    const roleLabel = ROLE_BADGE_LABELS[dev.role] || dev.role;
    const ppsText = tel && tel.connected ? `${tel.actualPps.toFixed(1)} PPS` : dev.enabled ? "Bereit" : "Aus";
    const delayText = dev.delayMs > 0 ? ` • +${dev.delayMs}ms` : "";
    const orgbTag =
      dev.kind === "open-rgb" && dev.openrgbDeviceIndex != null
        ? dev.openrgbZoneIndex != null
          ? ` • C${dev.openrgbDeviceIndex}/Z${dev.openrgbZoneIndex}`
          : ` • C${dev.openrgbDeviceIndex}`
        : "";

    row.innerHTML = `
      <span class="dev-dot${dotClass}"></span>
      <div class="dev-row-main">
        <div class="dev-row-title">${escapeHtml(dev.name)}</div>
        <div class="dev-row-meta">${escapeHtml(kindLabel)} &bull; ${escapeHtml(dev.host)}:${dev.port} &bull; ${dev.zoneCount}Z${orgbTag}${delayText}</div>
      </div>
      <span class="dev-role-badge role-${escapeHtml(dev.role)}">${escapeHtml(roleLabel)}</span>
      <div class="dev-row-stats">${escapeHtml(ppsText)}</div>
    `;
    row.addEventListener("click", () => selectStageDevice(dev.id));
    stageDeviceList.appendChild(row);
  });
}

function updateStageLiveStatus() {
  // Update live status dots & PPS text in-place without rebuilding DOM rows
  stageDeviceList.querySelectorAll(".device-row").forEach((row) => {
    const id = row.dataset.devId;
    const dev = stageDevices.find((d) => d.id === id);
    const tel = lastDeviceTelemetry.get(id);
    if (!dev) return;
    const dot = row.querySelector(".dev-dot");
    const stats = row.querySelector(".dev-row-stats");
    if (dot) {
      dot.className = `dev-dot${
        !dev.enabled ? "" : tel?.lastError ? " error" : tel?.connected ? " online" : ""
      }`;
    }
    if (stats) {
      stats.textContent = !dev.enabled
        ? "Aus"
        : tel?.lastError
        ? "Fehler"
        : tel?.connected
        ? `${tel.actualPps.toFixed(1)} PPS`
        : "Bereit";
    }
  });

  // Update inspector badge + error box for selected device
  const selTel = selectedDeviceId ? lastDeviceTelemetry.get(selectedDeviceId) : null;
  if (selTel) {
    devStatusBadge.textContent = selTel.connected
      ? `LIVE • ${selTel.actualPps.toFixed(1)} PPS • ${selTel.bandwidthKbps.toFixed(1)} KB/s`
      : selTel.enabled
      ? "GETRENNT"
      : "DEAKTIVIERT";
    if (selTel.lastError) {
      devErrorMsg.textContent = selTel.lastError;
      devErrorMsg.classList.remove("hidden");
    } else {
      devErrorMsg.classList.add("hidden");
    }
  } else {
    devStatusBadge.textContent = "--";
    devErrorMsg.classList.add("hidden");
  }
}

devKind.addEventListener("change", () => {
  devKind.blur();
  const kind = devKind.value;
  const def = KIND_DEFAULTS[kind];
  if (def) {
    devPort.value = String(def.port);
    devFps.value = String(def.fps);
    devGap.value = String(def.gap);
    devZones.value = String(def.zones);
    devDelay.value = String(def.delay);
    if (!devHost.value.trim() || kind === "open-rgb") {
      devHost.value = def.host;
    }
    const spanPct = Math.round(def.spanX * 100);
    devSpan.value = String(spanPct);
    devSpanVal.textContent = `${spanPct}%`;
  }
  syncDeviceProtocolOptions(kind);
});

devRole.addEventListener("change", () => {
  devRole.blur();
  const prevPreset = rolePresets[lastSelectedRoleValue];
  const nextPreset = rolePresets[devRole.value];
  const currentFormProfile = readRoleProfileFromForm();
  // Auto-apply the new role's preset only if user hasn't customized away from the previous preset
  // (otherwise keep custom tweaks intact; user can always click "Preset laden" anytime!)
  if (nextPreset && (!prevPreset || profilesRoughlyEqual(currentFormProfile, prevPreset))) {
    applyRoleProfileToForm(nextPreset);
  }
  lastSelectedRoleValue = devRole.value;
});
rpResetBtn.addEventListener("click", () => {
  rpResetBtn.blur();
  const preset = rolePresets[devRole.value];
  if (preset) {
    applyRoleProfileToForm(preset);
  }
});
rpMotion.addEventListener("change", () => rpMotion.blur());
rpColorMode.addEventListener("change", () => {
  rpColorMode.blur();
  rpCustomColorRow.classList.toggle("hidden", rpColorMode.value !== "custom");
});
rpCustomColor.addEventListener("change", () => rpCustomColor.blur());
[
  [rpBase, rpBaseVal],
  [rpSub, rpSubVal],
  [rpSnare, rpSnareVal],
  [rpHat, rpHatVal],
  [rpDrop, rpDropVal],
  [rpBoom, rpBoomVal],
].forEach(([slider, lbl]) => {
  slider.addEventListener("input", () => {
    lbl.textContent = `${slider.value}%`;
  });
});
rpSpeed.addEventListener("input", () => {
  rpSpeedVal.textContent = `${(Number(rpSpeed.value) / 100).toFixed(1)}x`;
});
rpOnlyBig.addEventListener("change", () => {
  rpOnlyBig.blur();
  syncRoleProfileControlStates();
});
[rpDimBuildup, rpAllowStrobe, rpSmoothWash].forEach((cb) => {
  cb.addEventListener("change", () => cb.blur());
});
devBlend.addEventListener("change", () => devBlend.blur());
devReversed.addEventListener("change", () => devReversed.blur());
devEnabled.addEventListener("change", () => devEnabled.blur());
devZones.addEventListener("input", () => syncDeviceProtocolOptions(devKind.value));

devSpan.addEventListener("input", () => {
  devSpanVal.textContent = `${devSpan.value}%`;
  if (selectedDeviceId) {
    stageCanvas.setSpanPreview(selectedDeviceId, Number(devSpan.value) / 100);
  }
});

devBright.addEventListener("input", () => {
  devBrightVal.textContent = `${devBright.value}%`;
});

devSaveBtn.addEventListener("click", async () => {
  devSaveBtn.blur();
  const current = stageDevices.find((d) => d.id === selectedDeviceId);
  if (!current || !invoke) return;

  const kind = devKind.value;
  const def = KIND_DEFAULTS[kind] || KIND_DEFAULTS["govee-dream-view"];
  let openrgbDeviceIndex = null;
  let openrgbZoneIndex = null;

  if (kind === "open-rgb") {
    const idxRaw = devOpenRgbIdx.value.trim();
    if (idxRaw !== "") {
      const parsedIdx = Number(idxRaw);
      if (!Number.isInteger(parsedIdx) || parsedIdx < 0 || parsedIdx > 63) {
        devErrorMsg.textContent = "OpenRGB Controller-Index muss eine ganze Zahl zwischen 0 und 63 sein (oder leer für alle).";
        devErrorMsg.classList.remove("hidden");
        return;
      }
      openrgbDeviceIndex = parsedIdx;
    }

    const zoneIdxRaw = devOpenRgbZoneIdx.value.trim();
    if (zoneIdxRaw !== "") {
      const parsedZone = Number(zoneIdxRaw);
      if (!Number.isInteger(parsedZone) || parsedZone < 0 || parsedZone > 63) {
        devErrorMsg.textContent = "OpenRGB Zone-Index muss eine ganze Zahl zwischen 0 und 63 sein (oder leer für ganzes Gerät).";
        devErrorMsg.classList.remove("hidden");
        return;
      }
      if (openrgbDeviceIndex === null) {
        devErrorMsg.textContent = "Für einen einzelnen Zone-Index muss auch ein OpenRGB Controller-Index angegeben sein.";
        devErrorMsg.classList.remove("hidden");
        return;
      }
      openrgbZoneIndex = parsedZone;
    }
  }

  const maxZones = kind === "govee-dream-view" ? 255 : 300;
  const payload = {
    ...current,
    name: devName.value.trim() || current.name,
    kind,
    role: devRole.value,
    roleProfile: readRoleProfileFromForm(),
    host: devHost.value.trim(),
    port: parseIntClamped(devPort.value, 1, 65535, def.port),
    zoneCount: parseIntClamped(devZones.value, 1, maxZones, def.zones),
    delayMs: parseIntClamped(devDelay.value, 0, 250, def.delay),
    spanX: Number(devSpan.value) / 100,
    brightness: Number(devBright.value) / 100,
    targetFps: parseIntClamped(devFps.value, 5, 60, def.fps),
    minPacketGapMs: parseIntClamped(devGap.value, 4, 150, def.gap),
    blendSegments: devBlend.checked,
    openrgbDeviceIndex,
    openrgbZoneIndex,
    artnetUniverse: parseIntClamped(devArtUniverse.value, 0, 32767, 0),
    artnetStartChannel: parseIntClamped(devArtChannel.value, 1, 510, 1),
    reversed: devReversed.checked,
    enabled: devEnabled.checked,
  };

  try {
    stageDevices = await invoke("upsert_device", { device: payload });
    stageCanvas.clearSpanPreview();
    syncPrimaryControlsFromDevices();
    stageCanvas.setDevices(stageDevices, selectedDeviceId);
    renderStageDeviceList(true);
    populateDeviceInspector();
    devErrorMsg.classList.add("hidden");
  } catch (err) {
    devErrorMsg.textContent = String(err);
    devErrorMsg.classList.remove("hidden");
  }
});

devDeleteBtn.addEventListener("click", async () => {
  devDeleteBtn.blur();
  if (!selectedDeviceId || !invoke) return;
  try {
    stageDevices = await invoke("delete_device", { id: selectedDeviceId });
    selectedDeviceId = stageDevices[0]?.id || null;
    stageDiscoveryBox.classList.add("hidden");
    syncPrimaryControlsFromDevices();
    stageCanvas.setDevices(stageDevices, selectedDeviceId);
    renderStageDeviceList(true);
    populateDeviceInspector();
  } catch (err) {
    devErrorMsg.textContent = String(err);
    devErrorMsg.classList.remove("hidden");
  }
});

stageAddDeviceBtn.addEventListener("click", async () => {
  stageAddDeviceBtn.blur();
  if (!invoke) return;
  const idx = stageDevices.length;
  const newDev = {
    id: "",
    name: `Zusatz-Gerät ${idx + 1}`,
    enabled: true,
    kind: "wled-ddp",
    host: "192.168.1.90",
    port: 4048,
    zoneCount: 30,
    role: idx === 1 ? "laser" : idx === 2 ? "blinder" : "accent",
    roleProfile: null,
    x: idx % 2 === 1 ? 0.2 : 0.8,
    y: 0.72,
    spanX: 0.35,
    reversed: false,
    brightness: 1.0,
    targetFps: 60,
    minPacketGapMs: 8,
    delayMs: 18,
    blendSegments: false,
    openrgbDeviceIndex: null,
    openrgbZoneIndex: null,
    artnetUniverse: 0,
    artnetStartChannel: 1,
  };
  try {
    stageDevices = await invoke("upsert_device", { device: newDev });
    selectedDeviceId = stageDevices[stageDevices.length - 1]?.id || null;
    stageCanvas.setDevices(stageDevices, selectedDeviceId);
    renderStageDeviceList(true);
    populateDeviceInspector();
  } catch (err) {
    devErrorMsg.textContent = String(err);
    devErrorMsg.classList.remove("hidden");
  }
});

stageScanGoveeBtn.addEventListener("click", async () => {
  stageScanGoveeBtn.blur();
  stageScanGoveeBtn.disabled = true;
  stageScanGoveeBtn.textContent = "Scanne...";
  try {
    const found = await invoke("scan_devices");
    stageDiscoveryBox.classList.remove("hidden");
    if (!found || found.length === 0) {
      stageDiscoveryBox.innerHTML =
        "<span>Keine weiteren Govee-Geräte gefunden (LAN Control in Govee-App aktiv?).</span>";
    } else {
      stageDiscoveryBox.innerHTML = "<strong>Govee LAN gefunden:</strong>";
      found.forEach((d) => {
        const exists = stageDevices.some((sd) => sd.host === d.ip);
        const btn = document.createElement("button");
        btn.className = "device-chip";
        btn.textContent = exists ? `${d.sku} (${d.ip}) ✓` : `+ ${d.sku} (${d.ip})`;
        btn.disabled = exists;
        btn.addEventListener("click", async () => {
          btn.blur();
          const newDev = {
            id: "",
            name: `Govee ${d.sku}`,
            enabled: true,
            kind: "govee-dream-view",
            host: d.ip,
            port: 4003,
            zoneCount: 10,
            role: "main",
            roleProfile: null,
            x: 0.5,
            y: 0.75,
            spanX: 0.7,
            reversed: false,
            brightness: 1.0,
            targetFps: 35,
            minPacketGapMs: 18,
            delayMs: 0,
            blendSegments: false,
            openrgbDeviceIndex: null,
            artnetUniverse: 0,
            artnetStartChannel: 1,
          };
          try {
            stageDevices = await invoke("upsert_device", { device: newDev });
            selectedDeviceId = stageDevices[stageDevices.length - 1]?.id || null;
            stageCanvas.setDevices(stageDevices, selectedDeviceId);
            renderStageDeviceList(true);
            populateDeviceInspector();
            btn.disabled = true;
            btn.textContent = `${d.sku} (${d.ip}) ✓`;
          } catch (err) {
            devErrorMsg.textContent = String(err);
            devErrorMsg.classList.remove("hidden");
          }
        });
        stageDiscoveryBox.appendChild(btn);
      });
    }
  } catch (err) {
    stageDiscoveryBox.classList.remove("hidden");
    stageDiscoveryBox.textContent = String(err);
  } finally {
    stageScanGoveeBtn.disabled = false;
    stageScanGoveeBtn.textContent = "Govee LAN Scan";
  }
});

stageScanOpenRgbBtn.addEventListener("click", async () => {
  stageScanOpenRgbBtn.blur();
  stageScanOpenRgbBtn.disabled = true;
  stageScanOpenRgbBtn.textContent = "Scanne...";
  const selDev = stageDevices.find((d) => d.id === selectedDeviceId);
  const scanHost =
    selDev?.kind === "open-rgb" && selDev.host?.trim() ? selDev.host.trim() : "127.0.0.1";
  const scanPort =
    selDev?.kind === "open-rgb" && selDev.port > 0 ? selDev.port : 6742;
  try {
    const ctrls = await invoke("scan_openrgb", { host: scanHost, port: scanPort });
    stageDiscoveryBox.classList.remove("hidden");
    if (!ctrls || ctrls.length === 0) {
      stageDiscoveryBox.innerHTML =
        "<span>OpenRGB verbunden, aber 0 Controller gemeldet.</span>";
    } else {
      stageDiscoveryBox.innerHTML = "<strong>OpenRGB PC-Geräte &amp; Header-Zonen:</strong>";
      ctrls.forEach((c) => {
        const hasMultiZones = Array.isArray(c.zones) && c.zones.length > 1;
        const isMainboard = c.deviceType === "Mainboard";
        const defaultFps = isMainboard ? 20 : 60;
        const defaultGap = isMainboard ? 30 : 8;

        const addOpenRgbChip = (label, doneLabel, devPayload, alreadyAdded, disabledReason) => {
          const btn = document.createElement("button");
          btn.className = "device-chip";
          btn.textContent = disabledReason || (alreadyAdded ? `${doneLabel} ✓` : `+ ${label}`);
          btn.disabled = Boolean(alreadyAdded || disabledReason);
          btn.addEventListener("click", async () => {
            btn.blur();
            try {
              stageDevices = await invoke("upsert_device", { device: devPayload });
              selectedDeviceId = stageDevices[stageDevices.length - 1]?.id || null;
              stageCanvas.setDevices(stageDevices, selectedDeviceId);
              renderStageDeviceList(true);
              populateDeviceInspector();
              btn.disabled = true;
              btn.textContent = `${doneLabel} ✓`;
            } catch (err) {
              devErrorMsg.textContent = String(err);
              devErrorMsg.classList.remove("hidden");
            }
          });
          stageDiscoveryBox.appendChild(btn);
        };

        const addWholeControllerChip = () => {
          const exists = stageDevices.some(
            (sd) =>
              sd.kind === "open-rgb" &&
              sd.openrgbDeviceIndex === c.index &&
              (sd.openrgbZoneIndex === null || sd.openrgbZoneIndex === undefined)
          );
          const label = `${c.name} (${c.deviceType}, ${c.ledCount} LEDs)`;
          const doneLabel = `${c.name} (${c.ledCount} LEDs)`;
          addOpenRgbChip(
            label,
            doneLabel,
            {
              id: "",
              name: c.name || `OpenRGB #${c.index}`,
              enabled: true,
              kind: "open-rgb",
              host: scanHost,
              port: scanPort,
              zoneCount: Math.max(1, Math.min(300, c.ledCount || 1)),
              role: (c.ledCount || 1) >= 4 ? "laser" : "accent",
              roleProfile: null,
              x: 0.5,
              y: 0.18,
              spanX: (c.ledCount || 1) > 1 ? 0.45 : 0.08,
              reversed: false,
              brightness: 1.0,
              targetFps: defaultFps,
              minPacketGapMs: defaultGap,
              delayMs: 20,
              blendSegments: false,
              openrgbDeviceIndex: c.index,
              openrgbZoneIndex: null,
              artnetUniverse: 0,
              artnetStartChannel: 1,
            },
            exists,
            !c.ledCount ? `${c.name} (0 LEDs)` : null
          );
        };

        if (hasMultiZones) {
          // For non-Mainboard multi-zone gear (e.g. Keyboards / GPUs), also offer a whole-device chip!
          if (!isMainboard) {
            addWholeControllerChip();
          }
          // Split Mainboard / multi-header controllers into individual Zone chips (JRGB1, JRAINBOW1, Onboard...)
          c.zones.forEach((z, zi) => {
            const exists = stageDevices.some(
              (sd) =>
                sd.kind === "open-rgb" &&
                sd.openrgbDeviceIndex === c.index &&
                sd.openrgbZoneIndex === z.index
            );
            const zName = z.name || `Zone #${z.index}`;
            const shortLabel = `${zName} (${z.ledCount} LEDs)`;
            if (!z.ledCount || z.ledCount <= 0) {
              addOpenRgbChip(
                shortLabel,
                shortLabel,
                null,
                false,
                `${zName} (0 LEDs — in OpenRGB Resize!)`
              );
              return;
            }
            const smartRole = z.ledCount >= 4 ? "laser" : "blinder";
            const spreadX = Math.max(0.15, Math.min(0.85, 0.2 + (zi % 4) * 0.2));
            addOpenRgbChip(
              `${c.name} › ${shortLabel}`,
              `${zName} (${z.ledCount} LEDs)`,
              {
                id: "",
                name: `${zName} (${c.deviceType})`,
                enabled: true,
                kind: "open-rgb",
                host: scanHost,
                port: scanPort,
                zoneCount: Math.max(1, Math.min(300, z.ledCount)),
                role: smartRole,
                roleProfile: null,
                x: spreadX,
                y: 0.18,
                spanX: z.ledCount > 1 ? 0.35 : 0.08,
                reversed: false,
                brightness: 1.0,
                targetFps: defaultFps,
                minPacketGapMs: defaultGap,
                delayMs: 20,
                blendSegments: false,
                openrgbDeviceIndex: c.index,
                openrgbZoneIndex: z.index,
                artnetUniverse: 0,
                artnetStartChannel: 1,
              },
              exists,
              null
            );
          });
        } else {
          addWholeControllerChip();
        }
      });
    }
  } catch (err) {
    stageDiscoveryBox.classList.remove("hidden");
    stageDiscoveryBox.innerHTML = `<span>${escapeHtml(String(err))} — Starte OpenRGB und aktiviere dort den <strong>SDK Server</strong> (Port ${scanPort}).</span>`;
  } finally {
    stageScanOpenRgbBtn.disabled = false;
    stageScanOpenRgbBtn.textContent = "OpenRGB Scan";
  }
});

stageTestSweepBtn.addEventListener("click", () => {
  stageTestSweepBtn.blur();
  invoke?.("trigger_stage_sync_test", { mode: "sweep" });
});
stageTestDropBtn.addEventListener("click", () => {
  stageTestDropBtn.blur();
  invoke?.("trigger_stage_sync_test", { mode: "drop" });
});
stageTestBoomBtn.addEventListener("click", () => {
  stageTestBoomBtn.blur();
  invoke?.("trigger_stage_sync_test", { mode: "boom" });
});

// ---------------------------------------------------------------------------
// Multi-Monitor Live Wallpaper Controls
// ---------------------------------------------------------------------------

function syncWallpaperControlsFromConfig() {
  const pct = Math.round((wpConfig.brightness ?? 0.6) * 100);
  if (document.activeElement !== wpBrightSlider) {
    wpBrightSlider.value = String(pct);
    wpBrightVal.textContent = `${pct}%`;
  }
  if (document.activeElement !== wpFpsSlider) {
    wpFpsSlider.value = String(wpConfig.fps || 30);
    wpFpsVal.textContent = String(wpConfig.fps || 30);
  }
  wpOledToggle.checked = wpConfig.oledSafe !== false;
  wpSpanToggle.checked = Boolean(wpConfig.spanAllMonitors);
  wpBoomToggle.checked = Boolean(wpConfig.reactToBoom);
  wpFullscreenToggle.checked = Boolean(wpConfig.pauseOnFullscreen);
  wpStyleCards.forEach((card) => {
    card.classList.toggle("active", card.dataset.wpStyle === wpConfig.style);
  });
  wpMasterBtn.textContent = wpConfig.enabled ? "WALLPAPER STOPPEN" : "WALLPAPER STARTEN";
  wpMasterBtn.classList.toggle("btn-danger", wpConfig.enabled);
  wpMasterBtn.classList.toggle("btn-primary", !wpConfig.enabled);
}

function applyWallpaperTelemetry(ws) {
  const nowMs = performance.now();
  const canSyncToggle = nowMs >= wpConfigGuardUntil;
  const effEnabled = canSyncToggle ? Boolean(ws.enabled) : Boolean(wpConfig.enabled);
  if (canSyncToggle) {
    wpConfig.enabled = effEnabled;
  }

  const quickText = effEnabled
    ? ws.pausedFullscreen
      ? "WP: PAUSE"
      : ws.oledSleeping
      ? "WP: OLED"
      : "WP: AN"
    : "WP: AUS";
  if (quickText !== lastWpQuickText) {
    lastWpQuickText = quickText;
    quickWpBtn.classList.toggle("active", effEnabled);
    quickWpBtn.textContent = quickText;
  }

  if (viewStage.classList.contains("hidden")) {
    return;
  }

  if (effEnabled !== lastWpMasterEnabled) {
    lastWpMasterEnabled = effEnabled;
    wpMasterBtn.textContent = effEnabled ? "WALLPAPER STOPPEN" : "WALLPAPER STARTEN";
    wpMasterBtn.classList.toggle("btn-danger", effEnabled);
    wpMasterBtn.classList.toggle("btn-primary", !effEnabled);
  }

  const statusLabel = effEnabled
    ? ws.pausedFullscreen
      ? `Pausiert (Vollbild erkannt) • ${ws.backendMode || ""}`
      : ws.oledSleeping
      ? `OLED-Ruhe (#000000 bei Stille) • ${ws.backendMode || ""}`
      : ws.active
      ? `LIVE${wpConfig.oledSafe !== false ? " (OLED-Safe)" : ""} • ${ws.virtualWidth}×${ws.virtualHeight} • ${ws.backendMode || ""}`
      : "Starte Desktop-Ebene..."
    : `Inaktiv (${(ws.monitors || []).length} Monitor${(ws.monitors || []).length === 1 ? "" : "e"} bereit)`;
  if (statusLabel !== lastWpStatusText) {
    lastWpStatusText = statusLabel;
    wpStatusText.textContent = statusLabel;
  }

  const errStr = ws.error || "";
  if (errStr !== lastWpError) {
    lastWpError = errStr;
    if (errStr) {
      wpErrorBox.textContent = errStr;
      wpErrorBox.classList.remove("hidden");
    } else {
      wpErrorBox.classList.add("hidden");
    }
  }

  const mons = Array.isArray(ws.monitors) ? ws.monitors : [];
  const sig = mons
    .map((m) => `${m.name}:${m.width}x${m.height}:${m.uStart}-${m.uEnd}:${m.isPrimary}`)
    .join("|");
  if (sig !== lastWpMonitorsSig) {
    lastWpMonitorsSig = sig;
    wpMonitorBar.innerHTML = "";
    if (mons.length === 0) {
      wpMonitorBar.innerHTML = '<span class="hint">Keine Monitore erkannt</span>';
    } else {
      mons.forEach((m, i) => {
        const activeSlice = m.uEnd > m.uStart;
        const box = document.createElement("div");
        box.className = `wp-mon-box${activeSlice ? "" : " inactive"}`;
        const pctStart = Math.round(m.uStart * 100);
        const pctEnd = Math.round(m.uEnd * 100);
        const rangeText = activeSlice ? `Bühne ${pctStart}% → ${pctEnd}%` : "Nicht aktiv";
        box.innerHTML = `
          <span class="wp-mon-title">Monitor ${i + 1}${m.isPrimary ? " (Haupt)" : ""} &bull; ${m.width}×${m.height}</span>
          <span class="wp-mon-meta">${escapeHtml(rangeText)}</span>
        `;
        wpMonitorBar.appendChild(box);
      });
    }
  }
}

async function pushWallpaperConfig(persist = true) {
  if (!invoke) return;
  wpConfigGuardUntil = performance.now() + 350;
  try {
    await invoke("update_wallpaper_config", { config: { ...wpConfig }, persist });
    if (lastWpError) {
      lastWpError = "";
      wpErrorBox.classList.add("hidden");
    }
  } catch (err) {
    const msg = String(err);
    lastWpError = msg;
    wpErrorBox.textContent = msg;
    wpErrorBox.classList.remove("hidden");
  }
}

function scheduleWallpaperPersist() {
  if (wpPersistTimer) clearTimeout(wpPersistTimer);
  wpPersistTimer = setTimeout(() => {
    wpPersistTimer = null;
    pushWallpaperConfig(true);
  }, 180);
}

async function handleToggleWallpaper() {
  if (!invoke) return;
  wpConfigGuardUntil = performance.now() + 350;
  wpConfig.enabled = !wpConfig.enabled;
  lastWpMasterEnabled = wpConfig.enabled;
  lastWpQuickText = null;
  syncWallpaperControlsFromConfig();
  quickWpBtn.classList.toggle("active", wpConfig.enabled);
  quickWpBtn.textContent = wpConfig.enabled ? "WP: AN" : "WP: AUS";
  try {
    const updated = await invoke("toggle_wallpaper");
    if (updated) {
      wpConfig.enabled = Boolean(updated.enabled);
      lastWpMasterEnabled = wpConfig.enabled;
      syncWallpaperControlsFromConfig();
    }
    if (lastWpError) {
      lastWpError = "";
      wpErrorBox.classList.add("hidden");
    }
  } catch (err) {
    const msg = String(err);
    lastWpError = msg;
    wpErrorBox.textContent = msg;
    wpErrorBox.classList.remove("hidden");
  }
}

quickWpBtn.addEventListener("click", () => {
  quickWpBtn.blur();
  handleToggleWallpaper();
});
wpMasterBtn.addEventListener("click", () => {
  wpMasterBtn.blur();
  handleToggleWallpaper();
});
document.querySelectorAll(".wp-style-card").forEach((card) => {
  card.addEventListener("click", () => {
    card.blur();
    wpConfig.style = card.dataset.wpStyle;
    syncWallpaperControlsFromConfig();
    pushWallpaperConfig(true);
  });
});
wpBrightSlider.addEventListener("input", () => {
  const pct = Number(wpBrightSlider.value);
  wpBrightVal.textContent = `${pct}%`;
  wpConfig.brightness = pct / 100;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});
wpFpsSlider.addEventListener("input", () => {
  const fps = Number(wpFpsSlider.value);
  wpFpsVal.textContent = String(fps);
  wpConfig.fps = fps;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});
[wpOledToggle, wpSpanToggle, wpBoomToggle, wpFullscreenToggle].forEach((cb) => {
  cb.addEventListener("change", () => {
    cb.blur();
    wpConfig.oledSafe = wpOledToggle.checked;
    wpConfig.spanAllMonitors = wpSpanToggle.checked;
    wpConfig.reactToBoom = wpBoomToggle.checked;
    wpConfig.pauseOnFullscreen = wpFullscreenToggle.checked;
    pushWallpaperConfig(true);
  });
});

// ---------------------------------------------------------------------------
// First-Run Setup Modal (OpenRGB + PawnIO)
// ---------------------------------------------------------------------------

function setSetupStatus(msg, tone = "") {
  if (!setupStatusBox) return;
  if (!msg) {
    setupStatusBox.classList.add("hidden");
    setupStatusBox.textContent = "";
    setupStatusBox.className = "setup-status hidden";
    return;
  }
  setupStatusBox.textContent = msg;
  setupStatusBox.className = `setup-status${tone ? ` ${tone}` : ""}`;
}

function applySetupStatusToUI(st) {
  if (!st) return;
  setupOpenRgbBadge.textContent = st.openrgbInstalled ? "Installiert ✓" : "Optional";
  setupOpenRgbBadge.classList.toggle("installed", Boolean(st.openrgbInstalled));
  setupInstallOpenRgbBtn.textContent = st.openrgbInstalled
    ? "OpenRGB erneut prüfen / aktualisieren"
    : "OpenRGB installieren";

  setupPawnIoBadge.textContent = st.pawnioInstalled ? "Installiert ✓" : "Empfohlen für RAM";
  setupPawnIoBadge.classList.toggle("installed", Boolean(st.pawnioInstalled));
  setupInstallPawnIoBtn.textContent = st.pawnioInstalled
    ? "PawnIO erneut prüfen / aktualisieren"
    : "PawnIO installieren";

  if (!st.wingetAvailable) {
    setupInstallOpenRgbBtn.disabled = true;
    setupInstallPawnIoBtn.disabled = true;
    setSetupStatus(
      "Windows Package Manager (winget) nicht gefunden — nutze bitte die direkten Download-Links rechts.",
      ""
    );
  }
}

async function openSetupModal(forceRefresh = true) {
  if (!setupModal) return;
  setSetupStatus("");
  setupModal.classList.remove("hidden");
  if (forceRefresh && invoke) {
    try {
      const st = await invoke("get_setup_status");
      applySetupStatusToUI(st);
    } catch {
      // keep default badges
    }
  }
}

async function closeSetupModal(markCompleted = true) {
  if (!setupModal) return;
  setupModal.classList.add("hidden");
  if (markCompleted && invoke) {
    try {
      await invoke("complete_first_run_setup");
    } catch {
      // non-fatal
    }
  }
}

async function runCompanionInstall(appId, btn, label) {
  if (!invoke) return;
  btn.blur();
  btn.disabled = true;
  const orig = btn.textContent;
  btn.textContent = "Installiere...";
  setSetupStatus(
    `${label} wird über winget heruntergeladen & installiert (ggf. Windows-UAC-Abfrage bestätigen)...`,
    ""
  );
  try {
    const msg = await invoke("install_companion_app", { appId });
    setSetupStatus(msg, "ok");
    const st = await invoke("get_setup_status");
    applySetupStatusToUI(st);
  } catch (err) {
    setSetupStatus(String(err), "err");
    btn.textContent = orig;
  } finally {
    btn.disabled = false;
  }
}

setupInstallOpenRgbBtn?.addEventListener("click", () =>
  runCompanionInstall("openrgb", setupInstallOpenRgbBtn, "OpenRGB")
);
setupInstallPawnIoBtn?.addEventListener("click", () =>
  runCompanionInstall("pawnio", setupInstallPawnIoBtn, "PawnIO")
);
setupLinkOpenRgbBtn?.addEventListener("click", () => {
  setupLinkOpenRgbBtn.blur();
  invoke?.("open_companion_url", { key: "openrgb" }).catch((e) => setSetupStatus(String(e), "err"));
});
setupLinkPawnIoBtn?.addEventListener("click", () => {
  setupLinkPawnIoBtn.blur();
  invoke?.("open_companion_url", { key: "pawnio" }).catch((e) => setSetupStatus(String(e), "err"));
});
setupSkipBtn?.addEventListener("click", () => {
  setupSkipBtn.blur();
  closeSetupModal(true);
});
setupDoneBtn?.addEventListener("click", () => {
  setupDoneBtn.blur();
  closeSetupModal(true);
});
stageSetupModalBtn?.addEventListener("click", () => {
  stageSetupModalBtn.blur();
  openSetupModal(true);
});

async function init() {
  sceneBtns = Array.from(document.querySelectorAll(".scene-btn"));
  styleCards = Array.from(document.querySelectorAll(".style-card"));
  wpStyleCards = Array.from(document.querySelectorAll(".wp-style-card"));

  if (!invoke || !listen) {
    ensureZoneCells(10);
    return;
  }

  config = await invoke("get_config");
  autoConfig = await invoke("get_auto_config");
  wpConfig = (await invoke("get_wallpaper_config")) || wpConfig;
  palettes = await invoke("get_palettes");
  rolePresets = (await invoke("get_role_presets")) || {};
  timeline.setPalettes(palettes);
  syncWallpaperControlsFromConfig();

  autoSensSlider.value = String(Math.round((autoConfig.sensitivity || 1) * 100));
  autoSensVal.textContent = `${Math.round((autoConfig.sensitivity || 1) * 100)}%`;
  autoColorToggle.checked = Boolean(autoConfig.autoColorShift);
  autoSmoothToggle.checked = autoConfig.adaptiveSmooth !== false;
  autoStrobeToggle.checked = Boolean(autoConfig.strobeOnDrops);

  ipInput.value = config.ip;
  dimmerSlider.value = String(Math.round(config.masterDimmer * 100));
  dimmerVal.textContent = `${Math.round(config.masterDimmer * 100)}%`;
  zoneSlider.value = String(config.zoneCount);
  zoneVal.textContent = String(config.zoneCount);
  fpsSlider.value = String(config.targetFps);
  fpsVal.textContent = `${config.targetFps} FPS`;
  gapSlider.value = String(config.minPacketGapMs);
  gapVal.textContent = `${config.minPacketGapMs} ms`;
  strobeSlider.value = String(Math.round(config.strobeHz));
  strobeVal.textContent = `${Math.round(config.strobeHz)} Hz`;
  blendToggle.checked = Boolean(config.blendSegments);

  ensureZoneCells(config.zoneCount);
  renderPalettes(0);

  await refreshStageDevices();
  await refreshShowList();
  activeShow = await invoke("get_active_show");
  syncActiveShowUI(true);

  const initialFrame = await invoke("get_telemetry");
  if (initialFrame) applyFrame(initialFrame);

  await listen("console://frame", (event) => applyFrame(event.payload));
  await listen("console://show-updated", (event) => {
    const incoming = event.payload;
    const switchedShow = activeShow?.id !== incoming?.id;
    activeShow = incoming;
    syncActiveShowUI(switchedShow);
  });

  // Tauri v2 native drag & drop for MP3/FLAC/WAV files
  await listen("tauri://drag-enter", () => dropOverlay.classList.remove("hidden"));
  await listen("tauri://drag-leave", () => dropOverlay.classList.add("hidden"));
  await listen("tauri://drag-drop", async (event) => {
    dropOverlay.classList.add("hidden");
    const paths = event.payload?.paths || [];
    const audioPath = paths.find((p) => /\.(mp3|flac|wav|ogg|m4a)$/i.test(p));
    if (audioPath) {
      await handleAudioImport(audioPath);
    } else if (paths.length > 0) {
      setStatusMsg("Bitte eine MP3, FLAC, WAV, OGG oder M4A Datei ablegen.", true);
    }
  });

  // Show first-run OpenRGB & PawnIO companion setup popup automatically on first launch
  try {
    const setupStatus = await invoke("get_setup_status");
    if (setupStatus && !setupStatus.completed) {
      applySetupStatusToUI(setupStatus);
      setupModal?.classList.remove("hidden");
    }
  } catch {
    // non-fatal
  }
}

init();
