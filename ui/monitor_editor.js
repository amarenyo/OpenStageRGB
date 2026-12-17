/**
 * OpenStageRGB Physical Monitor Layout Editor
 * Renders monitors using true physical centimeter dimensions & desk coordinates
 * (derived from EDID + user overrides), with 1.2 cm magnetic snapping and
 * full keyboard control. Zero raw hex colors: reads Tier 2 CSS custom properties.
 */
(function () {
  "use strict";

  const SNAP_THRESHOLD_CM = 1.2;

  class MonitorEditor {
    constructor(canvas, opts = {}) {
      this.canvas = canvas;
      this.ctx = canvas.getContext("2d");
      this.onSelect = opts.onSelect || (() => {});
      this.onMove = opts.onMove || (() => {});
      this.onMoveEnd = opts.onMoveEnd || (() => {});

      this.monitors = [];
      this.selectedName = null;
      this.dragging = null;
      this.snapGuides = [];
      this.view = { scale: 4, offsetX: 40, offsetY: 40, cxCm: 0, cyCm: 0 };

      this._bindEvents();
      this._observeResize();
    }

    _readTokens() {
      const s = getComputedStyle(document.documentElement);
      const get = (k, fb) => (s.getPropertyValue(k) || "").trim() || fb;
      return {
        well: get("--surface-well", "#090b0e"),
        panel: get("--surface-panel", "#15181e"),
        control: get("--surface-control", "#1d222b"),
        border: get("--border-subtle", "#2f3746"),
        borderStrong: get("--border-strong", "#6f7d96"),
        text: get("--text-primary", "#eef1f6"),
        muted: get("--text-muted", "#a7b1c2"),
        amber: get("--accent-primary", "#f5a623"),
        amberTint: get("--accent-primary-tint", "rgba(245, 166, 35, 0.14)"),
        cyan: get("--accent-secondary", "#38d9f5"),
        cyanTint: get("--accent-secondary-tint", "rgba(56, 217, 245, 0.14)"),
        live: get("--status-success", "#2ee59d"),
        liveTint: get("--status-success-tint", "rgba(46, 229, 157, 0.14)"),
        fontSans: get("--font-sans", "Segoe UI, sans-serif"),
        fontMono: get("--font-mono", "Consolas, monospace"),
      };
    }

    setMonitors(monitors, selectedName = null) {
      this.monitors = Array.isArray(monitors) ? monitors.map((m) => ({ ...m })) : [];
      if (selectedName && this.monitors.some((m) => m.name === selectedName)) {
        this.selectedName = selectedName;
      } else if (!this.selectedName || !this.monitors.some((m) => m.name === this.selectedName)) {
        const prim = this.monitors.find((m) => m.isPrimary);
        this.selectedName = prim ? prim.name : this.monitors[0]?.name || null;
      }
      this.draw();
    }

    setSelectedName(name) {
      if (name && this.monitors.some((m) => m.name === name)) {
        this.selectedName = name;
        this.draw();
      }
    }

    resize() {
      if (!this.canvas) return;
      const rect = this.canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2.5);
      const targetW = Math.round(rect.width * dpr);
      const targetH = Math.round(rect.height * dpr);
      if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
        this.canvas.width = targetW;
        this.canvas.height = targetH;
      }
      this.draw();
    }

    _observeResize() {
      if (typeof ResizeObserver !== "undefined") {
        this._ro = new ResizeObserver(() => this.resize());
        this._ro.observe(this.canvas);
      } else {
        window.addEventListener("resize", () => this.resize());
      }
    }

    _computeViewport(cssW, cssH) {
      if (this.monitors.length === 0) {
        this.view = { scale: 4, offsetX: cssW * 0.5, offsetY: cssH * 0.5, cxCm: 0, cyCm: 0 };
        return;
      }
      let minX = Infinity;
      let maxX = -Infinity;
      let minY = Infinity;
      let maxY = -Infinity;
      for (const m of this.monitors) {
        const x = m.physXCm ?? 0;
        const y = m.physYCm ?? 0;
        const w = Math.max(m.physWidthCm || 50, 10);
        const h = Math.max(m.physHeightCm || 30, 10);
        minX = Math.min(minX, x);
        maxX = Math.max(maxX, x + w);
        minY = Math.min(minY, y);
        maxY = Math.max(maxY, y + h);
      }
      const spanW = Math.max(maxX - minX, 40);
      const spanH = Math.max(maxY - minY, 30);
      const pad = 42;
      const availW = Math.max(cssW - pad * 2, 120);
      const availH = Math.max(cssH - pad * 2, 80);
      const scale = Math.max(1.2, Math.min(availW / (spanW * 1.28), availH / (spanH * 1.38), 11));
      const cxCm = (minX + maxX) * 0.5;
      const cyCm = (minY + maxY) * 0.5;
      this.view = {
        scale,
        offsetX: cssW * 0.5 - cxCm * scale,
        offsetY: cssH * 0.5 - cyCm * scale,
        cxCm,
        cyCm,
      };
    }

    _cmToCanvas(xCm, yCm) {
      return {
        x: xCm * this.view.scale + this.view.offsetX,
        y: yCm * this.view.scale + this.view.offsetY,
      };
    }

    _canvasToCm(xPx, yPx) {
      return {
        xCm: (xPx - this.view.offsetX) / this.view.scale,
        yCm: (yPx - this.view.offsetY) / this.view.scale,
      };
    }

    _hitTest(xPx, yPx) {
      const { xCm, yCm } = this._canvasToCm(xPx, yPx);
      for (let i = this.monitors.length - 1; i >= 0; i--) {
        const m = this.monitors[i];
        const mx = m.physXCm ?? 0;
        const my = m.physYCm ?? 0;
        const mw = m.physWidthCm || 50;
        const mh = m.physHeightCm || 30;
        if (xCm >= mx && xCm <= mx + mw && yCm >= my && yCm <= my + mh) {
          return m;
        }
      }
      return null;
    }

    _applyMagneticSnap(moving, candX, candY) {
      const w = moving.physWidthCm || 50;
      const h = moving.physHeightCm || 30;
      let bestX = candX;
      let bestY = candY;
      let bestDx = SNAP_THRESHOLD_CM;
      let bestDy = SNAP_THRESHOLD_CM;
      const guides = [];
      let snapLineX = null;
      let snapLineY = null;

      for (const other of this.monitors) {
        if (other.name === moving.name) continue;
        const ox = other.physXCm ?? 0;
        const oy = other.physYCm ?? 0;
        const ow = other.physWidthCm || 50;
        const oh = other.physHeightCm || 30;

        // Horizontal candidates: flush left/right edges, matching left/right/center
        const xCandidates = [
          { val: ox - w, guide: ox },
          { val: ox + ow, guide: ox + ow },
          { val: ox, guide: ox },
          { val: ox + ow - w, guide: ox + ow },
          { val: ox + ow * 0.5 - w * 0.5, guide: ox + ow * 0.5 },
        ];
        for (const c of xCandidates) {
          const d = Math.abs(candX - c.val);
          if (d < bestDx) {
            bestDx = d;
            bestX = c.val;
            snapLineX = c.guide;
          }
        }

        // Vertical candidates: flush top/bottom/center
        const yCandidates = [
          { val: oy, guide: oy },
          { val: oy + oh - h, guide: oy + oh },
          { val: oy + oh * 0.5 - h * 0.5, guide: oy + oh * 0.5 },
          { val: oy - h, guide: oy },
          { val: oy + oh, guide: oy + oh },
        ];
        for (const c of yCandidates) {
          const d = Math.abs(candY - c.val);
          if (d < bestDy) {
            bestDy = d;
            bestY = c.val;
            snapLineY = c.guide;
          }
        }
      }

      if (snapLineX !== null) guides.push({ axis: "x", posCm: snapLineX });
      if (snapLineY !== null) guides.push({ axis: "y", posCm: snapLineY });
      this.snapGuides = guides;

      return {
        xCm: Math.round(bestX * 10) / 10,
        yCm: Math.round(bestY * 10) / 10,
      };
    }

    _bindEvents() {
      this.canvas.addEventListener("pointerdown", (e) => {
        const rect = this.canvas.getBoundingClientRect();
        const xPx = e.clientX - rect.left;
        const yPx = e.clientY - rect.top;
        const hit = this._hitTest(xPx, yPx);
        if (!hit) return;

        this.selectedName = hit.name;
        this.onSelect(hit.name);
        this.canvas.focus();

        const { xCm, yCm } = this._canvasToCm(xPx, yPx);
        this.dragging = {
          name: hit.name,
          pointerId: e.pointerId,
          grabDxCm: xCm - (hit.physXCm ?? 0),
          grabDyCm: yCm - (hit.physYCm ?? 0),
          freezeView: { ...this.view },
        };
        this.canvas.setPointerCapture(e.pointerId);
        this.draw();
      });

      this.canvas.addEventListener("pointermove", (e) => {
        if (!this.dragging) return;
        const rect = this.canvas.getBoundingClientRect();
        const xPx = e.clientX - rect.left;
        const yPx = e.clientY - rect.top;
        const fv = this.dragging.freezeView;
        const rawXCm = (xPx - fv.offsetX) / fv.scale - this.dragging.grabDxCm;
        const rawYCm = (yPx - fv.offsetY) / fv.scale - this.dragging.grabDyCm;

        const m = this.monitors.find((item) => item.name === this.dragging.name);
        if (!m) return;
        const snapped = this._applyMagneticSnap(m, rawXCm, rawYCm);
        m.physXCm = snapped.xCm;
        m.physYCm = snapped.yCm;
        this.onMove(m.name, m.physXCm, m.physYCm);
        this.draw(true);
      });

      const finishDrag = (e) => {
        if (!this.dragging) return;
        if (this.canvas.hasPointerCapture && this.canvas.hasPointerCapture(this.dragging.pointerId)) {
          try {
            this.canvas.releasePointerCapture(this.dragging.pointerId);
          } catch (_) {
            /* ignore if capture already lost */
          }
        }
        const m = this.monitors.find((item) => item.name === this.dragging.name);
        this.dragging = null;
        this.snapGuides = [];
        if (m) {
          this.onMoveEnd(m.name, m.physXCm ?? 0, m.physYCm ?? 0);
        }
        this.draw();
      };

      this.canvas.addEventListener("pointerup", finishDrag);
      this.canvas.addEventListener("pointercancel", finishDrag);

      this.canvas.addEventListener("keydown", (e) => {
        if (!this.monitors.length) return;
        if (e.key === "[" || e.key === "]") {
          e.preventDefault();
          const idx = Math.max(0, this.monitors.findIndex((m) => m.name === this.selectedName));
          const nextIdx = (idx + (e.key === "]" ? 1 : this.monitors.length - 1)) % this.monitors.length;
          this.selectedName = this.monitors[nextIdx].name;
          this.onSelect(this.selectedName);
          this.draw();
          return;
        }
        const step = e.shiftKey ? 0.2 : 1.0;
        let dx = 0;
        let dy = 0;
        if (e.key === "ArrowLeft") dx = -step;
        else if (e.key === "ArrowRight") dx = step;
        else if (e.key === "ArrowUp") dy = -step;
        else if (e.key === "ArrowDown") dy = step;
        else return;

        e.preventDefault();
        const m = this.monitors.find((item) => item.name === this.selectedName);
        if (!m) return;
        m.physXCm = Math.round(((m.physXCm ?? 0) + dx) * 10) / 10;
        m.physYCm = Math.round(((m.physYCm ?? 0) + dy) * 10) / 10;
        this.draw();
        this.onMoveEnd(m.name, m.physXCm, m.physYCm);
      });
    }

    draw(keepFreezeView = false) {
      if (!this.ctx || !this.canvas) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2.5);
      const cssW = this.canvas.width / dpr;
      const cssH = this.canvas.height / dpr;
      if (cssW <= 0 || cssH <= 0) return;

      const tk = this._readTokens();
      const ctx = this.ctx;
      ctx.save();
      ctx.scale(dpr, dpr);

      if (!keepFreezeView) {
        this._computeViewport(cssW, cssH);
      }

      // Background well
      ctx.fillStyle = tk.well;
      ctx.fillRect(0, 0, cssW, cssH);

      // 10 cm physical grid lines
      const gridStepCm = 10;
      const gridStepPx = gridStepCm * this.view.scale;
      if (gridStepPx >= 12) {
        ctx.strokeStyle = tk.border;
        ctx.globalAlpha = 0.28;
        ctx.lineWidth = 1;
        const startX = ((this.view.offsetX % gridStepPx) + gridStepPx) % gridStepPx;
        for (let x = startX; x < cssW; x += gridStepPx) {
          ctx.beginPath();
          ctx.moveTo(Math.round(x) + 0.5, 0);
          ctx.lineTo(Math.round(x) + 0.5, cssH);
          ctx.stroke();
        }
        const startY = ((this.view.offsetY % gridStepPx) + gridStepPx) % gridStepPx;
        for (let y = startY; y < cssH; y += gridStepPx) {
          ctx.beginPath();
          ctx.moveTo(0, Math.round(y) + 0.5);
          ctx.lineTo(cssW, Math.round(y) + 0.5);
          ctx.stroke();
        }
        ctx.globalAlpha = 1;
      }

      // Empty state
      if (this.monitors.length === 0) {
        ctx.fillStyle = tk.muted;
        ctx.font = `500 13px ${tk.fontSans}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText("Keine Monitore erkannt", cssW * 0.5, cssH * 0.5);
        ctx.restore();
        return;
      }

      // Magnetic snap alignment guides
      if (this.snapGuides.length > 0) {
        ctx.save();
        ctx.strokeStyle = tk.cyan;
        ctx.lineWidth = 1.25;
        ctx.setLineDash([5, 4]);
        for (const g of this.snapGuides) {
          if (g.axis === "x") {
            const p = this._cmToCanvas(g.posCm, 0);
            ctx.beginPath();
            ctx.moveTo(p.x, 0);
            ctx.lineTo(p.x, cssH);
            ctx.stroke();
          } else {
            const p = this._cmToCanvas(0, g.posCm);
            ctx.beginPath();
            ctx.moveTo(0, p.y);
            ctx.lineTo(cssW, p.y);
            ctx.stroke();
          }
        }
        ctx.restore();
      }

      // Draw each monitor in exact physical proportions
      for (const m of this.monitors) {
        const xCm = m.physXCm ?? 0;
        const yCm = m.physYCm ?? 0;
        const wCm = Math.max(m.physWidthCm || 50, 10);
        const hCm = Math.max(m.physHeightCm || 30, 10);
        const topLeft = this._cmToCanvas(xCm, yCm);
        const wPx = wCm * this.view.scale;
        const hPx = hCm * this.view.scale;

        const isSel = m.name === this.selectedName;
        const isEnabled = m.enabled !== false;

        ctx.save();
        ctx.fillStyle = !isEnabled
          ? tk.panel
          : isSel
            ? tk.amberTint
            : tk.cyanTint;
        ctx.strokeStyle = isSel
          ? tk.amber
          : isEnabled
            ? tk.cyan
            : tk.borderStrong;
        ctx.lineWidth = isSel ? 2.2 : 1.3;
        if (!isEnabled) {
          ctx.setLineDash([5, 4]);
        }

        this._roundRect(ctx, topLeft.x, topLeft.y, wPx, hPx, 6);
        ctx.fill();
        ctx.stroke();
        ctx.setLineDash([]);

        // Non-color status pill & friendly name inside monitor rectangle
        const padX = 8;
        const padY = 8;
        ctx.beginPath();
        ctx.rect(topLeft.x + 3, topLeft.y + 3, Math.max(wPx - 6, 0), Math.max(hPx - 6, 0));
        ctx.clip();

        ctx.fillStyle = isEnabled ? tk.text : tk.muted;
        ctx.font = `600 12px ${tk.fontSans}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        const label = m.friendlyName && m.friendlyName !== m.name ? `${m.friendlyName}` : m.name;
        ctx.fillText(label, topLeft.x + padX, topLeft.y + padY);

        ctx.fillStyle = tk.muted;
        ctx.font = `500 11px ${tk.fontMono}`;
        const diag = (m.diagonalInches || 24).toFixed(1);
        ctx.fillText(`${diag}" (${wCm.toFixed(0)}x${hCm.toFixed(0)} cm)`, topLeft.x + padX, topLeft.y + padY + 17);
        ctx.fillText(`${m.width}x${m.height}px`, topLeft.x + padX, topLeft.y + padY + 32);

        if (hPx >= 78) {
          const tags = [];
          tags.push(isEnabled ? "AKTIV" : "AUS");
          if (m.showAlbumArt !== false && isEnabled) tags.push("COVER");
          if (m.isPrimary) tags.push("HAUPT");
          ctx.fillStyle = isEnabled ? (isSel ? tk.amber : tk.cyan) : tk.muted;
          ctx.font = `700 10px ${tk.fontMono}`;
          ctx.fillText(tags.join(" · "), topLeft.x + padX, topLeft.y + hPx - 18);
        }

        ctx.restore();
      }

      // Scale bar (20 cm) at bottom-right
      const barCm = 20;
      const barPx = barCm * this.view.scale;
      const bx = cssW - 14 - barPx;
      const by = cssH - 14;
      ctx.strokeStyle = tk.borderStrong;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(bx, by - 4);
      ctx.lineTo(bx, by);
      ctx.lineTo(bx + barPx, by);
      ctx.lineTo(bx + barPx, by - 4);
      ctx.stroke();

      ctx.fillStyle = tk.muted;
      ctx.font = `600 10px ${tk.fontMono}`;
      ctx.textAlign = "right";
      ctx.textBaseline = "bottom";
      ctx.fillText("20 cm (echte Größe)", cssW - 14, by - 5);

      ctx.restore();
    }

    _roundRect(ctx, x, y, w, h, r) {
      const rr = Math.min(r, w * 0.5, h * 0.5);
      ctx.beginPath();
      ctx.moveTo(x + rr, y);
      ctx.arcTo(x + w, y, x + w, y + h, rr);
      ctx.arcTo(x + w, y + h, x, y + h, rr);
      ctx.arcTo(x, y + h, x, y, rr);
      ctx.arcTo(x, y, x + w, y, rr);
      ctx.closePath();
    }
  }

  window.MonitorEditor = MonitorEditor;
})();
