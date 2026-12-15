# Setting up Clay for remote connections

This chapter turns the Clay on your computer into a **main Clay** that your other devices
can attach to. It takes a password and one command. Chapter 8 covers the network between
the devices, and chapter 9 connects them.

## What it takes

- **A Clay that stays running.** Other devices can attach only while the main Clay is
  running, on a computer that is switched on and awake.
- **A password.** Anyone who can reach your Clay and knows the password gets your
  sessions and your saved game logins, so make it long.
- **A route between the devices.** On the same home network there is nothing more to do.
  From outside, your router has to let the connection in.

## Set the password

<figure class="w40 right">
<img src="images/web.png" alt="The Web page of Settings">
<figcaption>Settings > Web, with a password typed in.</figcaption>
</figure>

1. Click **☰**, then **Settings**, then **Web** at the left.
2. Set **Port** to `9000`. It starts at Disabled, and the other fields appear once it
   isn't.
3. Type a password in the **Password** box, and leave **Web Path** at `clay`.
4. Click **Save**.

Clay starts listening on port 9000 when you save. Until you turn the port on, nothing
outside your computer can reach Clay.

> **In a terminal:** type `/web`. **Port** starts at Disabled: press Space to change it
> to 9000, and the other fields appear. Enter a **Password**, then save.

Five wrong passwords from one address ban that address. `/ban` on the main Clay lists
the banned addresses, and `/unban 192.168.1.30` lets that one back in.

<div class="clear"></div>

## Ask Clay how to reach it

Type `/reach` on the main Clay. It reports where it is listening and what to enter on
each kind of device:

<!-- reach: begin -->

```
Remote access to this Clay
  Web server: on, port 9000, path /clay/
  LAN:        https://192.168.1.20:9000/clay/
  Public IP:  unknown (use Look Up Public IP or /reach --lookup)
  Firewall:   n/a - Clay manages the firewall on Windows only
  Router:     off (enable Port Mapping (UPnP) to forward the port)
Connect from another device:
  Browser (LAN):         https://192.168.1.20:9000/clay/
  Clay GUI:              clay --gui=192.168.1.20
  Clay console:          clay --console=192.168.1.20
  Android app:           Host 192.168.1.20, Port 9000
```

<!-- reach: end -->

Your addresses will differ. The **LAN** line is this computer's address on your home
network, and the lines under **Connect from another device** are for chapter 9. Keep
them handy.

## Keep the main Clay running

Closing the main Clay's window, or typing `/quit` in it, ends everything: its
connections to the games, and every device attached to it. So:

- Leave it running, and stop the computer from going to sleep.
- On a computer with no screen, such as a home server or a Raspberry Pi, start it with
  `clay -D`. That runs Clay with no interface of its own, for other devices to attach to.
  Set the port and password with `/web` first.
