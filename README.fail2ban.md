# Using fail2ban with Clay

Clay bans misbehaving addresses on its own. [fail2ban](https://github.com/fail2ban/fail2ban)
can turn those bans into firewall rules. This page explains when that's worth doing and how
to set it up. Linux only: fail2ban doesn't run on Windows or macOS.

## What Clay already does

Every connection to Clay's web port, from anywhere but this machine, is checked before
anything is served. An address is **banned after**:

- **two probes**:
  - asking for a page outside Clay's web path (`/clay/` unless you changed the Web Path);
  - a malformed request;
  - a failed auth-key knock;
  - a secure (TLS) connection started and never finished;
  - more than 30 connections in 10 seconds;
- **five wrong passwords.**

Clay never bans:

- localhost;
- for probes only, an address matching a specific entry in your allow list, or the
  whitelisted host. Wrong passwords still count for these.

A banned address is dropped the moment it connects. **Bans are kept in `~/.clay/bans.dat`**
across reloads, updates, quits and reboots, and last until `/unban <address>` removes them.
`/ban` lists them.

Every ban is written to `~/.clay/remote.log` as one line, in local time:

```
[2026-12-09 14:02:11] BANNED 203.0.113.5 BANNED reason=stealth-probe:/wp-login.php
```

That line is all fail2ban needs.

## What fail2ban adds

- **The port looks closed.** Clay can only drop a banned address after the operating system
  has already accepted the connection, so a scanner can still see that something is
  listening. A firewall drop never answers at all.
- **One ban for every service.** An address that probes Clay can be shut out of SSH and
  everything else too. It works the other way as well: fail2ban's `sshd` jail can keep
  addresses that guess SSH passwords away from Clay.
- **Alerts and reports.** fail2ban's actions can email you, or report addresses to abuse
  lists such as AbuseIPDB.

**What it doesn't add:**

- **It isn't faster.** Clay bans the moment it decides to; fail2ban acts after it reads the
  log line.
- **It doesn't stop more guesses.** Clay already stops an address after five wrong passwords,
  on the connections it has open too.
- **It doesn't help against many addresses at once.** Neither one stops an attack spread
  across many addresses.

**In short:** if Clay's port is the only thing open to the internet, Clay's own bans are
enough. If SSH is open too (and it is, if you reach Clay from outside with `clay --ssh`),
fail2ban is worth it. Its standard `sshd` jail matters most, and the Clay jail rides along
for free.

## Setting it up

**Match only Clay's `BANNED` lines**, not the failures behind them (`HTTP-DROP`,
`WEBSOCKET ... AUTH-FAILURE`). Clay has already counted the strikes and skipped the addresses
it must never ban; fail2ban knows nothing of your allow list and would lock you out, for
example when your phone retries an old password.

### The filter: `/etc/fail2ban/filter.d/clay.conf`

```ini
[Definition]
datepattern = ^\[%%Y-%%m-%%d %%H:%%M:%%S\]
mode        = banned
mdre-banned = ^\s*BANNED <HOST>\b
mdre-gate   = ^\s*GATE-DROP <HOST>\b
failregex   = <mdre-<mode>>
```

`mode` picks which pattern a jail uses, the same mechanism fail2ban's own `sshd` filter uses.
`banned` is the default. `gate` is only for an allow list (see "Not caught" below).

### The jails: `/etc/fail2ban/jail.d/clay.local`

```ini
[clay]
enabled  = true
filter   = clay
backend  = polling
logpath  = /home/first/.clay/remote.log
port     = 9000
maxretry = 1
findtime = 1h
bantime  = 1d
bantime.increment = true
bantime.maxtime   = 4w
ignoreip = 127.0.0.1/8 ::1 192.168.0.0/16
```

- **`logpath`:** the home directory of the account that runs Clay.
- **`port`:** Clay's web port.
- **`ignoreip`:** your own network's range. fail2ban never bans these.
- **`backend = polling`:** reads a log file. Some distributions default to the systemd
  journal, which Clay doesn't write to.
- **`maxretry = 1`:** one `BANNED` line is enough, because Clay already did the counting.
- **No comments on a setting's line.** Write a comment on its own line, starting with `#`.
  Some fail2ban versions read `polling ; comment` as the whole value.

### Two Clays

One jail can watch several logs and protect several ports. A ban from either log then blocks
the address on both ports:

```ini
logpath  = /home/first/.clay/remote.log
           /home/second/.clay/remote.log
port     = 9000,9100
```

Put each `logpath` on its own indented line, and separate ports with commas.

To keep each ban to its own Clay's port, write two jails, `[clay-9000]` and `[clay-9100]`,
each with its own `logpath` and `port`. They can still go in the same file.

A wildcard also works: `logpath = /home/*/.clay/remote.log`. fail2ban only finds the matching
files when it starts or reloads, so a Clay set up later needs a `fail2ban-client reload`.

### How long a ban lasts

- **`bantime.increment = true`** doubles each new ban of the same address: 1 day, then 2, 4,
  8, up to `bantime.maxtime`.
- **`dbpurgeage`:** fail2ban remembers earlier bans in its database, which by default forgets
  entries after a day. If that's still 1 day, a ban from more than a day ago may be forgotten
  and the next ban starts again at 1 day. Raise it in `/etc/fail2ban/fail2ban.local`:
  ```ini
  [DEFINITION]
  dbpurgeage = 30d
  ```
- **Repeat bans are rare with Clay.** Clay keeps a ban until `/unban`, so a banned address
  can't trigger a second `BANNED` line until you unban it. fail2ban's job here is the firewall
  drop, and a long `bantime` is fine.

### Testing and starting

```bash
sudo fail2ban-regex /home/first/.clay/remote.log clay
sudo fail2ban-client -t && sudo systemctl restart fail2ban
sudo fail2ban-client status clay
```

`fail2ban-regex` should report one match per `BANNED` line already in the log, or none if
there aren't any yet.

## What is and isn't caught

**Caught**, by Clay's ban and then the jail:

- **Crawlers and scanners asking for any other path:** `/`, `/robots.txt`, `/wp-login.php`,
  `/.env` and so on. Strikes add up across visits until Clay restarts, so a crawler that asks
  for `/` today and `/robots.txt` next week is banned on the second visit.
- **Password guessing** and **connection floods**.

**Not caught:**

- **Something that finds `/clay/` itself.** It gets the login page, and fetching that isn't a
  strike. It's banned only after five wrong passwords. `clay` is the default and is no
  secret. **Set the Web Path** (Settings > Web) to something nobody would guess: then every
  crawler request is a strike, and only people you've given the address can reach the page.
- **Bare port scans.** A connection that opens and sends nothing is dropped without a strike.
  A scan that never completes the connection never reaches Clay at all, so neither Clay nor
  fail2ban sees it.
- **A scanner that rejects Clay's self-signed certificate** (`TLS-ERROR` in the log). That's
  not counted, because a person's browser refusing the certificate looks the same.
- **`/favicon.ico` and `/apple-touch-icon`:** dropped without a strike, since browsers ask
  for them on their own.
- **Everything an allow list stops.** With an allow list set, Clay drops every address not on
  it before answering at all, logs `GATE-DROP`, and never counts a strike. Such an address
  gets nothing, but fail2ban never hears about it. To firewall those too, add a second jail
  (in the same file):
  ```ini
  [clay-gate]
  enabled  = true
  filter   = clay[mode=gate]
  backend  = polling
  logpath  = /home/first/.clay/remote.log
  port     = 9000
  maxretry = 3
  findtime = 1h
  bantime  = 1d
  ignoreip = 127.0.0.1/8 ::1 192.168.0.0/16
  ```
  It needs its own jail because `maxretry` is per jail. The Android app and the GUI get past
  the allow list with the auth key, so they never produce `GATE-DROP`. A plain browser of
  yours from an address not on the list would, though, and three tries would block it in the
  firewall. Test the pattern with `sudo fail2ban-regex /home/first/.clay/remote.log
  "clay[mode=gate]"`.

## Unbanning

An address banned both ways has to be unbanned both ways:

```bash
sudo fail2ban-client set clay unbanip 203.0.113.5
```

…and in Clay, `/unban 203.0.113.5`, which also removes it from `~/.clay/bans.dat`.

The server builds have no `/unban`:

- **`clay_multi`:** its bans are in the operator's `~/.clay/bans.dat`.
- **`clay_web`:** its `bans.dat` is beside `web.dat`.

For either, delete the address's line and restart the server, or send it `SIGUSR1`.

## Things to know

- **Not behind a proxy or tunnel** (nginx, Cloudflare Tunnel, a port forward that rewrites
  the source address). Every client would then show the proxy's address, and Clay doesn't
  read `X-Forwarded-For`. Neither Clay's bans nor fail2ban can work there.
- **The port can move.** If Clay's port is taken when it starts, it uses the next free one,
  and the jail would watch the wrong port. To be safe, use the `iptables-allports` action
  (`banaction = iptables-allports` in the jail). It also blocks SSH and everything else for
  that address: good against an attacker, harsher if it's ever you, so keep `ignoreip` right.
- **Log rotation:** Clay never rotates `remote.log`. Plain logrotate is fine, because Clay
  opens the file again for every line.
- **Time zone:** the timestamps are local time with no zone, so run fail2ban in the same time
  zone as Clay. That's only a problem in a container.
- **SSH:** SSH logins, Clay's SSH Pipe included, go through sshd, so fail2ban's standard
  `sshd` jail covers them.

## When fail2ban won't start

`systemctl status fail2ban` shows only the last few lines. These show more:

```bash
sudo fail2ban-client -t                          # checks the whole config and names the bad line
sudo journalctl -u fail2ban -b -n 50 --no-pager  # the service's full start-up messages
sudo tail -50 /var/log/fail2ban.log              # fail2ban's own log
```

Start with `fail2ban-client -t`. A configuration error stops fail2ban before it opens its own
log, so `fail2ban.log` often has nothing about it.

**Common causes:**

- **A comment on a setting's line**, such as `maxretry = 1 ; one is enough`. Move it to a
  line of its own starting with `#`.
- **A placeholder left in**, such as `<your LAN>` or `/home/<you>/`.
- **A log file that doesn't exist yet.** fail2ban refuses to start if a jail's `logpath`
  matches no file ("Have not found any log file for clay jail"). Clay creates `remote.log`
  only at its first remote event, so a Clay that's never had a remote connection may not have
  one. Create it as the account that runs Clay, e.g.
  `sudo -u first touch /home/first/.clay/remote.log`, then restart fail2ban.
