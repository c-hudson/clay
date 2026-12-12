# Connecting remotely

The main Clay is running and has a password. Now attach another device to it. Use the
main computer's home address when the device is on your home network, and the public
address when it is away. This chapter writes the home address as `192.168.1.20`.

## From a web browser

Nothing needs installing. In any browser, on a phone, a tablet or a computer, open:

```
https://192.168.1.20:9000/clay/
```

Type the whole address, with `https://`, the `:9000` and the `/clay/`.

The first time, the browser warns that the connection is not private. That is expected:
Clay makes its own certificate instead of buying one. Choose the browser's **Advanced**
option and continue to the site. Then enter the password.

<div class="row small">
<figure class="browser" data-url="https://192.168.1.20:9000/clay/">
<img src="images/web-login.png" alt="The password box in a browser">
<figcaption>Clay asks for its password.</figcaption>
</figure>
<figure class="browser narrow" data-url="https://192.168.1.20:9000/clay/">
<img src="images/web-phone.png" alt="The session in a phone-sized browser">
<figcaption>The same session, in a phone-sized browser.</figcaption>
</figure>
</div>

## From another computer with Clay

Install Clay on the other computer (chapter 2) and start it with the main Clay's address:

```
clay --gui=192.168.1.20
```

`clay --console=192.168.1.20` does the same in a terminal. Either way Clay asks for the
password, then shows the main Clay's worlds as if you were sitting at it.

<figure class="w40 right">
<img src="images/remote.png" alt="The Remote Server page of Settings">
<figcaption>Settings > Remote on the second computer.</figcaption>
</figure>

To make that the normal way Clay starts on this computer:

1. Click **☰**, then **Settings**, then **Remote** at the left. (Clay 1.8.0 names
   this page **Server**.)
2. Enter the main Clay's address as **Host**, leave **Connection Type** at **Direct**
   and **Port** at `9000`, and type the **Password**.
3. Click **Save**.

From then on a plain `clay` on this computer attaches to the main Clay.
`clay --standalone` starts a separate Clay of this computer's own when you want one.

> **In a terminal:** type `/server` for the same page.

<div class="clear"></div>

## From the Android app

<figure class="w40 right">
<img src="images/android-server.png" alt="The Android app's Remote Server page">
<figcaption>The Android app's Remote Server page.</figcaption>
</figure>

Choose **Connect to a Server** when the app first asks how to run. If you chose **Run on
This Phone** earlier, open the app's Settings, go to its Remote Server page, and change
**Run Mode**.

- **Host**: the main Clay's home address.
- **Port**: `9000`.
- **Password**: the one you set in chapter 7.
- **Remote Host**: the public address, if you set up port forwarding in chapter 8. The
  app tries **Host** first and falls back to this one, so the same settings work at
  home and away.

Tap **Save & Connect**.

## What the devices share

Every attached device is looking at the same Clay:

- The worlds, their connections, the text, the actions and the settings are shared. A
  line you send from the phone appears on the desktop too.
- Each device chooses for itself which world it is looking at, and how big its text is.
- `/quit` on an attached device closes that device's view only. The main Clay and its
  connections carry on.

<div class="clear"></div>
