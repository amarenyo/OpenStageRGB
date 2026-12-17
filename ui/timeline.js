/**
 * Interactive Multi-Track Canvas Timeline for OpenStageRGB.
 * Lanes:
 *  - Ruler (0..26)
 *  - 3-Band Waveform + Auto-Drop Markers (26..124)
 *  - Scenes Track (124..178)
 *  - Cues Track (178..end)
 */
class TimelineEditor {
  constructor(canvas, scrollContainer, callbacks) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.scroll = scrollContainer;
    this.cb = callbacks;

    this.show = null;
    this.palettes = [];
    this.positionMs = 0;
    this.zoom = 1.0;
    this.loop = { enabled: false, startMs: 0, endMs: 0 };
    this.selected = null; // { kind: "scene" | "cue", id: string }

    this.drag = null;

    this.RULER_H = 26;
    this.WAVE_H = 98;
    this.SCENE_H = 54;

    this._bindEvents();
    this.resize();
    window.addEventListener("resize", () => this.resize());
  }

  isVisible() {
    return this.canvas.offsetParent !== null;
  }

  setPalettes(palettes) {
    this.palettes = palettes || [];
    if (this.isVisible()) this.render();
  }

  setShow(show) {
    this.show = show;
    if (this.selected && show) {
      const stillExists =
        this.selected.kind === "scene"
          ? show.scenes.some((s) => s.id === this.selected.id)
          : show.cues.some((c) => c.id === this.selected.id);
      if (!stillExists) {
        this.selected = null;
        this.cb.onSelect?.(null);
      }
    } else if (!show) {
      this.selected = null;
      this.cb.onSelect?.(null);
    }
    if (this.isVisible()) this.render();
  }

  /** Batched playback update — skips repaint when hidden, unchanged, or actively dragging. */
  updatePlayback(posMs, loopEnabled, loopStartMs, loopEndMs, isPlaying) {
    let dirty = false;

    if (this.drag?.type !== "scrub" && posMs !== this.positionMs) {
      this.positionMs = posMs;
      dirty = true;
    }

    if (
      this.drag?.type !== "loop" &&
      (this.loop.enabled !== loopEnabled ||
        this.loop.startMs !== loopStartMs ||
        this.loop.endMs !== loopEndMs)
    ) {
      this.loop = { enabled: loopEnabled, startMs: loopStartMs, endMs: loopEndMs };
      dirty = true;
    }

    if (!dirty || !this.isVisible()) return;

    // Smooth auto-scroll when zoomed in during playback
    if (isPlaying && this.zoom > 1.01) {
      const px = this.msToX(this.positionMs);
      const viewLeft = this.scroll.scrollLeft;
      const viewW = this.scroll.clientWidth;
      if (px > viewLeft + viewW * 0.85 || px < viewLeft + viewW * 0.05) {
        this.scroll.scrollLeft = Math.max(0, px - viewW * 0.2);
      }
    }

    this.render();
  }

  setLoop(enabled, startMs, endMs) {
    this.loop = { enabled, startMs, endMs };
    if (this.isVisible()) this.render();
  }

  setZoom(nextZoom, anchorRatio = null) {
    const clamped = Math.max(1, Math.min(16, nextZoom));
    if (Math.abs(clamped - this.zoom) < 0.001) return;

    const oldW = Math.max(1, this.cssWidth);
    const viewW = this.scroll.clientWidth;
    const focusX =
      anchorRatio !== null
        ? anchorRatio * oldW
        : this.msToX(this.positionMs);
    const focusScreenOffset = focusX - this.scroll.scrollLeft;

    this.zoom = clamped;
    this.resize();

    const newFocusX = (focusX / oldW) * this.cssWidth;
    if (focusScreenOffset >= 0 && focusScreenOffset <= viewW) {
      this.scroll.scrollLeft = Math.max(0, newFocusX - focusScreenOffset);
    } else {
      this.scroll.scrollLeft = Math.max(0, newFocusX - viewW * 0.35);
    }
  }

  getDurationMs() {
    return Math.max(10_000, this.show?.durationMs || 60_000);
  }

  msToX(ms) {
    return (ms / this.getDurationMs()) * this.cssWidth;
  }

  xToMs(x) {
    const w = Math.max(1, this.cssWidth);
    return Math.round(Math.max(0, Math.min(1, x / w)) * this.getDurationMs());
  }

  resize() {
    const rect = this.scroll.getBoundingClientRect();
    const baseW = Math.max(600, rect.width - 2);
    const h = Math.max(230, rect.height - 2);
    this.cssWidth = Math.round(baseW * this.zoom);
    this.cssHeight = Math.round(h);

    const dpr = window.devicePixelRatio || 1;
    this.canvas.style.width = `${this.cssWidth}px`;
    this.canvas.style.height = `${this.cssHeight}px`;
    this.canvas.width = Math.round(this.cssWidth * dpr);
    this.canvas.height = Math.round(this.cssHeight * dpr);
    this.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.render();
  }

  _laneBounds() {
    const rulerTop = 0;
    const waveTop = this.RULER_H;
    const sceneTop = waveTop + this.WAVE_H;
    const cueTop = sceneTop + this.SCENE_H;
    const cueH = Math.max(48, this.cssHeight - cueTop);
    return { rulerTop, waveTop, sceneTop, cueTop, cueH };
  }

  _readTheme() {
    const cs = getComputedStyle(document.documentElement);
    const tok = (name, fallback) => cs.getPropertyValue(name).trim() || fallback;
    return {
      well: tok("--surface-well", "#090b0e"),
      panel: tok("--surface-panel", "#15181e"),
      control: tok("--surface-control", "#1d222b"),
      borderSubtle: tok("--border-subtle", "#2f3746"),
      borderStrong: tok("--border-strong", "#6f7d96"),
      textBright: tok("--text-bright", "#ffffff"),
      textPrimary: tok("--text-primary", "#eef1f6"),
      textMuted: tok("--text-muted", "#a7b1c2"),
      accentPrimary: tok("--accent-primary", "#f5a623"),
      accentSecondary: tok("--accent-secondary", "#38d9f5"),
      accentSecondaryTint: tok("--accent-secondary-tint", "rgba(56, 217, 245, 0.14)"),
      danger: tok("--status-danger", "#ff6b7d"),
      overdrive: tok("--status-overdrive", "#ff7b47"),
      success: tok("--status-success", "#2ee59d"),
      roleWash: tok("--role-wash", "#6cb4ff"),
      fontSans: tok("--font-sans", "'Segoe UI', sans-serif"),
      fontMono: tok("--font-mono", "'Cascadia Mono', Consolas, monospace"),
    };
  }

  _cueColor(cue, t = this._readTheme()) {
    switch (cue) {
      case "flash": return t.textBright;
      case "drop": return t.accentSecondary;
      case "strobe": return t.roleWash;
      case "blackout": return t.danger;
      case "buildup": return t.accentPrimary;
      case "left-hit": return t.overdrive;
      case "right-hit": return t.accentPrimary;
      case "sweep-left":
      case "sweep-right": return t.roleWash;
      case "glitch": return t.success;
      default: return t.textMuted;
    }
  }

  _isOneShotCue(cue) {
    return cue === "drop" || cue === "sweep-left" || cue === "sweep-right";
  }

  _hitTest(x, y) {
    if (!this.show) return null;
    const { sceneTop, cueTop, cueH } = this._laneBounds();

    if (y >= sceneTop && y < cueTop) {
      for (let i = this.show.scenes.length - 1; i >= 0; i--) {
        const s = this.show.scenes[i];
        const x1 = this.msToX(s.startMs);
        const x2 = Math.max(x1 + 10, this.msToX(s.endMs));
        const cw = x2 - x1;
        if (x >= x1 - 4 && x <= x2 + 4) {
          if (cw >= 22) {
            const handle = Math.min(6, cw * 0.22);
            if (Math.abs(x - x1) <= handle) return { kind: "scene", item: s, mode: "resize-left" };
            if (Math.abs(x - x2) <= handle) return { kind: "scene", item: s, mode: "resize-right" };
          }
          return { kind: "scene", item: s, mode: "move" };
        }
      }
    }

    if (y >= cueTop && y <= cueTop + cueH) {
      for (let i = this.show.cues.length - 1; i >= 0; i--) {
        const c = this.show.cues[i];
        const x1 = this.msToX(c.startMs);
        const isOneShot = this._isOneShotCue(c.cue) || c.endMs <= c.startMs + 30;
        if (isOneShot) {
          if (Math.abs(x - x1) <= 10) {
            return { kind: "cue", item: c, mode: "move" };
          }
        } else {
          const x2 = Math.max(x1 + 10, this.msToX(c.endMs));
          const cw = x2 - x1;
          if (x >= x1 - 4 && x <= x2 + 4) {
            if (cw >= 22) {
              const handle = Math.min(6, cw * 0.22);
              if (Math.abs(x - x1) <= handle) return { kind: "cue", item: c, mode: "resize-left" };
              if (Math.abs(x - x2) <= handle) return { kind: "cue", item: c, mode: "resize-right" };
            }
            return { kind: "cue", item: c, mode: "move" };
          }
        }
      }
    }

    return null;
  }

  _bindEvents() {
    this.canvas.addEventListener("pointerdown", (e) => {
      if (!this.show) return;
      const rect = this.canvas.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const y = e.clientY - rect.top;
      this.canvas.setPointerCapture(e.pointerId);

      const { waveTop, sceneTop } = this._laneBounds();

      // Shift+Drag on ruler/waveform creates A/B loop region
      if (e.shiftKey && y < sceneTop) {
        const ms = this.xToMs(x);
        this.drag = { type: "loop", anchorMs: ms };
        this.setLoop(true, ms, ms + 500);
        return;
      }

      const hit = this._hitTest(x, y);
      if (hit) {
        this.selected = { kind: hit.kind, id: hit.item.id };
        this.cb.onSelect?.(this.selected);
        this.drag = {
          type: hit.kind,
          mode: hit.mode,
          item: { ...hit.item },
          originX: x,
          origStart: hit.item.startMs,
          origEnd: hit.item.endMs,
          moved: false,
        };
        this.render();
        return;
      }

      // Click on ruler or waveform => scrub playhead
      if (y < sceneTop || y >= waveTop) {
        this.selected = null;
        this.cb.onSelect?.(null);
        const ms = this.xToMs(x);
        this.drag = { type: "scrub" };
        this.positionMs = ms;
        this.cb.onSeek?.(ms);
        this.render();
      }
    });

    this.canvas.addEventListener("pointermove", (e) => {
      if (!this.drag || !this.show) return;
      const rect = this.canvas.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const ms = this.xToMs(x);

      if (this.drag.type === "scrub") {
        this.positionMs = ms;
        this.cb.onSeek?.(ms);
        this.render();
        return;
      }

      if (this.drag.type === "loop") {
        const s = Math.min(this.drag.anchorMs, ms);
        const en = Math.max(this.drag.anchorMs, ms);
        this.setLoop(true, s, Math.max(s + 200, en));
        return;
      }

      const deltaMs = this.xToMs(x) - this.xToMs(this.drag.originX);
      if (Math.abs(x - this.drag.originX) < 3 && !this.drag.moved) return;
      this.drag.moved = true;

      const dur = this.getDurationMs();

      if (this.drag.type === "scene") {
        const target = this.show.scenes.find((s) => s.id === this.drag.item.id);
        if (!target) return;
        if (this.drag.mode === "move") {
          const len = this.drag.origEnd - this.drag.origStart;
          const ns = Math.max(0, Math.min(dur - len, Math.round(this.drag.origStart + deltaMs)));
          target.startMs = ns;
          target.endMs = ns + len;
        } else if (this.drag.mode === "resize-left") {
          target.startMs = Math.max(
            0,
            Math.min(this.drag.origEnd - 200, Math.round(this.drag.origStart + deltaMs))
          );
        } else if (this.drag.mode === "resize-right") {
          target.endMs = Math.min(
            dur,
            Math.max(this.drag.origStart + 200, Math.round(this.drag.origEnd + deltaMs))
          );
        }
        this.render();
      } else if (this.drag.type === "cue") {
        const target = this.show.cues.find((c) => c.id === this.drag.item.id);
        if (!target) return;
        const len = this.drag.origEnd - this.drag.origStart;
        if (this.drag.mode === "move") {
          const ns = Math.max(0, Math.min(dur - len, Math.round(this.drag.origStart + deltaMs)));
          target.startMs = ns;
          target.endMs = ns + len;
        } else if (this.drag.mode === "resize-left") {
          target.startMs = Math.max(
            0,
            Math.min(this.drag.origEnd - 80, Math.round(this.drag.origStart + deltaMs))
          );
        } else if (this.drag.mode === "resize-right") {
          target.endMs = Math.min(
            dur,
            Math.max(this.drag.origStart + 80, Math.round(this.drag.origEnd + deltaMs))
          );
        }
        this.render();
      }
    });

    const endDrag = () => {
      if (!this.drag || !this.show) return;
      const d = this.drag;
      this.drag = null;

      if (d.type === "loop") {
        this.cb.onLoopChange?.(this.loop.enabled, this.loop.startMs, this.loop.endMs);
      } else if (d.type === "scene" && d.moved) {
        const target = this.show.scenes.find((s) => s.id === d.item.id);
        if (target && (target.startMs !== d.origStart || target.endMs !== d.origEnd)) {
          this.cb.onSceneEdited?.(target);
        }
      } else if (d.type === "cue" && d.moved) {
        const target = this.show.cues.find((c) => c.id === d.item.id);
        if (target && (target.startMs !== d.origStart || target.endMs !== d.origEnd)) {
          this.cb.onCueEdited?.(target);
        }
      }
    };

    this.canvas.addEventListener("pointerup", endDrag);
    this.canvas.addEventListener("pointercancel", endDrag);

    // Double-click on Scene or Cue lane creates a new clip at cursor
    this.canvas.addEventListener("dblclick", (e) => {
      if (!this.show) return;
      const rect = this.canvas.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const y = e.clientY - rect.top;
      const ms = this.xToMs(x);
      const { sceneTop, cueTop } = this._laneBounds();

      if (y >= sceneTop && y < cueTop) {
        this.cb.onCreateSceneAt?.(ms);
      } else if (y >= cueTop) {
        this.cb.onCreateCueAt?.(ms);
      }
    });

    // Keyboard seeking on focused timeline canvas
    this.canvas.addEventListener("keydown", (e) => {
      if (!this.show) return;
      const dur = this.getDurationMs();
      const step = e.shiftKey ? 5000 : 1000;
      let nextMs = null;
      if (e.key === "ArrowLeft") {
        nextMs = Math.max(0, this.positionMs - step);
      } else if (e.key === "ArrowRight") {
        nextMs = Math.min(dur, this.positionMs + step);
      } else if (e.key === "Home") {
        nextMs = 0;
      } else if (e.key === "End") {
        nextMs = dur;
      }
      if (nextMs !== null) {
        e.preventDefault();
        this.positionMs = nextMs;
        this.cb.onSeek?.(nextMs);
        this.render();
      }
    });

    // Ctrl + Wheel zoom anchored to mouse cursor
    this.scroll.addEventListener(
      "wheel",
      (e) => {
        if (!e.ctrlKey) return;
        e.preventDefault();
        const rect = this.canvas.getBoundingClientRect();
        const anchorRatio = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, this.cssWidth)));
        const factor = e.deltaY < 0 ? 1.25 : 0.8;
        const nextZoom = Math.max(1, Math.min(16, this.zoom * factor));
        this.setZoom(nextZoom, anchorRatio);
        this.cb.onZoomChange?.(nextZoom);
      },
      { passive: false }
    );
  }

  render() {
    const ctx = this.ctx;
    const w = this.cssWidth;
    const h = this.cssHeight;
    if (!w || !h) return;

    const t = this._readTheme();
    const { waveTop, sceneTop, cueTop, cueH } = this._laneBounds();

    ctx.fillStyle = t.well;
    ctx.fillRect(0, 0, w, h);

    ctx.fillStyle = t.panel;
    ctx.fillRect(0, 0, w, this.RULER_H);
    ctx.fillStyle = t.control;
    ctx.fillRect(0, sceneTop, w, this.SCENE_H);
    ctx.fillStyle = t.well;
    ctx.fillRect(0, cueTop, w, cueH);

    ctx.strokeStyle = t.borderSubtle;
    ctx.lineWidth = 1;
    [waveTop, sceneTop, cueTop].forEach((y) => {
      ctx.beginPath();
      ctx.moveTo(0, y + 0.5);
      ctx.lineTo(w, y + 0.5);
      ctx.stroke();
    });

    if (!this.show) {
      ctx.fillStyle = t.textMuted;
      ctx.font = `13px ${t.fontSans}`;
      ctx.textAlign = "center";
      ctx.fillText(
        "Ziehe eine MP3 / FLAC hierher oder wähle links eine Show aus",
        w / 2,
        h / 2
      );
      ctx.textAlign = "left";
      return;
    }

    const durMs = this.getDurationMs();

    // 1. Time grid & ruler ticks
    const stepMs = this._pickTickStep(durMs, w);
    ctx.font = `10px ${t.fontMono}`;
    for (let time = 0; time <= durMs; time += stepMs) {
      const x = this.msToX(time);
      ctx.strokeStyle = t.borderSubtle;
      ctx.beginPath();
      ctx.moveTo(x + 0.5, this.RULER_H);
      ctx.lineTo(x + 0.5, h);
      ctx.stroke();

      ctx.strokeStyle = t.borderStrong;
      ctx.beginPath();
      ctx.moveTo(x + 0.5, 16);
      ctx.lineTo(x + 0.5, this.RULER_H);
      ctx.stroke();

      ctx.fillStyle = t.textMuted;
      ctx.fillText(this._formatTime(time), x + 4, 14);
    }

    // Loop highlight
    if (this.loop.enabled && this.loop.endMs > this.loop.startMs) {
      const lx1 = this.msToX(this.loop.startMs);
      const lx2 = this.msToX(this.loop.endMs);
      ctx.fillStyle = t.accentSecondaryTint;
      ctx.fillRect(lx1, 0, lx2 - lx1, h);
      ctx.fillStyle = t.accentSecondary;
      ctx.fillRect(lx1, 0, lx2 - lx1, 3);
    }

    // 2. 3-Band Color Waveform
    this._drawWaveform(ctx, w, waveTop, this.WAVE_H, t);

    // Auto-drop suggestion markers
    if (this.show.autoMarkers && this.show.autoMarkers.length > 0) {
      ctx.fillStyle = t.accentPrimary;
      for (const m of this.show.autoMarkers) {
        const mx = this.msToX(m);
        ctx.beginPath();
        ctx.moveTo(mx, waveTop + 2);
        ctx.lineTo(mx - 4, waveTop + 10);
        ctx.lineTo(mx + 4, waveTop + 10);
        ctx.closePath();
        ctx.fill();
      }
    }

    // 3. Scenes Track
    for (const clip of this.show.scenes || []) {
      const x1 = this.msToX(clip.startMs);
      const x2 = Math.max(x1 + 8, this.msToX(clip.endMs));
      const cw = x2 - x1;
      const pal = this.palettes[clip.paletteIndex % Math.max(1, this.palettes.length)];
      const c1 = pal ? `rgb(${pal.primary.r},${pal.primary.g},${pal.primary.b})` : t.roleWash;
      const c2 = pal ? `rgb(${pal.secondary.r},${pal.secondary.g},${pal.secondary.b})` : t.accentSecondary;

      const grad = ctx.createLinearGradient(x1, sceneTop, x2, sceneTop);
      grad.addColorStop(0, c1);
      grad.addColorStop(1, c2);

      const isSel = this.selected?.kind === "scene" && this.selected.id === clip.id;
      ctx.save();
      ctx.globalAlpha = isSel ? 0.55 : 0.35;
      ctx.fillStyle = grad;
      ctx.fillRect(x1 + 1, sceneTop + 6, Math.max(4, cw - 2), this.SCENE_H - 12);
      ctx.restore();

      ctx.strokeStyle = isSel ? t.textBright : c2;
      ctx.lineWidth = isSel ? 2 : 1;
      ctx.strokeRect(x1 + 1, sceneTop + 6, Math.max(4, cw - 2), this.SCENE_H - 12);

      if (cw > 36) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(x1 + 4, sceneTop + 6, cw - 8, this.SCENE_H - 12);
        ctx.clip();
        ctx.fillStyle = t.textPrimary;
        ctx.font = `600 11px ${t.fontSans}`;
        ctx.fillText(
          `${clip.scene.toUpperCase()} • ${pal ? pal.name : "Palette"}`,
          x1 + 7,
          sceneTop + 26
        );
        ctx.fillStyle = t.textMuted;
        ctx.font = `10px ${t.fontMono}`;
        ctx.fillText(`${Math.round((clip.dimmer ?? 1) * 100)}%`, x1 + 7, sceneTop + 40);
        ctx.restore();
      }
    }

    // 4. Cues Track
    const cuePadY = 10;
    const cueBarH = Math.min(34, cueH - cuePadY * 2);
    for (const ev of this.show.cues || []) {
      const x1 = this.msToX(ev.startMs);
      const isOneShot = this._isOneShotCue(ev.cue) || ev.endMs <= ev.startMs + 30;
      const col = this._cueColor(ev.cue, t);
      const isSel = this.selected?.kind === "cue" && this.selected.id === ev.id;

      if (isOneShot) {
        const cy = cueTop + cueH / 2;
        ctx.fillStyle = col;
        ctx.beginPath();
        ctx.moveTo(x1, cy - 13);
        ctx.lineTo(x1 + 8, cy);
        ctx.lineTo(x1, cy + 13);
        ctx.lineTo(x1 - 8, cy);
        ctx.closePath();
        ctx.fill();
        if (isSel) {
          ctx.strokeStyle = t.textBright;
          ctx.lineWidth = 2;
          ctx.stroke();
        }
        ctx.fillStyle = t.textPrimary;
        ctx.font = `600 9px ${t.fontMono}`;
        ctx.fillText(ev.cue.toUpperCase(), x1 + 10, cy + 3);
      } else {
        const x2 = Math.max(x1 + 10, this.msToX(ev.endMs));
        const cw = x2 - x1;
        ctx.save();
        ctx.globalAlpha = isSel ? 0.55 : 0.35;
        ctx.fillStyle = col;
        ctx.fillRect(x1, cueTop + cuePadY, cw, cueBarH);
        ctx.restore();

        ctx.strokeStyle = isSel ? t.textBright : col;
        ctx.lineWidth = isSel ? 2 : 1.2;
        ctx.strokeRect(x1, cueTop + cuePadY, cw, cueBarH);

        if (cw > 26) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(x1 + 3, cueTop + cuePadY, cw - 6, cueBarH);
          ctx.clip();
          ctx.fillStyle = t.textBright;
          ctx.font = `700 10px ${t.fontMono}`;
          ctx.fillText(ev.cue.toUpperCase(), x1 + 5, cueTop + cuePadY + cueBarH / 2 + 4);
          ctx.restore();
        }
      }
    }

    // Track labels
    ctx.fillStyle = t.textMuted;
    ctx.font = `700 9px ${t.fontSans}`;
    ctx.fillText("WAVEFORM", 6, waveTop + 12);
    ctx.fillText("SCENES", 6, sceneTop + 13);
    ctx.fillText("CUES", 6, cueTop + 13);

    // 5. Playhead
    const px = this.msToX(this.positionMs);
    ctx.strokeStyle = t.danger;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(px, 0);
    ctx.lineTo(px, h);
    ctx.stroke();

    ctx.fillStyle = t.danger;
    ctx.beginPath();
    ctx.moveTo(px - 6, 0);
    ctx.lineTo(px + 6, 0);
    ctx.lineTo(px, 10);
    ctx.closePath();
    ctx.fill();
  }

  _drawWaveform(ctx, w, top, height, t = this._readTheme()) {
    const wf = this.show?.waveform;
    if (!wf || !wf.peaksTotal || wf.peaksTotal.length === 0) {
      ctx.fillStyle = t.textMuted;
      ctx.font = `11px ${t.fontSans}`;
      ctx.fillText(
        "Keine lokale Waveform (YT-Music-Show — nutze REC zum Live-Aufnehmen)",
        16,
        top + height / 2
      );
      return;
    }

    const n = wf.peaksTotal.length;
    const midY = top + height / 2;
    const halfH = height * 0.44;
    const barW = Math.max(1, w / n);

    for (let i = 0; i < n; i++) {
      const x = (i / n) * w;
      const tot = wf.peaksTotal[i] / 255;
      const low = (wf.peaksLow[i] || 0) / 255;
      const mid = (wf.peaksMid[i] || 0) / 255;
      const high = (wf.peaksHigh[i] || 0) / 255;

      const r = Math.min(255, Math.round(mid * 210 + high * 220));
      const g = Math.min(255, Math.round(low * 190 + high * 225));
      const b = Math.min(255, Math.round(low * 255 + mid * 170 + high * 240));

      const bh = Math.max(2, tot * halfH);
      ctx.fillStyle = `rgba(${r},${g},${b},0.85)`;
      ctx.fillRect(x, midY - bh, Math.max(1, barW - 0.3), bh * 2);
    }

    ctx.strokeStyle = t.borderSubtle;
    ctx.beginPath();
    ctx.moveTo(0, midY);
    ctx.lineTo(w, midY);
    ctx.stroke();
  }

  _pickTickStep(durMs, widthPx) {
    const candidates = [1000, 2000, 5000, 10000, 15000, 30000, 60000];
    for (const c of candidates) {
      const pxPerTick = (c / durMs) * widthPx;
      if (pxPerTick >= 65) return c;
    }
    return 60000;
  }

  _formatTime(ms) {
    const totalSec = Math.floor(ms / 1000);
    const min = Math.floor(totalSec / 60);
    const sec = totalSec % 60;
    return `${min}:${String(sec).padStart(2, "0")}`;
  }
}

window.TimelineEditor = TimelineEditor;
