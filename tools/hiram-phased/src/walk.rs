//! Lightweight mobile `/walk` HTTP server & CSV range-test logger for `hiram-phased`.
//!
//! Designed for walking around the array with an **iPhone 15 Pro + Elecraft KX2** (or an
//! Android + HackRF sweep client):
//! - `GET  /walk`       -> Mobile-friendly dark RF walk-test logger page (reads phone GPS)
//! - `GET  /walk/state` -> JSON snapshot of array center, live `SIG AZ`, `Floor Δ`, & logged points
//! - `POST /walk/log`   -> Logs `(lat, lon, acc_m, note)` against the radios' GPS center & appends CSV
//! - `GET  /walk/csv`   -> Downloads the complete range-test CSV
//! - `POST /walk/clear` -> Clears logged walk points

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct WalkPoint {
    pub ts_unix: u64,
    pub lat: f64,
    pub lon: f64,
    pub acc_m: f32,
    pub dist_m: f32,
    pub true_az_deg: f32,
    pub meas_az_deg: Option<f32>,
    pub err_deg: Option<f32>,
    pub freq_hz: u32,
    pub floor_delta_db: f32,
    pub ref_locked: bool,
    pub note: String,
}

#[derive(Clone, Debug, Default)]
pub struct WalkLiveSnap {
    pub freq_hz: u32,
    pub array_center_ll: Option<(f64, f64)>,
    pub meas_az_deg: Option<f32>,
    pub floor_delta_db: f32,
    pub ref_locked: bool,
    pub ref_snr_db: f32,
    pub n_ant: usize,
}

pub struct WalkStore {
    pub live: WalkLiveSnap,
    pub points: Vec<WalkPoint>,
    pub csv_path: String,
}

impl WalkStore {
    pub fn new(csv_path: String) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            live: WalkLiveSnap::default(),
            points: Vec::new(),
            csv_path,
        }))
    }

    pub fn to_csv(&self) -> String {
        let mut s = String::from(
            "ts_unix,freq_hz,lat,lon,acc_m,dist_m,true_az_deg,meas_az_deg,err_deg,floor_delta_db,ref_locked,note\n",
        );
        for p in &self.points {
            let meas = p.meas_az_deg.map(|v| format!("{v:.1}")).unwrap_or_default();
            let err = p.err_deg.map(|v| format!("{v:+.1}")).unwrap_or_default();
            let note = p.note.replace(',', ";").replace('\n', " ");
            s.push_str(&format!(
                "{},{},{:.7},{:.7},{:.1},{:.1},{:.1},{},{},{:.2},{},{}\n",
                p.ts_unix,
                p.freq_hz,
                p.lat,
                p.lon,
                p.acc_m,
                p.dist_m,
                p.true_az_deg,
                meas,
                err,
                p.floor_delta_db,
                u8::from(p.ref_locked),
                note
            ));
        }
        s
    }

    fn log_point(&mut self, lat: f64, lon: f64, acc_m: f32, note: String) -> WalkPoint {
        let ts_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (clat, clon) = self.live.array_center_ll.unwrap_or((41.79618, -87.59527));
        let m_per_lat = 111_132.0;
        let m_per_lon = 111_320.0 * clat.to_radians().cos();
        let east = (lon - clon) * m_per_lon;
        let north = (lat - clat) * m_per_lat;
        let dist_m = east.hypot(north) as f32;
        let mut true_az = east.atan2(north).to_degrees();
        if true_az < 0.0 {
            true_az += 360.0;
        }
        let true_az_deg = true_az as f32;
        let meas_az_deg = self.live.meas_az_deg;
        let err_deg = meas_az_deg.map(|m| {
            let mut d = m - true_az_deg;
            while d > 180.0 {
                d -= 360.0;
            }
            while d < -180.0 {
                d += 360.0;
            }
            d
        });
        let pt = WalkPoint {
            ts_unix,
            lat,
            lon,
            acc_m,
            dist_m,
            true_az_deg,
            meas_az_deg,
            err_deg,
            freq_hz: self.live.freq_hz,
            floor_delta_db: self.live.floor_delta_db,
            ref_locked: self.live.ref_locked,
            note,
        };
        self.points.push(pt.clone());
        let csv = self.to_csv();
        let _ = std::fs::write(&self.csv_path, csv);
        pt
    }
}

pub fn spawn_walk_server(port: u16, store: Arc<Mutex<WalkStore>>) {
    thread::spawn(move || {
        let Ok(listener) = TcpListener::bind(("0.0.0.0", port)) else {
            eprintln!("walk server: failed to bind 0.0.0.0:{port}");
            return;
        };
        for stream in listener.incoming().flatten() {
            let st = store.clone();
            thread::spawn(move || handle_conn(stream, st));
        }
    });
}

fn handle_conn(mut stream: std::net::TcpStream, store: Arc<Mutex<WalkStore>>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let mut buf = [0u8; 8192];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");

    match (method, path) {
        ("GET", "/") | ("GET", "/walk") => {
            send_resp(&mut stream, "200 OK", "text/html; charset=utf-8", WALK_HTML);
        }
        ("GET", "/walk/state") => {
            let json = build_state_json(&store);
            send_resp(&mut stream, "200 OK", "application/json", &json);
        }
        ("GET", "/walk/csv") => {
            let csv = store.lock().map(|s| s.to_csv()).unwrap_or_default();
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"hiram_walk_log.csv\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                csv.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(csv.as_bytes());
        }
        ("POST", "/walk/log") => {
            let lat = parse_json_f64(body, "lat");
            let lon = parse_json_f64(body, "lon");
            let acc = parse_json_f64(body, "acc_m").unwrap_or(0.0) as f32;
            let note = parse_json_str(body, "note").unwrap_or_default();
            if let (Some(lat), Some(lon)) = (lat, lon) {
                if let Ok(mut st) = store.lock() {
                    let pt = st.log_point(lat, lon, acc, note);
                    let resp = format!(
                        "{{\"ok\":true,\"true_az_deg\":{:.1},\"dist_m\":{:.1},\"count\":{}}}",
                        pt.true_az_deg,
                        pt.dist_m,
                        st.points.len()
                    );
                    send_resp(&mut stream, "200 OK", "application/json", &resp);
                    return;
                }
            }
            send_resp(&mut stream, "400 Bad Request", "application/json", "{\"ok\":false,\"err\":\"missing lat/lon\"}");
        }
        ("POST", "/walk/clear") => {
            if let Ok(mut st) = store.lock() {
                st.points.clear();
                let _ = std::fs::write(&st.csv_path, st.to_csv());
            }
            send_resp(&mut stream, "200 OK", "application/json", "{\"ok\":true}");
        }
        _ => {
            send_resp(&mut stream, "404 Not Found", "text/plain", "Not Found");
        }
    }
}

fn send_resp(stream: &mut std::net::TcpStream, status: &str, ctype: &str, body: &str) {
    let hdr = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn parse_json_f64(body: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\"");
    let pos = body.find(&pat)? + pat.len();
    let rest = body[pos..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'))
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok()
}

fn parse_json_str(body: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let pos = body.find(&pat)? + pat.len();
    let rest = body[pos..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn build_state_json(store: &Arc<Mutex<WalkStore>>) -> String {
    let Ok(st) = store.lock() else {
        return "{}".to_string();
    };
    let center = match st.live.array_center_ll {
        Some((la, lo)) => format!("[{la:.7},{lo:.7}]"),
        None => "null".to_string(),
    };
    let meas = match st.live.meas_az_deg {
        Some(a) => format!("{a:.1}"),
        None => "null".to_string(),
    };
    let mut pts = String::from("[");
    for (i, p) in st.points.iter().rev().take(25).enumerate() {
        if i > 0 {
            pts.push(',');
        }
        let ma = p.meas_az_deg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "null".into());
        let er = p.err_deg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "null".into());
        let note = p.note.replace('"', "'");
        pts.push_str(&format!(
            "{{\"true_az\":{:.1},\"meas_az\":{},\"err\":{},\"dist_m\":{:.1},\"delta_db\":{:.1},\"note\":\"{}\"}}",
            p.true_az_deg, ma, er, p.dist_m, p.floor_delta_db, note
        ));
    }
    pts.push(']');
    format!(
        "{{\"freq_hz\":{},\"n_ant\":{},\"center_ll\":{},\"meas_az\":{},\"floor_delta_db\":{:.1},\"ref_locked\":{},\"ref_snr_db\":{:.0},\"count\":{},\"points\":{}}}",
        st.live.freq_hz,
        st.live.n_ant,
        center,
        meas,
        st.live.floor_delta_db,
        st.live.ref_locked,
        st.live.ref_snr_db,
        st.points.len(),
        pts
    )
}

const WALK_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1">
<title>Hiram Phased RX — Walk-Test Logger</title>
<style>
  :root{color-scheme:dark;--bg:#080c14;--card:#11192a;--b:#1e2a40;--c:#38bdf8;--g:#10b981;--a:#f59e0b;--t:#e6edf7;--m:#93a4bd}
  body{margin:0;padding:14px;background:var(--bg);color:var(--t);font:15px/1.45 -apple-system,system-ui,sans-serif}
  h1{margin:0 0 8px;font-size:18px;color:var(--c);letter-spacing:.04em}
  .card{background:var(--card);border:1px solid var(--b);border-radius:12px;padding:12px;margin-bottom:12px}
  .grid{display:grid;grid-template-columns:1fr 1fr;gap:8px;font-family:ui-monospace,monospace;font-size:13px}
  .big{font-size:20px;font-weight:700;color:#fff}
  .ok{color:var(--g)} .warn{color:var(--a)}
  input{width:100%;box-sizing:border-box;padding:10px;border-radius:8px;border:1px solid var(--b);background:#090e18;color:#fff;font-size:15px;margin-bottom:10px}
  button{width:100%;padding:14px;border:0;border-radius:10px;font-size:16px;font-weight:700;cursor:pointer}
  .btn-go{background:linear-gradient(135deg,#0ea5e9,#10b981);color:#041019}
  .btn-go:disabled{opacity:.45}
  .row{display:flex;gap:8px;margin-top:8px}
  .btn-sec{background:#182235;color:var(--t);border:1px solid var(--b);padding:10px;font-size:14px}
  table{width:100%;border-collapse:collapse;font-family:ui-monospace,monospace;font-size:12px;margin-top:6px}
  th,td{padding:5px 4px;border-bottom:1px solid var(--b);text-align:right}
  th:first-child,td:first-child{text-align:left}
</style>
</head>
<body>
<h1>HIRAM WALK-TEST LOGGER</h1>
<div class="card">
  <div class="grid">
    <div>Array Freq<div class="big" id="freq">--</div></div>
    <div>Measured SIG AZ<div class="big" id="sigaz">--</div></div>
    <div>Ref Beacon<div id="ref">--</div></div>
    <div>Floor Δ<div id="delta">--</div></div>
  </div>
</div>
<div class="card">
  <div class="grid">
    <div>Phone GPS<div id="gps" class="warn">Acquiring...</div></div>
    <div>Accuracy<div id="acc">--</div></div>
  </div>
  <div style="margin-top:10px">
    <input id="note" placeholder="Optional note (e.g. KX2 0.5W North corner)">
    <button id="logbtn" class="btn-go" disabled>Log Measurement Point</button>
    <div id="msg" style="margin-top:6px;font-size:13px;color:var(--m)"></div>
    <div class="row">
      <button class="btn-sec" onclick="location='/walk/csv'">Download CSV</button>
      <button class="btn-sec" onclick="clearLog()">Clear Log</button>
    </div>
  </div>
</div>
<div class="card">
  <div style="font-weight:600">Logged Points (<span id="cnt">0</span>)</div>
  <table>
    <thead><tr><th>Note</th><th>True°</th><th>Meas°</th><th>Err°</th><th>Dist</th></tr></thead>
    <tbody id="rows"></tbody>
  </table>
</div>
<script>
let curLat=null, curLon=null, curAcc=0;
if (navigator.geolocation) {
  navigator.geolocation.watchPosition(p => {
    curLat = p.coords.latitude;
    curLon = p.coords.longitude;
    curAcc = p.coords.accuracy || 0;
    document.getElementById('gps').textContent = curLat.toFixed(6)+', '+curLon.toFixed(6);
    document.getElementById('gps').className = 'ok';
    document.getElementById('acc').textContent = '±' + curAcc.toFixed(1) + ' m';
    document.getElementById('logbtn').disabled = false;
  }, err => {
    document.getElementById('gps').textContent = 'GPS err (HTTPS required on iOS): ' + err.message;
  }, { enableHighAccuracy: true, maximumAge: 1000, timeout: 10000 });
}
document.getElementById('logbtn').onclick = async () => {
  if (curLat === null) return;
  const note = document.getElementById('note').value.trim();
  const r = await fetch('/walk/log', {
    method: 'POST',
    headers: {'Content-Type':'application/json'},
    body: JSON.stringify({lat: curLat, lon: curLon, acc_m: curAcc, note})
  });
  const j = await r.json();
  document.getElementById('msg').textContent = j.ok
    ? `Logged #${j.count}: True ${j.true_az_deg.toFixed(1)}° @ ${j.dist_m.toFixed(1)} m`
    : 'Error: ' + (j.err || 'failed');
  poll();
};
async function clearLog() {
  if (!confirm('Clear all logged walk points?')) return;
  await fetch('/walk/clear', {method:'POST'});
  poll();
}
async function poll() {
  try {
    const j = await (await fetch('/walk/state')).json();
    document.getElementById('freq').textContent = (j.freq_hz/1e6).toFixed(4) + ' MHz';
    document.getElementById('sigaz').textContent = j.meas_az !== null ? j.meas_az.toFixed(0) + '°' : '--';
    const refEl = document.getElementById('ref');
    refEl.textContent = j.ref_locked ? `LOCK (${j.ref_snr_db} dB)` : 'UNLOCKED';
    refEl.className = j.ref_locked ? 'ok' : 'warn';
    document.getElementById('delta').textContent = (j.floor_delta_db>=0?'+':'') + j.floor_delta_db.toFixed(1) + ' dB';
    document.getElementById('cnt').textContent = j.count;
    document.getElementById('rows').innerHTML = j.points.map(p =>
      `<tr><td>${p.note||'-'}</td><td>${p.true_az.toFixed(0)}</td><td>${p.meas_az!==null?p.meas_az.toFixed(0):'--'}</td><td>${p.err!==null?(p.err>=0?'+':'')+p.err.toFixed(0):'--'}</td><td>${p.dist_m.toFixed(0)}m</td></tr>`
    ).join('');
  } catch(e) {}
}
setInterval(poll, 1000); poll();
</script>
</body>
</html>
"#;
