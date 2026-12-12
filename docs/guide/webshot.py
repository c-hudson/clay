#!/usr/bin/env python3
"""Pictures of Clay's web page in headless Firefox, for the guide.

    webshot.py <url> <password> <login.png> <page.png> [width height scale]

Opens <url> (a Clay on this machine, so plain http), saves the login box as <login.png>,
logs in with <password>, types `look`, and saves the page as <page.png>. Firefox is driven
through geckodriver's WebDriver protocol, which is plain JSON over HTTP: nothing but the
standard library is needed. No window opens on the desktop."""
import base64
import json
import socket
import subprocess
import sys
import time
import urllib.request

url, password, login_png, page_png = sys.argv[1:5]
width = int(sys.argv[5]) if len(sys.argv) > 5 else 900
height = int(sys.argv[6]) if len(sys.argv) > 6 else 620
scale = sys.argv[7] if len(sys.argv) > 7 else "2"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORT = free_port()
BASE = f"http://127.0.0.1:{PORT}"


def call(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(BASE + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(r.read())["value"]


def script(session, js, *args):
    return call("POST", f"/session/{session}/execute/sync", {"script": js, "args": list(args)})


def wait_for(session, js, what, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if script(session, js):
            return
        time.sleep(0.2)
    raise SystemExit(f"webshot: timed out waiting for {what}")


def shot(session, path):
    png = base64.b64decode(call("GET", f"/session/{session}/screenshot"))
    with open(path, "wb") as f:
        f.write(png)
    print(f"webshot: {path}")


driver = subprocess.Popen(["geckodriver", "--port", str(PORT), "--host", "127.0.0.1"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
session = None
try:
    for _ in range(100):
        try:
            call("GET", "/status")
            break
        except OSError:
            time.sleep(0.1)
    session = call("POST", "/session", {"capabilities": {"alwaysMatch": {
        "browserName": "firefox",
        "moz:firefoxOptions": {
            "args": ["-headless", f"--width={width}", f"--height={height}"],
            "prefs": {"layout.css.devPixelsPerPx": scale},
        },
    }}})["sessionId"]
    call("POST", f"/session/{session}/url", {"url": url})
    wait_for(session, "var m = document.getElementById('auth-modal');"
                      "return !!m && getComputedStyle(m).display !== 'none'"
                      " && !!document.getElementById('auth-password');", "the login box")
    time.sleep(0.5)
    shot(session, login_png)
    script(session, "document.getElementById('auth-password').value = arguments[0];"
                    "document.getElementById('auth-submit').click();", password)
    wait_for(session, "return document.querySelectorAll('#output .line, #output > div').length > 3;",
             "the game's text")
    script(session, """
        var i = document.getElementById('input');
        i.focus(); i.value = 'look';
        i.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true}));
    """)
    time.sleep(1.5)
    shot(session, page_png)
finally:
    if session:
        try:
            call("DELETE", f"/session/{session}")
        except OSError:
            pass
    driver.terminate()
    driver.wait()
