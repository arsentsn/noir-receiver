<p align="center">
  <img src="assets/logo.png" alt="Noir Receiver" width="640">
</p>

<p align="center">
  <b>Play the music on your Android phone through your Mac's or PC's speakers.</b><br>
  A tiny menu bar app (on Windows, a tray app) for <a href="https://play.google.com/store/apps/details?id=me.arsentsn.noirplayer">Noir Player</a>. Free and open source.
</p>

<p align="center">
  <a href="https://github.com/arsentsn/noir-receiver/releases/latest"><img src="https://img.shields.io/github/v/release/arsentsn/noir-receiver?label=release&color=555" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/macOS-13%2B-555" alt="macOS 13 or later">
  <img src="https://img.shields.io/badge/Windows-10%20%2B%2011-555" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/Apple%20silicon%20%2B%20Intel-555" alt="Apple silicon and Intel">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-555" alt="MIT license"></a>
</p>

<p align="center">
  <img src="assets/demo.gif" alt="Picking the Mac in Noir Player's output picker: the song moves to the Mac's menu bar, and its popover shows the cover, scrubber and controls" width="874">
</p>

- **Lossless.** CD-quality audio over your Wi-Fi.
- **In your menu bar.** Song, artist, cover and a scrubber, with the icon moving to the music.
- **Your Mac's controls work.** Play, pause and skip from the menu bar, the media keys or
  Control Center, and the phone follows.
- **Nothing to configure.** Your phone finds your Mac by itself.
- **Only your phones.** A new phone has to be allowed once, so nobody else on your Wi-Fi can play
  through your Mac.

## Install

<!-- Noir Player links to #install: keep this heading. -->

### On a Mac

**The easy way.** Open Terminal (press ⌘ Space, type *Terminal*, press Return), paste this line,
press Return:

```sh
curl -fsSL https://raw.githubusercontent.com/arsentsn/noir-receiver/main/install.sh | sh
```

That's it: Noir Receiver is in your Applications folder and running. Run the same line again
to update. ([Here's what the script does.](install.sh))

**Or download it.** Get
[Noir-Receiver.zip](https://github.com/arsentsn/noir-receiver/releases/latest/download/Noir-Receiver.zip),
open it, and drag **Noir Receiver** into Applications. The first time you open it, macOS says
*"Apple could not verify 'Noir Receiver' is free of malware"* (older macOS: *"cannot be opened
because the developer cannot be verified"*). That's because the app isn't signed with a paid Apple
developer account. Click **Done**, open **System Settings → Privacy & Security**, scroll down and
click **Open Anyway**. You only do this once.

### On Windows

For Windows 10 (version 1809 or later) and 11.

**The easy way.** Right-click the Start button, choose **Terminal** (or **PowerShell**), paste this
line, press Enter. Run it again to update. ([Here's what the script does.](windows/install.ps1))

```powershell
irm https://raw.githubusercontent.com/arsentsn/noir-receiver/main/windows/install.ps1 | iex
```

**Or download it.** Get
[Noir-Receiver.exe](https://github.com/arsentsn/noir-receiver/releases/latest/download/Noir-Receiver.exe)
and open it. It is the whole app: there is nothing to install. The first time, Windows may say it
*"protected your PC"*, because the app isn't signed with a paid certificate: click **More info**,
then **Run anyway**.

Then:

1. When Windows asks about the firewall, allow **Private networks**.
2. Follow steps 2 and 3 below, with your PC in place of the Mac.

The icon sits by the clock; Windows may tuck it behind the **^** arrow, and you can drag it out.
If your phone doesn't list your PC, your Wi-Fi is probably set to *Public*: open **Settings →
Network & internet**, your Wi-Fi's properties, and choose **Private network**.

## Set up

1. When your Mac asks whether Noir Receiver may find devices on your local network, click **Allow**.
2. In Noir Player on your phone, turn on **Settings → Stream to Noir Receiver**.
3. In the player, open the output picker and choose your Mac. The first time, click **Allow** on
   your Mac.

Want it running all the time? Open **Settings…** from the popover and turn on **Start at login**.

## Good to know

- Your phone and your computer need to be on the **same Wi-Fi**.
- Everything stays on your network. No accounts, no cloud, no tracking.

**Uninstall:** click **Quit** in the popover, then drag Noir Receiver from Applications to the Trash.
On Windows, turn off **Start when I sign in** in Settings, click **Quit**, and delete
`%LOCALAPPDATA%\Programs\Noir Receiver` and its Start menu shortcut (or the .exe you downloaded).

## For developers

Building from source, how it works, and the wire protocol: [DEVELOPING.md](DEVELOPING.md).
Issues and pull requests are welcome.

[MIT](LICENSE) © arsentsn
