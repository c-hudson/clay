# Routers and firewalls

Routers and computers differ too much for a guide to give exact steps for each. This
chapter explains what has to happen, so you know what to look for in yours.

<figure>
<svg viewBox="0 0 660 150" xmlns="http://www.w3.org/2000/svg" font-family="Guide Sans, sans-serif" font-size="12.5">
<defs><marker id="a2" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="#5b6270"/></marker></defs>
<rect x="6" y="40" width="120" height="50" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="66" y="62" text-anchor="middle">Your phone,</text><text x="66" y="78" text-anchor="middle">away from home</text>
<ellipse cx="216" cy="65" rx="52" ry="26" fill="#fff" stroke="#aab2c0" stroke-dasharray="4 3"/><text x="216" y="69" text-anchor="middle">The internet</text>
<rect x="306" y="34" width="150" height="62" rx="6" fill="#fdf6e6" stroke="#c58a12"/><text x="381" y="55" text-anchor="middle" font-weight="700">Your router</text><text x="381" y="71" text-anchor="middle" font-size="11">public address 203.0.113.5</text><text x="381" y="86" text-anchor="middle" font-size="11">forwards port 9000</text>
<rect x="504" y="34" width="150" height="62" rx="6" fill="#2456c4"/><text x="579" y="55" text-anchor="middle" fill="#fff" font-weight="700">The main Clay</text><text x="579" y="71" text-anchor="middle" fill="#dbe5fb" font-size="11">home address 192.168.1.20</text><text x="579" y="86" text-anchor="middle" fill="#dbe5fb" font-size="11">listening on port 9000</text>
<g stroke="#5b6270" stroke-width="1.6" fill="none" marker-end="url(#a2)"><path d="M126,65 L162,65"/><path d="M268,65 L302,65"/><path d="M456,65 L500,65"/></g>
<rect x="306" y="112" width="348" height="30" rx="6" fill="none" stroke="#aab2c0" stroke-dasharray="4 3"/><text x="480" y="131" text-anchor="middle" font-size="11" fill="#5b6270">your home network</text>
</svg>
<figcaption>A connection from outside reaches the router first. The router has to be told to pass it on.</figcaption>
</figure>

## On the same network

A device on your home network, wired or on the same Wi-Fi, reaches the main Clay at its
home address: the **LAN** line of `/reach`. The router is not in the way.

The one thing that can be is the main computer's own firewall, which may refuse incoming
connections. It has to allow them on TCP port 9000.

- **Windows:** Clay can add the rule itself. In **Settings > Web**, click **Open** beside
  **Remote Access**, then **Add Firewall Rule**. Windows asks for permission once.
- **macOS and Linux:** if a firewall is switched on, allow incoming connections to port
  9000 in it.

## From outside your home

Your router shows the internet one **public address** and keeps the computers behind it
out of reach. To let a connection through, the router needs a **port forwarding** rule:
"send whatever arrives on port 9000 to the computer running Clay." There are two ways
to make it.

- **Let Clay ask the router.** In the same **Remote Access** window, switch on **Port
  Mapping (UPnP)**. Many home routers accept the request. When it works, the **Router**
  line of `/reach` says `active`, and new lines under **Connect from another device**
  give the address to use from outside.
- **Make the rule yourself.** Open your router's settings page and look for "port
  forwarding" or "virtual server". Forward TCP port 9000 to the main computer's home
  address. Also give that computer a fixed address there, often called a DHCP
  reservation, so the rule keeps pointing at it.

Away from home you use the public address, which `/reach --lookup` shows. Most home
connections change it now and then, so look again if a device can no longer connect.

> **Note:** Some internet providers put many customers behind one shared address, and
> then no router rule can work. `/reach` says so on its **Router** line. Clay can also be
> reached through SSH or a private network such as Tailscale, with no forwarding at all:
> see "Remote access" in the online manual.
