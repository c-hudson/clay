#!/usr/bin/env python3
"""Stonebridge: the made-up game in the guide's pictures.

    demo-mud.py <port> [<log file>]

It sends a welcome, answers `look`, `say` and `wave`, and after every `look` sends the
two lines the guide's actions match: the town crier's shout (recipe 1 gags it)
and "Tobias waves at you." (recipe 2 answers it). Every line a client sends is appended to
the log, which is how shots.sh proves the auto-reply reached the game."""
import socket
import sys
import threading

PORT = int(sys.argv[1])
LOG = sys.argv[2] if len(sys.argv) > 2 else None

BOLD, CYAN, GREEN, YELLOW, GREY, OFF = "\x1b[1m", "\x1b[1;36m", "\x1b[32m", "\x1b[33m", "\x1b[90m", "\x1b[0m"

WELCOME = [
    f"{CYAN}~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~{OFF}",
    f"{CYAN}   S T O N E B R I D G E{OFF}",
    f"{GREY}   a small town that exists only in this guide{OFF}",
    f"{CYAN}~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~{OFF}",
    "",
    'Type "look" to look around, or "say hello" to say hello.',
    "",
]
ROOM = [
    f"{BOLD}Market Square{OFF}",
    "Stalls crowd the cobbled square beneath a clock tower that has said ten past four "
    "for as long as anyone can remember. A baker is setting out trays of warm bread, and "
    "a grey cat watches the fish stall with great patience.",
    f"{GREEN}Obvious exits:{OFF} North, East, West",
    f"{YELLOW}Maren{OFF} and {YELLOW}Tobias{OFF} are here.",
]
EVENTS = [
    f'{YELLOW}Maren{OFF} says, "Good to see you again!"',
    'The town crier shouts, "Hear ye! The market closes at dusk!"',
    "Tobias waves at you.",
]


def strip_telnet(data, state):
    """Drop telnet commands (IAC x, IAC WILL/WONT/DO/DONT opt, IAC SB ... IAC SE)."""
    out = bytearray()
    for b in data:
        t = state[0]
        if t == 0:
            if b == 255:
                state[0] = 1
            else:
                out.append(b)
        elif t == 1:
            if b == 255:
                out.append(b)
                state[0] = 0
            elif 251 <= b <= 254:
                state[0] = 2
            elif b == 250:
                state[0] = 3
            else:
                state[0] = 0
        elif t == 2:
            state[0] = 0
        elif t == 3:
            if b == 255:
                state[0] = 4
        elif t == 4:
            state[0] = 0 if b == 240 else 3
    return bytes(out)


def send(conn, lines):
    conn.sendall("".join(line + "\r\n" for line in lines).encode())


def answer(conn, line):
    word, _, rest = line.strip().partition(" ")
    word = word.lower()
    if word in ("look", "l"):
        send(conn, ROOM + EVENTS)
    elif word == "say" and rest:
        send(conn, [f'You say, "{rest}"'])
    elif word == "wave" and rest:
        send(conn, [f"You wave at {rest}.", f"{YELLOW}{rest}{OFF} grins."])
    elif word:
        send(conn, ['Huh?  (Type "look" to look around.)'])


def client(conn):
    state = [0]
    buf = b""
    try:
        send(conn, WELCOME)
        while True:
            data = conn.recv(4096)
            if not data:
                return
            buf += strip_telnet(data, state)
            while b"\n" in buf:
                raw, buf = buf.split(b"\n", 1)
                line = raw.rstrip(b"\r").decode("utf-8", "replace")
                if LOG:
                    with open(LOG, "a") as f:
                        f.write(line + "\n")
                answer(conn, line)
    except OSError:
        pass
    finally:
        conn.close()


server = socket.socket()
server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
server.bind(("127.0.0.1", PORT))
server.listen(5)
while True:
    conn, _ = server.accept()
    threading.Thread(target=client, args=(conn,), daemon=True).start()
