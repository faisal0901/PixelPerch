<div align="center">

<img src="package/content/Assets/logo.png" width="88" alt="PixelPerch's logo">

# PixelPerch

**A Dynamic Island and a glass dock for Windows 11 and Windows 10, on x64 and ARM64. One small file, written in Rust.**

[![Latest release](https://img.shields.io/github/v/release/Rover1218/PixelPerch)](https://github.com/Rover1218/PixelPerch/releases/latest)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)
![Windows 11 and 10](https://img.shields.io/badge/Windows-11%20%7C%2010-0078D4)
![x64 and ARM64](https://img.shields.io/badge/PC-x64%20%7C%20ARM64-0078D4)

<a href="https://apps.microsoft.com/detail/9P2959VB9726"><img src="https://get.microsoft.com/images/en-us%20dark.svg" width="220" alt="Get it from Microsoft"></a>

### [⬇ Download PixelPerch-Setup.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup.exe)

> ### 1.4.0 is the most stable version so far
> It has more than 40 fixes, big and small. It is also more lightweight: it gives
> memory back soon after the island closes, and does less work in the background.
>
> **New in 1.4.0: Windows 10 and ARM64.** Both are first versions, so please
> [say what doesn't work](https://github.com/Rover1218/PixelPerch/issues).
> There are lyrics on the closed island, a switch between players, a dock button
> for each browser profile and much more, in a file of about 3 MB.
>
> **Free here on GitHub, forever.** The Microsoft Store version costs a
> one-time **1.99 USD**. It is the same app with the same features
> and the same updates. The price is for the convenience: Microsoft checks
> and signs it, so Windows shows no warning, and the Store updates it for you.
>
> **Updates about once a week.** Open issues and pull requests are looked at
> every 7 days, and if something needs fixing, a new version follows. The
> [latest release](https://github.com/Rover1218/PixelPerch/releases/latest) is
> always the main, stable one.

![The island opens with music, a reminder is typed, a file is dropped on the shelf, and the pointer goes along the dock](docs/pictures/film.webp)

</div>

PixelPerch sits at the top of your screen as a small pill with the time. Point
at it and it opens: music, search, clipboard history, notes, reminders, quick
settings and more. If you like, it also replaces the taskbar with a glass dock.

- **Light.** The download is about 3 MB. It usually takes 15 to 40 MB of memory
  and next to no processor time.
- **Private.** No account and no tracking. What it keeps stays in one folder on
  your PC.
- **Out of the way.** It hides for games and fullscreen videos, and shrinks to
  a thin line over maximised windows. It can also hide completely until you
  point at it, which is good for OLED screens.

![The closed island](docs/pictures/closed.png)

## Contents

[Install](#install) · [The island](#the-island) · [The dock](#the-dock) ·
[File preview](#file-preview) · [Updates](#updates) · [Uninstall](#uninstall) ·
[What goes online](#what-goes-online) · [Your data](#your-data) ·
[Questions](#questions) · [Build it yourself](#build-it-yourself) · [Contributing](#contributing) · [Licence](#licence)

## Install

There are two ways. Pick one, not both: only one copy runs at a time, and each
has its own settings.

| Your PC | What to take |
|---|---|
| Windows 11 | the Microsoft Store, or [PixelPerch-Setup.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup.exe) |
| Windows 11 on ARM (Snapdragon) | [PixelPerch-Setup-arm64.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup-arm64.exe) |
| Windows 10, version 2004 or later | the same two: the Microsoft Store, or [PixelPerch-Setup.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup.exe) |

<details>
<summary><b>What is different on Windows 10 and ARM64?</b></summary>

- **Windows 10** draws no blur behind windows like ours, so the glass is a
  see-through tint, and Settings has a plain background. The fonts and icons are
  Windows 10's own. The dock is the newest part there.
- **ARM64** is the same app, built for ARM processors. It updates itself with
  ARM's own file.
- Not sure which version you have? Press Win+R and type `winver`; the processor
  is in Windows Settings, System, About.

</details>

### From the Microsoft Store (1.99 USD)

Open [PixelPerch in the Microsoft Store](https://apps.microsoft.com/detail/9P2959VB9726)
and click **Get** or **Install**. Windows shows no warning, and the Store keeps
it up to date.

### With the setup file (free)

1. Download
   [PixelPerch-Setup.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup.exe)
   (on ARM: [PixelPerch-Setup-arm64.exe](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-Setup-arm64.exe))
   and open it.
2. Windows may say "Windows protected your PC", because the file isn't signed
   with a paid certificate. Click **More info**, then **Run anyway**.
3. Choose a folder if you want another one, and click **Install**.
4. Windows asks for permission once. Say **Yes** if you want notifications in
   the island. With **No**, everything else still works, and you can allow it
   later in the Notifications tab.

That's all. PixelPerch starts right away, and again each time you sign in. You
can switch that off in Settings.

<img src="docs/pictures/setup.png" width="520" alt="The setup window">

<details>
<summary><b>What is that one permission for?</b></summary>

Windows lets an app read notifications only if the app belongs to a *package*,
and takes a package only if it trusts the certificate that signed it.
PixelPerch carries a tiny package with its own certificate. Adding the
certificate to this PC's "Trusted People" needs an administrator's Yes. The key
behind the certificate signed this one package and was then destroyed, so
nothing else can be signed with it. Uninstalling takes both away again.

</details>

On PCs with **Smart App Control** switched on, Windows may block the setup
altogether, as it does with most small unsigned apps.

### Portable, without installing

Download
[PixelPerch-portable-x64.zip](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-portable-x64.zip)
(on ARM: [PixelPerch-portable-arm64.zip](https://github.com/Rover1218/PixelPerch/releases/latest/download/PixelPerch-portable-arm64.zip)),
unzip it anywhere and open `pixelperch.exe` inside. It is the same app: its
settings stay in a `data` folder beside it, and updates replace it where it is.

## The island

Point at the pill to open it. Right-click PixelPerch's icon near the clock for
Settings. Every tab can be switched on or off there. PixelPerch speaks 13
languages: English, Deutsch, Español, Français, हिन्दी, 日本語, 한국어, Português
(Brasil), Русский, Türkçe, Tiếng Việt, 简体中文 and עברית. It follows Windows, or pick one
in **Settings, General**.

| | |
|---|---|
| **Music**: whatever plays on your PC, with a seek bar, volume and, if you like, synced lyrics, on the closed island too. The bars on the closed island move with the real sound of your PC, which is only looked at in memory (`plain_bars = true` under `[music]` turns that off). When several apps have something playing, dots switch between them.<br>![Music](docs/pictures/music.png) | **Search** (Alt+Space): apps, settings and files. Windows' own tools such as Device Manager are found too, and an open app comes to the front. Paste a path, and Enter opens that file or folder. With nothing typed, the last 10 things you opened.<br>![Search](docs/pictures/search.png) |
| **AI**: ChatGPT, Claude, Gemini and others, one click away in your browser. Drag the tiles into your own order.<br>![AI](docs/pictures/ai.png) | **Calendar**: the month, and reminders. Write "call mum 6pm", and the island tells you then.<br>![Calendar](docs/pictures/calendar.png) |
| **Notes**: write something down. It is saved by itself.<br>![Notes](docs/pictures/notes.png) | **File shelf**: drop files on the island, go to another folder or app, and drag them out again.<br>![File shelf](docs/pictures/shelf.png) |
| **Widgets**: weather, your drives and a timer.<br>![Widgets](docs/pictures/widgets.png) | **Wallpapers**: sections such as Calm, Nature and Space, cut to your screen. "Daily" brings a new one every day.<br>![Wallpapers](docs/pictures/wallpapers.png) |
| **Tools**: screenshots, and files into other formats.<br>![Tools](docs/pictures/tools.png) | **Task Manager**: what your PC is doing (the NPU too, if it has one), and an ✕ to end an app.<br>![Task Manager](docs/pictures/taskmgr.png) |
| **Screen time**: how long you used each app, today and in the last 7 days.<br>![Screen time](docs/pictures/screentime.png) | **Clipboard**: what you copied, to paste, pin, search or drag out.<br>![Clipboard](docs/pictures/clipboard.png) |
| **Notifications**: the same ones as in Windows' notification centre. A small count on the closed island says how many are new; click one to open its app, or swipe it aside.<br>![Notifications](docs/pictures/notifications.png) | **Quick Controls**: volume, brightness, Wi-Fi, Bluetooth, night light and more.<br>![Quick Controls](docs/pictures/controls.png) |

**Todo**: tasks to tick off. Write "pay rent friday" and it gets that day; overdue ones turn red, and done ones fold away under "3 done".

**Game mode** (this fork's own): three modes, Low, Balance and Performance, and
a switch that puts the time, FPS, and the load and temperature of the processor
and graphics card on the closed island, over a game too. Low runs the processor
without turbo, so it stays cooler; Performance keeps it fast. Switching game mode
off brings back the power plan you had. There are two modes,
one for every day and one for games, such as Low for work and Performance to play: pick
**Sehari-hari** or **Pas main** at the top of the tab, then a card. While a game is in
front, other apps get a lower priority, so the game goes first; nothing is closed, apps
that play sound are left alone, and all is as before once you leave the game
(`calm = false` turns that off, `leave = ["blender.exe"]` spares an app). If something took
much of the processor meanwhile, you are told after the game. **Otomatis** in its tab switches it on when a
game opens and off when it closes: Roblox, and every game Windows knows. Others can be
named in `config.toml`: `games = ["minecraft.exe"]` under `[game]`. Only the processor's temperature
needs MSI Afterburner running, as Windows doesn't tell it. The watts of the processor
come from Windows 11, and those of an NVIDIA card, its temperature and fan from its
driver; with other cards they come from Afterburner too. On a laptop games start
with Balance until you pick another mode, so that its maker's own modes (such as
Armoury Crate's, which also steer the fans) are left alone. The watts of the whole PC (±) are an estimate from
those two: nothing in a PC measures them. FPS need an
administrator's Yes once and signing in to Windows again; nothing is put into the
game. A game in exclusive fullscreen covers the island: choose borderless.
When the processor (92°, in a laptop 97°) or the graphics card (87°, in a laptop 90°) stays hot for some seconds, the
island glows orange and says what helps: for the processor Ctrl+Alt+L goes to Low, for
the graphics card lower the game's graphics or limit its FPS.

**Daftar game** in the tab lists the games it knows, and there you add one that runs, or pick
its .exe.

**Agent: every conversation** (this fork's own): **Percakapan** in the Agent tab lists all
conversations with Claude Code on this PC, from VS Code, the terminal, Claude's desktop app
and the tab itself. Click one to go on with it there. While it is still open in another
program, you go on in a copy, and the original stays as it is.

**Jadwal mati** (this fork's own): the power button at the foot of Quick Controls turns the PC
off, or lets it sleep or hibernate, after 30 minutes to 3 hours, at a time (once or every day),
or once Claude has finished its work, also in VS Code or a terminal. What is left stands beside
the clock. The last minute is always shown, with **Tunda 15 menit** and **Batalin**, and it
waits while Claude works or you play. Nothing is forced: an app with something unsaved holds
it up, and then the PC stays on.

**Popups**: volume, brightness, microphone, Caps Lock, Bluetooth devices,
reminders and new notifications show in the island for a moment. A Wi-Fi
network joined or left, and a Bluetooth device going away, can too: both are
off at first, in **Settings, Popups**.

**Colours**: in **Settings, Appearance** there are several sets. "Wallpaper"
takes its colour from your desktop picture and changes with it. **Windows accent
colour** uses the one you picked in Windows, and **Opacity** sets how much of
what is behind shows through the island and the dock.

**When nothing is playing**, the closed island can show a clock, a thin line, an
empty pill, or nothing at all until you point at it (**Hidden**, good for OLED
screens). That is in **Settings** too.

**The closed clock** can be up to 150% bigger (**Settings, Appearance**), and show
the weekday, the date or only the time (**Settings, General**). It can also stay
while an app is in fullscreen.

**Opening it**: point at the island, or click it if you prefer; a key can open
it from any app too. With two screens it can stay on the main one, on the other
one, or follow the mouse.

**Drives** in Widgets open in File Explorer with a click.

*The pictures are drawn by the app itself with made-up content.*

### Keys

| Key | What it does |
|---|---|
| Alt+Space | Search. Enter opens, Ctrl+Enter shows the file's folder, Ctrl+Backspace deletes a word, Esc closes |
| Ctrl+Print Screen | Screenshot: drag over an area or click a window; Enter takes the whole screen, Esc nothing |
| Ctrl+Shift+Space, or Alt+` | Opens and closes the island. Off at first: **Settings, Behaviour**, "Open island key" |
| Ctrl+Alt+G | Game mode on and off, from inside a game too. Another key: `key` under `[game]` in `config.toml` |
| Ctrl+Alt+L | Goes to Low, only while game mode warns of a hot processor. Another key: `cool_key` under `[game]` |
| Space on a file in Explorer | Preview |
| Win+1 to Win+9 | The dock's apps, while the dock is on |

Search and screenshots can have other keys, or none, in Settings. Alt+Space
normally opens a window's menu; that comes back when you pick another key.

### Reminders

Type what and when into the box in the Calendar tab, and press Enter. While you
type, the line above says what was understood.

| You write | You are told |
|---|---|
| call mum 6pm | today at 18:00, or on the day you picked in the calendar |
| dentist tomorrow 9:30 | tomorrow at 9:30 |
| report friday 10am | next Friday at 10:00 |
| tea in 5 min | five minutes from now |

Days with a reminder have a dot. If the island is hidden at that time, for
example behind a game, you hear the sound and see the reminder afterwards. If
the PC was off, you see it at the next start.

### Your calendars

The Calendar tab can show the events of Google Calendar, Outlook or Todoist
too, each calendar with a colour of its own. In **Settings, Calendar**, pick
where your calendar is, follow the three steps to copy its secret link, and
press **Paste link**: PixelPerch checks it at once and says how many events it
found. There is no sign-in, and PixelPerch only reads the calendar, every half
hour. Ten minutes before an event, the island says so; that can be switched
off on the same page.

### The file shelf

Hold the files over the pill until it opens, and drop them on "Keep on the
shelf". They stay where they are; the shelf only remembers them. The switch at
the top says what dragging out does:

- **Copy**: like copy and paste. The original stays, and the file stays on the
  shelf for the next place.
- **Move**: like cut and paste. The file goes to the new folder and leaves the
  shelf.

### Convert files

Open the Tools tab and choose files, or drag files onto the island and drop them
on "Convert". The new file goes next
to the original, which is never changed or overwritten.

| From | Into |
| --- | --- |
| Pictures | PNG, JPG, TIFF, BMP, or one PDF of several |
| Sound | MP3, M4A, WAV, FLAC |
| Video | MP4, a smaller MP4, or just the sound |
| PDF | Word, text, a picture of each page |
| Word, RTF, ODT, text | PDF, Word, text, RTF, pictures |
| Excel, ODS, CSV | PDF, Excel, CSV (a file for each sheet) |
| PowerPoint, ODP | PDF, PowerPoint, pictures |

Documents need Microsoft Office or LibreOffice (free) on the PC. Pictures,
sound, video and PDF pages need nothing. Everything happens on your PC. Files
with a password, and videos Windows can't play, can't be converted.

### Quick Controls

A click on a tile switches it. The **›** opens a page inside the island: Wi-Fi
networks, Bluetooth devices, accessibility, projecting and casting. Scroll over
the tiles for the second page. What your PC doesn't have, such as Wi-Fi on a
desktop with a cable, is grey and comes last. On the sound page, each app has a
volume and a mute button of its own.

## The dock

![The dock](docs/pictures/dock.png)

Off at first. Switch it on in **Settings, Taskbar**, and it takes the place of
Windows' taskbar:

- your pinned apps, running apps, and live previews of their windows
- a button for each browser profile
- with several screens: all apps on each dock, or only the ones open there
- tray icons (on the main screen or on every one), battery, microphone, and a
  clock if you want one
- unread notifications counted on the apps
- at the bottom, top, left or right, on one screen or all
- hanging from the edge like the island, or floating
- hidden while a window is maximised, always, or never; an app that flashes for
  attention brings it out for a few seconds

**Another look** (this fork's own): with `look = "dock"` under `[taskbar]` in
`config.toml` the dock has large icons that grow in a wave under the pointer.
An app you start hops until it is there. With `genie = true` a click on an app in front
draws its window into the icon, and the next click brings it out again (still being tried).
Previews and menus come out of their icon, glide on to the next one, and an app
that starts hops. It looks best floating (`shape = "island"`) and 64 high.

With **Tray icons** set to **Main screen**, only the date and time follow
the apps on other docks. Choose **Every screen** for all system controls.

Right-click PixelPerch's tray icon to switch between the Windows taskbar
and PixelPerch's dock.

Drag apps to reorder them. Drop a file on an app to open it there.
Right-click the Start button for Windows' quick links menu (as Win+X), and an
app for its Jump List (recent items and tasks), plus **End task** when it is on in Windows' settings. To get
Windows' own taskbar back, right-click the dock or PixelPerch's tray icon.
Right-clicking the dock also gives Windows' Task Manager, Settings, Pause
notch, Restart and Quit,
so the tray icon can be switched off in **Settings, General** while the dock
is on; with the dock off the icon stays, since it is then the way to Settings
and Quit. If PixelPerch
ever stops unexpectedly, Windows' taskbar comes back by itself.

## File preview

Select a file in Explorer or on the desktop and press **Space**. The arrow keys
go on to the next file; Space or Esc closes it. Pictures and text always work;
other files, such as PDF and Office ones, work when Windows has a preview for
them. A folder lists what it holds: click an item to look at it, double-click to
open it.

## Updates

A new version comes about once a week, when there is something to fix or add.
It is the same for both; the Store's can be a few days later, because
Microsoft checks each one first.

**From the Microsoft Store:** the Store updates it.

**With the setup file:** PixelPerch looks for a new version here on GitHub
every hour. When there is one, an **Update** button shows in the island.
One click puts it in place, and your settings stay. Nothing is installed without that click, and only
updates signed with this project's own key are accepted.

To look right now: **Settings, Data & about**. To switch it off: **Settings,
General**.

## Uninstall

**Windows Settings, Apps, Installed apps, PixelPerch, Uninstall.** You can keep
your settings and history, or delete them too. The copy from the Store always
takes them with it, screenshots too, so copy the ones you want to keep first.

## What goes online

Only this. There is no account and no tracking, and nothing about you or your
files is sent.

| Service | When | What it gets |
|---|---|---|
| GitHub | only with the setup file's copy: every hour, with "Look for updates" on | a request for the newest version |
| Open-Meteo | in the Widgets tab, once you typed a place | that place |
| Wallhaven, Picsum, Bing | in the Wallpapers tab, and once a day with "Daily" on | the section you look at |
| LRCLIB | while music plays, with "Synced lyrics" on (off at first) | the song's title and artist |
| Your calendar's service (Google Calendar, Outlook, Todoist) | every half hour, once you pasted its link in Settings, Calendar | a request for that calendar, by its link |
| Google | only when you pick "Search the web for …" | the words you typed |

As with any website, these services see your internet address. The whole
[privacy page](PRIVACY.md) is short, too.

## Your data

A backup: **Settings, Data & about, Export** puts your settings, notes, tasks and
reminders into one file, and **Restore** brings them back, on another PC too.
PixelPerch then starts again. What you had before stays in `data\before-restore`.
Clipboard history, screen time and calendar links aren't in the file. Keep it
safe: anyone who has it can read the notes in it.

Everything is in the `data` folder next to `pixelperch.exe`. Unless you chose
another folder, that is `%LOCALAPPDATA%\Programs\PixelPerch\data`. The copy from
the Store has a folder of its own, which **Settings, Data & about** opens.

| What | Where |
|---|---|
| Settings | `config.toml` |
| Clipboard history (at most 200 items; pictures at most 200 MB) | `clipboard\` |
| Screenshots, until you delete them | `screenshots\` |
| Wallpapers you picked, and a copy of your own one | `wallpapers\` |
| The last things opened from Search | `search.json` |
| Notes | `notes.json` |
| Reminders, until a week after their time | `reminders.json` |
| The links of the calendars you follow, always encrypted (their events are not kept) | `calendars.json` |
| Where the files on the shelf are, not the files themselves | `shelf.json` |
| How long each app was in front and in the background, and the PC's electricity, for at most 21 days | `screentime.json` |
| The days' reports, for a year | `laporan` |
| When the PC is to be turned off | `jadwal.json` |
| The code of the Phone tab and the phones let in, only with "Ingat HP ini", always encrypted | `hp.dat` |

Copies from password managers are encrypted, so only your Windows account can
read them. You can also leave them out, in Settings. The copy from the Store
leaves them out at first, and encrypts everything in this table except settings
and pictures.

**Screen time** never leaves your PC. It counts only names of apps and minutes,
not what you do in them. "Background" is how long an app ran behind another one,
also in the tray, while you were at the PC; it counts for apps you have opened in
the last days, and isn't part of the total. To stop it, switch the tab off in **Settings, Tabs**; the
bin in the tab deletes what was counted.

**The day's report** (this fork's own): the page icon in the Screen time tab opens a
text file with how long the PC was on, your apps, and about how much electricity
that took, in kWh and rupiah, with what it comes to in a week, a month and a year. It
is written every 10 minutes and once more when the PC shuts down, one file a day for
a year, in `data\laporan`. The watts are read as in game mode, without Afterburner on most PCs; only the
processor and the graphics card are measured, the rest is an estimate, and the screen
isn't in it. A laptop on battery is measured whole, and its screen counts. The price is PLN's for 1300 and 2200 VA; another goes into `config.toml`:
`price = 1352` under `[screentime]`, and `report = false` stops the files. The bin
deletes them too.

**The week's recap** (this fork's own): **Rekap** in the Screen time tab shows your most
productive hours, the apps that took most of your time, and what changed since the week
before. Each app counts as work, fun or other; click it to change that. On Monday the island
tells you about last week once.

**The Phone tab** (this fork's own): files, pictures and text between a phone and the
PC, like AirDrop, for Android and iPhone and without an app on the phone. Scan the code
in the tab with the phone's camera: a page opens in its browser. What you pick there
comes into `Download\Dari HP`, after you have said **Terima** once; text goes to the
clipboard. Files dragged onto the island (or picked with a click) wait on that page to be
saved. Both have to be on the same Wi-Fi or network, and nothing goes over the internet.
Windows asks once whether PixelPerch may be reached (its firewall): allow it. The code is
another one each time, and the PC can be reached only while the tab is open, something is
on its way, or a phone still has the page open. **Ingat HP ini** keeps the code, so that
the page can be saved on the phone's home screen; the PC can then be reached from your
network all the time. What is sent isn't encrypted on the way: use it at home, not on a
public Wi-Fi.

## Questions

**I see every notification twice.** Windows still shows its own banner. Turn
off "Show notification banners" in Windows Settings, System, Notifications.

**A song doesn't show up.** The app that plays it must appear in Windows' own
media controls. Browsers, Spotify and most players do.

**"Set up" in the Notifications tab does nothing.** That was a fault of the
portable copy up to 1.3.0. Update, then click **Set up** once more.

**Does it work on Windows 10 or ARM?** Yes, since 1.4.0: see [Install](#install).

**Something is wrong.**
[Open an issue](https://github.com/Rover1218/PixelPerch/issues) and say what
you did, what happened, and your Windows version.

## Build it yourself

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
git clone https://github.com/Rover1218/PixelPerch
cd PixelPerch
cargo test
cargo build --release
```

`target\release\pixelperch.exe` is the app. Renamed to `PixelPerch-Setup.exe`
it is the setup. How the code is put together and how releases are made is in
[CLAUDE.md](CLAUDE.md), for people as well as for coding agents.

## Contributing

Want to help? Thank you! Here is how it works:

1. Pick an [open issue](https://github.com/Rover1218/PixelPerch/issues), or
   open one first if yours isn't there.
2. Open a pull request that names it (`Fixes #123`). It gets checked, tested
   and merged if all is well.
3. **Keep it small: one fix or one feature per pull request**, not 10 or 15
   issues together. Small ones are checked and merged much sooner.
4. Fill in the pull request template and follow
   [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

[MIT](LICENSE). The logos in `res/brands` belong to their owners and are only
used to point to their services; see
[res/brands/LICENSE.txt](res/brands/LICENSE.txt). PixelPerch has nothing to do
with Microsoft, Apple or any of the services it links to.
