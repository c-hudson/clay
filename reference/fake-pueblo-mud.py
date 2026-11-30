#!/usr/bin/env python3
"""A tiny MUSH that speaks Pueblo, for testing Clay's Pueblo support (src/pueblo.rs).

    fake-pueblo-mud.py PORT [--style penn|mux|moo] [--picture URL] [--rxlog FILE] [--no-banner]

It behaves as the real servers do (their source is quoted in .claude/rules/pueblo.md):

  penn  PennMUSH: silent at the connect; the banner "This world is Pueblo 1.10
        Enhanced." and the welcome text come a second later, or at once when the client
        sends anything first (src/bsd.c: do_command cancels the timer and calls
        welcome_user). PUEBLOCLIENT is taken before or after login and answered with
        </xch_mudtext><img xch_mode=purehtml><xch_page clear=text>; lines end <BR>\\n
        (the contents list with a bare \\n); ANSI codes stay between the tags; text is
        escaped (&lt; &amp; &quot;).
  mux   TinyMUX/TinyMUSH: "This world is Pueblo 1.0 enhanced" (no period); the answer
        is </xch_mudtext><img xch_mode=html>; lines end \\r\\n; exits are
        <a xch_cmd="North"> North </a>; colour as <COLOR #rrggbb>.

  moo   A MOO, as one behaved live on 2026-11-26: the banner is the FIRST line of the
        welcome text, sent at the connect, and PUEBLOCLIENT is a login-screen command
        only - after "connect" it is "I don't understand that." and Pueblo never comes
        on. (How a MOO marks up its rooms is not copied from any core: the mux forms.)

Until a client says PUEBLOCLIENT the same rooms are sent as plain text, so one server
shows both. Two rooms: "look", "goto #1"/"goto #2", "north"/"south" move between them;
"look #N" looks at something; "prompt" sends a prompt ending in GA; "say <x>" echoes it
back escaped (try "say <b>hi</b> & bye"); "quit" closes. Every line received is printed
and, with --rxlog, appended to FILE (so a test can check what a link's click sent).
"""
import argparse
import socketserver
import sys
import threading
import time

ap = argparse.ArgumentParser()
ap.add_argument("port", type=int)
ap.add_argument("--style", choices=["penn", "mux", "moo"], default="penn")
ap.add_argument("--picture", default=None, metavar="URL", help="an <img src> in room #1's description")
ap.add_argument("--rxlog", default=None, metavar="FILE")
ap.add_argument("--no-banner", action="store_true", help="a game with Pueblo switched off: no banner, PUEBLOCLIENT is 'Huh?'")
args = ap.parse_args()

ESC = "\x1b"
IAC_GA = b"\xff\xf9"

ROOMS = {
    1: {"name": "Room One", "desc": 'A café & a sign that says "<welcome>".', "exits": [("North", 2)], "things": [("Widget", 3)]},
    2: {"name": "Room Two", "desc": "A long hall. The door back is south.", "exits": [("South", 1)], "things": []},
}


def esc(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


class Mush(socketserver.BaseRequestHandler):
    def setup(self):
        self.html = False
        self.room = 1
        self.lock = threading.Lock()
        self.connected = False
        self.welcomed = False

    def send(self, text):
        with self.lock:
            try:
                self.request.sendall(text.encode("utf-8"))
            except OSError:
                pass

    def eol(self):
        if self.html and args.style == "penn":
            return "<BR>\n"
        return "\r\n"

    def line(self, text):
        """One line of the game's own text (escaped in HTML mode)."""
        self.send((esc(text) if self.html else text) + self.eol())

    def look(self):
        room = ROOMS[self.room]
        if not self.html:
            self.send(f"{ESC}[1m{room['name']}{ESC}[0m(#{self.room}R)\r\n{room['desc']}\r\n")
            if room["things"]:
                self.send("Contents:\r\n" + "".join(f"{n}(#{i})\r\n" for n, i in room["things"]))
            self.send("Obvious exits:\r\n" + "  ".join(n for n, _ in room["exits"]) + "\r\n")
            return
        if args.style == "penn":
            out = '<XCH_PAGE CLEAR="LINKS PLUGINS"><IMG XCH_GRAPH=HIDE><HR>'
            out += f'<A XCH_CMD="look #{self.room}">{ESC}[1m{esc(room["name"])}{ESC}[0m(#{self.room}R)</A><BR>\n'
            out += esc(room["desc"]) + "<BR>\n"
            if self.room == 1 and args.picture:
                out += f'<IMG SRC="{esc(args.picture)}" ALT="The room"><BR>\n'
            if room["things"]:
                out += "Contents:\n" + "".join(f'<A XCH_CMD="look #{i}">{ESC}[1m{n}{ESC}[0m(#{i})</A>\n' for n, i in room["things"])
            out += "Obvious exits:<BR>\n"
            out += ", ".join(f'<A XCH_CMD="goto #{i}" XCH_HINT="Go {n.lower()}">{n}</A>' for n, i in room["exits"]) + "<BR>\n"
        else:
            out = f"<img xch_graph=hide><center><h3>{esc(room['name'])}(#{self.room}R)\r\n</h3></center>{esc(room['desc'])}\r\n"
            if self.room == 1 and args.picture:
                out += f'<img src="{esc(args.picture)}">\r\n'
            if room["things"]:
                out += "Contents:\r\n" + "".join(f'<a xch_cmd="look {n}">{n}(#{i})</a>\r\n' for n, i in room["things"])
            out += "Obvious exits:\r\n"
            out += "  ".join(f'<a xch_cmd="{n}"> {n} </a>' for n, _ in room["exits"]) + "\r\n"
            out += '<COLOR #ff0000>A red line.</COLOR> <a href="https://example.com/help">Help</a>\r\n'
        self.send(out)

    WELCOME = "Welcome to the test MUSH.\r\nUse connect <name> <password>.\r\n"

    def welcome(self):
        """The banner and the welcome text, once, in the order and at the time the style's server sends them."""
        with self.lock:
            if self.welcomed:
                return
            self.welcomed = True
        banner = "" if args.no_banner else {
            "penn": "This world is Pueblo 1.10 Enhanced.\r\n",
            "mux": "This world is Pueblo 1.0 enhanced\r\n\r\n",
            "moo": "This world is Pueblo 1.10 enhanced.\r\nMOOId: #-1\r\n",
        }[args.style]
        self.send(banner + self.WELCOME)

    def late_welcome(self):
        time.sleep(1.0)
        self.welcome()

    def handle(self):
        if args.style == "penn":
            # Nothing for a second, unless the client speaks first (see `command`).
            threading.Thread(target=self.late_welcome, daemon=True).start()
        else:
            self.welcome()
        buf = b""
        while True:
            try:
                data = self.request.recv(4096)
            except OSError:
                return
            if not data:
                return
            # Telnet negotiation is not this server's subject: drop IAC sequences.
            clean = bytearray()
            i = 0
            while i < len(data):
                if data[i] == 0xFF and i + 1 < len(data):
                    i += 3 if data[i + 1] in (0xFB, 0xFC, 0xFD, 0xFE) else 2
                    continue
                clean.append(data[i])
                i += 1
            buf += bytes(clean)
            while b"\n" in buf:
                raw, buf = buf.split(b"\n", 1)
                text = raw.decode("utf-8", "replace").rstrip("\r")
                print(f"RX {text!r}", flush=True)
                if args.rxlog:
                    with open(args.rxlog, "a", encoding="utf-8") as f:
                        f.write(text + "\n")
                if not self.command(text):
                    return

    def command(self, text):
        word = text.split(" ", 1)[0].lower()
        rest = text[len(word):].strip()
        self.welcome()
        if text.startswith("PUEBLOCLIENT "):
            if args.no_banner:
                self.send('Huh?  (Type "help" for help.)\r\n')
            elif args.style == "moo" and self.connected:
                self.send("I don't understand that.\r\n")
            elif not self.html:
                self.html = True
                if args.style == "penn":
                    self.send("</xch_mudtext><img xch_mode=purehtml><xch_page clear=text>\n")
                else:
                    self.send("</xch_mudtext><img xch_mode=html>\r\n")
        elif word == "connect":
            self.connected = True
            self.line("Connected. Last connect was from <somewhere> & nowhere.")
            self.look()
        elif word in ("look", "l"):
            if rest.startswith("#") and rest[1:].isdigit() and int(rest[1:]) not in ROOMS:
                self.line(f"You see thing {rest}: nothing special.")
            elif rest and not rest.startswith("#"):
                self.line(f"You see {rest}: nothing special.")
            else:
                self.look()
        elif word == "goto" or word in ("north", "south", "n", "s"):
            target = None
            if word == "goto" and rest.startswith("#") and rest[1:].isdigit():
                target = int(rest[1:])
            else:
                for name, to in ROOMS[self.room]["exits"]:
                    if name.lower().startswith(word):
                        target = to
            if target in ROOMS and any(to == target for _, to in ROOMS[self.room]["exits"]):
                self.room = target
                self.look()
            else:
                self.line("You can't go that way.")
        elif word == "say":
            self.line(f'You say, "{rest}"')
        elif word == "prompt":
            with self.lock:
                self.request.sendall(("HP 10&gt; " if self.html else "HP 10> ").encode() + IAC_GA)
        elif word == "quit":
            self.line("Bye.")
            return False
        elif text.strip():
            self.line('Huh?  (Type "help" for help.)')
        return True


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


if __name__ == "__main__":
    with Server(("127.0.0.1", args.port), Mush) as server:
        print(f"fake Pueblo MUSH ({args.style}) on 127.0.0.1:{args.port}", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            sys.exit(0)
