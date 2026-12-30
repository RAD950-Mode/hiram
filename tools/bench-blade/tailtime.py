"""How long the noise lasts after a call's carrier drops (SQL-22, ferrite#103), from the radio's cable log.
The radio: a bench build, Cable log On, slot A alone on 446.4625 FM, restarted since anything last spoke to it (a byte
from the PC ends the log). Usage: FERRITE_XEON=HOST tailtime.py PORT [LEVEL]. Listens only, never sends a byte."""
import os, re, sys, tempfile, threading, time
import serial
import scantest as st

st.CENTRE = 446_200_000
OFF = 446_462_500 - st.CENTRE
def call(**kw):
    return [{"off": OFF, "mod": "fm", "tone": 1000, "on": 1.0, "period": 2.0, **kw}]
def fading(hz, **kw):
    return [{"off": OFF, "mod": "fm", "tone": 1000, "fade": hz, **kw}]
CASES = {"strong": call(), "-18 dB": call(db=-18), "walking": fading(1.5), "walking weak": fading(1.5, db=-18), "driving": fading(15), "driving weak": fading(15, db=-18)}
CASES = {k.replace(" ", ""): (v, None) for k, v in CASES.items()}

port = serial.Serial(sys.argv[1], 115200, timeout=0.05)
buf, stop = bytearray(), False
def read():
    while not stop:
        buf.extend(port.read(4096))
threading.Thread(target=read, daemon=True).start()
blade = st.Blade(int(sys.argv[2]) if len(sys.argv) > 2 else -4, CASES, 12)
try:
    for name in CASES:
        blade.play(name)
        del buf[:]
        time.sleep(8)
        blade.stop()
        time.sleep(0.5)
        t = bytes(buf).decode("latin1")
        ms = lambda tag: [int(x) for x in re.findall(re.escape(tag) + r"\D*?(\d+)", t)]
        back, shut = ms("tail back, ms"), ms("tail closed, ms")
        print(f"{name}: opens {t.count('sq open (chip)')}, closes {len(ms('sq shut, ms after the bit'))}; between ticks {t.count('tail peek')}; "
              f"muted to the close {shut}; muted and back {len(back)}, {sum(back)} ms in 8 s, longest {max(back, default=0)}", flush=True)
        open(os.path.join(tempfile.gettempdir(), f"tail-{name}.log"), "w").write(t)
finally:
    blade.close()
    stop = True
