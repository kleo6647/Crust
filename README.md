<p align="center"><img src="icon/logo.png" width="96" alt="Crust logo"></p>

<h3 align="center">Crust</h3>

<p align="center">A very light instant replay and gameplay recorder for Windows, written in Rust.<br>Press a key and the last minute of your game is saved.</p>

<p align="center"><a href="https://github.com/kleo6647/Crust/releases/latest/download/Crust.exe"><img src="docs/download.svg" width="280" alt="Download Crust.exe for Windows"></a></p>

<p align="center"><a href="#download">How to start</a></p>

<details align="center">
<summary>Older versions</summary>
<br>
<table align="center">
  <tr><th>Version</th><th>Date</th><th>Download</th></tr>
  <tr><td>1.0.5 (newest)</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.5/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.4</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.4/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.3</td><td>Dec 30, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.3/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.2</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.2/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.1</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.1/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.0</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.0/Crust-1.0.0.zip">Crust-1.0.0.zip</a></td></tr>
</table>
</details>

<br>

One small file, no account, no ads, no watermark. It goes online to look for a new version, and to upload a clip only when you choose to share one.

**Lighter on RAM and CPU than NVIDIA's instant replay, Medal and Outplayed**, going by [these numbers](#compared-with-other-recorders).

- **About 106x less RAM than NVIDIA's instant replay when both are turned off** (1.44 MB against 152 MB, measured on our PC on different days)
- **About 7x lighter on average** than NVIDIA, Medal and Outplayed, RAM and CPU together (a rough number, about 1.8x against NVIDIA alone)

Crust started out as **ClipRust**: *Clip* for the clips, *Rust* for the language it is written in. We shortened it to **Crust**.

<table align="center">
  <tr>
    <td width="50%" align="center"><b>Recording</b><br><br><img src="docs/settings-recording.png" alt="The Recording page of the settings"></td>
    <td width="50%" align="center"><b>Clips</b><br><br><img src="docs/settings-clips.png" alt="The Clips page of the settings"></td>
  </tr>
  <tr>
    <td width="50%" align="center"><b>Trim</b><br><br><img src="docs/trim.png" alt="Trimming a clip"></td>
    <td width="50%" align="center"><b>Audio</b><br><br><img src="docs/settings-sound.png" alt="The Audio page of the settings"></td>
  </tr>
  <tr>
    <td width="50%" align="center"><b>Hotkeys</b><br><br><img src="docs/settings-hotkeys.png" alt="The Hotkeys page of the settings"></td>
    <td width="50%" align="center"><b>Settings</b><br><br><img src="docs/app-page.png" alt="The Settings page"></td>
  </tr>
  <tr>
    <td colspan="2" align="center"><b>Help</b><br><br><img src="docs/settings-help.png" width="50%" alt="The Help page of the settings"></td>
  </tr>
</table>

## Download

1. [Download Crust.exe](https://github.com/kleo6647/Crust/releases/latest/download/Crust.exe) and move it to a folder of its own, not Program Files. Crust keeps its settings and clips next to it.
2. Open `Crust.exe`. The settings open, and Crust is on.
3. Play, and press **Ctrl+F10** to save the last 60 seconds. You can [change the key](#hotkeys).

Windows may say "Windows protected your PC", because Crust is new and not signed. If you trust it, click **More info**, then **Run anyway**. You can also read the code here first.

**Is it really this code?** From the version after 1.0.3 on, GitHub builds the downloads from the code here and signs a statement of it. With the [GitHub CLI](https://cli.github.com) you can check yours: `gh attestation verify Crust.exe --repo kleo6647/Crust`. Version 1.0.3 and older were built on our own PC, so they do not have that.

Prefer a zip, or an older version? They are all on the [releases page](../../releases).

**Updating:** Crust asks GitHub if there is a new version when it starts and once a day, never during a game. When there is one, a small window shows what is new. Click *Update now*, or open the settings, go to *Settings* and click *Check for updates* (the page is called *App* in 1.0.4 and older). Nothing is downloaded before you click *Update*. Version 1.0.0 does not have that yet, so replace its `Crust.exe` with the new one. Your settings and clips stay.

To remove Crust, turn off *Start with Windows* in the settings, quit it and delete the folder.

## What it does

- **Instant replay** of the last 5 seconds to 20 minutes, kept in RAM or on your drive
- **Recording** for as long as you like
- **Screenshots** with one key
- **Up to 4K, and up to 240 FPS**, if your graphics card can keep up
- **Pick the monitor** to record, if you have more than one
- **Game sound** from the output you pick, the microphone you pick, both, or only the microphone
- **Game only**: leaves voice chat apps and music out of the clip while a game is running
- **Trim** a clip on the Clips page. It saves a new clip in seconds and keeps the quality, because the video is not converted again
- **Separate sound files** of the game and your microphone for editing, if you want them
- **Copy for Discord**: one key makes a copy of the last clip that is under 20 MB. Paste it into a chat with Ctrl+V.
- **Temporary sharing**: optionally upload a clip you choose to free Litterbox hosting for 24 hours, and copy its link. No account needed.
- **Sorted by game**, each in its own folder, and one for desktop clips if you want it
- **All your clips in one place**: watch, trim, copy or delete them right in the app. Deleted clips are gone for good, they do not go to the Recycle Bin.
- **Optimize**: one button that quits Medal, OBS and Overwolf (Outplayed) when they run next to Crust
- **On and off with one key**, or by itself when a game opens and closes
- **Starts with Windows** if you want it, already turned on or waiting
- **Your own mix**: set how loud the game and your microphone are
- **With or without the mouse** in the video
- **Stretched resolutions** fill the whole video, the way you see them

## Temporary clip sharing

1. Open **Settings**, turn on **Enable clip uploads** under **Temporary sharing**, and click **Save**. It is off by default.
2. Open **Clips** and click the upload arrow in the upper-right corner of the clip you want to share.
3. When the upload finishes, its link is copied to the clipboard. Paste it into your chat or browser. Clicking the arrow again copies the same link while it is valid.

Uploads use [Litterbox](https://litterbox.catbox.moe/), a free host with no account, and request deletion after **24 hours**. Its limit is **1 GB per clip**; trim a larger recording first. Only the selected MP4 is uploaded, including the audio already in that video. Screenshots and separate audio files are not uploaded.

**Anyone with the link can view the clip.** Your original stays on your PC. A `.share.txt` file beside it keeps the link and expiry information. Deleting your local clip or switching sharing off does not remove a hosted copy; it expires through Litterbox. Switching sharing off prevents new uploads, and an upload already running can finish. Hosting availability and expiry are controlled by Litterbox; see its [API documentation](https://litterbox.catbox.moe/tools.php) and [terms](https://catbox.moe/legal.php).

Uploads run in a separate helper process, one at a time. A failed upload leaves your local clip intact and can be retried. No clip is uploaded automatically.

## Hotkeys

**You can change every key.** Click the Crust icon near the clock, open *Hotkeys*, click a key and press the new one. Almost any key works, with or without Ctrl.

| Key at first | |
|---|---|
| Ctrl+F10 | Save the replay |
| Ctrl+F9 | Start or stop recording |
| Ctrl+F8 | Turn Crust on or off |
| Ctrl+F7 | Copy the last clip for Discord |
| Ctrl+F11 | Take a screenshot |
| Ctrl+F6 | Turn the microphone on or off, when it is recorded |

Right-click the icon near the clock for the menu.

## How light is it?

Measured in VALORANT on one PC (Ryzen 7 5800X, RTX 2060 Super, 1440p 60 FPS video, 60 second replay in RAM):

| | |
|---|---|
| RAM in use | 259 MB, nearly all of it the replay itself |
| CPU | 0.14% |
| FPS lost | 2.6% facing a wall, 8.8% in a busier view |

The CPU and FPS numbers are from an older version. Your PC and game will give different ones.

### Compared with other recorders

| | RAM in use | CPU | Measured by |
|---|---|---|---|
| **Crust** | **177 MB** | **0.14%** | us, in VALORANT |
| NVIDIA instant replay | 231 MB | 0.34% | us, same PC and game |
| Medal | 1,269 MB | 1.78% | [Ascent](https://www.ascent.gg/blog/ascent-vs-medal-vs-outplayed-cpu-ram-deadlock), in Deadlock |
| Outplayed | 2,004 MB | 4.49% | [Ascent](https://www.ascent.gg/blog/ascent-vs-medal-vs-outplayed-cpu-ram-deadlock), in Deadlock |

- Crust and NVIDIA both held about 40 seconds of video here, with a slightly older version of Crust. A full 60 seconds in Crust is the 259 MB above.
- The Medal and Outplayed numbers are only a rough guide. Ascent makes a clip app too, used another PC and game, and had both apps record full matches. Medal itself says it uses [100 to 400 MB](https://medal.tv/learn/low-cpu-game-recording).
- The 7x is the average (geometric mean) of how many times less RAM and CPU Crust used than each app in this table: 1.8x for NVIDIA, 9.5x for Medal and 19x for Outplayed. It leans on Ascent's numbers and leaves out FPS.
- We have not tested OBS or the Xbox Game Bar.
- This is about RAM and CPU. On FPS, Crust lost less than NVIDIA facing a wall (2.6% against 3.7%) and more in a busier view (8.8% against 3.2%).

## Good to know

- Needs 64-bit Windows 10 (version 2004 or newer) or 11. So far it has only been tested on Windows 11.
- It uses the video encoder of your graphics card, so NVIDIA, AMD and Intel should all work. Only NVIDIA has been tested. There Crust asks the driver directly, which takes less work, and on other cards it goes through Windows.
- In some fullscreen games, such as older ones with OpenGL, the mouse can be missing for about 2 seconds after the game starts.
- The sharpest Discord copy (1080p 60 FPS) needs an NVIDIA card with B-frames for HEVC. Others get 1080p 30 FPS or 720p.
- Clips longer than about 6 minutes do not fit into a Discord copy.
- Discord copies are deleted after a day. The clips themselves stay until you delete them.

Found a problem? Open the settings, go to *Help* and click *Open GitHub*. It opens a new issue here with your Windows version and graphics card filled in, and shows the `log.txt` to add. It can contain folder names, so have a look at it first. Nothing is sent by itself.

## License

[MIT](LICENSE). See also the [third-party notices](THIRD-PARTY.md).
