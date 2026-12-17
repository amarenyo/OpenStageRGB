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
  vibeOverride: "auto",
  smoothThreshold: 0.62,
  raveMinBpm: 142.0,
  raveBias: 1.0,
  subDominanceMin: 0.65,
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
  quality: "auto",
  usePhysicalLayout: true,
  monitorLayouts: {},
  albumArtSize: 0.42,
  albumBlurIntensity: 0.68,
  albumBeatReact: 0.75,
  albumUseCoverColors: true,
  albumFallbackStyle: "concert-stage",
  albumSpinSpeed: 0.35,
};
let wpConfigGuardUntil = 0;
let wpPersistTimer = null;
let wpStyleCards = [];
let lastWpQuickText = null;
let lastWpMasterEnabled = null;
let lastWpStatusText = null;
let lastWpError = null;
let lastWpMonitorsSig = "";
let latestWpMonitors = [];
let selectedWpMonitor = null;
let lastArtStatusKey = "";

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
const appShell = document.getElementById("appShell");
const setupModal = document.getElementById("setupModal");
const setupCloseBtn = document.getElementById("setupCloseBtn");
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
const confirmModal = document.getElementById("confirmModal");
const confirmModalTitle = document.getElementById("confirmModalTitle");
const confirmModalMessage = document.getElementById("confirmModalMessage");
const confirmCancelBtn = document.getElementById("confirmCancelBtn");
const confirmOkBtn = document.getElementById("confirmOkBtn");
const globalBanner = document.getElementById("globalBanner");
const dropOverlay = document.getElementById("dropOverlay");
const statusPill = document.getElementById("statusPill");
const statusDot = document.getElementById("statusDot");
const statusBadge = document.getElementById("statusBadge");
const ipInput = document.getElementById("ipInput");
const ipGroup = ipInput?.closest(".ip-group");
const scanBtn = document.getElementById("scanBtn");
const connectBtn = document.getElementById("connectBtn");
const discoveredBar = document.getElementById("discoveredBar");
const stripVisualizer = document.getElementById("stripVisualizer");

const tabSwitcher = document.querySelector(".tab-switcher");
const tabLive = document.getElementById("tabLive");
const tabAuto = document.getElementById("tabAuto");
const tabTimeline = document.getElementById("tabTimeline");
const tabStage = document.getElementById("tabStage");
const tabWallpaper = document.getElementById("tabWallpaper");
const viewLive = document.getElementById("viewLive");
const viewAuto = document.getElementById("viewAuto");
const viewTimeline = document.getElementById("viewTimeline");
const viewStage = document.getElementById("viewStage");
const viewWallpaper = document.getElementById("viewWallpaper");
const quickWpBtn = document.getElementById("quickWpBtn");
const quickAutoBtn = document.getElementById("quickAutoBtn");

// Multi-Monitor Live Wallpaper & Physical Monitor Editor DOM
const wpStatusText = document.getElementById("wpStatusText");
const wpMonitorBar = document.getElementById("wpMonitorBar");
const wpMasterBtn = document.getElementById("wpMasterBtn");
const wpBrightSlider = document.getElementById("wpBrightSlider");
const wpBrightVal = document.getElementById("wpBrightVal");
const wpFpsSlider = document.getElementById("wpFpsSlider");
const wpFpsVal = document.getElementById("wpFpsVal");
const wpQualitySelect = document.getElementById("wpQualitySelect");
const wpSpanToggle = document.getElementById("wpSpanToggle");
const wpPhysicalToggle = document.getElementById("wpPhysicalToggle");
const wpBoomToggle = document.getElementById("wpBoomToggle");
const wpFullscreenToggle = document.getElementById("wpFullscreenToggle");
const wpOledToggle = document.getElementById("wpOledToggle");
const wpErrorBox = document.getElementById("wpErrorBox");
const wpArtSizeSlider = document.getElementById("wpArtSizeSlider");
const wpArtSizeVal = document.getElementById("wpArtSizeVal");
const wpArtBlurSlider = document.getElementById("wpArtBlurSlider");
const wpArtBlurVal = document.getElementById("wpArtBlurVal");
const wpArtReactSlider = document.getElementById("wpArtReactSlider");
const wpArtReactVal = document.getElementById("wpArtReactVal");
const wpArtSpinSlider = document.getElementById("wpArtSpinSlider");
const wpArtSpinVal = document.getElementById("wpArtSpinVal");
const wpArtColorsToggle = document.getElementById("wpArtColorsToggle");
const wpArtFallbackSelect = document.getElementById("wpArtFallbackSelect");
const monitorEditorCanvasEl = document.getElementById("monitorEditorCanvas");
const wpAutoArrangeBtn = document.getElementById("wpAutoArrangeBtn");
const wpResetLayoutBtn = document.getElementById("wpResetLayoutBtn");

// Album Artwork Preview Card DOM
const wpArtCard = document.querySelector(".wp-art-card");
const wpArtRefreshBtn = document.getElementById("wpArtRefreshBtn");
const wpArtPreview = document.getElementById("wpArtPreview");
const wpArtPlaceholder = document.getElementById("wpArtPlaceholder");
const wpArtPlaceholderText = document.getElementById("wpArtPlaceholderText");
const wpArtTitle = document.getElementById("wpArtTitle");
const wpArtArtist = document.getElementById("wpArtArtist");
const wpArtSourceBadge = document.getElementById("wpArtSourceBadge");
const wpArtResBadge = document.getElementById("wpArtResBadge");
const wpArtSwatches = document.getElementById("wpArtSwatches");
const wpArtError = document.getElementById("wpArtError");

// Selected Monitor Physical Inspector DOM
const wpMonSelect = document.getElementById("wpMonSelect");
const wpMonEdidBadge = document.getElementById("wpMonEdidBadge");
const wpMonDetailsHint = document.getElementById("wpMonDetailsHint");
const wpMonEnabledToggle = document.getElementById("wpMonEnabledToggle");
const wpMonArtToggle = document.getElementById("wpMonArtToggle");
const wpMonDiagInput = document.getElementById("wpMonDiagInput");
const wpMonDiagResetBtn = document.getElementById("wpMonDiagResetBtn");
const wpMonDiagError = document.getElementById("wpMonDiagError");
const wpMonPosX = document.getElementById("wpMonPosX");
const wpMonPosY = document.getElementById("wpMonPosY");
const wpMonPosError = document.getElementById("wpMonPosError");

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
const calibResetBtn = document.getElementById("calibResetBtn");
const diagSubMid = document.getElementById("diagSubMid");
const diagDeepKick = document.getElementById("diagDeepKick");
const diagRegularity = document.getElementById("diagRegularity");
const diagSmoothPct = document.getElementById("diagSmoothPct");
const diagRavePct = document.getElementById("diagRavePct");
const autoVibeOverride = document.getElementById("autoVibeOverride");
const calibSubDomSlider = document.getElementById("calibSubDomSlider");
const calibSubDomVal = document.getElementById("calibSubDomVal");
const calibRaveBpmSlider = document.getElementById("calibRaveBpmSlider");
const calibRaveBpmVal = document.getElementById("calibRaveBpmVal");
const calibRaveBiasSlider = document.getElementById("calibRaveBiasSlider");
const calibRaveBiasVal = document.getElementById("calibRaveBiasVal");
const calibSmoothThreshSlider = document.getElementById("calibSmoothThreshSlider");
const calibSmoothThreshVal = document.getElementById("calibSmoothThreshVal");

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
let bannerTimer = null;
let lastAsyncErrorAt = 0;
let activeModal = null;
let modalReturnFocus = null;
let modalOnRequestClose = null;
let isSetupInstalling = false;
const deIntFormatter = new Intl.NumberFormat("de-DE");
const ledStateCache = new Map();

function setStatusMsg(msg, isError = false) {
  studioStatus.textContent = msg;
  studioStatus.classList.toggle("is-error", Boolean(isError));
  if (statusTimer) clearTimeout(statusTimer);
  statusTimer = setTimeout(() => {
    studioStatus.textContent = "";
    studioStatus.classList.remove("is-error");
  }, 4500);
}

function clearGlobalBanner() {
  if (bannerTimer) {
    clearTimeout(bannerTimer);
    bannerTimer = null;
  }
  if (!globalBanner) return;
  globalBanner.classList.add("hidden");
  globalBanner.className = "global-banner hidden";
  globalBanner.innerHTML = "";
}

function showGlobalBanner(message, { tone = "error", retryLabel = "", onRetry = null, autoHideMs = 0 } = {}) {
  if (!globalBanner) return;
  if (bannerTimer) {
    clearTimeout(bannerTimer);
    bannerTimer = null;
  }
  globalBanner.innerHTML = "";
  globalBanner.className = `global-banner tone-${tone}`;

  const msgSpan = document.createElement("span");
  msgSpan.className = "global-banner-msg";
  msgSpan.textContent = message;
  globalBanner.appendChild(msgSpan);

  const actions = document.createElement("div");
  actions.className = "global-banner-actions";
  if (typeof onRetry === "function" && retryLabel) {
    const retryBtn = document.createElement("button");
    retryBtn.type = "button";
    retryBtn.className = "btn btn-secondary btn-xs";
    retryBtn.textContent = retryLabel;
    retryBtn.addEventListener("click", () => {
      clearGlobalBanner();
      onRetry();
    });
    actions.appendChild(retryBtn);
  }
  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "btn btn-secondary btn-xs";
  closeBtn.setAttribute("aria-label", "Meldung schließen");
  closeBtn.textContent = "Schließen";
  closeBtn.addEventListener("click", clearGlobalBanner);
  actions.appendChild(closeBtn);
  globalBanner.appendChild(actions);

  if (autoHideMs > 0) {
    bannerTimer = setTimeout(clearGlobalBanner, autoHideMs);
  }
}

function reportAsyncError(prefix, err) {
  const now = performance.now();
  if (now - lastAsyncErrorAt < 1200) return;
  lastAsyncErrorAt = now;
  const msg = err ? `${prefix}: ${String(err)}` : prefix;
  showGlobalBanner(msg, { tone: "error", autoHideMs: 6000 });
}

async function withButtonBusy(btn, busyText, fn) {
  if (!btn) return await fn();
  if (btn.dataset.busy === "1") return undefined;
  const origText = btn.textContent;
  const wasDisabled = btn.disabled;
  btn.dataset.busy = "1";
  btn.disabled = true;
  btn.setAttribute("aria-busy", "true");
  btn.classList.add("is-busy");
  if (busyText) btn.textContent = busyText;
  try {
    return await fn();
  } finally {
    delete btn.dataset.busy;
    btn.removeAttribute("aria-busy");
    btn.classList.remove("is-busy");
    if (busyText && btn.textContent === busyText) {
      btn.textContent = origText;
    }
    btn.disabled = wasDisabled;
  }
}

function renderSkeletonList(container, rows = 3) {
  if (!container) return;
  container.innerHTML = "";
  const wrap = document.createElement("div");
  wrap.className = "skeleton-list";
  wrap.setAttribute("aria-busy", "true");
  wrap.setAttribute("aria-label", "Lade Daten...");
  for (let i = 0; i < rows; i++) {
    const row = document.createElement("div");
    row.className = "skeleton-row";
    wrap.appendChild(row);
  }
  container.appendChild(wrap);
}

function isValidHost(value) {
  const trimmed = String(value ?? "").trim();
  if (!trimmed || /\s/.test(trimmed) || trimmed.length > 253) return false;
  if (/^\d+\.\d+\.\d+\.\d+$/.test(trimmed)) {
    const octets = trimmed.split(".");
    return octets.length === 4 && octets.every((o) => {
      const n = Number(o);
      return Number.isInteger(n) && n >= 0 && n <= 255;
    });
  }
  return /^[a-zA-Z0-9.-]+$/.test(trimmed) && !trimmed.startsWith("-") && !trimmed.endsWith("-");
}

function setFieldError(inputEl, message) {
  if (!inputEl) return;
  const errEl = document.getElementById(`${inputEl.id}Error`);
  if (message) {
    inputEl.setAttribute("aria-invalid", "true");
    if (errEl) {
      errEl.textContent = message;
      errEl.classList.remove("hidden");
    }
  } else {
    inputEl.removeAttribute("aria-invalid");
    if (errEl) {
      errEl.textContent = "";
      errEl.classList.add("hidden");
    }
  }
}

function clearInspectorValidation() {
  [
    devName,
    devHost,
    devPort,
    devZones,
    devDelay,
    devFps,
    devGap,
    devOpenRgbIdx,
    devOpenRgbZoneIdx,
    devArtUniverse,
    devArtChannel,
  ].forEach((el) => setFieldError(el, ""));
}

function getFocusableElements(container) {
  if (!container) return [];
  return Array.from(
    container.querySelectorAll(
      'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    )
  ).filter((el) => el.offsetParent !== null);
}

function openModal(modalEl, triggerEl = null, onRequestClose = null) {
  if (!modalEl) return;
  modalReturnFocus = triggerEl || document.activeElement;
  modalOnRequestClose = onRequestClose;
  activeModal = modalEl;
  modalEl.classList.remove("hidden");
  if (appShell) {
    appShell.inert = true;
    appShell.setAttribute("aria-hidden", "true");
  }
  requestAnimationFrame(() => {
    const focusables = getFocusableElements(modalEl);
    (focusables[0] || modalEl).focus();
  });
}

function closeModal(modalEl = activeModal) {
  if (!modalEl) return;
  modalEl.classList.add("hidden");
  if (appShell) {
    appShell.inert = false;
    appShell.removeAttribute("aria-hidden");
  }
  const returnTarget = modalReturnFocus;
  activeModal = null;
  modalReturnFocus = null;
  modalOnRequestClose = null;
  if (returnTarget && typeof returnTarget.focus === "function" && document.contains(returnTarget)) {
    returnTarget.focus();
  }
}

function handleModalKeyDown(e) {
  if (!activeModal) return false;
  if (e.code === "Escape") {
    e.preventDefault();
    if (activeModal === setupModal && isSetupInstalling) return true;
    if (modalOnRequestClose) {
      modalOnRequestClose();
    } else {
      closeModal(activeModal);
    }
    return true;
  }
  if (e.code === "Tab") {
    const focusables = getFocusableElements(activeModal);
    if (focusables.length === 0) {
      e.preventDefault();
      return true;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (e.shiftKey && (document.activeElement === first || !activeModal.contains(document.activeElement))) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && (document.activeElement === last || !activeModal.contains(document.activeElement))) {
      e.preventDefault();
      first.focus();
    }
    return true;
  }
  return false;
}

function confirmAction({
  title = "Aktion bestätigen",
  message = "Möchtest du fortfahren?",
  confirmLabel = "Löschen",
  triggerEl = null,
}) {
  if (!confirmModal || !confirmOkBtn || !confirmCancelBtn) {
    return Promise.resolve(true);
  }
  confirmModalTitle.textContent = title;
  confirmModalMessage.textContent = message;
  confirmOkBtn.textContent = confirmLabel;

  return new Promise((resolve) => {
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      confirmOkBtn.removeEventListener("click", onOk);
      confirmCancelBtn.removeEventListener("click", onCancel);
      confirmModal.removeEventListener("click", onBackdrop);
      closeModal(confirmModal);
      resolve(result);
    };
    const onOk = () => finish(true);
    const onCancel = () => finish(false);
    const onBackdrop = (ev) => {
      if (ev.target === confirmModal) finish(false);
    };
    confirmOkBtn.addEventListener("click", onOk);
    confirmCancelBtn.addEventListener("click", onCancel);
    confirmModal.addEventListener("click", onBackdrop);
    openModal(confirmModal, triggerEl, () => finish(false));
  });
}

setupModal?.addEventListener("click", (e) => {
  if (e.target === setupModal && !isSetupInstalling) {
    closeSetupModal(true);
  }
});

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
    invoke?.("transport_seek", { positionMs: ms }).catch((err) =>
      setStatusMsg(`Spulen fehlgeschlagen: ${String(err)}`, true)
    );
  },
  onLoopChange: (enabled, startMs, endMs) => {
    invoke?.("set_loop_region", { enabled, startMs, endMs }).catch((err) =>
      setStatusMsg(`Loop konnte nicht gesetzt werden: ${String(err)}`, true)
    );
  },
  onSelect: (sel) => {
    selectedClip = sel;
    renderClipInspector(true);
  },
  onSceneEdited: async (clip) => {
    if (!invoke) return;
    try {
      activeShow = await invoke("upsert_scene_clip", { clip });
      timeline.setShow(activeShow);
      renderClipInspector(false);
    } catch (err) {
      setStatusMsg(`Szene konnte nicht aktualisiert werden: ${String(err)}`, true);
    }
  },
  onCueEdited: async (event) => {
    if (!invoke) return;
    try {
      activeShow = await invoke("upsert_cue_event", { event });
      timeline.setShow(activeShow);
      renderClipInspector(false);
    } catch (err) {
      setStatusMsg(`Cue konnte nicht aktualisiert werden: ${String(err)}`, true);
    }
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
    try {
      activeShow = await invoke("upsert_scene_clip", { clip });
      timeline.setShow(activeShow);
      setStatusMsg("Szene hinzugefügt");
    } catch (err) {
      setStatusMsg(`Szene konnte nicht angelegt werden: ${String(err)}`, true);
    }
  },
  onCreateCueAt: async (ms) => {
    if (!invoke || !activeShow) return;
    const event = {
      id: "",
      cue: "drop",
      startMs: ms,
      endMs: ms,
    };
    try {
      activeShow = await invoke("upsert_cue_event", { event });
      timeline.setShow(activeShow);
      setStatusMsg("Drop-Cue hinzugefügt");
    } catch (err) {
      setStatusMsg(`Drop-Cue konnte nicht angelegt werden: ${String(err)}`, true);
    }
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

const TAB_ORDER = ["live", "auto", "timeline", "stage", "wallpaper"];
const TAB_ELEMENTS = {
  live: tabLive,
  auto: tabAuto,
  timeline: tabTimeline,
  stage: tabStage,
  wallpaper: tabWallpaper,
};
const VIEW_ELEMENTS = {
  live: viewLive,
  auto: viewAuto,
  timeline: viewTimeline,
  stage: viewStage,
  wallpaper: viewWallpaper,
};

function switchTab(tab, moveFocus = false) {
  TAB_ORDER.forEach((key) => {
    const isSel = key === tab;
    const tabBtn = TAB_ELEMENTS[key];
    const viewEl = VIEW_ELEMENTS[key];
    if (tabBtn) {
      tabBtn.classList.toggle("active", isSel);
      tabBtn.setAttribute("aria-selected", String(isSel));
      tabBtn.setAttribute("tabindex", isSel ? "0" : "-1");
      if (isSel && moveFocus) {
        tabBtn.focus();
      }
    }
    if (viewEl) {
      viewEl.classList.toggle("hidden", !isSel);
    }
  });
  if (tab === "timeline") {
    requestAnimationFrame(() => timeline.resize());
  } else if (tab === "stage") {
    refreshStageDevices()
      .then(() => requestAnimationFrame(() => stageCanvas.resize()))
      .catch((err) => reportAsyncError("Bühnen-Geräte konnten nicht geladen werden", err));
  } else if (tab === "wallpaper") {
    requestAnimationFrame(() => monitorEditor?.resize());
    if (invoke) {
      invoke("get_wallpaper_status")
        .then((ws) => ws && applyWallpaperTelemetry(ws, true))
        .catch((err) => wpErrorMsgFallback(String(err)));
      invoke("get_artwork_status")
        .then((art) => art && applyArtworkStatus(art))
        .catch((err) => wpErrorMsgFallback(String(err)));
    }
  }
}

tabSwitcher?.addEventListener("keydown", (e) => {
  const idx = TAB_ORDER.findIndex((key) => TAB_ELEMENTS[key] === document.activeElement);
  if (idx === -1) return;
  let nextIdx = null;
  if (e.key === "ArrowRight") nextIdx = (idx + 1) % TAB_ORDER.length;
  else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + TAB_ORDER.length) % TAB_ORDER.length;
  else if (e.key === "Home") nextIdx = 0;
  else if (e.key === "End") nextIdx = TAB_ORDER.length - 1;
  if (nextIdx !== null) {
    e.preventDefault();
    switchTab(TAB_ORDER[nextIdx], true);
  }
});

tabLive.addEventListener("click", () => switchTab("live"));
tabAuto.addEventListener("click", () => switchTab("auto"));
tabTimeline.addEventListener("click", () => switchTab("timeline"));
tabStage.addEventListener("click", () => switchTab("stage"));
tabWallpaper?.addEventListener("click", () => switchTab("wallpaper"));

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
    const isSel = idx === activeIndex;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `palette-chip${isSel ? " active" : ""}`;
    btn.setAttribute("aria-pressed", String(isSel));
    const c1 = `rgb(${p.primary.r}, ${p.primary.g}, ${p.primary.b})`;
    const c2 = `rgb(${p.secondary.r}, ${p.secondary.g}, ${p.secondary.b})`;
    btn.innerHTML = `<span class="swatch" style="background: linear-gradient(135deg, ${c1}, ${c2});"></span>${escapeHtml(p.name)}`;
    btn.addEventListener("click", () => {
      invoke?.("set_palette", { index: idx }).catch((err) =>
        reportAsyncError("Farbpalette konnte nicht gewechselt werden", err)
      );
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
  if (statusPill) statusPill.classList.toggle("is-live", isConnected);
  if (statusBadge) statusBadge.textContent = isConnected ? "LIVE" : "OFFLINE";
  connectBtn.classList.toggle("connected", isConnected);
  if (connectBtn.dataset.busy !== "1") {
    connectBtn.textContent = isConnected ? "Trennen" : "Verbinden";
  }
}

function renderShowList() {
  showListEl.innerHTML = "";
  if (shows.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.innerHTML = `
      <div class="empty-state-title">Keine Shows vorhanden</div>
      <p class="empty-state-desc">Ziehe eine MP3, FLAC oder WAV direkt ins Fenster — oder lege den aktuellen YT-Music-Track als Show an.</p>
      <button type="button" class="btn btn-primary btn-sm" id="emptyImportShowBtn">+ MP3 / FLAC importieren</button>
    `;
    empty.querySelector("#emptyImportShowBtn")?.addEventListener("click", () => {
      importAudioBtn?.click();
    });
    showListEl.appendChild(empty);
    return;
  }

  shows.forEach((s) => {
    const isSel = activeShow?.id === s.id;
    const row = document.createElement("div");
    row.className = `show-item${isSel ? " active" : ""}`;
    const artist = s.artist ? `${s.artist} — ` : "";
    const fullTitle = `${artist}${s.title}`;
    const audioBadge = s.hasAudio ? "Audio" : "YT";
    row.innerHTML = `
      <button type="button" class="show-item-select" aria-pressed="${isSel}">
        <span class="show-item-info">
          <span class="show-item-title">${escapeHtml(fullTitle)}</span>
          <span class="show-item-sub">${formatClock(s.durationMs)} &bull; ${audioBadge} &bull; ${s.sceneCount} Sz &bull; ${s.cueCount} Cues</span>
        </span>
      </button>
      <button type="button" class="show-del-btn" aria-label="Show ${escapeHtml(fullTitle)} löschen" title="Show löschen">&times;</button>
    `;
    row.querySelector(".show-item-select").addEventListener("click", async () => {
      try {
        activeShow = await invoke("load_show", { id: s.id });
        syncActiveShowUI(true);
      } catch (err) {
        setStatusMsg(`Show konnte nicht geladen werden: ${String(err)}`, true);
      }
    });
    const delBtn = row.querySelector(".show-del-btn");
    delBtn.addEventListener("click", async () => {
      const confirmed = await confirmAction({
        title: "Show wirklich löschen?",
        message: `Möchtest du die Show „${fullTitle}“ mit ${s.sceneCount} Szenen und ${s.cueCount} Cues unwiderruflich entfernen?`,
        confirmLabel: "Show löschen",
        triggerEl: delBtn,
      });
      if (!confirmed) return;
      try {
        await invoke("delete_show", { id: s.id });
        if (activeShow?.id === s.id) {
          activeShow = null;
          selectedClip = null;
          syncActiveShowUI(true);
        }
        await refreshShowList();
        setStatusMsg("Show gelöscht.");
      } catch (err) {
        setStatusMsg(`Show konnte nicht gelöscht werden: ${String(err)}`, true);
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
        <label for="inspScene">Effekt</label>
        <select id="inspScene" class="select-sm">
          ${ALL_SCENES.map((sc) => `<option value="${sc}"${sc === clip.scene ? " selected" : ""}>${sc}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label for="inspPalette">Palette</label>
        <select id="inspPalette" class="select-sm">
          ${palettes.map((p, idx) => `<option value="${idx}"${idx === clip.paletteIndex ? " selected" : ""}>${escapeHtml(p.name)}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label for="inspDimmer">Dimmer</label>
        <input id="inspDimmer" class="inspector-slider" type="range" min="0" max="100" value="${Math.round((clip.dimmer ?? 1) * 100)}" />
      </div>
      <div class="inspector-field">
        <label for="inspRole">Ziel</label>
        <select id="inspRole" class="select-sm">
          ${ROLE_OPTIONS.map((r) => `<option value="${r.value}"${(clip.targetRole || "") === r.value ? " selected" : ""}>${r.label}</option>`).join("")}
        </select>
      </div>
      <span id="inspTime" class="hint">${formatClock(clip.startMs)} &rarr; ${formatClock(clip.endMs)}</span>
      <button id="inspDelete" type="button" class="btn btn-danger btn-xs">Löschen</button>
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
      try {
        activeShow = await invoke("upsert_scene_clip", { clip: updated });
        timeline.setShow(activeShow);
      } catch (err) {
        setStatusMsg(`Szene konnte nicht gespeichert werden: ${String(err)}`, true);
      }
    };

    document.getElementById("inspScene").addEventListener("change", commit);
    document.getElementById("inspPalette").addEventListener("change", commit);
    document.getElementById("inspRole").addEventListener("change", commit);
    document.getElementById("inspDimmer").addEventListener("input", commit);
    const inspDelBtn = document.getElementById("inspDelete");
    inspDelBtn.addEventListener("click", async () => {
      const ok = await confirmAction({
        title: "Szenen-Clip löschen?",
        message: `Szene „${clip.scene}“ (${formatClock(clip.startMs)} → ${formatClock(clip.endMs)}) entfernen?`,
        confirmLabel: "Löschen",
        triggerEl: inspDelBtn,
      });
      if (!ok) return;
      try {
        activeShow = await invoke("delete_scene_clip", { clipId: clip.id });
        selectedClip = null;
        syncActiveShowUI(true);
      } catch (err) {
        setStatusMsg(`Szenen-Clip konnte nicht gelöscht werden: ${String(err)}`, true);
      }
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
        <label for="inspCue">Typ</label>
        <select id="inspCue" class="select-sm">
          ${ALL_CUES.map((c) => `<option value="${c}"${c === ev.cue ? " selected" : ""}>${c}</option>`).join("")}
        </select>
      </div>
      <div class="inspector-field">
        <label for="inspCueRole">Ziel</label>
        <select id="inspCueRole" class="select-sm">
          ${ROLE_OPTIONS.map((r) => `<option value="${r.value}"${(ev.targetRole || "") === r.value ? " selected" : ""}>${r.label}</option>`).join("")}
        </select>
      </div>
      <span id="inspTime" class="hint">${formatClock(ev.startMs)} &rarr; ${formatClock(ev.endMs)} (${ev.endMs - ev.startMs} ms)</span>
      <button id="inspDelete" type="button" class="btn btn-danger btn-xs">Löschen</button>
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
      try {
        activeShow = await invoke("upsert_cue_event", { event: updated });
        timeline.setShow(activeShow);
        renderClipInspector(false);
      } catch (err) {
        setStatusMsg(`Cue konnte nicht gespeichert werden: ${String(err)}`, true);
      }
    };

    document.getElementById("inspCue").addEventListener("change", commitCue);
    document.getElementById("inspCueRole").addEventListener("change", commitCue);

    const inspCueDelBtn = document.getElementById("inspDelete");
    inspCueDelBtn.addEventListener("click", async () => {
      const ok = await confirmAction({
        title: "Cue-Clip löschen?",
        message: `Cue „${ev.cue}“ (${formatClock(ev.startMs)}) entfernen?`,
        confirmLabel: "Löschen",
        triggerEl: inspCueDelBtn,
      });
      if (!ok) return;
      try {
        activeShow = await invoke("delete_cue_event", { cueId: ev.id });
        selectedClip = null;
        syncActiveShowUI(true);
      } catch (err) {
        setStatusMsg(`Cue konnte nicht gelöscht werden: ${String(err)}`, true);
      }
    });
  }
}

function setLedVisual(el, lit, boom = false) {
  if (!el) return;
  const label = boom ? "BOOM" : lit ? "HIT" : "IDLE";
  if (ledStateCache.get(el) === label) return;
  ledStateCache.set(el, label);
  el.classList.toggle("lit", lit);
  if (el === ledDrop) el.classList.toggle("boom-lit", boom);
  const badge = el.querySelector(".led-state");
  if (badge) badge.textContent = label;
}

function applyFrame(frame) {
  updateConnectionUI(frame.connected);
  statPps.textContent = frame.actualPps.toFixed(1);
  statBw.textContent = frame.bandwidthKbps.toFixed(2);
  statBytes.textContent = deIntFormatter.format(frame.lastPacketBytes || 0);
  statRender.textContent = deIntFormatter.format(frame.renderUs || 0);
  statSkipped.textContent = deIntFormatter.format(frame.skippedDuplicates || 0);

  blackoutPad.classList.toggle("latched", frame.blackoutLatched);
  blackoutPad.setAttribute("aria-pressed", String(Boolean(frame.blackoutLatched)));

  if (frame.activeScene !== lastRenderedScene) {
    lastRenderedScene = frame.activeScene;
    sceneBtns.forEach((btn) => {
      const active = btn.dataset.scene === frame.activeScene;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", String(active));
    });
  }
  if (frame.paletteIndex !== lastRenderedPaletteIdx) {
    lastRenderedPaletteIdx = frame.paletteIndex;
    paletteList.querySelectorAll(".palette-chip").forEach((chip, idx) => {
      const active = idx === frame.paletteIndex;
      chip.classList.toggle("active", active);
      chip.setAttribute("aria-pressed", String(active));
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
      brightness > 15 ? `0 0 12px rgba(${r}, ${g}, ${b}, 0.6)` : "none";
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
    recBtn.setAttribute("aria-pressed", String(Boolean(pb.recording)));
    loopBtn.classList.toggle("active", pb.loopEnabled);
    loopBtn.setAttribute("aria-pressed", String(Boolean(pb.loopEnabled)));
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

function syncAutoCalibrationInputs() {
  const subPct = Math.round((autoConfig.subDominanceMin ?? 0.65) * 100);
  if (calibSubDomSlider && document.activeElement !== calibSubDomSlider) {
    calibSubDomSlider.value = String(subPct);
    calibSubDomVal.textContent = (subPct / 100).toFixed(2);
  }
  const bpmVal = Math.round(autoConfig.raveMinBpm ?? 142);
  if (calibRaveBpmSlider && document.activeElement !== calibRaveBpmSlider) {
    calibRaveBpmSlider.value = String(bpmVal);
    calibRaveBpmVal.textContent = `${bpmVal} BPM`;
  }
  const biasPct = Math.round((autoConfig.raveBias ?? 1.0) * 100);
  if (calibRaveBiasSlider && document.activeElement !== calibRaveBiasSlider) {
    calibRaveBiasSlider.value = String(biasPct);
    calibRaveBiasVal.textContent = `${biasPct}%`;
  }
  const smoothPct = Math.round((autoConfig.smoothThreshold ?? 0.62) * 100);
  if (calibSmoothThreshSlider && document.activeElement !== calibSmoothThreshSlider) {
    calibSmoothThreshSlider.value = String(smoothPct);
    calibSmoothThreshVal.textContent = `${smoothPct}%`;
  }
  if (autoVibeOverride && document.activeElement !== autoVibeOverride) {
    autoVibeOverride.value = autoConfig.vibeOverride || "auto";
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
    autoConfig.vibeOverride = a.vibeOverride || "auto";
    autoConfig.smoothThreshold = a.smoothThreshold ?? 0.62;
    autoConfig.raveMinBpm = a.raveMinBpm ?? 142.0;
    autoConfig.raveBias = a.raveBias ?? 1.0;
    autoConfig.subDominanceMin = a.subDominanceMin ?? 0.65;

    if (document.activeElement !== autoSensSlider) {
      const pct = Math.round((a.sensitivity || 1) * 100);
      autoSensSlider.value = String(pct);
      autoSensVal.textContent = `${pct}%`;
    }
    autoColorToggle.checked = Boolean(a.autoColorShift);
    autoSmoothToggle.checked = a.adaptiveSmooth !== false;
    autoStrobeToggle.checked = Boolean(a.strobeOnDrops);
    syncAutoCalibrationInputs();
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
    quickAutoBtn.setAttribute("aria-pressed", String(Boolean(a.enabled)));
    quickAutoBtn.textContent = quickText;
  }

  // Skip heavy Auto-Show HUD DOM updates while the Auto-Show tab is hidden
  if (viewAuto.classList.contains("hidden")) {
    return;
  }

  autoMasterBtn.classList.toggle("active", a.enabled);
  autoMasterBtn.setAttribute("aria-pressed", String(Boolean(a.enabled)));
  autoMasterBtn.textContent = a.enabled ? "AUTO-MODUS STOPPEN (M)" : "AUTO-MODUS STARTEN (M)";

  styleCards.forEach((card) => {
    const active = card.dataset.style === a.style;
    card.classList.toggle("active", active);
    card.setAttribute("aria-pressed", String(active));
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
    const bypassed = !adaptiveOn && vibe === "smooth";
    autoVibe.textContent = `${vibeLabels[vibe] || "--"}${bypassed ? " (AUS)" : ""}`;
    autoVibe.className = `phase-stat-val vibe-${vibe}${bypassed ? " vibe-bypassed" : ""}`;
  }

  const bpmStr = a.bpm > 0 ? String(Math.round(a.bpm)) : "--";
  if (bpmStr !== lastAutoBpm) {
    lastAutoBpm = bpmStr;
    autoBpm.textContent = bpmStr;
  }

  const dropsStr = deIntFormatter.format(a.dropCount || 0);
  if (dropsStr !== lastAutoDrops) {
    lastAutoDrops = dropsStr;
    autoDropCount.textContent = dropsStr;
  }

  setLedVisual(ledKick, Boolean(a.kickFlash), false);
  setLedVisual(ledSnare, Boolean(a.snareFlash), false);
  setLedVisual(ledHat, Boolean(a.hatFlash), false);
  setLedVisual(ledDrop, Boolean(a.dropFlash), Boolean(a.boomFlash));

  // GPU-composited scaleX (zero layout reflow!)
  barSub.style.transform = `scaleX(${Math.min(1, Math.max(0, a.subLevel || 0))})`;
  barLowMid.style.transform = `scaleX(${Math.min(1, Math.max(0, a.lowMidLevel || 0))})`;
  barSnare.style.transform = `scaleX(${Math.min(1, Math.max(0, a.snareLevel || 0))})`;
  barHat.style.transform = `scaleX(${Math.min(1, Math.max(0, a.hatLevel || 0))})`;
  barTension.style.transform = `scaleX(${Math.min(1, Math.max(0, a.buildupTension || 0))})`;

  if (diagSubMid) diagSubMid.textContent = Number(a.subMidRatio || 0).toFixed(2);
  if (diagDeepKick) diagDeepKick.textContent = `${Number(a.deepKickRateHz || 0).toFixed(1)} Hz`;
  if (diagRegularity) diagRegularity.textContent = `${Math.round((a.kickRegularity || 0) * 100)}%`;
  if (diagSmoothPct) diagSmoothPct.textContent = `${Math.round((a.smoothness ?? 0.5) * 100)}%`;
  if (diagRavePct) diagRavePct.textContent = `${Math.round((a.raveIntensity || 0) * 100)}%`;
}

function pushAutoConfig() {
  if (!invoke) return;
  autoConfigGuardUntil = performance.now() + 250;
  invoke("update_auto_config", { config: { ...autoConfig } }).catch((err) =>
    reportAsyncError("Auto-Modus Einstellung konnte nicht übernommen werden", err)
  );
}

async function handleToggleAutoMode() {
  if (!invoke) return;
  autoConfigGuardUntil = performance.now() + 250;
  try {
    const updated = await invoke("toggle_auto_mode");
    if (updated) autoConfig = { ...updated };
  } catch (err) {
    reportAsyncError("Auto-Modus konnte nicht umgeschaltet werden", err);
  }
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
  invoke("update_config", { config: { ...config } }).catch((err) =>
    reportAsyncError("Konfiguration konnte nicht gespeichert werden", err)
  );
}

function isKeyboardActivatedControl(el) {
  if (!el || typeof el.matches !== "function") return false;
  if (el.tagName === "SELECT" || el.tagName === "TEXTAREA") return true;
  if (el.tagName === "INPUT") {
    const t = (el.type || "text").toLowerCase();
    return t === "checkbox" || t === "radio" || t === "range";
  }
  return el.matches("button:focus-visible, a:focus-visible, [role='tab']:focus-visible");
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
    invoke?.("transport_pause").catch((err) => setStatusMsg(String(err), true));
  } else {
    invoke?.("transport_play").catch((err) => setStatusMsg(String(err), true));
  }
}

// Keyboard handling
window.addEventListener("keydown", async (e) => {
  if (handleModalKeyDown(e)) return;
  if (isTypingInTextField(e)) return;
  if ((e.target === stageCanvasEl || e.target === timelineCanvas) && e.key.startsWith("Arrow")) {
    return;
  }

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

  // Preserve keyboard activation with Space when a button/tab/checkbox has keyboard focus-visible
  if (e.code === "Space" && isKeyboardActivatedControl(e.target)) {
    return;
  }

  // Delete selected clip on Timeline (with confirmation)
  if (
    (e.code === "Delete" || e.code === "Backspace") &&
    selectedClip &&
    !viewTimeline.classList.contains("hidden")
  ) {
    e.preventDefault();
    const ok = await confirmAction({
      title: selectedClip.kind === "scene" ? "Szenen-Clip löschen?" : "Cue-Clip löschen?",
      message: "Möchtest du den aktuell ausgewählten Timeline-Clip entfernen?",
      confirmLabel: "Löschen",
      triggerEl: timelineCanvas,
    });
    if (!ok) return;
    try {
      if (selectedClip.kind === "scene") {
        activeShow = await invoke("delete_scene_clip", { clipId: selectedClip.id });
      } else {
        activeShow = await invoke("delete_cue_event", { cueId: selectedClip.id });
      }
      selectedClip = null;
      syncActiveShowUI(true);
    } catch (err) {
      setStatusMsg(`Clip konnte nicht gelöscht werden: ${String(err)}`, true);
    }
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
    invoke?.("nudge_yt_offset", { deltaMs: -50 }).catch((err) =>
      reportAsyncError("Sync-Offset konnte nicht geändert werden", err)
    );
    return;
  }
  if (e.code === "BracketRight" && !e.repeat) {
    e.preventDefault();
    invoke?.("nudge_yt_offset", { deltaMs: 50 }).catch((err) =>
      reportAsyncError("Sync-Offset konnte nicht geändert werden", err)
    );
    return;
  }

  if (e.code === "KeyC" && !e.repeat) {
    e.preventDefault();
    invoke?.("cycle_palette").catch((err) =>
      reportAsyncError("Palette konnte nicht gewechselt werden", err)
    );
    return;
  }

  if (e.code === "KeyB" && e.shiftKey && !e.repeat) {
    e.preventDefault();
    invoke?.("toggle_blackout_latch").catch((err) =>
      reportAsyncError("Blackout-Latch fehlgeschlagen", err)
    );
    return;
  }

  const scene = KEY_TO_SCENE[e.code];
  if (scene && !e.repeat) {
    e.preventDefault();
    invoke?.("set_scene", { scene }).catch((err) =>
      reportAsyncError("Szene konnte nicht gesetzt werden", err)
    );
    return;
  }

  const cue = KEY_TO_CUE[e.code];
  if (!cue) return;
  e.preventDefault();

  if (e.repeat || pressedKeys.has(e.code)) return;
  pressedKeys.add(e.code);
  setPadVisual(cue, true);
  invoke?.("cue_down", { cue }).catch((err) =>
    reportAsyncError("Cue konnte nicht ausgelöst werden", err)
  );
});

window.addEventListener("keyup", (e) => {
  const cue = KEY_TO_CUE[e.code];
  if (!cue) return;
  if (e.code === "Space" && isKeyboardActivatedControl(e.target)) {
    return;
  }
  if (!isTypingInTextField(e)) {
    e.preventDefault();
  }
  if (!pressedKeys.has(e.code)) return;
  pressedKeys.delete(e.code);
  setPadVisual(cue, false);
  invoke?.("cue_up", { cue }).catch(() => {});
});

window.addEventListener("blur", () => {
  if (pressedKeys.size > 0) {
    pressedKeys.forEach((code) => {
      const cue = KEY_TO_CUE[code];
      if (cue) setPadVisual(cue, false);
    });
    pressedKeys.clear();
    invoke?.("release_all_cues").catch(() => {});
  }
});

// Pointer support on both Live pads & Mini Timeline pads (tracks active pointer per pad)
document.querySelectorAll(".pad, .mini-pad").forEach((pad) => {
  const cue = pad.dataset.cue;
  pad.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    pad.setPointerCapture(e.pointerId);
    activePadPointers.set(pad, e.pointerId);
    setPadVisual(cue, true);
    invoke?.("cue_down", { cue }).catch((err) =>
      reportAsyncError("Cue konnte nicht gestartet werden", err)
    );
  });
  const release = (e) => {
    if (activePadPointers.get(pad) !== e.pointerId) return;
    activePadPointers.delete(pad);
    setPadVisual(cue, false);
    invoke?.("cue_up", { cue }).catch(() => {});
  };
  pad.addEventListener("pointerup", release);
  pad.addEventListener("pointercancel", release);
});

// Scenes & Palettes
document.querySelectorAll(".scene-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    invoke?.("set_scene", { scene: btn.dataset.scene }).catch((err) =>
      reportAsyncError("Szene konnte nicht gesetzt werden", err)
    );
  });
});
cyclePaletteBtn.addEventListener("click", () => {
  invoke?.("cycle_palette").catch((err) =>
    reportAsyncError("Farbpalette konnte nicht gewechselt werden", err)
  );
});

function validatePrimaryIpInput() {
  const raw = ipInput.value.trim();
  const valid = isValidHost(raw);
  ipInput.setAttribute("aria-invalid", String(!valid));
  ipGroup?.classList.toggle("is-invalid", !valid);
  if (!valid) {
    showGlobalBanner("Bitte eine gültige IP-Adresse oder einen Hostnamen (z. B. 192.168.1.100) eingeben.", {
      tone: "error",
      autoHideMs: 5000,
    });
  }
  return valid;
}

// Connection & LAN Scan
connectBtn.addEventListener("click", async () => {
  if (!invoke) return;
  if (!connected && !validatePrimaryIpInput()) {
    ipInput.focus();
    return;
  }
  clearGlobalBanner();
  config.ip = ipInput.value.trim();
  pushConfig();
  await withButtonBusy(connectBtn, connected ? "Trenne..." : "Verbinde...", async () => {
    try {
      await invoke("set_connected", { connected: !connected });
    } catch (err) {
      reportAsyncError("Verbindung konnte nicht geändert werden", err);
    }
  });
});
ipInput.addEventListener("input", () => {
  ipInput.removeAttribute("aria-invalid");
  ipGroup?.classList.remove("is-invalid");
});
ipInput.addEventListener("change", () => {
  if (!validatePrimaryIpInput()) return;
  config.ip = ipInput.value.trim();
  pushConfig();
});
scanBtn.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(scanBtn, "Scanne...", async () => {
    discoveredBar.classList.remove("hidden");
    discoveredBar.innerHTML = "";
    const itemsWrap = document.createElement("div");
    itemsWrap.className = "discovery-items";
    try {
      const devices = await invoke("scan_devices");
      if (!devices || devices.length === 0) {
        itemsWrap.innerHTML =
          "<span>Keine Govee-Geräte gefunden (LAN Control aktiv? Falls eine andere RGB-App läuft, ist Port 4002 evtl. belegt — IP direkt oben eintragen).</span>";
        const retry = document.createElement("button");
        retry.type = "button";
        retry.className = "btn btn-secondary btn-xs";
        retry.textContent = "Erneut scannen";
        retry.addEventListener("click", () => scanBtn.click());
        itemsWrap.appendChild(retry);
      } else {
        const strong = document.createElement("strong");
        strong.textContent = "Gefunden:";
        itemsWrap.appendChild(strong);
        devices.forEach((d) => {
          const chip = document.createElement("button");
          chip.type = "button";
          chip.className = "device-chip";
          chip.textContent = `${d.sku} — ${d.ip}`;
          chip.addEventListener("click", async () => {
            ipInput.value = d.ip;
            ipInput.removeAttribute("aria-invalid");
            ipGroup?.classList.remove("is-invalid");
            config.ip = d.ip;
            pushConfig();
            try {
              await invoke("set_connected", { connected: true });
            } catch (err) {
              reportAsyncError("Geräte-Verbindung fehlgeschlagen", err);
            }
          });
          itemsWrap.appendChild(chip);
        });
      }
    } catch (err) {
      itemsWrap.textContent = `LAN Scan fehlgeschlagen: ${String(err)}`;
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "btn btn-secondary btn-xs";
      retry.textContent = "Erneut versuchen";
      retry.addEventListener("click", () => scanBtn.click());
      itemsWrap.appendChild(retry);
    }
    discoveredBar.appendChild(itemsWrap);
    const close = document.createElement("button");
    close.type = "button";
    close.className = "btn-icon";
    close.setAttribute("aria-label", "Suchergebnisse schließen");
    close.innerHTML = "&times;";
    close.addEventListener("click", () => discoveredBar.classList.add("hidden"));
    discoveredBar.appendChild(close);
  });
});

// GSMTC Controls
function pushGsmtcSettings() {
  invoke?.("set_gsmtc_settings", {
    enabled: gsmtcToggle.checked,
    fallback: gsmtcFallbackSelect.value,
  }).catch((err) => reportAsyncError("Medien-Sync Einstellung fehlgeschlagen", err));
}
gsmtcToggle.addEventListener("change", pushGsmtcSettings);
gsmtcFallbackSelect.addEventListener("change", pushGsmtcSettings);
offsetMinusBtn.addEventListener("click", () => {
  invoke?.("nudge_yt_offset", { deltaMs: -50 }).catch((err) =>
    reportAsyncError("Sync-Offset konnte nicht geändert werden", err)
  );
});
offsetPlusBtn.addEventListener("click", () => {
  invoke?.("nudge_yt_offset", { deltaMs: 50 }).catch((err) =>
    reportAsyncError("Sync-Offset konnte nicht geändert werden", err)
  );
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
  config.blendSegments = blendToggle.checked;
  pushConfig();
});

// Auto Mode UI Controls
quickAutoBtn.addEventListener("click", handleToggleAutoMode);
autoMasterBtn.addEventListener("click", handleToggleAutoMode);
document.querySelectorAll(".style-card").forEach((card) => {
  card.addEventListener("click", () => {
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
  autoConfig.autoColorShift = autoColorToggle.checked;
  pushAutoConfig();
});
autoSmoothToggle.addEventListener("change", () => {
  autoConfig.adaptiveSmooth = autoSmoothToggle.checked;
  pushAutoConfig();
});
autoStrobeToggle.addEventListener("change", () => {
  autoConfig.strobeOnDrops = autoStrobeToggle.checked;
  pushAutoConfig();
});
autoVibeOverride?.addEventListener("change", () => {
  autoConfig.vibeOverride = autoVibeOverride.value;
  pushAutoConfig();
});
calibSubDomSlider?.addEventListener("input", () => {
  const val = Number(calibSubDomSlider.value) / 100;
  calibSubDomVal.textContent = val.toFixed(2);
  autoConfig.subDominanceMin = val;
  pushAutoConfig();
});
calibRaveBpmSlider?.addEventListener("input", () => {
  const bpm = Number(calibRaveBpmSlider.value);
  calibRaveBpmVal.textContent = `${bpm} BPM`;
  autoConfig.raveMinBpm = bpm;
  pushAutoConfig();
});
calibRaveBiasSlider?.addEventListener("input", () => {
  const pct = Number(calibRaveBiasSlider.value);
  calibRaveBiasVal.textContent = `${pct}%`;
  autoConfig.raveBias = pct / 100;
  pushAutoConfig();
});
calibSmoothThreshSlider?.addEventListener("input", () => {
  const pct = Number(calibSmoothThreshSlider.value);
  calibSmoothThreshVal.textContent = `${pct}%`;
  autoConfig.smoothThreshold = pct / 100;
  pushAutoConfig();
});
calibResetBtn?.addEventListener("click", () => {
  autoConfig.vibeOverride = "auto";
  autoConfig.smoothThreshold = 0.62;
  autoConfig.raveMinBpm = 142.0;
  autoConfig.raveBias = 1.0;
  autoConfig.subDominanceMin = 0.65;
  syncAutoCalibrationInputs();
  pushAutoConfig();
});

// Studio: Audio Import, YT Create, Transport, REC, Save
async function handleAudioImport(filePath) {
  if (!filePath || !invoke) return;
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
    setStatusMsg(`Audio-Import fehlgeschlagen: ${String(err)}`, true);
  }
}

importAudioBtn.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(importAudioBtn, "Importiere...", async () => {
    try {
      const picked = await invoke("pick_audio_file");
      if (picked) await handleAudioImport(picked);
    } catch (err) {
      setStatusMsg(String(err), true);
    }
  });
});

createFromYtBtn.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(createFromYtBtn, "Erstelle...", async () => {
    try {
      activeShow = await invoke("create_show_from_media");
      syncActiveShowUI(true);
      await refreshShowList();
      setStatusMsg(`YT-Show angelegt: ${activeShow.title}`);
    } catch (err) {
      setStatusMsg(String(err), true);
    }
  });
});

playPauseBtn.addEventListener("click", toggleLocalPlayPause);

stopBtn.addEventListener("click", async () => {
  if (!invoke) return;
  try {
    await invoke("transport_stop");
    await refreshShowList();
  } catch (err) {
    setStatusMsg(String(err), true);
  }
});

recBtn.addEventListener("click", async () => {
  if (!invoke) return;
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
  if (lastPlayback.recording && invoke) {
    invoke("set_recording", { recording: true, overdub: overdubToggle.checked }).catch((err) =>
      setStatusMsg(`Overdub-Status konnte nicht geändert werden: ${String(err)}`, true)
    );
  }
});

loopBtn.addEventListener("click", () => {
  if (!invoke) return;
  const next = !lastPlayback.loopEnabled;
  const dur = activeShow?.durationMs || 15000;
  let start = lastPlayback.loopStartMs;
  let end = lastPlayback.loopEndMs;
  if (end <= start + 200) {
    end = Math.min(dur, lastPlayback.positionMs + 10000);
    start = Math.max(0, end - 10000);
  }
  invoke("set_loop_region", { enabled: next, startMs: start, endMs: end }).catch((err) =>
    setStatusMsg(`Loop konnte nicht umgeschaltet werden: ${String(err)}`, true)
  );
});

volumeSlider.addEventListener("input", () => {
  invoke?.("set_audio_volume", { volume: Number(volumeSlider.value) / 100 }).catch(() => {});
});

zoomSlider.addEventListener("input", () => {
  timeline.setZoom(Number(zoomSlider.value));
});

autoDropsBtn.addEventListener("click", async () => {
  if (!activeShow || !invoke) return;
  await withButtonBusy(autoDropsBtn, "Berechne...", async () => {
    try {
      activeShow = await invoke("apply_auto_drop_markers");
      syncActiveShowUI(false);
      setStatusMsg("Auto-Drops (Pre-Drop Blackout + Drop) eingefügt!");
    } catch (err) {
      setStatusMsg(String(err), true);
    }
  });
});

saveShowBtn.addEventListener("click", async () => {
  if (!activeShow || !invoke) return;
  await withButtonBusy(saveShowBtn, "Speichere...", async () => {
    try {
      await invoke("save_active_show");
      await refreshShowList();
      setStatusMsg("Show gespeichert!");
    } catch (err) {
      setStatusMsg(String(err), true);
    }
  });
});

saveMetaBtn.addEventListener("click", async () => {
  if (!activeShow || !invoke) return;
  const nextTitle = showTitleInput.value.trim();
  if (!nextTitle) {
    showTitleInput.setAttribute("aria-invalid", "true");
    setStatusMsg("Bitte einen Song-Titel eingeben.", true);
    showTitleInput.focus();
    return;
  }
  showTitleInput.removeAttribute("aria-invalid");
  await withButtonBusy(saveMetaBtn, "Speichere...", async () => {
    try {
      activeShow = await invoke("update_show_meta", {
        title: nextTitle,
        artist: showArtistInput.value.trim(),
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
  clearInspectorValidation();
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
  if (stageDevices.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.innerHTML = `
      <div class="empty-state-title">Noch keine Bühnen-Geräte</div>
      <p class="empty-state-desc">Scanne nach Govee/OpenRGB-Geräten oder lege manuell ein WLED-, Art-Net- oder WiZ-Gerät an.</p>
      <button type="button" class="btn btn-primary btn-sm" id="emptyAddDevBtn">+ Erstes Gerät anlegen</button>
    `;
    empty.querySelector("#emptyAddDevBtn")?.addEventListener("click", () => {
      stageAddDeviceBtn?.click();
    });
    stageDeviceList.appendChild(empty);
    return;
  }

  stageDevices.forEach((dev) => {
    const tel = lastDeviceTelemetry.get(dev.id);
    const isSel = dev.id === selectedDeviceId;
    const row = document.createElement("button");
    row.type = "button";
    row.className = `device-row${isSel ? " active" : ""}${dev.enabled ? "" : " disabled"}`;
    row.setAttribute("aria-pressed", String(isSel));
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
    const ppsText = !dev.enabled
      ? "AUS"
      : tel?.lastError
      ? "FEHLER"
      : tel?.connected
      ? `LIVE • ${tel.actualPps.toFixed(1)} PPS`
      : "BEREIT";
    const delayText = dev.delayMs > 0 ? ` • +${dev.delayMs}ms` : "";
    const orgbTag =
      dev.kind === "open-rgb" && dev.openrgbDeviceIndex != null
        ? dev.openrgbZoneIndex != null
          ? ` • C${dev.openrgbDeviceIndex}/Z${dev.openrgbZoneIndex}`
          : ` • C${dev.openrgbDeviceIndex}`
        : "";

    row.innerHTML = `
      <span class="dev-dot${dotClass}" aria-hidden="true"></span>
      <span class="dev-row-main">
        <span class="dev-row-title">${escapeHtml(dev.name)}</span>
        <span class="dev-row-meta">${escapeHtml(kindLabel)} &bull; ${escapeHtml(dev.host)}:${dev.port} &bull; ${dev.zoneCount}Z${orgbTag}${delayText}</span>
      </span>
      <span class="dev-role-badge role-${escapeHtml(dev.role)}">${escapeHtml(roleLabel)}</span>
      <span class="dev-row-stats">${escapeHtml(ppsText)}</span>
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
        ? "AUS"
        : tel?.lastError
        ? "FEHLER"
        : tel?.connected
        ? `LIVE • ${tel.actualPps.toFixed(1)} PPS`
        : "BEREIT";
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

[
  devName,
  devHost,
  devPort,
  devZones,
  devDelay,
  devFps,
  devGap,
  devOpenRgbIdx,
  devOpenRgbZoneIdx,
  devArtUniverse,
  devArtChannel,
].forEach((inputEl) => {
  inputEl?.addEventListener("input", () => setFieldError(inputEl, ""));
});

devKind.addEventListener("change", () => {
  clearInspectorValidation();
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
  const preset = rolePresets[devRole.value];
  if (preset) {
    applyRoleProfileToForm(preset);
  }
});
rpColorMode.addEventListener("change", () => {
  rpCustomColorRow.classList.toggle("hidden", rpColorMode.value !== "custom");
});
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
rpOnlyBig.addEventListener("change", syncRoleProfileControlStates);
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

function validateInspectorForm(kind) {
  clearInspectorValidation();
  let firstInvalid = null;
  const fail = (el, msg) => {
    setFieldError(el, msg);
    if (!firstInvalid) firstInvalid = { el, msg };
  };
  const checkIntRange = (el, label, min, max) => {
    const raw = String(el.value ?? "").trim();
    const num = Number(raw);
    if (raw === "" || !Number.isInteger(num) || num < min || num > max) {
      fail(el, `${label}: ganze Zahl zwischen ${min} und ${max} erforderlich.`);
      return null;
    }
    return num;
  };

  const name = devName.value.trim();
  if (!name) fail(devName, "Bitte einen Gerätenamen eingeben.");

  const host = devHost.value.trim();
  if (!isValidHost(host)) fail(devHost, "Ungültige IP-Adresse oder ungültiger Hostname.");

  const port = checkIntRange(devPort, "Port", 1, 65535);
  const maxZones = kind === "govee-dream-view" ? 255 : 300;
  const isSingle = kind === "govee-single" || kind === "wiz-udp";
  const zoneCount = isSingle ? 1 : checkIntRange(devZones, "LED-Zonen", 1, maxZones);
  const delayMs = checkIntRange(devDelay, "Sync-Delay", 0, 250);
  const targetFps = checkIntRange(devFps, "Target FPS", 5, 60);
  const minPacketGapMs = checkIntRange(devGap, "Min. Abstand", 4, 150);

  let openrgbDeviceIndex = null;
  let openrgbZoneIndex = null;
  if (kind === "open-rgb") {
    const idxRaw = devOpenRgbIdx.value.trim();
    if (idxRaw !== "") {
      const parsedIdx = Number(idxRaw);
      if (!Number.isInteger(parsedIdx) || parsedIdx < 0 || parsedIdx > 63) {
        fail(devOpenRgbIdx, "Controller-Index: 0 bis 63 oder leer für alle.");
      } else {
        openrgbDeviceIndex = parsedIdx;
      }
    }
    const zoneRaw = devOpenRgbZoneIdx.value.trim();
    if (zoneRaw !== "") {
      const parsedZone = Number(zoneRaw);
      if (!Number.isInteger(parsedZone) || parsedZone < 0 || parsedZone > 63) {
        fail(devOpenRgbZoneIdx, "Zone-Index: 0 bis 63 oder leer für ganzes Gerät.");
      } else if (openrgbDeviceIndex === null) {
        fail(devOpenRgbIdx, "Für einen Zone-Index muss ein Controller-Index gewählt werden.");
      } else {
        openrgbZoneIndex = parsedZone;
      }
    }
  }

  let artnetUniverse = 0;
  let artnetStartChannel = 1;
  if (kind === "art-net") {
    const u = checkIntRange(devArtUniverse, "Universe", 0, 32767);
    const ch = checkIntRange(devArtChannel, "Start-Kanal", 1, 510);
    if (u !== null) artnetUniverse = u;
    if (ch !== null) artnetStartChannel = ch;
  } else {
    artnetUniverse = parseIntClamped(devArtUniverse.value, 0, 32767, 0);
    artnetStartChannel = parseIntClamped(devArtChannel.value, 1, 510, 1);
  }

  if (firstInvalid) {
    devErrorMsg.textContent = firstInvalid.msg;
    devErrorMsg.classList.remove("hidden");
    firstInvalid.el.focus();
    return null;
  }

  devErrorMsg.classList.add("hidden");
  return {
    name,
    host,
    port,
    zoneCount,
    delayMs,
    targetFps,
    minPacketGapMs,
    openrgbDeviceIndex,
    openrgbZoneIndex,
    artnetUniverse,
    artnetStartChannel,
  };
}

devSaveBtn.addEventListener("click", async () => {
  const current = stageDevices.find((d) => d.id === selectedDeviceId);
  if (!current || !invoke) return;

  const kind = devKind.value;
  const validated = validateInspectorForm(kind);
  if (!validated) return;

  const payload = {
    ...current,
    ...validated,
    kind,
    role: devRole.value,
    roleProfile: readRoleProfileFromForm(),
    spanX: Number(devSpan.value) / 100,
    brightness: Number(devBright.value) / 100,
    blendSegments: devBlend.checked,
    reversed: devReversed.checked,
    enabled: devEnabled.checked,
  };

  await withButtonBusy(devSaveBtn, "Speichere...", async () => {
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
});

devDeleteBtn.addEventListener("click", async () => {
  if (!selectedDeviceId || !invoke) return;
  const current = stageDevices.find((d) => d.id === selectedDeviceId);
  const confirmed = await confirmAction({
    title: "Gerät von der Bühne entfernen?",
    message: `Möchtest du „${current?.name || "dieses Gerät"}“ (${current?.host || ""}) wirklich löschen?`,
    confirmLabel: "Gerät entfernen",
    triggerEl: devDeleteBtn,
  });
  if (!confirmed) return;

  await withButtonBusy(devDeleteBtn, "Entferne...", async () => {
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
});

stageAddDeviceBtn.addEventListener("click", async () => {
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
  await withButtonBusy(stageAddDeviceBtn, "Lege an...", async () => {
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
});

function appendDiscoveryCloseButton(container) {
  const close = document.createElement("button");
  close.type = "button";
  close.className = "btn-icon";
  close.setAttribute("aria-label", "Ergebnisse schließen");
  close.innerHTML = "&times;";
  close.addEventListener("click", () => container.classList.add("hidden"));
  container.appendChild(close);
}

stageScanGoveeBtn.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(stageScanGoveeBtn, "Scanne...", async () => {
    stageDiscoveryBox.classList.remove("hidden");
    stageDiscoveryBox.innerHTML = "";
    const itemsWrap = document.createElement("div");
    itemsWrap.className = "discovery-items";
    try {
      const found = await invoke("scan_devices");
      if (!found || found.length === 0) {
        const msg = document.createElement("span");
        msg.textContent = "Keine weiteren Govee-Geräte gefunden (LAN Control in Govee-App aktiv?).";
        const retry = document.createElement("button");
        retry.type = "button";
        retry.className = "btn btn-secondary btn-xs";
        retry.textContent = "Erneut scannen";
        retry.addEventListener("click", () => stageScanGoveeBtn.click());
        itemsWrap.append(msg, retry);
      } else {
        const strong = document.createElement("strong");
        strong.textContent = "Govee LAN gefunden:";
        itemsWrap.appendChild(strong);
        found.forEach((d) => {
          const exists = stageDevices.some((sd) => sd.host === d.ip);
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "device-chip";
          btn.textContent = exists ? `${d.sku} (${d.ip}) ✓` : `+ ${d.sku} (${d.ip})`;
          btn.disabled = exists;
          btn.addEventListener("click", async () => {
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
          itemsWrap.appendChild(btn);
        });
      }
    } catch (err) {
      const msg = document.createElement("span");
      msg.textContent = `Govee Scan fehlgeschlagen: ${String(err)}`;
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "btn btn-secondary btn-xs";
      retry.textContent = "Erneut versuchen";
      retry.addEventListener("click", () => stageScanGoveeBtn.click());
      itemsWrap.append(msg, retry);
    }
    stageDiscoveryBox.appendChild(itemsWrap);
    appendDiscoveryCloseButton(stageDiscoveryBox);
  });
});

stageScanOpenRgbBtn.addEventListener("click", async () => {
  if (!invoke) return;
  const selDev = stageDevices.find((d) => d.id === selectedDeviceId);
  const scanHost =
    selDev?.kind === "open-rgb" && selDev.host?.trim() ? selDev.host.trim() : "127.0.0.1";
  const scanPort =
    selDev?.kind === "open-rgb" && selDev.port > 0 ? selDev.port : 6742;

  await withButtonBusy(stageScanOpenRgbBtn, "Scanne...", async () => {
    stageDiscoveryBox.classList.remove("hidden");
    stageDiscoveryBox.innerHTML = "";
    const itemsWrap = document.createElement("div");
    itemsWrap.className = "discovery-items";
    try {
      const ctrls = await invoke("scan_openrgb", { host: scanHost, port: scanPort });
      if (!ctrls || ctrls.length === 0) {
        itemsWrap.innerHTML = "<span>OpenRGB verbunden, aber 0 Controller gemeldet.</span>";
        const retry = document.createElement("button");
        retry.type = "button";
        retry.className = "btn btn-secondary btn-xs";
        retry.textContent = "Erneut scannen";
        retry.addEventListener("click", () => stageScanOpenRgbBtn.click());
        itemsWrap.appendChild(retry);
      } else {
        const strong = document.createElement("strong");
        strong.innerHTML = "OpenRGB PC-Geräte &amp; Header-Zonen:";
        itemsWrap.appendChild(strong);

        ctrls.forEach((c) => {
          const hasMultiZones = Array.isArray(c.zones) && c.zones.length > 1;
          const isMainboard = c.deviceType === "Mainboard";
          const defaultFps = isMainboard ? 20 : 60;
          const defaultGap = isMainboard ? 30 : 8;

          const addOpenRgbChip = (label, doneLabel, devPayload, alreadyAdded, disabledReason) => {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "device-chip";
            btn.textContent = disabledReason || (alreadyAdded ? `${doneLabel} ✓` : `+ ${label}`);
            btn.disabled = Boolean(alreadyAdded || disabledReason);
            btn.addEventListener("click", async () => {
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
            itemsWrap.appendChild(btn);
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
      itemsWrap.innerHTML = `<span>${escapeHtml(String(err))} — Starte OpenRGB und aktiviere dort den <strong>SDK Server</strong> (Port ${scanPort}).</span>`;
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "btn btn-secondary btn-xs";
      retry.textContent = "Erneut versuchen";
      retry.addEventListener("click", () => stageScanOpenRgbBtn.click());
      itemsWrap.appendChild(retry);
    }
    stageDiscoveryBox.appendChild(itemsWrap);
    appendDiscoveryCloseButton(stageDiscoveryBox);
  });
});

stageTestSweepBtn.addEventListener("click", () => {
  invoke?.("trigger_stage_sync_test", { mode: "sweep" }).catch((err) =>
    reportAsyncError("Stage-Test fehlgeschlagen", err)
  );
});
stageTestDropBtn.addEventListener("click", () => {
  invoke?.("trigger_stage_sync_test", { mode: "drop" }).catch((err) =>
    reportAsyncError("Stage-Test fehlgeschlagen", err)
  );
});
stageTestBoomBtn.addEventListener("click", () => {
  invoke?.("trigger_stage_sync_test", { mode: "boom" }).catch((err) =>
    reportAsyncError("Stage-Test fehlgeschlagen", err)
  );
});

// ---------------------------------------------------------------------------
// Multi-Monitor Live Wallpaper, Album Artwork & Physical Monitor Editor
// ---------------------------------------------------------------------------

const ARTWORK_SOURCE_LABELS = {
  "itunes-hd": "iTunes HD",
  "deezer-hd": "Deezer HD",
  embedded: "Audio-Tag",
  smtc: "Windows Media",
  "disk-cache": "Cache",
  none: "Keine",
};

const monitorEditor =
  monitorEditorCanvasEl && window.MonitorEditor
    ? new window.MonitorEditor(monitorEditorCanvasEl, {
        onSelect: (name) => {
          selectedWpMonitor = name;
          populateMonitorInspector();
        },
        onMove: (name, xCm, yCm) => {
          if (selectedWpMonitor === name) {
            if (wpMonPosX && document.activeElement !== wpMonPosX) wpMonPosX.value = xCm.toFixed(1);
            if (wpMonPosY && document.activeElement !== wpMonPosY) wpMonPosY.value = yCm.toFixed(1);
          }
        },
        onMoveEnd: (name, xCm, yCm) => {
          selectedWpMonitor = name;
          updateMonitorPlacement(name, (p) => {
            p.physXCm = xCm;
            p.physYCm = yCm;
            p.customPosition = true;
          });
          populateMonitorInspector();
          pushWallpaperConfig(true);
        },
      })
    : null;

function ensurePlacementObj(name) {
  if (!wpConfig.monitorLayouts) wpConfig.monitorLayouts = {};
  if (!wpConfig.monitorLayouts[name]) {
    wpConfig.monitorLayouts[name] = {
      enabled: true,
      showAlbumArt: true,
      diagonalInches: 0,
      physXCm: 0,
      physYCm: 0,
      customPosition: false,
      customSize: false,
    };
  }
  return wpConfig.monitorLayouts[name];
}

function updateMonitorPlacement(name, mutator) {
  const m = latestWpMonitors.find((item) => item.name === name);
  const p = ensurePlacementObj(name);
  if (m && !p.customPosition) {
    p.physXCm = m.physXCm || 0;
    p.physYCm = m.physYCm || 0;
  }
  if (m && !p.customSize) {
    p.diagonalInches = m.diagonalInches || 24;
  }
  mutator(p);
  if (m) {
    m.enabled = p.enabled;
    m.showAlbumArt = p.showAlbumArt;
    if (p.customPosition) {
      m.physXCm = p.physXCm;
      m.physYCm = p.physYCm;
    }
    if (p.customSize && p.diagonalInches >= 5) {
      m.diagonalInches = p.diagonalInches;
    }
  }
}

function populateMonitorInspector() {
  if (!wpMonSelect) return;
  if (latestWpMonitors.length === 0) {
    wpMonSelect.innerHTML = '<option value="">Keine Monitore</option>';
    if (wpMonDetailsHint) wpMonDetailsHint.textContent = "Keine Monitore erkannt.";
    if (wpMonEdidBadge) wpMonEdidBadge.textContent = "--";
    return;
  }
  if (!selectedWpMonitor || !latestWpMonitors.some((m) => m.name === selectedWpMonitor)) {
    const prim = latestWpMonitors.find((m) => m.isPrimary);
    selectedWpMonitor = prim ? prim.name : latestWpMonitors[0].name;
  }

  const optsHtml = latestWpMonitors
    .map((m, idx) => {
      const label =
        m.friendlyName && m.friendlyName !== m.name
          ? `${idx + 1}: ${m.friendlyName}`
          : `${idx + 1}: ${m.name}`;
      return `<option value="${escapeHtml(m.name)}">${escapeHtml(label)}${m.isPrimary ? " (Haupt)" : ""}</option>`;
    })
    .join("");
  if (wpMonSelect.innerHTML !== optsHtml) {
    wpMonSelect.innerHTML = optsHtml;
  }
  wpMonSelect.value = selectedWpMonitor;

  const mon = latestWpMonitors.find((m) => m.name === selectedWpMonitor);
  if (!mon) return;
  const p = wpConfig.monitorLayouts?.[mon.name];
  const isEnabled = wpConfig.spanAllMonitors === false ? mon.isPrimary : p ? p.enabled !== false : mon.enabled !== false;
  const showArt = p ? p.showAlbumArt !== false : mon.showAlbumArt !== false;
  const diagVal = p && p.customSize && p.diagonalInches >= 5 ? p.diagonalInches : mon.diagonalInches || 24;
  const xCm = p && p.customPosition ? p.physXCm : mon.physXCm || 0;
  const yCm = p && p.customPosition ? p.physYCm : mon.physYCm || 0;

  if (wpMonEdidBadge) {
    wpMonEdidBadge.textContent =
      mon.edidDiagonalInches > 0 ? `EDID ${mon.edidDiagonalInches.toFixed(1)}"` : "Standard 24\"";
  }
  if (wpMonDetailsHint) {
    const stagePct0 = Math.round((mon.stageU0 ?? mon.uStart ?? 0) * 100);
    const stagePct1 = Math.round((mon.stageU1 ?? mon.uEnd ?? 0) * 100);
    wpMonDetailsHint.textContent = `${mon.width}×${mon.height} px • ${(mon.physWidthCm || 0).toFixed(1)}×${(mon.physHeightCm || 0).toFixed(1)} cm • Bühne ${stagePct0}%–${stagePct1}%`;
  }
  if (wpMonEnabledToggle) {
    wpMonEnabledToggle.checked = isEnabled;
    wpMonEnabledToggle.disabled = wpConfig.spanAllMonitors === false && !mon.isPrimary;
  }
  if (wpMonArtToggle) wpMonArtToggle.checked = showArt;
  if (wpMonDiagInput && document.activeElement !== wpMonDiagInput) {
    wpMonDiagInput.value = Number(diagVal).toFixed(1);
    wpMonDiagInput.removeAttribute("aria-invalid");
    wpMonDiagError?.classList.add("hidden");
  }
  if (wpMonPosX && document.activeElement !== wpMonPosX) {
    wpMonPosX.value = Number(xCm).toFixed(1);
    wpMonPosX.removeAttribute("aria-invalid");
  }
  if (wpMonPosY && document.activeElement !== wpMonPosY) {
    wpMonPosY.value = Number(yCm).toFixed(1);
    wpMonPosY.removeAttribute("aria-invalid");
  }
  wpMonPosError?.classList.add("hidden");
  monitorEditor?.setSelectedName(selectedWpMonitor);
}

function applyArtworkStatus(art) {
  if (!art) return;
  const sig = `${art.trackKey}|${art.source}|${art.width}x${art.height}|${art.loading}|${art.error || ""}|${art.previewDataUrl ? art.previewDataUrl.length : 0}`;
  if (sig === lastArtStatusKey) return;
  lastArtStatusKey = sig;

  if (wpArtCard) wpArtCard.setAttribute("aria-busy", String(Boolean(art.loading)));
  if (wpArtTitle) wpArtTitle.textContent = art.title || "Kein Track aktiv";
  if (wpArtArtist) wpArtArtist.textContent = art.artist || "—";

  const srcLabel = ARTWORK_SOURCE_LABELS[art.source] || art.source || "—";
  if (wpArtSourceBadge) {
    wpArtSourceBadge.textContent = art.loading ? "Quelle: Suche..." : `Quelle: ${srcLabel}`;
  }
  if (wpArtResBadge) {
    wpArtResBadge.textContent = art.width > 0 ? `${art.width}×${art.height}` : "—";
  }

  if (art.previewDataUrl && wpArtPreview && wpArtPlaceholder) {
    wpArtPreview.src = art.previewDataUrl;
    wpArtPreview.classList.remove("hidden");
    wpArtPlaceholder.classList.add("hidden");
  } else if (wpArtPreview && wpArtPlaceholder) {
    wpArtPreview.classList.add("hidden");
    wpArtPlaceholder.classList.remove("hidden");
    if (wpArtPlaceholderText) {
      wpArtPlaceholderText.textContent = art.loading
        ? "Lade hochauflösendes Album-Cover..."
        : art.title
        ? "Kein Album-Cover für diesen Track gefunden — Fallback aktiv."
        : "Warte auf Song (YT Music, Windows Media Player oder lokale FLAC/MP3)...";
    }
  }

  if (wpArtSwatches) {
    wpArtSwatches.innerHTML = "";
    const pal = art.palette;
    if (pal) {
      [pal.primary, pal.secondary, pal.accent].forEach((c) => {
        if (!c) return;
        const sw = document.createElement("span");
        sw.className = "wp-art-swatch";
        sw.style.backgroundColor = `rgb(${c.r}, ${c.g}, ${c.b})`;
        sw.title = `RGB(${c.r}, ${c.g}, ${c.b})`;
        wpArtSwatches.appendChild(sw);
      });
    }
  }

  if (wpArtError) {
    if (art.error) {
      wpArtError.textContent = art.error;
      wpArtError.classList.remove("hidden");
    } else {
      wpArtError.classList.add("hidden");
    }
  }
}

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
  if (wpQualitySelect && document.activeElement !== wpQualitySelect) {
    wpQualitySelect.value = wpConfig.quality || "auto";
  }
  wpOledToggle.checked = wpConfig.oledSafe !== false;
  wpSpanToggle.checked = Boolean(wpConfig.spanAllMonitors);
  if (wpPhysicalToggle) wpPhysicalToggle.checked = wpConfig.usePhysicalLayout !== false;
  wpBoomToggle.checked = Boolean(wpConfig.reactToBoom);
  wpFullscreenToggle.checked = Boolean(wpConfig.pauseOnFullscreen);

  const artSizePct = Math.round((wpConfig.albumArtSize ?? 0.42) * 100);
  if (wpArtSizeSlider && document.activeElement !== wpArtSizeSlider) {
    wpArtSizeSlider.value = String(artSizePct);
    wpArtSizeVal.textContent = `${artSizePct}%`;
  }
  const blurPct = Math.round((wpConfig.albumBlurIntensity ?? 0.68) * 100);
  if (wpArtBlurSlider && document.activeElement !== wpArtBlurSlider) {
    wpArtBlurSlider.value = String(blurPct);
    wpArtBlurVal.textContent = `${blurPct}%`;
  }
  const reactPct = Math.round((wpConfig.albumBeatReact ?? 0.75) * 100);
  if (wpArtReactSlider && document.activeElement !== wpArtReactSlider) {
    wpArtReactSlider.value = String(reactPct);
    wpArtReactVal.textContent = `${reactPct}%`;
  }
  const spinPct = Math.round((wpConfig.albumSpinSpeed ?? 0.35) * 100);
  if (wpArtSpinSlider && document.activeElement !== wpArtSpinSlider) {
    wpArtSpinSlider.value = String(spinPct);
    wpArtSpinVal.textContent = `${spinPct}%`;
  }
  if (wpArtColorsToggle) wpArtColorsToggle.checked = wpConfig.albumUseCoverColors !== false;
  if (wpArtFallbackSelect && document.activeElement !== wpArtFallbackSelect) {
    wpArtFallbackSelect.value = wpConfig.albumFallbackStyle || "concert-stage";
  }

  wpStyleCards.forEach((card) => {
    const active = card.dataset.wpStyle === wpConfig.style;
    card.classList.toggle("active", active);
    card.setAttribute("aria-pressed", String(active));
  });
  wpMasterBtn.textContent = wpConfig.enabled ? "WALLPAPER STOPPEN" : "WALLPAPER STARTEN";
  wpMasterBtn.setAttribute("aria-pressed", String(Boolean(wpConfig.enabled)));
  wpMasterBtn.classList.toggle("btn-danger", wpConfig.enabled);
  wpMasterBtn.classList.toggle("btn-primary", !wpConfig.enabled);
}

function applyWallpaperTelemetry(ws, forceUpdate = false) {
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
    quickWpBtn.setAttribute("aria-pressed", String(effEnabled));
    quickWpBtn.textContent = quickText;
  }

  if (!forceUpdate && viewWallpaper && viewWallpaper.classList.contains("hidden")) {
    return;
  }

  if (effEnabled !== lastWpMasterEnabled) {
    lastWpMasterEnabled = effEnabled;
    wpMasterBtn.textContent = effEnabled ? "WALLPAPER STOPPEN" : "WALLPAPER STARTEN";
    wpMasterBtn.setAttribute("aria-pressed", String(effEnabled));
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
  latestWpMonitors = mons;
  const sig = mons
    .map(
      (m) =>
        `${m.name}:${m.width}x${m.height}:${m.enabled}:${m.showAlbumArt}:${(m.physXCm || 0).toFixed(1)},${(m.physYCm || 0).toFixed(1)}:${(m.diagonalInches || 0).toFixed(1)}:${m.uStart}-${m.uEnd}:${m.isPrimary}`
    )
    .join("|");
  if (forceUpdate || sig !== lastWpMonitorsSig) {
    lastWpMonitorsSig = sig;
    monitorEditor?.setMonitors(mons, selectedWpMonitor);
    populateMonitorInspector();
    wpMonitorBar.innerHTML = "";
    if (mons.length === 0) {
      wpMonitorBar.innerHTML = '<div class="empty-state"><span class="empty-state-desc">Keine Monitore erkannt.</span></div>';
    } else {
      mons.forEach((m, i) => {
        const isOn = m.enabled !== false && m.uEnd > m.uStart;
        const box = document.createElement("button");
        box.type = "button";
        box.className = `wp-mon-box${isOn ? "" : " inactive"}`;
        const pctStart = Math.round((m.stageU0 ?? m.uStart ?? 0) * 100);
        const pctEnd = Math.round((m.stageU1 ?? m.uEnd ?? 0) * 100);
        const rangeText = isOn
          ? `Bühne ${pctStart}% → ${pctEnd}% • ${(m.diagonalInches || 24).toFixed(1)}"`
          : "Ausgeschaltet";
        const label = m.friendlyName && m.friendlyName !== m.name ? m.friendlyName : `Monitor ${i + 1}`;
        box.innerHTML = `
          <span class="wp-mon-title">${escapeHtml(label)}${m.isPrimary ? " (Haupt)" : ""} &bull; ${m.width}×${m.height}</span>
          <span class="wp-mon-meta">${escapeHtml(rangeText)}</span>
        `;
        box.addEventListener("click", () => {
          selectedWpMonitor = m.name;
          populateMonitorInspector();
        });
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
    wpErrorMsgFallback(msg);
  }
}

function wpErrorMsgFallback(msg) {
  wpErrorBox.textContent = msg;
  wpErrorBox.classList.remove("hidden");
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
  quickWpBtn.setAttribute("aria-pressed", String(wpConfig.enabled));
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

quickWpBtn.addEventListener("click", handleToggleWallpaper);
wpMasterBtn.addEventListener("click", handleToggleWallpaper);
document.querySelectorAll(".wp-style-card").forEach((card) => {
  card.addEventListener("click", () => {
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
[wpOledToggle, wpSpanToggle, wpPhysicalToggle, wpBoomToggle, wpFullscreenToggle].forEach((cb) => {
  if (!cb) return;
  cb.addEventListener("change", () => {
    wpConfig.oledSafe = wpOledToggle.checked;
    wpConfig.spanAllMonitors = wpSpanToggle.checked;
    if (wpPhysicalToggle) wpConfig.usePhysicalLayout = wpPhysicalToggle.checked;
    wpConfig.reactToBoom = wpBoomToggle.checked;
    wpConfig.pauseOnFullscreen = wpFullscreenToggle.checked;
    pushWallpaperConfig(true);
    populateMonitorInspector();
  });
});

wpQualitySelect?.addEventListener("change", () => {
  wpConfig.quality = wpQualitySelect.value;
  pushWallpaperConfig(true);
});

wpArtSizeSlider?.addEventListener("input", () => {
  const pct = Number(wpArtSizeSlider.value);
  wpArtSizeVal.textContent = `${pct}%`;
  wpConfig.albumArtSize = pct / 100;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});

wpArtBlurSlider?.addEventListener("input", () => {
  const pct = Number(wpArtBlurSlider.value);
  wpArtBlurVal.textContent = `${pct}%`;
  wpConfig.albumBlurIntensity = pct / 100;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});

wpArtReactSlider?.addEventListener("input", () => {
  const pct = Number(wpArtReactSlider.value);
  wpArtReactVal.textContent = `${pct}%`;
  wpConfig.albumBeatReact = pct / 100;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});

wpArtSpinSlider?.addEventListener("input", () => {
  const pct = Number(wpArtSpinSlider.value);
  wpArtSpinVal.textContent = `${pct}%`;
  wpConfig.albumSpinSpeed = pct / 100;
  pushWallpaperConfig(false);
  scheduleWallpaperPersist();
});

wpArtColorsToggle?.addEventListener("change", () => {
  wpConfig.albumUseCoverColors = wpArtColorsToggle.checked;
  pushWallpaperConfig(true);
});

wpArtFallbackSelect?.addEventListener("change", () => {
  wpConfig.albumFallbackStyle = wpArtFallbackSelect.value;
  pushWallpaperConfig(true);
});

wpArtRefreshBtn?.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(wpArtRefreshBtn, "Lade...", async () => {
    try {
      const art = await invoke("refresh_artwork");
      if (art) applyArtworkStatus(art);
    } catch (err) {
      wpErrorMsgFallback(`Cover konnte nicht aktualisiert werden: ${String(err)}`);
    }
  });
});

wpAutoArrangeBtn?.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(wpAutoArrangeBtn, "Ordne...", async () => {
    try {
      const updated = await invoke("auto_arrange_monitors");
      if (updated) {
        wpConfig = updated;
        syncWallpaperControlsFromConfig();
      }
      const ws = await invoke("get_wallpaper_status");
      if (ws) applyWallpaperTelemetry(ws, true);
    } catch (err) {
      wpErrorMsgFallback(String(err));
    }
  });
});

wpResetLayoutBtn?.addEventListener("click", async () => {
  if (!invoke) return;
  await withButtonBusy(wpResetLayoutBtn, "Reset...", async () => {
    try {
      const updated = await invoke("reset_monitor_layout");
      if (updated) {
        wpConfig = updated;
        syncWallpaperControlsFromConfig();
      }
      const ws = await invoke("get_wallpaper_status");
      if (ws) applyWallpaperTelemetry(ws, true);
    } catch (err) {
      wpErrorMsgFallback(String(err));
    }
  });
});

wpMonSelect?.addEventListener("change", () => {
  selectedWpMonitor = wpMonSelect.value;
  populateMonitorInspector();
});

wpMonEnabledToggle?.addEventListener("change", () => {
  if (!selectedWpMonitor) return;
  updateMonitorPlacement(selectedWpMonitor, (p) => {
    p.enabled = wpMonEnabledToggle.checked;
  });
  monitorEditor?.setMonitors(latestWpMonitors, selectedWpMonitor);
  pushWallpaperConfig(true);
});

wpMonArtToggle?.addEventListener("change", () => {
  if (!selectedWpMonitor) return;
  updateMonitorPlacement(selectedWpMonitor, (p) => {
    p.showAlbumArt = wpMonArtToggle.checked;
  });
  monitorEditor?.setMonitors(latestWpMonitors, selectedWpMonitor);
  pushWallpaperConfig(true);
});

wpMonDiagInput?.addEventListener("change", () => {
  if (!selectedWpMonitor) return;
  const val = Number(wpMonDiagInput.value);
  if (!Number.isFinite(val) || val < 5 || val > 120) {
    wpMonDiagInput.setAttribute("aria-invalid", "true");
    if (wpMonDiagError) {
      wpMonDiagError.textContent = "Diagonale muss zwischen 5 und 120 Zoll liegen.";
      wpMonDiagError.classList.remove("hidden");
    }
    return;
  }
  wpMonDiagInput.removeAttribute("aria-invalid");
  wpMonDiagError?.classList.add("hidden");
  updateMonitorPlacement(selectedWpMonitor, (p) => {
    p.diagonalInches = Math.round(val * 10) / 10;
    p.customSize = true;
  });
  pushWallpaperConfig(true);
});

wpMonDiagResetBtn?.addEventListener("click", () => {
  if (!selectedWpMonitor) return;
  updateMonitorPlacement(selectedWpMonitor, (p) => {
    p.customSize = false;
    p.diagonalInches = 0;
  });
  wpMonDiagInput?.removeAttribute("aria-invalid");
  wpMonDiagError?.classList.add("hidden");
  pushWallpaperConfig(true);
  invoke?.("get_wallpaper_status")
    .then((ws) => ws && applyWallpaperTelemetry(ws, true))
    .catch((err) => wpErrorMsgFallback(String(err)));
});

function commitMonitorPosInputs() {
  if (!selectedWpMonitor || !wpMonPosX || !wpMonPosY) return;
  const x = Number(wpMonPosX.value);
  const y = Number(wpMonPosY.value);
  const validX = Number.isFinite(x) && x >= -800 && x <= 800;
  const validY = Number.isFinite(y) && y >= -500 && y <= 500;
  wpMonPosX.setAttribute("aria-invalid", String(!validX));
  wpMonPosY.setAttribute("aria-invalid", String(!validY));
  if (!validX || !validY) {
    if (wpMonPosError) {
      wpMonPosError.textContent = "Position muss im gültigen Bereich (-800..800 cm X, -500..500 cm Y) liegen.";
      wpMonPosError.classList.remove("hidden");
    }
    return;
  }
  wpMonPosX.removeAttribute("aria-invalid");
  wpMonPosY.removeAttribute("aria-invalid");
  wpMonPosError?.classList.add("hidden");
  updateMonitorPlacement(selectedWpMonitor, (p) => {
    p.physXCm = Math.round(x * 10) / 10;
    p.physYCm = Math.round(y * 10) / 10;
    p.customPosition = true;
  });
  monitorEditor?.setMonitors(latestWpMonitors, selectedWpMonitor);
  pushWallpaperConfig(true);
}

wpMonPosX?.addEventListener("change", commitMonitorPosInputs);
wpMonPosY?.addEventListener("change", commitMonitorPosInputs);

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

async function openSetupModal(forceRefresh = true, triggerEl = null) {
  if (!setupModal) return;
  setSetupStatus("");
  openModal(setupModal, triggerEl, () => closeSetupModal(true));
  if (forceRefresh && invoke) {
    try {
      const st = await invoke("get_setup_status");
      applySetupStatusToUI(st);
    } catch (err) {
      setSetupStatus(`Statusprüfung fehlgeschlagen: ${String(err)}`, "err");
    }
  }
}

async function closeSetupModal(markCompleted = true) {
  if (!setupModal) return;
  closeModal(setupModal);
  if (markCompleted && invoke) {
    try {
      await invoke("complete_first_run_setup");
    } catch {
      // non-fatal background preference save
    }
  }
}

async function runCompanionInstall(appId, btn, label) {
  if (!invoke) return;
  isSetupInstalling = true;
  if (setupSkipBtn) setupSkipBtn.disabled = true;
  if (setupDoneBtn) setupDoneBtn.disabled = true;
  if (setupCloseBtn) setupCloseBtn.disabled = true;
  setSetupStatus(
    `${label} wird über winget heruntergeladen & installiert (ggf. Windows-UAC-Abfrage bestätigen)...`,
    ""
  );
  try {
    await withButtonBusy(btn, "Installiere...", async () => {
      const msg = await invoke("install_companion_app", { appId });
      setSetupStatus(msg, "ok");
      const st = await invoke("get_setup_status");
      applySetupStatusToUI(st);
    });
  } catch (err) {
    setSetupStatus(String(err), "err");
  } finally {
    isSetupInstalling = false;
    if (setupSkipBtn) setupSkipBtn.disabled = false;
    if (setupDoneBtn) setupDoneBtn.disabled = false;
    if (setupCloseBtn) setupCloseBtn.disabled = false;
  }
}

setupInstallOpenRgbBtn?.addEventListener("click", () =>
  runCompanionInstall("openrgb", setupInstallOpenRgbBtn, "OpenRGB")
);
setupInstallPawnIoBtn?.addEventListener("click", () =>
  runCompanionInstall("pawnio", setupInstallPawnIoBtn, "PawnIO")
);
setupLinkOpenRgbBtn?.addEventListener("click", () => {
  invoke?.("open_companion_url", { key: "openrgb" }).catch((e) => setSetupStatus(String(e), "err"));
});
setupLinkPawnIoBtn?.addEventListener("click", () => {
  invoke?.("open_companion_url", { key: "pawnio" }).catch((e) => setSetupStatus(String(e), "err"));
});
setupCloseBtn?.addEventListener("click", () => {
  if (!isSetupInstalling) closeSetupModal(true);
});
setupSkipBtn?.addEventListener("click", () => {
  if (!isSetupInstalling) closeSetupModal(true);
});
setupDoneBtn?.addEventListener("click", () => {
  if (!isSetupInstalling) closeSetupModal(true);
});
stageSetupModalBtn?.addEventListener("click", () => openSetupModal(true, stageSetupModalBtn));

let tauriListenersBound = false;

async function init() {
  sceneBtns = Array.from(document.querySelectorAll(".scene-btn"));
  styleCards = Array.from(document.querySelectorAll(".style-card"));
  wpStyleCards = Array.from(document.querySelectorAll(".wp-style-card"));

  renderSkeletonList(showListEl, 3);
  renderSkeletonList(stageDeviceList, 3);
  if (wpMonitorBar) {
    wpMonitorBar.innerHTML = '<div class="skeleton-row"></div>';
  }

  if (!invoke || !listen) {
    ensureZoneCells(10);
    shows = [];
    stageDevices = [];
    renderShowList();
    renderStageDeviceList(true);
    if (wpMonitorBar) {
      wpMonitorBar.innerHTML =
        '<div class="empty-state"><span class="empty-state-desc">Vorschau ohne Tauri-Backend — Monitore werden in der Desktop-App erkannt.</span></div>';
    }
    showGlobalBanner(
      "Vorschau-Modus ohne Tauri-Backend — lokale UI-Steuerung aktiv, Hardware-Befehle benötigen die Desktop-App.",
      { tone: "info" }
    );
    return;
  }

  try {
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
    syncAutoCalibrationInputs();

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

    const initialWpStatus = await invoke("get_wallpaper_status");
    if (initialWpStatus) applyWallpaperTelemetry(initialWpStatus, true);

    const initialArtwork = await invoke("get_artwork_status");
    if (initialArtwork) applyArtworkStatus(initialArtwork);

    if (!tauriListenersBound) {
      tauriListenersBound = true;
      await listen("console://frame", (event) => applyFrame(event.payload));
      await listen("console://artwork-updated", (event) => applyArtworkStatus(event.payload));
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
    }

    clearGlobalBanner();

    // Show first-run OpenRGB & PawnIO companion setup popup automatically on first launch
    try {
      const setupStatus = await invoke("get_setup_status");
      if (setupStatus && !setupStatus.completed) {
        applySetupStatusToUI(setupStatus);
        openModal(setupModal, null, () => closeSetupModal(true));
      }
    } catch {
      // non-fatal background preference check
    }
  } catch (err) {
    renderShowList();
    renderStageDeviceList(true);
    showGlobalBanner(`Initialisierung fehlgeschlagen: ${String(err)}`, {
      tone: "error",
      retryLabel: "Erneut laden",
      onRetry: init,
    });
  }
}

init();
