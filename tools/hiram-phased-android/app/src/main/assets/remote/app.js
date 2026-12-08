"use strict";

(() => {
  const $ = (id) => document.getElementById(id);

  const elSubtitle = $("subtitle");
  const elSsePill = $("sse-pill");
  const elLockPill = $("lock-pill");
  const elLinkDots = $("link-dots");
  const elToast = $("cmd-toast");
  const elVfo = $("vfo-input");
  const elAgc = $("agc-range");
  const elAgcLabel = $("agc-label");
  const elPanafall = $("panafall-canvas");
  const elPanafallMeta = $("panafall-meta");
  const elPolar = $("polar-canvas");
  const elGeom = $("geom-canvas");
  const elElCut = $("elcut-canvas");
  const elSigAz = $("sig-az-label");
  const elPolarMode = $("btn-polar-mode");
  const elChkRef = $("chk-ref-track");
  const elAz = $("az-range");
  const elAzLabel = $("az-label");
  const elEl = $("el-range");
  const elElLabel = $("el-label");
  const elElRow = $("el-row");
  const elBeaconRate = $("beacon-rate");
  const elBeaconStatus = $("beacon-status");
  const elBeaconCal = $("beacon-cal");
  const elChkBeacon = $("chk-beacon-on");
  const elVga = $("vga-range");
  const elVgaLabel = $("vga-label");
  const elRefOff = $("refoff-range");
  const elRefOffLabel = $("refoff-label");
  const elChk3d = $("chk-3d");
  const elSpacing = $("spacing-range");
  const elSpacingLabel = $("spacing-label");
  const elNodesTbody = $("nodes-tbody");
  const elEventList = $("event-list");
  const elEventCount = $("event-count");
  const elBtnAudio = $("btn-audio");
  const elBtnRec = $("btn-record");
  const elTcpInput = $("tcp-input");
  const elTrimInput = $("trim-input");
  const elZNodeSel = $("z-node-sel");
  const elZValInput = $("z-val-input");
  const elCwPitch = $("cwpitch-range");
  const elCwPitchLabel = $("cwpitch-label");
  const elCwOff = $("cwoff-range");
  const elCwOffLabel = $("cwoff-label");
  const elManPhase = $("manphase-range");
  const elManPhaseLabel = $("manphase-label");
  const elManGain = $("mangain-range");
  const elManGainLabel = $("mangain-label");
  const elFfwFile = $("ffw-file");
  const elFfwStatus = $("ffw-upload-status");

  let lastSnap = null;
  let recording = false;
  let recordedLines = [];
  let toastTimer = null;
  let draggingControl = false;

  // Waterfall offscreen buffer (256 x 72)
  const wfCols = 256;
  const wfRows = 72;
  const wfOff = document.createElement("canvas");
  wfOff.width = wfCols;
  wfOff.height = wfRows;
  const wfCtx = wfOff.getContext("2d");
  const wfImg = wfCtx.createImageData(wfCols, wfRows);
  for (let i = 0; i < wfImg.data.length; i += 4) {
    wfImg.data[i] = 7;
    wfImg.data[i + 1] = 11;
    wfImg.data[i + 2] = 20;
    wfImg.data[i + 3] = 255;
  }
  wfCtx.putImageData(wfImg, 0, 0);

  function showToast(text) {
    elToast.textContent = text;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      elToast.textContent = "";
    }, 3200);
  }

  async function sendCmd(payload) {
    try {
      const resp = await fetch("/api/cmd", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const data = await resp.json();
      if (data.ok) {
        showToast(data.message || "ok");
      } else {
        showToast("ERR: " + (data.error || "failed"));
      }
    } catch (err) {
      showToast("NET ERR: " + err.message);
    }
  }

  function wfColor(t) {
    const c = Math.max(0, Math.min(1, t));
    if (c < 0.25) {
      const u = c / 0.25;
      return [7 + 12 * u, 11 + 30 * u, 22 + 78 * u];
    }
    if (c < 0.55) {
      const u = (c - 0.25) / 0.30;
      return [19 + 15 * u, 41 + 148 * u, 100 + 135 * u];
    }
    if (c < 0.80) {
      const u = (c - 0.55) / 0.25;
      return [34 + 216 * u, 189 + 10 * u, 235 - 190 * u];
    }
    const u = (c - 0.80) / 0.20;
    return [255, 199 + 56 * u, 45 + 205 * u];
  }

  function drawPanafall(s) {
    const ctx = elPanafall.getContext("2d");
    const w = elPanafall.width;
    const h = elPanafall.height;
    const specH = Math.floor(h * 0.54);
    const floorDb = -82;
    const rangeDb = 65;

    // Shift waterfall down by 1 row
    const d = wfImg.data;
    d.copyWithin(wfCols * 4, 0, (wfRows - 1) * wfCols * 4);
    const comb = s.specCombDb || [];
    for (let i = 0; i < Math.min(wfCols, comb.length); i++) {
      const norm = (comb[i] - floorDb) / rangeDb;
      const [r, g, b] = wfColor(norm);
      const o = i * 4;
      d[o] = r;
      d[o + 1] = g;
      d[o + 2] = b;
      d[o + 3] = 255;
    }
    wfCtx.putImageData(wfImg, 0, 0);

    ctx.fillStyle = "#090e18";
    ctx.fillRect(0, 0, w, h);

    // Grid
    ctx.strokeStyle = "#1c293e";
    ctx.lineWidth = 1;
    for (let i = 1; i <= 3; i++) {
      const y = (specH * i) / 4;
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
      const x = (w * i) / 4;
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
    }

    // Waterfall bitmap
    ctx.drawImage(wfOff, 0, specH + 2, w, h - specH - 2);

    // Reference trace (amber) + Combined trace (cyan)
    const ref = s.specRefDb || [];
    function drawTrace(arr, color, width) {
      if (!arr.length) return;
      ctx.strokeStyle = color;
      ctx.lineWidth = width;
      ctx.beginPath();
      for (let i = 0; i < arr.length; i++) {
        const x = (w * i) / Math.max(1, arr.length - 1);
        const n = Math.max(0, Math.min(1, (arr[i] - floorDb) / rangeDb));
        const y = specH * (1 - n);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    drawTrace(ref, "rgba(245, 158, 11, 0.65)", 1.5);
    drawTrace(comb, "#38bdf8", 2.2);

    const half = Math.max(50, s.rateHz * 0.5);
    // CW cursor (cyan vertical)
    const cwX = Math.max(0, Math.min(1, 0.5 + s.cwOffsetHz / (2 * half))) * w;
    ctx.strokeStyle = "rgba(34, 211, 238, 0.85)";
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(cwX, 0);
    ctx.lineTo(cwX, h);
    ctx.stroke();

    // Ref Lock marker (magenta)
    if (s.refTrack) {
      const rx = Math.max(0, Math.min(1, 0.5 + s.refOffsetHz / (2 * half))) * w;
      ctx.strokeStyle = "rgba(232, 121, 249, 0.85)";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(rx, 0);
      ctx.lineTo(rx, specH);
      ctx.stroke();
    }

    elPanafallMeta.textContent =
      `±${Math.round(half)} Hz · CW ${s.cwOffsetHz >= 0 ? "+" : ""}${s.cwOffsetHz.toFixed(0)} Hz · Δ ${s.floorDeltaDb >= 0 ? "+" : ""}${s.floorDeltaDb.toFixed(1)} dB`;
  }

  function drawPolar(s) {
    const ctx = elPolar.getContext("2d");
    const w = elPolar.width;
    const h = elPolar.height;
    const cx = w * 0.5;
    const cy = h * 0.5;
    const r = Math.min(w, h) * 0.40;

    ctx.fillStyle = "#090e18";
    ctx.fillRect(0, 0, w, h);

    // Rings & crosshairs
    ctx.strokeStyle = "#22314a";
    ctx.lineWidth = 1.2;
    for (const f of [0.33, 0.66, 1.0]) {
      ctx.beginPath();
      ctx.arc(cx, cy, r * f, 0, Math.PI * 2);
      ctx.stroke();
    }
    ctx.beginPath();
    ctx.moveTo(cx - r, cy);
    ctx.lineTo(cx + r, cy);
    ctx.moveTo(cx, cy - r);
    ctx.lineTo(cx, cy + r);
    ctx.stroke();

    ctx.fillStyle = "#94a3b8";
    ctx.font = "12px ui-monospace, monospace";
    ctx.textAlign = "center";
    ctx.fillText("N", cx, cy - r - 8);
    ctx.fillText("S", cx, cy + r + 16);
    ctx.fillText("E", cx + r + 12, cy + 4);
    ctx.fillText("W", cx - r - 12, cy + 4);

    // Capon RDF lobe
    const rdf = s.rdfNorm || [];
    if (rdf.length === 72) {
      ctx.strokeStyle = "rgba(251, 146, 60, 0.8)";
      ctx.lineWidth = 2;
      ctx.beginPath();
      for (let k = 0; k < 72; k++) {
        const ang = (k * 5 * Math.PI) / 180;
        const rad = r * (0.12 + 0.86 * rdf[k]);
        const x = cx + rad * Math.sin(ang);
        const y = cy - rad * Math.cos(ang);
        if (k === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.closePath();
      ctx.stroke();
    }

    // Beam pattern
    const pat = s.patternDb || [];
    if (pat.length === 72) {
      ctx.fillStyle = "rgba(16, 185, 129, 0.25)";
      ctx.strokeStyle = "#10b981";
      ctx.lineWidth = 2.2;
      ctx.beginPath();
      for (let k = 0; k < 72; k++) {
        const ang = (k * 5 * Math.PI) / 180;
        const norm = Math.max(0.05, Math.min(1, (pat[k] + 30) / 30));
        const rad = r * norm;
        const x = cx + rad * Math.sin(ang);
        const y = cy - rad * Math.cos(ang);
        if (k === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.closePath();
      ctx.fill();
      ctx.stroke();
    }

    // Signal azimuth line(s)
    if (s.sigAz) {
      ctx.strokeStyle = "#facc15";
      ctx.lineWidth = 2.5;
      const degs = s.sigAz.type === "unambiguous" ? [s.sigAz.deg] : [s.sigAz.deg1, s.sigAz.deg2];
      for (const deg of degs) {
        const ang = (deg * Math.PI) / 180;
        ctx.beginPath();
        ctx.moveTo(cx, cy);
        ctx.lineTo(cx + r * 0.95 * Math.sin(ang), cy - r * 0.95 * Math.cos(ang));
        ctx.stroke();
      }
      elSigAz.textContent =
        s.sigAz.type === "unambiguous"
          ? `SIG: ${s.sigAz.deg.toFixed(0)}°`
          : `SIG: ${s.sigAz.deg1.toFixed(0)}° / ${s.sigAz.deg2.toFixed(0)}°`;
    } else {
      elSigAz.textContent = "SIG: —";
    }

    // Steer / Null handle
    const isBeam = s.polarMode !== "Null";
    const hDeg = isBeam ? s.steerAzDeg : s.nullAzDeg;
    const hAng = (hDeg * Math.PI) / 180;
    const hx = cx + r * Math.sin(hAng);
    const hy = cy - r * Math.cos(hAng);
    ctx.strokeStyle = isBeam ? "#38bdf8" : "#ef4444";
    ctx.lineWidth = 2.5;
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(hx, hy);
    ctx.stroke();
    ctx.fillStyle = isBeam ? "#38bdf8" : "#ef4444";
    ctx.beginPath();
    ctx.arc(hx, hy, 7, 0, Math.PI * 2);
    ctx.fill();
  }

  function drawGeometry(s) {
    const ctx = elGeom.getContext("2d");
    const w = elGeom.width;
    const h = elGeom.height;
    const cx = w * 0.5;
    const cy = h * 0.52;

    ctx.fillStyle = "#090e18";
    ctx.fillRect(0, 0, w, h);

    // Crosshairs & N/E labels
    ctx.strokeStyle = "#1e293b";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(0, cy);
    ctx.lineTo(w, cy);
    ctx.moveTo(cx, 0);
    ctx.lineTo(cx, h);
    ctx.stroke();

    const nodes = s.nodes || [];
    if (!nodes.length) return;

    let maxCoord = 5;
    for (const n of nodes) {
      maxCoord = Math.max(maxCoord, Math.abs(n.xM || 0), Math.abs(n.yM || 0));
    }
    const maxAbs = maxCoord * 1.35;
    const scale = (Math.min(w, h) * 0.40) / maxAbs;

    // Reference radius ring
    const ringM = Math.max(2, Math.round(maxCoord));
    ctx.strokeStyle = "#22314a";
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.arc(cx, cy, ringM * scale, 0, Math.PI * 2);
    ctx.stroke();
    ctx.setLineDash([]);

    // Beam / Null direction vectors from center
    const drawDir = (deg, color) => {
      const a = (deg * Math.PI) / 180;
      const len = Math.min(w, h) * 0.43;
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.6;
      ctx.setLineDash([5, 4]);
      ctx.beginPath();
      ctx.moveTo(cx, cy);
      ctx.lineTo(cx + len * Math.sin(a), cy - len * Math.cos(a));
      ctx.stroke();
      ctx.setLineDash([]);
    };
    drawDir(s.steerAzDeg || 0, "rgba(56, 189, 248, 0.55)");
    drawDir(s.nullAzDeg || 0, "rgba(239, 68, 68, 0.45)");

    // Array polygon / line outline
    ctx.strokeStyle = "rgba(56, 189, 248, 0.55)";
    ctx.lineWidth = 2;
    ctx.beginPath();
    nodes.forEach((n, idx) => {
      const x = cx + (n.xM || 0) * scale;
      const y = cy - (n.yM || 0) * scale;
      if (idx === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    if (nodes.length >= 3 && s.layout !== "Line") ctx.closePath();
    ctx.stroke();

    // Center HackRF beacon / chair marker
    ctx.fillStyle = "#e879f9";
    ctx.beginPath();
    ctx.arc(cx, cy, 4.5, 0, Math.PI * 2);
    ctx.fill();

    // Element dots & labels
    ctx.font = "11px ui-monospace, monospace";
    ctx.textAlign = "left";
    nodes.forEach((n, idx) => {
      const x = cx + (n.xM || 0) * scale;
      const y = cy - (n.yM || 0) * scale;
      const z = Number(n.zM || 0);
      ctx.fillStyle = n.noiseSense
        ? "#f59e0b"
        : s.mode3d && Math.abs(z) > 1
        ? "#10b981"
        : "#38bdf8";
      ctx.beginPath();
      ctx.arc(x, y, 6.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = "#090e18";
      ctx.lineWidth = 1.5;
      ctx.stroke();

      ctx.fillStyle = "#e2e8f0";
      const idStr = n.radioId ? ` ${n.radioId}` : "";
      const lbl = s.mode3d ? `R${idx + 1}${idStr}(${z >= 0 ? "+" : ""}${z.toFixed(0)}m)` : `R${idx + 1}${idStr}`;
      ctx.fillText(lbl, x + 9, y + 4);
    });

    // Axis & span annotations
    ctx.fillStyle = "#94a3b8";
    ctx.font = "11px ui-monospace, monospace";
    ctx.textAlign = "center";
    ctx.fillText("N", cx, 13);
    ctx.textAlign = "right";
    ctx.fillText("E", w - 6, cy - 4);
    ctx.textAlign = "left";
    const spanTxt = `Span: ${Number(s.effectiveSpacingM || 0).toFixed(1)}m${s.mode3d ? ` · ΔZ: ${Number(s.effectiveDzM || 0).toFixed(1)}m` : " (2D)"} · R=${ringM}m`;
    ctx.fillText(spanTxt, 8, h - 7);
  }

  function drawElCut(s) {
    if (!s.mode3d) return;
    const ctx = elElCut.getContext("2d");
    const w = elElCut.width;
    const h = elElCut.height;
    ctx.fillStyle = "#090e18";
    ctx.fillRect(0, 0, w, h);

    // 0..90 deg vertical grid (30°, 60°)
    ctx.strokeStyle = "#1e293b";
    ctx.lineWidth = 1;
    for (const deg of [30, 60]) {
      const x = (deg / 90) * w;
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
    }

    const pat = s.elPatternDb || [];
    if (pat.length >= 2) {
      ctx.strokeStyle = "#10b981";
      ctx.lineWidth = 2;
      ctx.beginPath();
      for (let i = 0; i < pat.length; i++) {
        const x = (i / (pat.length - 1)) * w;
        const norm = Math.max(0, Math.min(1, (pat[i] + 30) / 30));
        const y = (h - 14) * (1 - norm) + 4;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }

    const rdf = s.elRdfNorm || [];
    if (rdf.length >= 2) {
      ctx.strokeStyle = "rgba(251, 146, 60, 0.85)";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      for (let i = 0; i < rdf.length; i++) {
        const x = (i / (rdf.length - 1)) * w;
        const y = (h - 14) * (1 - Math.max(0, Math.min(1, rdf[i]))) + 4;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }

    const elX = ((s.polarMode === "Null" ? s.nullElDeg : s.steerElDeg) / 90) * w;
    ctx.strokeStyle = s.polarMode === "Null" ? "#ef4444" : "#38bdf8";
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(elX, 0);
    ctx.lineTo(elX, h - 12);
    ctx.stroke();

    ctx.fillStyle = "#94a3b8";
    ctx.font = "10px ui-monospace, monospace";
    ctx.textAlign = "left";
    ctx.fillText("0° (horz)", 4, h - 3);
    ctx.textAlign = "center";
    ctx.fillText("45°", w * 0.5, h - 3);
    ctx.textAlign = "right";
    ctx.fillText("90° (zenith)", w - 4, h - 3);
  }

  function renderLinkDots(s) {
    elLinkDots.replaceChildren();
    (s.nodes || []).forEach((n, idx) => {
      const chip = document.createElement("span");
      chip.className = "link-chip" + (n.clipped ? " link-chip-clip" : "");
      const dot = document.createElement("span");
      dot.className = "dot dot-" + (n.health || "standby").toLowerCase();
      const lbl = document.createElement("span");
      const idStr = n.radioId ? ` ${n.radioId}` : "";
      lbl.textContent = `R${idx + 1}${idStr}${n.clipped ? "!" : ""}`;
      chip.append(dot, lbl);
      elLinkDots.appendChild(chip);
    });

    const b = s.beacon || {};
    const bChip = document.createElement("span");
    bChip.className = "link-chip";
    const bDot = document.createElement("span");
    bDot.className = "dot dot-" + (b.health || "standby").toLowerCase();
    const bLbl = document.createElement("span");
    const bTag = !b.enabled
      ? "HRF OFF"
      : b.hunting
      ? "HRF HUNT"
      : b.health === "ONLINE"
      ? "HRF TX"
      : "HRF WAIT";
    bLbl.textContent = bTag;
    bChip.append(bDot, bLbl);
    elLinkDots.appendChild(bChip);
  }

  function renderNodesTable(s) {
    elNodesTbody.replaceChildren();
    (s.nodes || []).forEach((n, idx) => {
      const tr = document.createElement("tr");

      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = n.radioId ? `R${idx + 1} ${n.radioId} (${n.label})` : `R${idx + 1} ${n.label}`;
      tr.appendChild(th);

      const addTd = (text, cls) => {
        const td = document.createElement("td");
        td.textContent = text;
        if (cls) td.className = cls;
        tr.appendChild(td);
        return td;
      };

      const expFw = s.expectedFwBuild || "";
      const fw = n.fwBuild || "";
      const fwMismatch = Boolean(fw && expFw && fw !== expFw);
      addTd(fw ? (fwMismatch ? `${fw}!` : fw) : "—", fwMismatch ? "cell-clip" : fw ? "cell-ok" : "");
      addTd(n.health || "—", n.health === "ONLINE" ? "cell-ok" : "");
      addTd(n.rssiDbm !== null && n.rssiDbm !== undefined ? `${n.rssiDbm} dBm` : "—");
      addTd(`${n.packets} / ${n.drops}`);
      addTd(
        `${Number(n.rms).toFixed(2)}${n.clipped ? ` CLIP(${n.clipCount})` : n.clipCount > 0 ? ` (${n.clipCount})` : ""}`,
        n.clipped ? "cell-clip" : ""
      );
      addTd(`${n.calDfHz >= 0 ? "+" : ""}${Number(n.calDfHz).toFixed(1)} Hz`);
      addTd(`${Number(n.calPhaseDeg).toFixed(0)}°`);
      addTd(`${Number(n.calSnrDb).toFixed(1)} dB`, n.calSnrDb >= 8 ? "cell-ok" : "");
      const fixStr = n.pntFix === 3 ? `3D(${n.pntSats})` : n.pntFix === 2 ? `2D(${n.pntSats})` : `SRCH(${n.pntSats})`;
      addTd(`${fixStr} z=${Number(n.zM).toFixed(1)}m`);
      addTd(`${n.battPct}%`);

      const tdAux = document.createElement("td");
      if (idx > 0) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "btn btn-sm" + (n.noiseSense ? " btn-active" : "");
        btn.textContent = n.noiseSense ? "AUX" : "ARR";
        btn.addEventListener("click", () => sendCmd({ cmd: "noise_sense", index: idx }));
        tdAux.appendChild(btn);
      } else {
        tdAux.textContent = "REF";
      }
      tr.appendChild(tdAux);

      elNodesTbody.appendChild(tr);
    });
  }

  function renderSnapshot(s) {
    lastSnap = s;
    if (recording) {
      recordedLines.push(JSON.stringify(s));
      elBtnRec.textContent = `STOP REC (${recordedLines.length})`;
    }

    elSubtitle.textContent =
      `${s.isLive ? "LIVE" : "SIM"} (${(s.nodes || []).length}-el) · ${(s.freqHz / 1e6).toFixed(4)} MHz · ${s.rateHz} sps · Δ${s.floorDeltaDb >= 0 ? "+" : ""}${s.floorDeltaDb.toFixed(1)} dB`;

    if (!s.refTrack) {
      elLockPill.textContent = "REF OFF";
      elLockPill.className = "pill pill-off";
    } else if (s.refLocked) {
      elLockPill.textContent = `LOCK ${s.calSnrDb.toFixed(0)}dB ${s.calDfHz0 >= 0 ? "+" : ""}${s.calDfHz0.toFixed(0)}Hz`;
      elLockPill.className = "pill pill-ok";
    } else {
      elLockPill.textContent = `SRCH ${s.calSnrDb.toFixed(0)}dB`;
      elLockPill.className = "pill pill-warn";
    }

    elBtnAudio.textContent = s.audioMuted ? "AUDIO OFF" : "AUDIO ON";
    elBtnAudio.className = "btn" + (s.audioMuted ? "" : " btn-green");

    renderLinkDots(s);
    drawPanafall(s);
    drawPolar(s);
    drawGeometry(s);
    drawElCut(s);
    renderNodesTable(s);

    // Active buttons
    document.querySelectorAll("[data-rate]").forEach((b) => {
      b.classList.toggle("btn-active", Number(b.dataset.rate) === s.rateHz);
    });
    document.querySelectorAll("[data-mode]").forEach((b) => {
      b.classList.toggle("btn-active", b.dataset.mode === s.mode);
    });
    document.querySelectorAll("[data-layout]").forEach((b) => {
      b.classList.toggle("btn-active", b.dataset.layout === s.layout);
    });
    document.querySelectorAll("[data-mrc]").forEach((b) => {
      b.classList.toggle("btn-active", b.dataset.mrc === s.mrcTarget);
    });

    const isBeam = s.polarMode !== "Null";
    elPolarMode.textContent = isBeam ? "BEAM STEER" : "NULL STEER";
    elPolarMode.className = "btn " + (isBeam ? "btn-primary" : "btn-rec-active");
    elElRow.classList.toggle("hidden", !s.mode3d);

    if (!draggingControl) {
      if (document.activeElement !== elVfo) {
        elVfo.value = (s.freqHz / 1000).toFixed(1);
      }
      elAgc.value = String(s.agcLevel);
      elAgcLabel.textContent = `SI4732 RF Attenuation: ${s.agcLevel}/10 (raise if CLIP)`;
      elChkRef.checked = Boolean(s.refTrack);
      const azVal = Math.round(isBeam ? s.steerAzDeg : s.nullAzDeg);
      elAz.value = String(azVal);
      elAzLabel.textContent = `${isBeam ? "Beam" : "Null"} AZ: ${azVal}°`;
      const elVal = Math.round(isBeam ? s.steerElDeg : s.nullElDeg);
      elEl.value = String(elVal);
      elElLabel.textContent = `${isBeam ? "Beam" : "Null"} EL: ${elVal}°`;

      const b = s.beacon || {};
      elChkBeacon.checked = Boolean(b.enabled);
      elVga.value = String(b.vgaDb ?? 8);
      elVgaLabel.textContent = `TX VGA Gain: ${b.vgaDb ?? 8} dB`;
      const halfSafe = Math.round(s.rateHz * 0.44);
      elRefOff.min = String(-halfSafe);
      elRefOff.max = String(halfSafe);
      elRefOff.value = String(Math.round(s.refOffsetHz));
      elRefOffLabel.textContent = `Ref Offset: ${s.refOffsetHz >= 0 ? "+" : ""}${Math.round(s.refOffsetHz)} Hz`;

      elChk3d.checked = Boolean(s.mode3d);
      elSpacing.value = String(Math.round(s.spacingM));
      elSpacingLabel.textContent = `Spacing: ${Number(s.spacingM).toFixed(1)} m (eff ${Number(s.effectiveSpacingM).toFixed(1)} m)`;
      if (document.activeElement !== elTrimInput) {
        elTrimInput.value = String(b.trimHz || 0);
      }
      elCwPitch.value = String(Math.round(s.cwPitchHz || 700));
      elCwPitchLabel.textContent = `CW Audio Pitch: ${Math.round(s.cwPitchHz || 700)} Hz`;
      const halfCw = Math.round(s.rateHz * 0.48);
      elCwOff.min = String(-halfCw);
      elCwOff.max = String(halfCw);
      elCwOff.value = String(Math.round(s.cwOffsetHz || 0));
      elCwOffLabel.textContent = `CW Offset: ${s.cwOffsetHz >= 0 ? "+" : ""}${Math.round(s.cwOffsetHz || 0)} Hz`;
      elManPhase.value = String(Math.round(s.manualPhaseDeg || 0));
      elManPhaseLabel.textContent = `Manual NCC-2 Phase: ${Math.round(s.manualPhaseDeg || 0)}°`;
      elManGain.value = String(Number(s.manualGainDb || 0).toFixed(1));
      elManGainLabel.textContent = `Manual NCC-2 Gain: ${Number(s.manualGainDb || 0).toFixed(1)} dB`;
    }

    const b = s.beacon || {};
    elBeaconRate.textContent = `${Number(b.txMbps || 0).toFixed(1)} MB/s`;
    elBeaconStatus.textContent = b.status || "HackRF: —";
    const huntStr = b.huntStatus ? ` · ${b.huntStatus}` : "";
    elBeaconCal.textContent = `trim ${b.trimHz >= 0 ? "+" : ""}${b.trimHz || 0} Hz (${b.ppm >= 0 ? "+" : ""}${Number(b.ppm || 0).toFixed(1)} ppm)${huntStr}`;
  }

  async function refreshEvents() {
    try {
      const resp = await fetch("/api/events");
      const data = await resp.json();
      const evs = (data.events || []).slice().reverse();
      elEventCount.textContent = String(evs.length);
      elEventList.replaceChildren();
      for (const ev of evs) {
        const li = document.createElement("li");
        const ts = document.createElement("span");
        ts.className = "event-ts";
        const d = new Date(ev.tsMs);
        ts.textContent = d.toTimeString().slice(0, 8);
        li.append(ts, document.createTextNode(ev.text));
        elEventList.appendChild(li);
      }
    } catch {
      // ignore transient poll error
    }
  }

  // Event wiring
  document.querySelectorAll("[data-band]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "tune", freq_hz: Number(btn.dataset.band) }));
  });
  $("btn-tune").addEventListener("click", () => {
    const khz = parseFloat(elVfo.value);
    if (Number.isFinite(khz)) sendCmd({ cmd: "tune", freq_khz: khz });
  });
  elVfo.addEventListener("keydown", (e) => {
    if (e.key === "Enter") $("btn-tune").click();
  });
  $("btn-step-dn").addEventListener("click", () => sendCmd({ cmd: "step_khz", delta: -1 }));
  $("btn-step-up").addEventListener("click", () => sendCmd({ cmd: "step_khz", delta: 1 }));

  document.querySelectorAll("[data-rate]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "rate", rate_hz: Number(btn.dataset.rate) }));
  });
  document.querySelectorAll("[data-mode]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "mode", mode: btn.dataset.mode }));
  });
  document.querySelectorAll("[data-layout]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "layout", layout: btn.dataset.layout }));
  });

  function wireRange(el, onCommit, onLabel) {
    el.addEventListener("pointerdown", () => { draggingControl = true; });
    el.addEventListener("pointerup", () => { draggingControl = false; });
    el.addEventListener("input", () => { if (onLabel) onLabel(Number(el.value)); });
    el.addEventListener("change", () => {
      draggingControl = false;
      onCommit(Number(el.value));
    });
  }

  wireRange(elAgc, (v) => sendCmd({ cmd: "agc", level: v }), (v) => {
    elAgcLabel.textContent = `SI4732 RF Attenuation: ${v}/10 (raise if CLIP)`;
  });
  wireRange(elAz, (v) => {
    const isBeam = !lastSnap || lastSnap.polarMode !== "Null";
    sendCmd({ cmd: isBeam ? "steer" : "null_dir", az_deg: v });
  }, (v) => {
    const isBeam = !lastSnap || lastSnap.polarMode !== "Null";
    elAzLabel.textContent = `${isBeam ? "Beam" : "Null"} AZ: ${v}°`;
  });
  wireRange(elEl, (v) => {
    const isBeam = !lastSnap || lastSnap.polarMode !== "Null";
    sendCmd({ cmd: isBeam ? "steer" : "null_dir", el_deg: v });
  }, (v) => {
    const isBeam = !lastSnap || lastSnap.polarMode !== "Null";
    elElLabel.textContent = `${isBeam ? "Beam" : "Null"} EL: ${v}°`;
  });
  wireRange(elVga, (v) => sendCmd({ cmd: "beacon", vga_db: v }), (v) => {
    elVgaLabel.textContent = `TX VGA Gain: ${v} dB`;
  });
  wireRange(elRefOff, (v) => sendCmd({ cmd: "ref_offset", hz: v }), (v) => {
    elRefOffLabel.textContent = `Ref Offset: ${v >= 0 ? "+" : ""}${v} Hz`;
  });
  wireRange(elSpacing, (v) => sendCmd({ cmd: "layout", spacing_m: v }), (v) => {
    elSpacingLabel.textContent = `Spacing: ${v.toFixed(1)} m`;
  });

  elPolarMode.addEventListener("click", () => {
    const next = lastSnap && lastSnap.polarMode === "Null" ? "Beam" : "Null";
    sendCmd({ cmd: "polar_mode", mode: next });
  });
  elChkRef.addEventListener("change", () => sendCmd({ cmd: "ref_track", enabled: elChkRef.checked }));
  $("btn-cal").addEventListener("click", () => sendCmd({ cmd: "cal_center" }));
  $("btn-clr-cal").addEventListener("click", () => sendCmd({ cmd: "clear_cal" }));

  elChkBeacon.addEventListener("change", () => sendCmd({ cmd: "beacon", enabled: elChkBeacon.checked }));
  $("btn-autofind").addEventListener("click", () => sendCmd({ cmd: "auto_find" }));
  $("btn-center").addEventListener("click", () => sendCmd({ cmd: "center_beacon" }));
  $("btn-reset-trim").addEventListener("click", () => sendCmd({ cmd: "reset_beacon_trim" }));
  elChk3d.addEventListener("change", () => sendCmd({ cmd: "layout", mode_3d: elChk3d.checked }));

  $("btn-ble-scan").addEventListener("click", () => sendCmd({ cmd: "ble_scan" }));
  $("btn-ble-conn").addEventListener("click", () => sendCmd({ cmd: "ble_connect_all" }));
  $("btn-ble-disc").addEventListener("click", () => sendCmd({ cmd: "ble_disconnect" }));
  document.querySelectorAll("[data-sim]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "sim", n: Number(btn.dataset.sim) }));
  });
  $("btn-tcp-conn").addEventListener("click", () => {
    const spec = elTcpInput.value.trim();
    if (spec) sendCmd({ cmd: "tcp_connect", spec });
  });
  $("btn-set-trim").addEventListener("click", () => {
    const t = parseInt(elTrimInput.value, 10);
    if (Number.isFinite(t)) sendCmd({ cmd: "beacon", trim_hz: t });
  });
  $("btn-set-z").addEventListener("click", () => {
    const idx = Number(elZNodeSel.value);
    const v = parseFloat(elZValInput.value);
    if (Number.isFinite(v)) sendCmd({ cmd: "node_z", index: idx, z_m: v });
  });
  $("btn-clr-z").addEventListener("click", () => {
    const idx = Number(elZNodeSel.value);
    elZValInput.value = "";
    sendCmd({ cmd: "node_z", index: idx, z_m: null });
  });
  document.querySelectorAll("[data-mrc]").forEach((btn) => {
    btn.addEventListener("click", () => sendCmd({ cmd: "mrc_target", target: btn.dataset.mrc }));
  });
  wireRange(elCwPitch, (v) => sendCmd({ cmd: "cw_pitch", hz: v }), (v) => {
    elCwPitchLabel.textContent = `CW Audio Pitch: ${Math.round(v)} Hz`;
  });
  wireRange(elCwOff, (v) => sendCmd({ cmd: "cw_offset", hz: v }), (v) => {
    elCwOffLabel.textContent = `CW Offset: ${v >= 0 ? "+" : ""}${Math.round(v)} Hz`;
  });
  wireRange(elManPhase, (v) => sendCmd({ cmd: "manual", phase_deg: v }), (v) => {
    elManPhaseLabel.textContent = `Manual NCC-2 Phase: ${Math.round(v)}°`;
  });
  wireRange(elManGain, (v) => sendCmd({ cmd: "manual", gain_db: v }), (v) => {
    elManGainLabel.textContent = `Manual NCC-2 Gain: ${v.toFixed(1)} dB`;
  });
  $("btn-upload-ffw").addEventListener("click", async () => {
    const file = elFfwFile.files && elFfwFile.files[0];
    if (!file) {
      elFfwStatus.textContent = "Pick a .ffw file first.";
      return;
    }
    elFfwStatus.textContent = `Uploading ${file.name} (${Math.round(file.size / 1024)} KB)...`;
    try {
      const resp = await fetch("/api/firmware", { method: "POST", body: file });
      const data = await resp.json();
      if (data.ok) {
        elFfwStatus.textContent = `Loaded on Moto: ${data.summary}`;
        showToast(`Uploaded ${data.build}`);
      } else {
        elFfwStatus.textContent = `REFUSED: ${data.error || "invalid .ffw"}`;
      }
    } catch (err) {
      elFfwStatus.textContent = `Upload error: ${err.message}`;
    }
  });

  elBtnAudio.addEventListener("click", () => {
    const nextMuted = lastSnap ? !lastSnap.audioMuted : false;
    sendCmd({ cmd: "audio", muted: nextMuted });
  });

  elBtnRec.addEventListener("click", () => {
    if (!recording) {
      recordedLines = [];
      recording = true;
      elBtnRec.className = "btn btn-rec-active";
      elBtnRec.textContent = "STOP REC (0)";
      showToast("Recording JSONL telemetry...");
    } else {
      recording = false;
      elBtnRec.className = "btn";
      elBtnRec.textContent = "REC JSONL";
      if (recordedLines.length > 0) {
        const blob = new Blob([recordedLines.join("\n") + "\n"], { type: "application/x-ndjson" });
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
        a.href = url;
        a.download = `hiram-phased-${stamp}.jsonl`;
        document.body.appendChild(a);
        a.click();
        a.remove();
        URL.revokeObjectURL(url);
        showToast(`Saved ${recordedLines.length} snapshots`);
      }
    }
  });

  // Canvas pointer drag: CW cursor on panafall
  let panDragging = false;
  function handlePanPointer(e) {
    if (!lastSnap) return;
    const rect = elPanafall.getBoundingClientRect();
    const norm = Math.max(0.02, Math.min(0.98, (e.clientX - rect.left) / Math.max(1, rect.width)));
    const half = lastSnap.rateHz * 0.5;
    const hz = (norm - 0.5) * 2 * half;
    sendCmd({ cmd: "cw_offset", hz: Math.round(hz) });
  }
  elPanafall.addEventListener("pointerdown", (e) => { panDragging = true; handlePanPointer(e); });
  window.addEventListener("pointerup", () => { panDragging = false; });
  elPanafall.addEventListener("pointermove", (e) => { if (panDragging) handlePanPointer(e); });

  // Canvas pointer drag: Azimuth on polar radar
  let polDragging = false;
  function handlePolarPointer(e) {
    if (!lastSnap) return;
    const rect = elPolar.getBoundingClientRect();
    const dx = e.clientX - (rect.left + rect.width * 0.5);
    const dy = (rect.top + rect.height * 0.5) - e.clientY;
    let deg = (Math.atan2(dx, dy) * 180) / Math.PI;
    if (deg < 0) deg += 360;
    const isBeam = lastSnap.polarMode !== "Null";
    sendCmd({ cmd: isBeam ? "steer" : "null_dir", az_deg: Math.round(deg) });
  }
  elPolar.addEventListener("pointerdown", (e) => { polDragging = true; handlePolarPointer(e); });
  window.addEventListener("pointerup", () => { polDragging = false; });
  elPolar.addEventListener("pointermove", (e) => { if (polDragging) handlePolarPointer(e); });

  // Connect live SSE stream with automatic reconnect + /api/state poll fallback
  let lastSseMs = 0;

  async function pollStateOnce() {
    try {
      const resp = await fetch("/api/state", { cache: "no-store" });
      if (!resp.ok) return;
      const snap = await resp.json();
      renderSnapshot(snap);
      if (Date.now() - lastSseMs > 1500) {
        elSsePill.textContent = "LIVE (POLL)";
        elSsePill.className = "pill pill-ok";
      }
    } catch {
      // ignore transient poll error
    }
  }

  function connectSse() {
    elSsePill.textContent = "CONNECTING";
    elSsePill.className = "pill pill-warn";
    const es = new EventSource("/api/stream");
    es.addEventListener("open", () => {
      elSsePill.textContent = "SSE LIVE";
      elSsePill.className = "pill pill-ok";
    });
    es.addEventListener("state", (ev) => {
      lastSseMs = Date.now();
      elSsePill.textContent = "SSE LIVE";
      elSsePill.className = "pill pill-ok";
      try {
        renderSnapshot(JSON.parse(ev.data));
      } catch (err) {
        console.error("renderSnapshot failed:", err);
        showToast("UI ERR: " + err.message);
      }
    });
    es.addEventListener("error", () => {
      if (Date.now() - lastSseMs > 2000) {
        elSsePill.textContent = "RECONNECTING";
        elSsePill.className = "pill pill-warn";
      }
    });
  }

  pollStateOnce();
  connectSse();
  refreshEvents();
  setInterval(() => {
    if (Date.now() - lastSseMs > 1500) {
      pollStateOnce();
    }
  }, 300);
  setInterval(refreshEvents, 2500);
})();
