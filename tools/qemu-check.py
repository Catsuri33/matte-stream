#!/usr/bin/env python3
"""Check Game Stream inside Matte, in QEMU (headless): install it from the
local OCI layout tools/oci.sh made, open it from Home, plug a DualSense made
through uhid (Matte's smoke fixture), and check the app has it, then that
Back leaves. Then the network: a made-up PC on this machine (QEMU's
10.0.2.2) answers /serverinfo, the app asks it from its sandbox and lists
it. Screenshots go to <out>.

  tools/qemu-check.py [--gui] <matte> <images> <oci> <out>
    <matte>   a Matte checkout at the commit Cargo.toml pins (its tools/)
    <images>  its qemu image, built (output/qemu/images)
    <oci>     what tools/oci.sh wrote (dist/oci)
    --gui     instead of the checks: install it in a VM with a window, open
              it, and leave it to you, to play against your own Sunshine
              (the PC is 10.0.2.2). Its data (the PCs paired) is kept in
              <out> for the next run. Click in the window to give the VM
              the mouse; Ctrl+Alt+G takes it back.

Run it where Matte's tools/qemu-apps.py runs (python3, QEMU).
"""
import http.server, os, re, subprocess, sys, tarfile, threading, time
GUI = "--gui" in sys.argv[1:]
ARGS = [a for a in sys.argv[1:] if a != "--gui"]
if len(ARGS) != 4 or ARGS[0] in ("-h", "--help"):
    print(__doc__.strip())
    sys.exit(0 if ARGS[:1] in (["-h"], ["--help"]) else 2)
MATTE, IMAGES, OCI, OUT = ARGS
TOOLS = os.path.join(MATTE, "tools")
VERSION = subprocess.run([os.path.join(os.path.dirname(os.path.abspath(__file__)), "version.sh")], capture_output=True, text=True, check=True).stdout.strip()
os.makedirs(OUT, exist_ok=True)
QMP = os.path.join(OUT, "qmp.sock"); SERIAL = os.path.join(OUT, "serial.log")
failures = []

# A made-up PC: what Sunshine answers an unpaired client. The VM reaches
# this machine's 127.0.0.1 at 10.0.2.2.
asked = []
class FakePc(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        asked.append(self.path)
        body = (b'<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>QEMU-HOST-PC</hostname>'
                b'<appversion>7.1.431.-1</appversion><uniqueid>QEMU-HOST-0001</uniqueid><HttpsPort>47984</HttpsPort>'
                b'<mac>00:00:00:00:00:00</mac><PairStatus>0</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>')
        self.send_response(200 if self.path.startswith("/serverinfo?") else 404)
        self.send_header("Content-Type", "application/xml")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
pc = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakePc)
threading.Thread(target=pc.serve_forever, daemon=True).start()
PC = f"10.0.2.2:{pc.server_address[1]}"
# The QMP client and helpers of Matte's smoke test.
src = open(os.path.join(TOOLS, "qemu-smoke.py")).read()
ns = {"OUT": OUT, "SERIAL": SERIAL, "failures": failures, "GPU": None}
exec("import json, os, re, socket, subprocess, time\n" + src[src.index("def check("):src.index("def install_jellyfin")], ns)
check, Qmp, mark, wait_for, wait_re, serial_text = (ns[k] for k in ["check", "Qmp", "mark", "wait_for", "wait_re", "serial_text"])
fixture = os.path.join(OUT, "input-fixture")
subprocess.run([os.path.join(IMAGES, "..", "host", "bin", "x86_64-linux-gcc"), "-Os", "-s", os.path.join(TOOLS, "qemu-input.c"), "-o", fixture], check=True)
bundle = os.path.join(OUT, "apps.tar")
with tarfile.open(bundle, "w") as t:
    for n in ["matte-stream", "matte-repo.toml"]:
        t.add(os.path.join(OCI, n), arcname=n)
    t.add(fixture, arcname="input-fixture")
size = os.path.getsize(bundle)
with open(bundle, "r+b") as f:
    f.truncate((size + 511) // 512 * 512)
DATA = os.path.join(OUT, "data.ext4"); SEED = os.path.join(OUT, "seed")
os.makedirs(SEED, exist_ok=True)
open(os.path.join(SEED, "settings.toml"), "w").write("setup_version = 1\n")
if not (GUI and os.path.exists(DATA)):
    with open(DATA, "wb") as f:
        f.truncate(600 * 1024 * 1024)
    subprocess.run([os.path.join(IMAGES, "..", "host", "sbin", "mkfs.ext4"), "-F", "-q", "-L", "data", "-d", SEED, DATA], check=True)
if os.path.exists(QMP):
    os.remove(QMP)
qemu = subprocess.Popen([os.path.join(IMAGES, "run-qemu.sh"), "window" if GUI else "headless", "--qmp", QMP, "--data", DATA],
                        stdin=subprocess.PIPE, stdout=open(SERIAL, "w"), stderr=subprocess.STDOUT)
def sh(cmd, done, timeout=60):
    at = mark(); qemu.stdin.write(("\n" + cmd + "\n").encode()); qemu.stdin.flush()
    return wait_for(done, timeout, at), at
try:
    q = Qmp(QMP)
    check(wait_re(r"first frame on screen|shell info: frames: ", 40), "shell up")
    check(wait_for("appd info: listening", 20), "appd up")
    time.sleep(2)
    q.cmd("blockdev-add", **{"driver": "raw", "node-name": "apps", "file": {"driver": "file", "filename": bundle, "read-only": True}, "read-only": True})
    q.cmd("device_add", driver="usb-storage", id="apps0", drive="apps")
    ok, _ = sh(f"for i in 1 2 3 4 5; do [ -b /dev/sda ] && break; sleep 1; done; mkdir -p /run/apps && dd if=/dev/sda bs=512 count={(size + 511) // 512} 2>/dev/null | tar -x -C /run/apps && echo 'cop''ied'", "copied", 30)
    check(ok, "copied")
    ok, at = sh(f"matte-appctl install oci:/run/apps/matte-stream:{VERSION} --repo /run/apps/matte-repo.toml; echo 'rc-'$?", "rc-", 90)
    check("rc-0" in serial_text()[at:], "Game Stream installed")
    time.sleep(2)
    at = mark()
    q.key("home", *["left"] * 10, "ret")
    check(wait_re(r"dev\.catsuri33\.stream drew its first frame", 20, at), "Game Stream drew on screen")
    if GUI:
        print("\nGame Stream is open in the window: add the PC 10.0.2.2 and play.\n"
              "Close the window when you are done (the app's log: " + SERIAL + ").")
        qemu.wait()
        sys.exit(0)
    check(wait_for("the controllers are the app's", 10, at), "the shell gave it the controllers")
    pad = mark()
    qemu.stdin.write(b"\n/run/apps/input-fixture dualsense 3; echo 'pad''-gone'\n"); qemu.stdin.flush()
    check(wait_for("fake pad sent its controls", 15, pad), "DualSense plugged")
    time.sleep(0.5)
    q.shot("stream-start")
    check(wait_for("pad-gone", 10, pad), "DualSense left")
    at = mark()
    q.key("ret")
    time.sleep(1)
    q.shot("stream-keyboard")
    q.key("esc")
    time.sleep(1)
    at = mark()
    q.key("esc")
    check(wait_re(r"apps: dev\.catsuri33\.stream (exit status 0|exited)", 10, at), "Back left the app")
    ok, at = sh("matte-appctl logs dev.catsuri33.stream | tail -8; echo 'lo''gs'", "logs", 10)
    text = serial_text()[at:]
    check(re.search(r"stream: controller \d+: .*DualSense.* \(player 1\)", text) is not None, "the app got the DualSense as player 1")
    # The network, from the sandbox: a PC the app knows (as if added by
    # address) is asked again when the app opens.
    ok, at = sh("echo dir=$(dirname $(dirname $(find /data -path '*/moonlight/uniqueid' 2>/dev/null | head -1)))", "dir=/", 10)
    m = re.search(r"dir=(/\S+)", serial_text()[at:])
    check(m is not None, "the app's data folder")
    if m:
        hosts = '[{"id":"QEMU-HOST-0001","name":"PC","address":"' + PC + '"}]'
        sh(f"printf '%s' '{hosts}' > {m.group(1)}/hosts.json; chmod 666 {m.group(1)}/hosts.json; echo 'writ''ten'", "written", 10)
        at = mark()
        q.key("home", *["left"] * 10, "ret")
        check(wait_re(r"dev\.catsuri33\.stream drew its first frame", 20, at), "Game Stream opened again")
        deadline = time.time() + 10
        while not asked and time.time() < deadline:
            time.sleep(0.2)
        check(any(p.startswith("/serverinfo?uniqueid=") for p in asked), f"the app asked the PC at {PC} from its sandbox")
        time.sleep(1)
        q.shot("stream-pc")
        q.key("esc")
finally:
    try:
        qemu.stdin.write(b"\npoweroff -f\n"); qemu.stdin.flush(); qemu.wait(10)
    except Exception:
        qemu.kill()
print(f"\n{len(failures)} failure(s)" + "".join(f"\n  - {f}" for f in failures))
sys.exit(1 if failures else 0)
