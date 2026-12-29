#pragma once
#include <Arduino.h>

static const char HUB_HTML[] PROGMEM = R"HTML(<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Hiram Phased RX — Array Hub Console</title>
<style>
  :root{--bg:#080c12;--panel:#101722;--panel2:#0b111a;--line:#1e2c3e;--fg:#e8eef6;--mut:#8499b2;--acc:#f5b731;--cyan:#38bdf8;--em:#10b981;--red:#ef4444;--warn:#f59e0b;}
  *{box-sizing:border-box}
  body{margin:0;background:var(--bg);color:var(--fg);font:13px/1.4 -apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif;}
  .top{display:flex;flex-wrap:wrap;align-items:center;gap:10px;padding:10px 14px;background:#0d141e;border-bottom:1px solid var(--line);}
  .brand{font-weight:800;letter-spacing:.05em;color:var(--acc);font-size:15px;}
  .pill{display:inline-flex;align-items:center;gap:5px;padding:2px 9px;border-radius:999px;font-size:11px;font-weight:700;background:#162231;border:1px solid var(--line);}
  .pill.ok{background:#0f3320;color:var(--em);border-color:#1c5b39;}
  .pill.warn{background:#38280e;color:var(--warn);border-color:#684814;}
  .pill.bad{background:#3a1418;color:var(--red);border-color:#6b2027;}
  .spacer{flex:1}
  .tabs{display:flex;gap:6px;}
  button,select,input{background:#15202e;color:var(--fg);border:1px solid #283a50;border-radius:6px;padding:5px 10px;font-size:12px;font-family:inherit;}
  button{cursor:pointer;font-weight:600;}
  button:hover{background:#1d2c40;}
  button.primary{background:var(--acc);color:#111;border-color:var(--acc);}
  button.active{background:var(--em);color:#06170f;border-color:var(--em);}
  button.danger{background:#3c161a;color:#fca5a5;border-color:#7f1d1d;}
  .main{display:grid;grid-template-columns:280px 1fr 310px;gap:10px;padding:10px;max-width:1520px;margin:0 auto;}
  @media(max-width:1100px){.main{grid-template-columns:1fr;}}
  .col{display:flex;flex-direction:column;gap:10px;min-width:0;}
  .card{background:var(--panel);border:1px solid var(--line);border-radius:9px;padding:11px;}
  .card h2{margin:0 0 8px;font-size:11px;text-transform:uppercase;letter-spacing:.09em;color:var(--mut);display:flex;justify-content:space-between;align-items:center;}
  .kv{display:flex;justify-content:space-between;gap:8px;padding:3px 0;border-bottom:1px solid #16202e;font-size:12px;}
  .kv:last-child{border-bottom:0}
  .k{color:var(--mut)}
  .v{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;text-align:right;}
  .row{display:flex;flex-wrap:wrap;gap:6px;align-items:center;margin-top:6px;}
  .modes{display:grid;grid-template-columns:1fr 1fr;gap:5px;}
  .modes button{padding:6px 6px;font-size:11px;text-align:center;}
  canvas{display:block;width:100%;background:#060a10;border:1px solid #192536;border-radius:7px;touch-action:none;}
  #specCv{height:175px;}
  #wfCv{height:230px;margin-top:6px;}
  #polarCv{height:275px;cursor:crosshair;}
  #elCv{height:105px;margin-top:6px;cursor:crosshair;}
  #mapCv{height:150px;}
  .slider-row{display:grid;grid-template-columns:64px 1fr 52px;gap:6px;align-items:center;margin-top:5px;font-size:12px;}
  input[type=range]{padding:0;accent-color:var(--acc);}
  table{width:100%;border-collapse:collapse;font-size:11.5px;}
  th,td{padding:4px 5px;border-bottom:1px solid #16202e;text-align:left;}
  th{color:var(--mut);font-weight:600;}
  .mono{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;}
  .hide{display:none!important;}
  .tci-bar{display:flex;gap:6px;align-items:center;background:#070b10;border:1px solid var(--line);border-radius:6px;padding:4px 8px;font-size:11.5px;}
  .tci-bar code{color:var(--acc);flex:1;overflow:auto;}
  .metric-big{font-size:18px;font-weight:800;font-family:ui-monospace,Menlo,monospace;}
</style>
</head>
<body>
<div class="top">
  <span class="brand">HIRAM PHASED RX</span>
  <span class="pill" id="wsBadge">TCI: Connecting...</span>
  <span class="pill" id="srcBadge">Source: -</span>
  <span class="pill" id="healthBadge">Health: -</span>
  <span class="pill warn hide" id="beaconBadge">Beacon 0V</span>
  <div class="tci-bar">
    <code id="tciUrl">ws://192.168.4.1:50001</code>
    <button onclick="copyTci()">Copy</button>
  </div>
  <div class="spacer"></div>
  <button id="audioBtn" onclick="toggleAudio()">Listen Audio: OFF</button>
  <div class="tabs">
    <button id="tabOp" class="primary" onclick="setTab('op')">Operate</button>
    <button id="tabCfg" onclick="setTab('cfg')">Settings / Wi-Fi</button>
  </div>
</div>

<!-- OPERATE VIEW -->
<div class="main" id="viewOp">
  <!-- LEFT COLUMN: Tuning, Modes, Manual Sliders, Nodes -->
  <div class="col">
    <div class="card">
      <h2>VFO &amp; Array Telemetry <span id="smeterVal" class="mono">-110 dBm</span></h2>
      <div class="row" style="margin-top:0;">
        <input id="inFreqKhz" type="number" step="0.1" style="flex:1;font-size:15px;font-weight:700;" class="mono" placeholder="14074.0">
        <span class="k">kHz</span>
        <button class="primary" onclick="tuneKhz()">Tune</button>
      </div>
      <div class="row">
        <button onclick="quickFreq(1825)">160m</button>
        <button onclick="quickFreq(3573)">80m</button>
        <button onclick="quickFreq(7074)">40m</button>
        <button onclick="quickFreq(14074)">20m</button>
        <button onclick="quickFreq(28074)">10m</button>
      </div>
      <div class="kv" style="margin-top:6px;"><span class="k">Floor &Delta; (Out vs Raw)</span><span class="v" id="floorVal">0.0 dB</span></div>
      <div class="kv"><span class="k">Signal Azimuth (RDF)</span><span class="v" id="sigAzVal">-</span></div>
      <div class="kv"><span class="k">Calibration</span><span class="v" id="calVal">Idle</span></div>
      <div class="row">
        <button class="primary" onclick="sendTci('hiram_cal:start;')">Calibrate</button>
        <button onclick="sendTci('hiram_cal:clear;')">Clear Cal</button>
        <button id="btn3d" onclick="toggle3d()">3D: OFF</button>
      </div>
    </div>

    <div class="card">
      <h2>Operating Mode</h2>
      <div class="modes">
        <button id="m_mrc_cursor" onclick="setMode('mrc_cursor')">MRC (Max SNR)</button>
        <button id="m_auto_null" onclick="setMode('auto_null')">Auto-Null MVDR</button>
        <button id="m_steer_null" onclick="setMode('steer_null')">Steer+Null MVDR</button>
        <button id="m_mrc_az" onclick="setMode('mrc_az')">Beam Steer DAS</button>
        <button id="m_manual" onclick="setMode('manual')">Manual NCC-2</button>
        <button id="m_radio_a" onclick="setMode('radio_a')">Radio A Only</button>
        <button id="m_radio_b" onclick="setMode('radio_b')">Radio B Only</button>
      </div>
      <div class="slider-row" style="margin-top:9px;">
        <span class="k">Phase</span>
        <input id="slPhase" type="range" min="-180" max="180" step="1" value="0" oninput="onManualSlide()">
        <span class="v" id="lblPhase">0&deg;</span>
      </div>
      <div class="slider-row">
        <span class="k">Gain</span>
        <input id="slGain" type="range" min="-24" max="24" step="0.5" value="0" oninput="onManualSlide()">
        <span class="v" id="lblGain">0.0 dB</span>
      </div>
    </div>

    <div class="card">
      <h2>Flea-Power Cal TX <span id="fleaPill" class="pill">Off</span></h2>
      <div class="row" style="margin-top:0;">
        <span class="k">Source</span>
        <select id="fleaSrc" style="flex:1;" onchange="onFleaSrcChange()">
          <option value="0">Off / External CW</option>
          <option value="1">Node R1 (Flea 0V &ge;18M)</option>
          <option value="2">Node R2 (Flea 0V &ge;18M)</option>
          <option value="3">Node R3 (Flea 0V &ge;18M)</option>
          <option value="4">Node R4 (Flea 0V &ge;18M)</option>
          <option value="5">Node R5 (Flea 0V &ge;18M)</option>
          <option value="6">Node R6 (Flea 0V &ge;18M)</option>
          <option value="7">Si5351 / HackRF Bridge URL</option>
        </select>
      </div>
      <div class="row" id="fleaUrlRow" style="display:none;">
        <input id="fleaUrl" type="text" style="flex:1;" class="mono" placeholder="http://hiram-beacon.local/api/beacon">
      </div>
      <div class="slider-row">
        <span class="k">Offset</span>
        <input id="fleaOff" type="range" min="-200" max="200" step="10" value="0" oninput="document.getElementById('fleaOffLbl').textContent=(this.value>=0?'+':'')+this.value+' Hz'">
        <span class="v" id="fleaOffLbl">+0 Hz</span>
      </div>
      <div class="slider-row">
        <span class="k">Drive</span>
        <input id="fleaGain" type="range" min="1" max="127" step="1" value="24" oninput="document.getElementById('fleaGainLbl').textContent=this.value">
        <span class="v" id="fleaGainLbl">24</span>
      </div>
      <div class="row" style="justify-content:space-between;">
        <label style="font-size:11px;color:var(--muted);display:flex;align-items:center;gap:5px;">
          <input id="fleaAutoCal" type="checkbox" checked> Auto-key on Calibrate
        </label>
        <div class="row" style="margin-top:0;">
          <button onclick="saveFlea()">Save</button>
          <button id="fleaTxBtn" class="primary" onclick="toggleFleaTx()">Key Flea (15s)</button>
        </div>
      </div>
      <div class="k" id="fleaStat" style="font-size:11px;margin-top:4px;">PA=0V hardware-safe local cal tone</div>
    </div>

    <div class="card">
      <h2>Phased Nodes <span id="nodeCnt" class="mono">0</span></h2>
      <table>
        <thead><tr><th>Node</th><th>ID</th><th>Pkts</th><th>Drop</th><th>Batt</th></tr></thead>
        <tbody id="nodeBody"><tr><td colspan="5" class="k">Waiting for TCI...</td></tr></tbody>
      </table>
      <div class="row" style="margin-top:8px;">
        <button id="adoptBtn" class="primary" onclick="toggleAdopt()">Adopt New Nodes (60s)</button>
        <span id="adoptStatus" class="k" style="font-size:11px;"></span>
      </div>
    </div>
  </div>

  <!-- CENTER COLUMN: Dual-Trace Spectrum + Scrolling Waterfall -->
  <div class="col">
    <div class="card">
      <h2>
        <span>Dual-Trace Panafall (<span style="color:#64748b">Raw R1</span> vs <span style="color:var(--em)">Combined Array</span>)</span>
        <span class="mono" id="spanLbl">&plusmn;500 Hz</span>
      </h2>
      <canvas id="specCv" width="760" height="220"></canvas>
      <canvas id="wfCv" width="760" height="260"></canvas>
      <div class="row" style="justify-content:space-between;">
        <div class="row" style="margin-top:0;">
          <span class="k">Floor</span>
          <input id="slFloor" type="range" min="-110" max="-30" value="-85" style="width:95px;">
          <span class="k">Range</span>
          <input id="slRange" type="range" min="30" max="90" value="60" style="width:80px;">
        </div>
        <div class="row" style="margin-top:0;">
          <span class="k">Mod</span>
          <select id="selMod" onchange="sendTci('modulation:0,'+this.value+';')">
            <option value="usb">USB</option><option value="lsb">LSB</option>
            <option value="cw">CW</option><option value="am">AM</option>
          </select>
          <span class="k">Vol</span>
          <input id="slVol" type="range" min="0" max="150" value="80" style="width:70px;">
        </div>
      </div>
    </div>

    <div class="card">
      <h2>2D Array Geometry <span id="layoutLbl" class="mono">polygon 40.0 m</span></h2>
      <div style="display:grid;grid-template-columns:1fr 210px;gap:10px;align-items:center;">
        <canvas id="mapCv" width="380" height="170"></canvas>
        <div>
          <div class="k">Layout</div>
          <select id="selLayout" style="width:100%;margin:4px 0 8px;" onchange="applyLayout()">
            <option value="polygon">Polygon / 2x2</option>
            <option value="line">Line (E-W)</option>
            <option value="gps">GPS Survey</option>
          </select>
          <div class="k">Element Spacing (m)</div>
          <div class="row" style="margin-top:4px;">
            <input id="inSpacing" type="number" step="0.5" min="0.1" max="500" value="40" style="flex:1;">
            <button onclick="applyLayout()">Set</button>
          </div>
        </div>
      </div>
    </div>
  </div>

  <!-- RIGHT COLUMN: 360° Polar Pattern & Capon RDF Radar + Elevation Slice -->
  <div class="col">
    <div class="card">
      <h2>
        <span>360&deg; Polar Pattern &amp; Capon RDF</span>
        <span>
          <button id="btnHandleBeam" class="active" style="padding:2px 7px;font-size:11px;" onclick="dragTarget='beam';syncHandleBtns()">Beam</button>
          <button id="btnHandleNull" style="padding:2px 7px;font-size:11px;" onclick="dragTarget='null';syncHandleBtns()">Null</button>
        </span>
      </h2>
      <canvas id="polarCv" width="320" height="320"></canvas>
      <div class="kv" style="margin-top:6px;"><span class="k" style="color:var(--em)">Beam Az / El</span><span class="v" id="beamVal">45.0&deg; / 15.0&deg;</span></div>
      <div class="kv"><span class="k" style="color:var(--red)">Null Az / El</span><span class="v" id="nullVal">155.0&deg; / 0.0&deg;</span></div>
      <canvas id="elCv" width="320" height="120"></canvas>
    </div>
  </div>
</div>

<!-- SETTINGS VIEW -->
<div class="main hide" id="viewCfg" style="grid-template-columns:repeat(auto-fit,minmax(320px,1fr));max-width:960px;">
  <div class="card">
    <h2>Hub Network &amp; Field AP</h2>
    <div class="kv"><span class="k">Mode</span><span class="v" id="netMode">-</span></div>
    <div class="kv"><span class="k">Active SSID</span><span class="v" id="netSsid">-</span></div>
    <div class="kv"><span class="k">IP Address</span><span class="v" id="netIp">-</span></div>
    <div class="kv"><span class="k">AP Stations</span><span class="v" id="apStas">-</span></div>
    <div class="kv"><span class="k">TCI Clients</span><span class="v" id="tciCnt">0</span></div>
    <div class="kv"><span class="k">Uptime</span><span class="v" id="upVal">0s</span></div>
    <div class="row">
      <button onclick="apiCtrl({sim:'toggle'})">Toggle Sim / Live</button>
      <button onclick="apiCtrl({aponly:'toggle'})">Toggle AP-Only Mode</button>
      <button class="danger" onclick="fetch('/api/reboot',{method:'POST'})">Reboot Hub</button>
    </div>
  </div>

  <div class="card">
    <h2>Saved 2.4 GHz Wi-Fi Networks (Lab / Hotspot)</h2>
    <table>
      <thead><tr><th>#</th><th>SSID</th><th>Action</th></tr></thead>
      <tbody id="wifiBody"></tbody>
    </table>
    <form onsubmit="addWifi(event)" class="row" style="margin-top:10px;">
      <input id="wSsid" required placeholder="2.4 GHz SSID" style="flex:1">
      <input id="wPass" type="password" placeholder="Password" style="flex:1">
      <button class="primary" type="submit">Add &amp; Connect</button>
    </form>
  </div>

  <div class="card" style="grid-column:1/-1;">
    <h2>Add Radio Node Manually (optional — UDP :9501 auto-discovers XIAO Bridges)</h2>
    <div class="row">
      <input id="inNodeIp" placeholder="Node IP (e.g. 192.168.4.2)" style="flex:1">
      <button class="primary" onclick="addNodeManual()">Connect Node :9500</button>
    </div>
  </div>
</div>

<script>
const S = {
  freq: 14074000, mode: 'mrc_cursor', az: 45, el: 15, nullAz: 155, nullEl: 0,
  layout: 'polygon', spacing: 40, mode3d: false, floorDelta: 0, smeter: -110,
  calActive: false, calStatus: 'Idle', sigAz: -1, nodes: [],
  specRaw: new Array(128).fill(-90), specOut: new Array(128).fill(-90),
  pattern: new Array(72).fill(-20), rdf: new Array(72).fill(0),
  elPat: new Array(19).fill(-20), elRdf: new Array(19).fill(0),
  mapPts: [[-20,-20,0],[20,-20,0],[20,20,0],[-20,20,0]],
};

let ws = null;
let dragTarget = 'beam';
let draggingPolar = false;
let draggingEl = false;
let audioCtx = null, audioOn = false, audioNextTime = 0;

const wfCanvas = document.getElementById('wfCv');
const wfCtx = wfCanvas.getContext('2d');
wfCtx.fillStyle = '#05080d'; wfCtx.fillRect(0,0,wfCanvas.width,wfCanvas.height);

function setTab(t){
  document.getElementById('viewOp').classList.toggle('hide', t!=='op');
  document.getElementById('viewCfg').classList.toggle('hide', t!=='cfg');
  document.getElementById('tabOp').className = t==='op'?'primary':'';
  document.getElementById('tabCfg').className = t==='cfg'?'primary':'';
}

function copyTci(){ navigator.clipboard && navigator.clipboard.writeText(document.getElementById('tciUrl').textContent); }

function sendTci(cmd){ if(ws && ws.readyState===1) ws.send(cmd); }

function syncHandleBtns(){
  document.getElementById('btnHandleBeam').className = dragTarget==='beam'?'active':'';
  document.getElementById('btnHandleNull').className = dragTarget==='null'?'active':'';
}

function setMode(m){ S.mode = m; sendTci('hiram_mode:'+m+';'); highlightMode(); }
function highlightMode(){
  ['mrc_cursor','auto_null','steer_null','mrc_az','manual','radio_a','radio_b'].forEach(m=>{
    const el = document.getElementById('m_'+m);
    if(el) el.className = (S.mode===m)?'active':'';
  });
}

function tuneKhz(){
  const khz = parseFloat(document.getElementById('inFreqKhz').value);
  if(isFinite(khz) && khz>=100) sendTci('vfo:0,0,'+Math.round(khz*1000)+';');
}
function quickFreq(khz){
  document.getElementById('inFreqKhz').value = khz.toFixed(1);
  sendTci('vfo:0,0,'+Math.round(khz*1000)+';');
}
function onManualSlide(){
  const p = parseFloat(document.getElementById('slPhase').value);
  const g = parseFloat(document.getElementById('slGain').value);
  document.getElementById('lblPhase').textContent = p.toFixed(0)+'°';
  document.getElementById('lblGain').textContent = g.toFixed(1)+' dB';
  S.mode = 'manual'; highlightMode();
  sendTci('hiram_manual:'+p.toFixed(1)+','+g.toFixed(1)+';');
}
function toggle3d(){
  S.mode3d = !S.mode3d;
  sendTci('hiram_3d:'+(S.mode3d?'true':'false')+';');
}
function applyLayout(){
  const l = document.getElementById('selLayout').value;
  const sp = parseFloat(document.getElementById('inSpacing').value)||40;
  sendTci('hiram_layout:'+l+','+sp.toFixed(2)+';');
}

// Browser WebAudio player for TCI binary RX_AUDIO_STREAM (48 kHz float32 stereo)
function toggleAudio(){
  if(!audioOn){
    const AC = window.AudioContext || window.webkitAudioContext;
    if(!audioCtx) audioCtx = new AC({sampleRate: 48000});
    if(audioCtx.state === 'suspended') audioCtx.resume();
    audioNextTime = audioCtx.currentTime + 0.05;
    audioOn = true;
    sendTci('audio_start:0;');
  } else {
    audioOn = false;
    sendTci('audio_stop:0;');
  }
  const b = document.getElementById('audioBtn');
  b.textContent = audioOn ? 'Listen Audio: ON' : 'Listen Audio: OFF';
  b.className = audioOn ? 'active' : '';
}

function handleBinaryTci(buf){
  if(!audioOn || !audioCtx || buf.byteLength < 68) return;
  const dv = new DataView(buf);
  const srate = dv.getUint32(4, true);
  const stype = dv.getUint32(24, true);
  if(stype !== 1) return; // RX_AUDIO_STREAM
  const floats = new Float32Array(buf, 64);
  const frames = floats.length >> 1;
  if(frames <= 0) return;
  const vol = (parseFloat(document.getElementById('slVol').value)||80)/100;
  const ab = audioCtx.createBuffer(2, frames, srate || 48000);
  const chL = ab.getChannelData(0), chR = ab.getChannelData(1);
  for(let i=0;i<frames;i++){
    chL[i] = floats[i*2] * vol;
    chR[i] = floats[i*2+1] * vol;
  }
  const src = audioCtx.createBufferSource();
  src.buffer = ab;
  src.connect(audioCtx.destination);
  const now = audioCtx.currentTime;
  if(audioNextTime < now || audioNextTime > now + 0.25) audioNextTime = now + 0.04;
  src.start(audioNextTime);
  audioNextTime += frames / (srate || 48000);
}

// TCI WebSocket connection
function connectWs(){
  const host = location.hostname || '192.168.4.1';
  const url = 'ws://' + host + ':50001';
  document.getElementById('tciUrl').textContent = url;
  const badge = document.getElementById('wsBadge');
  badge.textContent = 'TCI: Connecting...'; badge.className = 'pill warn';
  ws = new WebSocket(url);
  ws.binaryType = 'arraybuffer';
  ws.onopen = ()=>{
    badge.textContent = 'TCI: Connected'; badge.className = 'pill ok';
    if(audioOn) sendTci('audio_start:0;');
  };
  ws.onclose = ()=>{
    badge.textContent = 'TCI: Reconnecting...'; badge.className = 'pill bad';
    setTimeout(connectWs, 1500);
  };
  ws.onmessage = (ev)=>{
    if(typeof ev.data !== 'string'){ handleBinaryTci(ev.data); return; }
    ev.data.split(';').forEach(raw=>{
      const c = raw.trim(); if(!c) return;
      const idx = c.indexOf(':');
      const name = (idx>=0?c.slice(0,idx):c).toLowerCase();
      const arg = idx>=0?c.slice(idx+1):'';
      if(name==='vfo'){
        const p = arg.split(',');
        if(p.length>=3){ S.freq = parseInt(p[2],10)||S.freq; syncFreqInput(); }
      } else if(name==='rx_smeter'){
        const p = arg.split(',');
        if(p.length>=3){ S.smeter = parseFloat(p[2]); document.getElementById('smeterVal').textContent = S.smeter.toFixed(0)+' dBm'; }
      } else if(name==='hiram_mode'){
        S.mode = arg.trim(); highlightMode();
      } else if(name==='hiram_steer'){
        const p = arg.split(','); S.az = parseFloat(p[0])||0; if(p[1]!==undefined) S.el = parseFloat(p[1])||0; syncSteerText();
      } else if(name==='hiram_null'){
        const p = arg.split(','); S.nullAz = parseFloat(p[0])||0; if(p[1]!==undefined) S.nullEl = parseFloat(p[1])||0; syncSteerText();
      } else if(name==='hiram_cal'){
        const p = arg.split(','); S.calActive = (p[0]==='active'); S.calStatus = p.slice(1).join(' ');
        document.getElementById('calVal').textContent = S.calStatus || (S.calActive?'Active':'Idle');
      } else if(name==='hiram_3d'){
        S.mode3d = (arg==='true');
        const b = document.getElementById('btn3d'); b.textContent = '3D: '+(S.mode3d?'ON':'OFF'); b.className = S.mode3d?'active':'';
      } else if(name==='hiram_layout'){
        const p = arg.split(','); S.layout = p[0]||S.layout; if(p[1]) S.spacing = parseFloat(p[1])||S.spacing;
        document.getElementById('selLayout').value = S.layout;
        document.getElementById('inSpacing').value = S.spacing;
        document.getElementById('layoutLbl').textContent = S.layout+' '+S.spacing.toFixed(1)+' m';
      } else if(name==='hiram_status'){
        arg.split(',').forEach(kv=>{
          const [k,v] = kv.split('=');
          if(k==='freq'){ S.freq=parseInt(v,10)||S.freq; syncFreqInput(); }
          else if(k==='mode'){ S.mode=v; highlightMode(); }
          else if(k==='az'){ S.az=parseFloat(v)||0; }
          else if(k==='el'){ S.el=parseFloat(v)||0; }
          else if(k==='null_az'){ S.nullAz=parseFloat(v)||0; }
          else if(k==='null_el'){ S.nullEl=parseFloat(v)||0; }
          else if(k==='floor_delta_db'){ S.floorDelta=parseFloat(v)||0; document.getElementById('floorVal').textContent=(S.floorDelta>=0?'+':'')+S.floorDelta.toFixed(1)+' dB'; }
          else if(k==='mode3d'){ S.mode3d=(v==='true'); const b=document.getElementById('btn3d'); b.textContent='3D: '+(S.mode3d?'ON':'OFF'); b.className=S.mode3d?'active':''; }
          else if(k==='cal_locked'){ S.calLocked=(v==='true'); }
          else if(k==='ref_locked'){ S.refLocked=(v==='true'); }
          else if(k==='ref_snr_db'){ S.refSnrDb=parseFloat(v)||0; }
          else if(k==='flea_on'){ S.fleaOn=(v==='true'); }
          else if(k==='health'){ S.health=v; }
        });
        syncSteerText();
        syncHealthPills();
      } else if(name==='hiram_nodes'){
        const rows = arg.split(',').filter(Boolean).map(e=>{
          const f = e.split('|');
          const pkts = (f[3]||'').replace('pkts=','');
          const drops = (f[4]||'').replace('drops=','');
          const batt = (f[5]||'').replace('batt=','');
          return `<tr><td class="mono">${f[0]}</td><td class="mono">${f[1]}</td><td class="mono">${pkts}</td><td class="mono">${drops}</td><td class="mono">${batt}%</td></tr>`;
        });
        document.getElementById('nodeBody').innerHTML = rows.join('') || '<tr><td colspan="5" class="k">None</td></tr>';
        document.getElementById('nodeCnt').textContent = rows.length;
      } else if(name==='hiram_spec'){
        const parts = arg.split('|');
        if(parts.length>=2){
          S.specRaw = parts[0].split(',').map(Number);
          S.specOut = parts[1].split(',').map(Number);
          drawSpectrum();
          pushWaterfallRow(S.specOut);
        }
      } else if(name==='hiram_polar'){
        const parts = arg.split('|');
        if(parts.length>=2){
          S.pattern = parts[0].split(',').map(Number);
          S.rdf = parts[1].split(',').map(Number);
          S.sigAz = parts[2]!==undefined ? parseFloat(parts[2]) : -1;
          document.getElementById('sigAzVal').textContent = (S.sigAz>=0) ? S.sigAz.toFixed(0)+'°' : '-';
          drawPolar();
        }
      } else if(name==='hiram_el'){
        const parts = arg.split('|');
        if(parts.length>=2){
          S.elPat = parts[0].split(',').map(Number);
          S.elRdf = parts[1].split(',').map(Number);
          drawElevation();
        }
      } else if(name==='hiram_map'){
        S.mapPts = arg.split('|').filter(Boolean).map(pt=>pt.split(',').map(Number));
        drawMap();
      }
    });
  };
}

function syncFreqInput(){
  const inp = document.getElementById('inFreqKhz');
  if(document.activeElement !== inp) inp.value = (S.freq/1000).toFixed(1);
}
function syncSteerText(){
  document.getElementById('beamVal').textContent = S.az.toFixed(1)+'° / '+S.el.toFixed(1)+'°';
  document.getElementById('nullVal').textContent = S.nullAz.toFixed(1)+'° / '+S.nullEl.toFixed(1)+'°';
}

// Drawing: Spectrum + Waterfall
function drawSpectrum(){
  const cv = document.getElementById('specCv'), ctx = cv.getContext('2d');
  const W = cv.width, H = cv.height;
  const floor = parseFloat(document.getElementById('slFloor').value)||-85;
  const range = parseFloat(document.getElementById('slRange').value)||60;
  ctx.fillStyle = '#060a10'; ctx.fillRect(0,0,W,H);

  // Grid
  ctx.strokeStyle = '#152233'; ctx.lineWidth = 1;
  for(let i=1;i<5;i++){ const y = H*i/5; ctx.beginPath(); ctx.moveTo(0,y); ctx.lineTo(W,y); ctx.stroke(); }
  ctx.beginPath(); ctx.moveTo(W/2,0); ctx.lineTo(W/2,H); ctx.stroke();

  const plot = (arr, color, lw)=>{
    ctx.strokeStyle = color; ctx.lineWidth = lw; ctx.beginPath();
    for(let i=0;i<arr.length;i++){
      const x = (i/(arr.length-1))*W;
      const norm = Math.max(0, Math.min(1, (arr[i]-floor)/range));
      const y = H - norm*(H-10) - 5;
      if(i===0) ctx.moveTo(x,y); else ctx.lineTo(x,y);
    }
    ctx.stroke();
  };
  plot(S.specRaw, '#64748b', 1.4);
  plot(S.specOut, '#10b981', 2.2);
}

function wfColor(t){
  t = Math.max(0, Math.min(1, t));
  if(t < 0.35){ const u=t/0.35; return [5, Math.round(12+u*45), Math.round(28+u*110)]; }
  if(t < 0.7){ const u=(t-0.35)/0.35; return [Math.round(u*245), Math.round(57+u*155), Math.round(138-u*110)]; }
  const u=(t-0.7)/0.3; return [255, Math.round(212+u*43), Math.round(28+u*210)];
}
function pushWaterfallRow(arr){
  const W = wfCanvas.width, H = wfCanvas.height;
  wfCtx.drawImage(wfCanvas, 0, 0, W, H-2, 0, 2, W, H-2);
  const floor = parseFloat(document.getElementById('slFloor').value)||-85;
  const range = parseFloat(document.getElementById('slRange').value)||60;
  const img = wfCtx.createImageData(W, 2);
  for(let x=0;x<W;x++){
    const idx = Math.min(arr.length-1, Math.floor((x/W)*arr.length));
    const [r,g,b] = wfColor((arr[idx]-floor)/range);
    for(let row=0;row<2;row++){
      const o = (row*W + x)*4;
      img.data[o]=r; img.data[o+1]=g; img.data[o+2]=b; img.data[o+3]=255;
    }
  }
  wfCtx.putImageData(img, 0, 0);
}

// Drawing: 360° Polar Pattern + Capon RDF + Interactive Drag
function drawPolar(){
  const cv = document.getElementById('polarCv'), ctx = cv.getContext('2d');
  const W = cv.width, H = cv.height, cx = W/2, cy = H/2, R = Math.min(W,H)*0.41;
  ctx.fillStyle = '#060a10'; ctx.fillRect(0,0,W,H);

  // Rings & crosshairs
  ctx.strokeStyle = '#182638'; ctx.lineWidth = 1;
  [0.25,0.5,0.75,1].forEach(f=>{ ctx.beginPath(); ctx.arc(cx,cy,R*f,0,Math.PI*2); ctx.stroke(); });
  ctx.beginPath(); ctx.moveTo(cx-R,cy); ctx.lineTo(cx+R,cy); ctx.moveTo(cx,cy-R); ctx.lineTo(cx,cy+R); ctx.stroke();
  ctx.fillStyle = '#7c93ad'; ctx.font = 'bold 11px sans-serif'; ctx.textAlign='center';
  ctx.fillText('N 0°', cx, cy-R-7); ctx.fillText('S 180°', cx, cy+R+14);
  ctx.fillText('E', cx+R+11, cy+4); ctx.fillText('W', cx-R-11, cy+4);

  // Capon RDF (amber fill)
  ctx.fillStyle = 'rgba(245,183,49,0.22)'; ctx.strokeStyle = '#f5b731'; ctx.lineWidth = 1.5;
  ctx.beginPath();
  for(let i=0;i<=72;i++){
    const a = (i%72)*5*Math.PI/180;
    const r = R * Math.max(0.05, Math.min(1, (S.rdf[i%72]||0)/100));
    const x = cx + r*Math.sin(a), y = cy - r*Math.cos(a);
    if(i===0) ctx.moveTo(x,y); else ctx.lineTo(x,y);
  }
  ctx.closePath(); ctx.fill(); ctx.stroke();

  // Array Factor Pattern (cyan)
  ctx.strokeStyle = '#38bdf8'; ctx.lineWidth = 2;
  ctx.beginPath();
  for(let i=0;i<=72;i++){
    const a = (i%72)*5*Math.PI/180;
    const db = Math.max(-40, Math.min(0, S.pattern[i%72]??-40));
    const r = R * ((db + 40)/40);
    const x = cx + r*Math.sin(a), y = cy - r*Math.cos(a);
    if(i===0) ctx.moveTo(x,y); else ctx.lineTo(x,y);
  }
  ctx.closePath(); ctx.stroke();

  // Beam (emerald) & Null (red) handles
  const drawHandle = (deg, col, label)=>{
    const a = deg*Math.PI/180;
    const x = cx + R*Math.sin(a), y = cy - R*Math.cos(a);
    ctx.strokeStyle = col; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.moveTo(cx,cy); ctx.lineTo(x,y); ctx.stroke();
    ctx.fillStyle = col; ctx.beginPath(); ctx.arc(x,y,6,0,Math.PI*2); ctx.fill();
    ctx.fillStyle = '#fff'; ctx.font = 'bold 9px monospace'; ctx.fillText(label, x, y-10);
  };
  drawHandle(S.nullAz, '#ef4444', 'NULL');
  drawHandle(S.az, '#10b981', 'BEAM');
}

function polarInteract(ev){
  const cv = document.getElementById('polarCv'), r = cv.getBoundingClientRect();
  const x = (ev.clientX - r.left) - r.width/2;
  const y = (ev.clientY - r.top) - r.height/2;
  let deg = Math.atan2(x, -y) * 180 / Math.PI;
  if(deg < 0) deg += 360;
  if(dragTarget === 'beam'){
    S.az = deg; sendTci('hiram_steer:'+S.az.toFixed(1)+','+S.el.toFixed(1)+';');
  } else {
    S.nullAz = deg; sendTci('hiram_null:'+S.nullAz.toFixed(1)+','+S.nullEl.toFixed(1)+';');
  }
  syncSteerText(); drawPolar();
}
const polarCv = document.getElementById('polarCv');
polarCv.addEventListener('pointerdown', e=>{ draggingPolar=true; polarCv.setPointerCapture(e.pointerId); polarInteract(e); });
polarCv.addEventListener('pointermove', e=>{ if(draggingPolar) polarInteract(e); });
polarCv.addEventListener('pointerup', ()=>{ draggingPolar=false; });

// Drawing: 0-90° Elevation Arc
function drawElevation(){
  const cv = document.getElementById('elCv'), ctx = cv.getContext('2d');
  const W = cv.width, H = cv.height, cx = 24, cy = H-14, R = Math.min(W-44, H-24);
  ctx.fillStyle = '#060a10'; ctx.fillRect(0,0,W,H);
  ctx.strokeStyle = '#182638'; ctx.lineWidth = 1;
  [0.5,1].forEach(f=>{ ctx.beginPath(); ctx.arc(cx,cy,R*f,-Math.PI/2,0); ctx.stroke(); });
  ctx.beginPath(); ctx.moveTo(cx,cy); ctx.lineTo(cx+R,cy); ctx.moveTo(cx,cy); ctx.lineTo(cx,cy-R); ctx.stroke();

  ctx.strokeStyle = '#38bdf8'; ctx.lineWidth = 2; ctx.beginPath();
  for(let i=0;i<19;i++){
    const a = i*5*Math.PI/180;
    const db = Math.max(-40, Math.min(0, S.elPat[i]??-40));
    const r = R * ((db+40)/40);
    const x = cx + r*Math.cos(a), y = cy - r*Math.sin(a);
    if(i===0) ctx.moveTo(x,y); else ctx.lineTo(x,y);
  }
  ctx.stroke();

  const elA = (dragTarget==='beam'?S.el:S.nullEl)*Math.PI/180;
  ctx.strokeStyle = dragTarget==='beam'?'#10b981':'#ef4444'; ctx.lineWidth = 2;
  ctx.beginPath(); ctx.moveTo(cx,cy); ctx.lineTo(cx+R*Math.cos(elA), cy-R*Math.sin(elA)); ctx.stroke();
  ctx.fillStyle = '#7c93ad'; ctx.font = '10px monospace';
  ctx.fillText('0° Horizon', cx+R-54, cy+11); ctx.fillText('90° Zenith', cx+4, 12);
}

function elInteract(ev){
  const cv = document.getElementById('elCv'), r = cv.getBoundingClientRect();
  const x = Math.max(1, (ev.clientX - r.left) - 24*(r.width/cv.width));
  const y = Math.max(0, (r.height - 14*(r.height/cv.height)) - (ev.clientY - r.top));
  const deg = Math.max(0, Math.min(90, Math.atan2(y, x)*180/Math.PI));
  if(dragTarget==='beam'){ S.el = deg; sendTci('hiram_steer:'+S.az.toFixed(1)+','+S.el.toFixed(1)+';'); }
  else { S.nullEl = deg; sendTci('hiram_null:'+S.nullAz.toFixed(1)+','+S.nullEl.toFixed(1)+';'); }
  syncSteerText(); drawElevation();
}
const elCv = document.getElementById('elCv');
elCv.addEventListener('pointerdown', e=>{ draggingEl=true; elCv.setPointerCapture(e.pointerId); elInteract(e); });
elCv.addEventListener('pointermove', e=>{ if(draggingEl) elInteract(e); });
elCv.addEventListener('pointerup', ()=>{ draggingEl=false; });

// Drawing: 2D Element Map
function drawMap(){
  const cv = document.getElementById('mapCv'), ctx = cv.getContext('2d');
  const W = cv.width, H = cv.height, cx = W/2, cy = H/2;
  ctx.fillStyle = '#060a10'; ctx.fillRect(0,0,W,H);
  ctx.strokeStyle = '#152233'; ctx.beginPath(); ctx.moveTo(0,cy); ctx.lineTo(W,cy); ctx.moveTo(cx,0); ctx.lineTo(cx,H); ctx.stroke();
  let maxD = 1;
  S.mapPts.forEach(p=>{ maxD = Math.max(maxD, Math.abs(p[0]||0), Math.abs(p[1]||0)); });
  const scale = Math.min(W,H)*0.36 / maxD;
  S.mapPts.forEach((p,i)=>{
    const x = cx + (p[0]||0)*scale, y = cy - (p[1]||0)*scale;
    ctx.fillStyle = i===0 ? '#f5b731' : '#38bdf8';
    ctx.beginPath(); ctx.arc(x,y,6,0,Math.PI*2); ctx.fill();
    ctx.fillStyle = '#e8eef6'; ctx.font = 'bold 11px monospace';
    ctx.fillText('R'+(i+1), x+9, y+4);
  });
}

let adoptActive = false;
let fleaTxOn = false;
let fleaSynced = false;
function syncHealthPills(){
  const hb = document.getElementById('healthBadge');
  const bb = document.getElementById('beaconBadge');
  if(hb){
    const h = S.health || 'uncal';
    if(h==='ok'){ hb.textContent='Array OK \u2713 Cal'; hb.className='pill ok'; }
    else if(h==='beacon'){ hb.textContent='Beacon Cal'; hb.className='pill warn'; }
    else if(h==='warn'){ hb.textContent='Check Nodes / Batt'; hb.className='pill warn'; }
    else if(h==='sim'){ hb.textContent='Simulator'; hb.className='pill warn'; }
    else { hb.textContent='Online \u00b7 Uncal'; hb.className='pill'; }
  }
  if(bb){
    if(S.fleaOn){
      bb.classList.remove('hide');
      bb.textContent = S.refLocked ? ('Beacon 0V \u00b7 +' + (S.refSnrDb||0).toFixed(0) + ' dB') : 'Beacon 0V \u00b7 No Sig';
      bb.className = S.refLocked ? 'pill ok' : 'pill warn';
    } else {
      bb.classList.add('hide');
    }
  }
}
function onFleaSrcChange(){
  const v = document.getElementById('fleaSrc').value;
  document.getElementById('fleaUrlRow').style.display = (v==='7') ? 'flex' : 'none';
}
async function saveFlea(txCmd){
  const p = {
    src: document.getElementById('fleaSrc').value,
    offset: document.getElementById('fleaOff').value,
    gain: document.getElementById('fleaGain').value,
    autocal: document.getElementById('fleaAutoCal').checked ? '1' : '0',
    url: document.getElementById('fleaUrl').value.trim(),
  };
  if(txCmd !== undefined) p.tx = txCmd;
  const r = await fetch('/api/flea',{method:'POST',body:new URLSearchParams(p)});
  document.getElementById('fleaStat').textContent = await r.text();
  pollHttpStatus();
}
function toggleFleaTx(){ saveFlea(fleaTxOn ? '0' : '1'); }
async function toggleAdopt(){
  const r = await fetch('/api/adopt',{method:'POST',body:new URLSearchParams(adoptActive?{stop:'1'}:{sec:'60'})});
  document.getElementById('adoptStatus').textContent = await r.text();
  pollHttpStatus();
}

// Settings HTTP polling (every 3s)
async function pollHttpStatus(){
  try{
    const s = await (await fetch('/api/status')).json();
    const sb = document.getElementById('srcBadge');
    sb.textContent = s.using_sim ? '4-Node Simulator' : (s.live_nodes + ' Live Radio(s)');
    sb.className = s.using_sim ? 'pill warn' : 'pill ok';
    adoptActive = !!s.adopt_active;
    const ab = document.getElementById('adoptBtn');
    if(ab){
      ab.textContent = adoptActive ? ('Stop Adopting ('+s.adopt_left_s+'s)') : 'Adopt New Nodes (60s)';
      ab.className = adoptActive ? 'active' : 'primary';
    }
    const as = document.getElementById('adoptStatus');
    if(as && s.adopt_msg && s.adopt_msg !== 'Idle') as.textContent = s.adopt_msg;
    document.getElementById('netMode').textContent = s.ap_mode ? ('Field AP'+(s.ap_only?' (Locked)':'')) : 'Wi-Fi STA';
    document.getElementById('netSsid').textContent = s.ssid;
    document.getElementById('netIp').textContent = s.ip;
    document.getElementById('apStas').textContent = s.ap_mode ? s.ap_stas : '-';
    document.getElementById('tciCnt').textContent = s.tci_clients;
    document.getElementById('upVal').textContent = s.uptime_s + 's';
    const wb = document.getElementById('wifiBody');
    wb.innerHTML = (s.wifi_nets && s.wifi_nets.length)
      ? s.wifi_nets.map((w,i)=>`<tr><td>${i+1}</td><td class="mono">${w}</td><td><button onclick="delWifi(${i})">Delete</button></td></tr>`).join('')
      : '<tr><td colspan="3" class="k">None — boots directly into HIRAM-ARRAY Field AP</td></tr>';
    fleaTxOn = !!s.flea_tx_on;
    const fp = document.getElementById('fleaPill');
    if(fp){ fp.textContent = fleaTxOn ? 'TX ON (0V)' : 'Off'; fp.className = fleaTxOn ? 'pill warn' : 'pill'; }
    const fb = document.getElementById('fleaTxBtn');
    if(fb){ fb.textContent = fleaTxOn ? 'Stop Flea TX' : 'Key Flea (15s)'; fb.className = fleaTxOn ? 'active' : 'primary'; }
    if(s.flea_status) document.getElementById('fleaStat').textContent = s.flea_status;
    if(!fleaSynced && typeof s.flea_src === 'number'){
      fleaSynced = true;
      document.getElementById('fleaSrc').value = String(s.flea_src);
      document.getElementById('fleaOff').value = String(s.flea_offset_hz||0);
      document.getElementById('fleaOffLbl').textContent = ((s.flea_offset_hz||0)>=0?'+':'')+(s.flea_offset_hz||0)+' Hz';
      document.getElementById('fleaGain').value = String(s.flea_gain||24);
      document.getElementById('fleaGainLbl').textContent = String(s.flea_gain||24);
      document.getElementById('fleaAutoCal').checked = !!s.flea_autocal;
      document.getElementById('fleaUrl').value = s.flea_url || '';
      onFleaSrcChange();
    }
  }catch(e){}
}
async function apiCtrl(obj){ await fetch('/api/ctrl',{method:'POST',body:new URLSearchParams(obj)}); pollHttpStatus(); }
async function addWifi(ev){
  ev.preventDefault();
  await fetch('/api/wifi',{method:'POST',body:new URLSearchParams({ssid:document.getElementById('wSsid').value.trim(),pass:document.getElementById('wPass').value})});
  document.getElementById('wPass').value='';
  setTimeout(pollHttpStatus, 2000);
}
async function delWifi(i){ await fetch('/api/wifi/del',{method:'POST',body:new URLSearchParams({idx:i})}); pollHttpStatus(); }
async function addNodeManual(){
  const ip = document.getElementById('inNodeIp').value.trim(); if(!ip) return;
  await fetch('/api/ctrl',{method:'POST',body:new URLSearchParams({add_node:ip})});
  document.getElementById('inNodeIp').value='';
  pollHttpStatus();
}

highlightMode(); drawSpectrum(); drawPolar(); drawElevation(); drawMap();
connectWs(); pollHttpStatus();
setInterval(pollHttpStatus, 3000);
</script>
</body>
</html>)HTML";
