# What Clay is

Clay is a MUD client: a program for playing text games (MUDs, MUSHes, MOOs and their
relatives) over the internet. It runs on Windows, macOS, Linux and Android, as a desktop
app, in a terminal, or in a web browser.

This guide covers the basics: installing Clay, setting up a world, connecting, two simple
actions, a few settings, and reaching your Clay from another device. Everything else
(scripting, the map, logs, Slack and Discord worlds, text-to-speech and more) is in the
online manual; the last page says where.

## One Clay, several devices

Most clients run on one computer, and the game sees you leave when that computer goes to
sleep. Clay can work that way too. But it can also be shared: one copy of Clay, which this
guide calls the **main Clay**, holds your connections to the games, and your other devices
attach to it instead of connecting to the games themselves.

<figure class="w90">
<svg viewBox="0 0 640 190" xmlns="http://www.w3.org/2000/svg" font-family="Guide Sans, sans-serif" font-size="13">
<defs><marker id="a1" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="#5b6270"/></marker></defs>
<rect x="8" y="20" width="150" height="38" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="83" y="44" text-anchor="middle">A phone</text>
<rect x="8" y="76" width="150" height="38" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="83" y="100" text-anchor="middle">A web browser</text>
<rect x="8" y="132" width="150" height="38" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="83" y="156" text-anchor="middle">Another computer</text>
<rect x="250" y="56" width="150" height="78" rx="8" fill="#2456c4"/><text x="325" y="90" text-anchor="middle" fill="#fff" font-weight="700" font-size="15">The main Clay</text><text x="325" y="110" text-anchor="middle" fill="#dbe5fb" font-size="11.5">stays running</text>
<rect x="482" y="34" width="150" height="38" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="557" y="58" text-anchor="middle">A game</text>
<rect x="482" y="118" width="150" height="38" rx="6" fill="#f3f5f9" stroke="#aab2c0"/><text x="557" y="142" text-anchor="middle">Another game</text>
<g stroke="#5b6270" stroke-width="1.6" fill="none" marker-end="url(#a1)"><path d="M158,39 L246,78"/><path d="M158,95 L246,95"/><path d="M158,151 L246,112"/><path d="M400,82 L478,55"/><path d="M400,108 L478,135"/></g>
<text x="204" y="182" text-anchor="middle" font-size="11" fill="#5b6270">attach when you like</text><text x="441" y="182" text-anchor="middle" font-size="11" fill="#5b6270">stay connected</text>
</svg>
<figcaption>Every device shows the same session: the same worlds, the same text, the same history.</figcaption>
</figure>

You can start a conversation at your desk and carry on from your phone, and the game
never sees you leave. Chapters 2 to 6 need only one computer. Chapters 7 to 9 set up the
sharing.

## How this guide shows things

- The steps follow the **desktop app**, which is what opens on a Windows, macOS or Linux
  desktop. A green box marked **In a terminal** gives the same step for Clay's terminal
  interface.
- **☰** is the menu button at the left end of the status bar. "☰ > Settings" means:
  click ☰, then Settings.
- Text in `this type` is typed exactly as shown. Clay's own commands begin with `/`.
  Anything else you type is sent to the game.
- The pictures show a made-up game called Stonebridge. Wherever its address appears, use
  your own game's.
