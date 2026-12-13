// Interactive 2D Room Stage Canvas (Drag & Drop fixture layout + live LED color visualization)
// Zero-bundler vanilla JS matching timeline.js conventions.

class StageCanvas {
  constructor(canvas, callbacks) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.callbacks = callbacks || {};

    this.devices = []; // StageDevice[]
    this.telemetryById = new Map(); // id -> DeviceTelemetry
    this.selectedId = null;
    this.spanPreview = null; // { id, spanX } without mutating unsaved devices

    this.draggingId = null;
    this.activePointerId = null;
    this.dragMoved = false;
    this.pointerStart = { x: 0, y: 0 };
    this.grabOffset = { x: 0, y: 0 };
    this.pad = { left: 28, right: 28, top: 26, bottom: 26 };

    this._resizeObserver = new ResizeObserver(() => this.resize());
    if (canvas.parentElement) {
      this._resizeObserver.observe(canvas.parentElement);
    }

    canvas.addEventListener("pointerdown", (e) => this._onPointerDown(e));
    window.addEventListener("pointermove", (e) => this._onPointerMove(e));
    window.addEventListener("pointerup", (e) => this._onPointerUp(e));
    window.addEventListener("pointercancel", (e) => this._onPointerCancel(e));

    this.resize();
  }

  resize() {
    const parent = this.canvas.parentElement;
    if (!parent) return;
    const rect = parent.getBoundingClientRect();
    const w = Math.floor(rect.width);
    const h = Math.floor(rect.height);
    if (w <= 0 || h <= 0) return; // hidden tab: skip until visible
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    this.cssWidth = w;
    this.cssHeight = h;
    this.canvas.width = Math.floor(w * dpr);
    this.canvas.height = Math.floor(h * dpr);
    this.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.draw();
  }

  setDevices(devices, selectedId) {
    this.devices = Array.isArray(devices) ? devices : [];
    this.spanPreview = null;
    if (selectedId !== undefined) {
      this.selectedId = selectedId;
    }
    this.draw();
  }

  setSelected(id) {
    if (this.selectedId !== id) {
      this.spanPreview = null;
    }
    this.selectedId = id;
    this.draw();
  }

  setSpanPreview(id, spanX) {
    this.spanPreview = { id, spanX };
    this.draw();
  }

  clearSpanPreview() {
    this.spanPreview = null;
    this.draw();
  }

  updateTelemetry(deviceTelemetries) {
    this.telemetryById.clear();
    if (Array.isArray(deviceTelemetries)) {
      for (const dt of deviceTelemetries) {
        this.telemetryById.set(dt.id, dt);
      }
    }
    this.draw();
  }

  _effectiveSpan(dev) {
    if (this.spanPreview && this.spanPreview.id === dev.id) {
      return Math.max(0.05, Math.min(1, this.spanPreview.spanX));
    }
    return Math.max(0.05, Math.min(1, dev.spanX ?? 0.5));
  }

  _stageRect() {
    const x0 = this.pad.left;
    const y0 = this.pad.top;
    const w = Math.max(60, (this.cssWidth || 400) - this.pad.left - this.pad.right);
    const h = Math.max(60, (this.cssHeight || 200) - this.pad.top - this.pad.bottom);
    return { x0, y0, w, h };
  }

  _toPixel(nx, ny) {
    const { x0, y0, w, h } = this._stageRect();
    return {
      px: x0 + Math.max(0, Math.min(1, nx)) * w,
      py: y0 + (1 - Math.max(0, Math.min(1, ny))) * h,
    };
  }

  _fromPixel(px, py) {
    const { x0, y0, w, h } = this._stageRect();
    const nx = Math.max(0, Math.min(1, (px - x0) / w));
    const ny = Math.max(0, Math.min(1, 1 - (py - y0) / h));
    return { x: Math.round(nx * 100) / 100, y: Math.round(ny * 100) / 100 };
  }

  /// Preserves exact `spanX` near stage edges (matching Rust `StageDevice::stage_coords()`).
  _barBoundsPx(dev) {
    const { x0, w } = this._stageRect();
    const span = this._effectiveSpan(dev);
    const leftNorm = Math.max(0, Math.min(1 - span, (dev.x ?? 0.5) - span * 0.5));
    const rightNorm = leftNorm + span;
    let leftX = x0 + leftNorm * w;
    let rightX = x0 + rightNorm * w;
    if (rightX - leftX < 28) {
      const mid = (leftX + rightX) * 0.5;
      leftX = Math.max(x0, mid - 14);
      rightX = Math.min(x0 + w, mid + 14);
    }
    return { leftX, rightX, centerX: (leftX + rightX) * 0.5 };
  }

  _hitTest(mx, my) {
    for (let i = this.devices.length - 1; i >= 0; i--) {
      const d = this.devices[i];
      const { px, py } = this._toPixel(d.x ?? 0.5, d.y ?? 0.5);
      const isPoint = (d.zoneCount || 1) <= 1;
      if (isPoint) {
        if (Math.hypot(mx - px, my - py) <= 18) return d;
      } else {
        const { leftX, rightX } = this._barBoundsPx(d);
        if (mx >= leftX - 6 && mx <= rightX + 6 && Math.abs(my - py) <= 18) {
          return d;
        }
      }
    }
    return null;
  }

  _canvasCoords(e) {
    const rect = this.canvas.getBoundingClientRect();
    return { mx: e.clientX - rect.left, my: e.clientY - rect.top };
  }

  _releaseCapture() {
    if (this.activePointerId !== null) {
      try {
        this.canvas.releasePointerCapture?.(this.activePointerId);
      } catch (_) {}
      this.activePointerId = null;
    }
  }

  _onPointerDown(e) {
    if (e.button !== 0) return;
    const { mx, my } = this._canvasCoords(e);
    const hit = this._hitTest(mx, my);
    if (!hit) return;

    const isPoint = (hit.zoneCount || 1) <= 1;
    const { px, py } = this._toPixel(hit.x ?? 0.5, hit.y ?? 0.5);
    const anchorX = isPoint ? px : this._barBoundsPx(hit).centerX;

    this.selectedId = hit.id;
    this.draggingId = hit.id;
    this.activePointerId = e.pointerId;
    this.dragMoved = false;
    this.pointerStart = { x: mx, y: my };
    this.grabOffset = { x: mx - anchorX, y: my - py };

    try {
      this.canvas.setPointerCapture?.(e.pointerId);
    } catch (_) {}

    this.callbacks.onSelect?.(hit.id);
    this.draw();
  }

  _onPointerMove(e) {
    if (!this.draggingId) return;
    const dev = this.devices.find((d) => d.id === this.draggingId);
    if (!dev) return;

    const { mx, my } = this._canvasCoords(e);
    if (!this.dragMoved) {
      // Require 4px movement before dragging so clicks never accidentally shift wide strips
      if (Math.hypot(mx - this.pointerStart.x, my - this.pointerStart.y) < 4) {
        return;
      }
      this.dragMoved = true;
    }

    const pos = this._fromPixel(mx - this.grabOffset.x, my - this.grabOffset.y);
    const isPoint = (dev.zoneCount || 1) <= 1;
    if (!isPoint) {
      const halfSpan = this._effectiveSpan(dev) * 0.5;
      dev.x = Math.round(Math.max(halfSpan, Math.min(1 - halfSpan, pos.x)) * 100) / 100;
    } else {
      dev.x = pos.x;
    }
    dev.y = pos.y;
    this.draw();
  }

  _onPointerUp() {
    if (!this.draggingId) return;
    const id = this.draggingId;
    const moved = this.dragMoved;
    this.draggingId = null;
    this.dragMoved = false;
    this._releaseCapture();
    if (moved) {
      const dev = this.devices.find((d) => d.id === id);
      if (dev) {
        this.callbacks.onMoveCommit?.(dev);
      }
    }
  }

  _onPointerCancel() {
    if (!this.draggingId) return;
    this.draggingId = null;
    this.dragMoved = false;
    this._releaseCapture();
    this.draw();
  }

  draw() {
    const ctx = this.ctx;
    const cw = this.cssWidth || 0;
    const ch = this.cssHeight || 0;
    if (cw <= 0 || ch <= 0) return;
    const { x0, y0, w, h } = this._stageRect();

    ctx.clearRect(0, 0, cw, ch);

    ctx.fillStyle = "#060912";
    ctx.fillRect(0, 0, cw, ch);

    // Subtle grid lines
    ctx.strokeStyle = "rgba(40, 56, 94, 0.35)";
    ctx.lineWidth = 1;
    for (let i = 0; i <= 4; i++) {
      const gx = x0 + (w * i) / 4;
      ctx.beginPath();
      ctx.moveTo(gx, y0);
      ctx.lineTo(gx, y0 + h);
      ctx.stroke();
    }
    for (let j = 0; j <= 4; j++) {
      const gy = y0 + (h * j) / 4;
      ctx.beginPath();
      ctx.moveTo(x0, gy);
      ctx.lineTo(x0 + w, gy);
      ctx.stroke();
    }

    // Center axis (Drop / Sweep origin)
    ctx.strokeStyle = "rgba(0, 212, 255, 0.22)";
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(x0 + w / 2, y0);
    ctx.lineTo(x0 + w / 2, y0 + h);
    ctx.stroke();
    ctx.setLineDash([]);

    ctx.strokeStyle = "#1d2a47";
    ctx.lineWidth = 1.5;
    ctx.strokeRect(x0, y0, w, h);

    // Orientation labels
    ctx.fillStyle = "#5c6d92";
    ctx.font = "600 10px 'Segoe UI', sans-serif";
    ctx.textAlign = "center";
    ctx.fillText("HINTEN / WAND / DECKE", x0 + w / 2, 15);
    ctx.fillText("VORNE / SCHREIBTISCH / PC", x0 + w / 2, ch - 8);
    ctx.textAlign = "left";
    ctx.fillText("LINKS", x0 + 4, y0 + 13);
    ctx.textAlign = "right";
    ctx.fillText("RECHTS", x0 + w - 4, y0 + 13);

    // Draw every configured device with its live rendered LED colors!
    for (const dev of this.devices) {
      const tel = this.telemetryById.get(dev.id);
      const zones = tel?.previewZones || [];
      const isSelected = dev.id === this.selectedId;
      const isPoint = (dev.zoneCount || 1) <= 1;
      const { px, py } = this._toPixel(dev.x ?? 0.5, dev.y ?? 0.5);

      ctx.save();
      ctx.globalAlpha = dev.enabled ? 1.0 : 0.35;

      let labelCenterX = px;

      if (isPoint) {
        const [r, g, b] = zones[0] || [45, 65, 110];
        const lum = Math.max(r, g, b);
        if (lum > 18) {
          const grad = ctx.createRadialGradient(px, py, 3, px, py, 30);
          grad.addColorStop(0, `rgba(${r},${g},${b},0.65)`);
          grad.addColorStop(1, `rgba(${r},${g},${b},0)`);
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(px, py, 30, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.fillStyle = `rgb(${r},${g},${b})`;
        ctx.beginPath();
        ctx.arc(px, py, 11, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = isSelected ? "#00d4ff" : tel?.lastError ? "#ff3b5c" : "#ffffff";
        ctx.lineWidth = isSelected ? 2.5 : 1.3;
        ctx.stroke();
      } else {
        const { leftX, rightX, centerX } = this._barBoundsPx(dev);
        labelCenterX = centerX;
        const barW = Math.max(20, rightX - leftX);
        const barH = 14;
        const topY = py - barH / 2;

        ctx.fillStyle = "#0a1020";
        ctx.fillRect(leftX - 2, topY - 2, barW + 4, barH + 4);

        const segCount = Math.max(1, zones.length || Math.min(dev.zoneCount || 10, 20));
        const segW = barW / segCount;
        for (let s = 0; s < segCount; s++) {
          const srcIdx = dev.reversed ? segCount - 1 - s : s;
          const [r, g, b] = zones[srcIdx] || [35, 55, 95];
          ctx.fillStyle = `rgb(${r},${g},${b})`;
          ctx.fillRect(leftX + s * segW + 0.5, topY, Math.max(1, segW - 1), barH);
        }

        if (zones.length > 0) {
          const mid = zones[Math.floor(zones.length / 2)];
          const peak = Math.max(mid[0], mid[1], mid[2]);
          if (peak > 25) {
            ctx.shadowColor = `rgba(${mid[0]},${mid[1]},${mid[2]},0.65)`;
            ctx.shadowBlur = 14;
          }
        }

        ctx.strokeStyle = isSelected
          ? "#00d4ff"
          : tel?.lastError
          ? "#ff3b5c"
          : "rgba(255,255,255,0.28)";
        ctx.lineWidth = isSelected ? 2.2 : 1;
        ctx.strokeRect(leftX - 2, topY - 2, barW + 4, barH + 4);
        ctx.shadowBlur = 0;

        ctx.fillStyle = "#8aa0cc";
        ctx.font = "700 9px monospace";
        ctx.textAlign = "center";
        ctx.fillText(dev.reversed ? "◄" : "►", centerX, topY - 5);
      }

      // Keep text centered on fixture and safely inside canvas bounds
      const roleLabels = {
        main: "LED-BAR",
        laser: "LASER",
        blinder: "BLINDER",
        strobe: "STROBE",
        wash: "WASH",
        accent: "ACCENT",
        "left-wing": "L-WING",
        "right-wing": "R-WING",
      };
      const roleShort = roleLabels[dev.role] || (dev.role || "main").toUpperCase();
      const label = `${dev.name} [${roleShort}]`;
      ctx.font = isSelected ? "700 10px 'Segoe UI', sans-serif" : "600 10px 'Segoe UI', sans-serif";
      const halfTextW = ctx.measureText(label).width * 0.5;
      const clampedLabelX = Math.max(x0 + halfTextW + 4, Math.min(x0 + w - halfTextW - 4, labelCenterX));
      ctx.textAlign = "center";
      ctx.fillStyle = isSelected ? "#ffffff" : "#b8c7e6";
      ctx.fillText(label, clampedLabelX, py + (isPoint ? 24 : 21));

      if (tel?.lastError) {
        ctx.fillStyle = "#ff6b85";
        ctx.font = "600 9px 'Segoe UI', sans-serif";
        ctx.fillText("OFFLINE / FEHLER", clampedLabelX, py + (isPoint ? 35 : 32));
      } else if (dev.delayMs > 0) {
        ctx.fillStyle = "#6c84b5";
        ctx.font = "600 9px monospace";
        ctx.fillText(`+${dev.delayMs}ms sync`, clampedLabelX, py + (isPoint ? 35 : 32));
      }

      ctx.restore();
    }
  }
}

window.StageCanvas = StageCanvas;
