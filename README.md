<p align="center"><img src="icon/logo.png" width="96" alt="Crust logo"></p>

<h3 align="center">Crust</h3>

<p align="center">A very light instant replay and gameplay recorder for Windows, written in Rust.<br>Press a key and the last minute of your game is saved.</p>

<p align="center"><a href="https://github.com/kleo6647/Crust/releases/latest/download/Crust.exe"><img src="docs/download.svg" width="280" alt="Download Crust.exe for Windows"></a></p>

<p align="center"><a href="#download">How to start</a> · <a href="https://discord.gg/sveQQ4zybB">Join our Discord</a></p>

<details align="center">
<summary>Older versions</summary>
<br>
<table align="center">
  <tr><th>Version</th><th>Date</th><th>Download</th></tr>
  <tr><td>1.0.9 (newest)</td><td>Jan 2, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.9/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.8</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.8/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.7</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.7/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.6</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.6/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.5</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.5/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.4</td><td>Jan 1, 2027</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.4/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.3</td><td>Dec 30, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.3/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.2</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.2/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.1</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.1/Crust.exe">Crust.exe</a></td></tr>
  <tr><td>1.0.0</td><td>Dec 28, 2026</td><td><a href="https://github.com/kleo6647/Crust/releases/download/v1.0.0/Crust-1.0.0.zip">Crust-1.0.0.zip</a></td></tr>
</table>
</details>

<br>

One small file, no account, no ads, no watermark, and it only goes online to look for a new version. If Discord is open, it also tells Discord on your PC which game you play, which you can [turn off](#good-to-know). Clips go to YouTube only if you [set that up](#youtube) and click the button.

**Lighter on RAM and CPU than NVIDIA's instant replay, Medal and Outplayed**, going by [these numbers](#compared-with-other-recorders).

- **About 2x lighter than NVIDIA's instant replay**, RAM and CPU together, with a full 60 second replay in both
- **About 100x less RAM than NVIDIA's instant replay when both are turned off** (1.5 MB against 153 MB, measured on our PC at the same time)
- **About 6x lighter on average** than NVIDIA, Medal and Outplayed, RAM and CPU together (a rough number)

Crust started out as **ClipRust**: *Clip* for the clips, *Rust* for the language it is written in. We shortened it to **Crust**.

<table align="center">
  <tr>
    <td width="50%" align="center"><b>Recording</b><br><br><img src="docs/settings-recording.png" alt="The Recording page of the settings"></td>
    <td width="50%" align="center"><b>Clips</b><br><br><img src="docs/settings-clips.png" alt="The Clips page of the settings"></td>
  </tr>
  <tr>
    <td width="50%" align="center"><b>Trim</b><br><br><img src="docs/trim.png" alt="Trimming a clip"></td>
    <td width="50%" align="center"><b>Screenshots</b><br><br><img src="docs/settings-screenshots.png" alt="The Screenshots page"></td>
  </tr>
  <tr>
    <td width="50%" align="center"><b>Audio</b><br><br><img src="docs/settings-sound.png" alt="The Audio page of the settings"></td>
    <td width="50%" align="center"><b>Hotkeys</b><br><br><img src="docs/settings-hotkeys.png" alt="The Hotkeys page of the settings"></td>
  </tr>
  <tr>
    <td width="50%" align="center"><b>Settings</b><br><br><img src="docs/app-page.png" alt="The Settings page"></td>
    <td width="50%" align="center"><b>Help</b><br><br><img src="docs/settings-help.png" alt="The Help page of the settings"></td>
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

To remove Crust, turn off *Start with Windows* in the settings, quit it and delete the folder. Windows also remembers that folder's name for Crust, in the registry under `HKEY_CURRENT_USER\Software\Crust`.

## What it does

- **Instant replay** of the last 5 seconds to 20 minutes, kept in RAM or on your drive
- **Recording** for as long as you like
- **Screenshots** with one key, and a page in the app to see, copy and delete them
- **Up to 4K, and up to 240 FPS**, if your graphics card can keep up, or a size you type yourself
- **Pick what to record**: *Display* for a whole monitor, or *Window* for only your game: *Game detected* for any game you play, or always the same one. Other open apps are on the list too. With *Window*, clips leave out the time while it is minimized. On Windows 10, *Window* most likely still records the whole screen
- **More than one monitor?** Pick one, or let Crust record the one you are playing on
- **Game sound** from the output you pick, the microphone you pick, both, or only the microphone
- **Game only**: leaves voice chat apps and music out of the clip while a game is running. **Game + Discord** keeps your friends in it, with their own volume
- **Trim** a clip on the Clips page, and play it there first. It saves a new clip in seconds and keeps the quality, because the video is not converted again
- **Separate sound** of the game and your microphone for editing, if you want it: as files, or as extra tracks in the video
- **Constant quality** if you want it, so calm scenes take less space (NVIDIA only)
- **Copy for Discord**: one key makes a copy of the last clip that is under 20 MB. Paste it into a chat with Ctrl+V.
- **Put on YouTube**: one click uploads a clip to your own channel as an unlisted video, another one copies its link, if you [set it up](#youtube)
- **Discord status**: your profile shows the game you play, with its picture, and that Crust is on
- **Sorted by game**, each in its own folder, and one for desktop clips if you want it
- **All your clips in one place**: watch, trim, copy or delete them right in the app, also several at once. Deleted clips are gone for good, they do not go to the Recycle Bin.
- **Optimize**: one button that quits Medal, OBS and Overwolf (Outplayed) when they run next to Crust
- **On and off with one key**, or by itself when a game opens and closes
- **Starts with Windows** if you want it, already turned on or waiting
- **Your own mix**: set how loud the game and your microphone are
- **With or without the mouse** in the video
- **Stretched resolutions** fill the whole video, the way you see them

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

## YouTube

Crust can put clips on your own YouTube channel, to keep them and look back at them years later. It is off until you give Crust a Google project of your own, which is free and takes about five minutes:

1. Make a project at [console.cloud.google.com](https://console.cloud.google.com/projectcreate), and turn on the [YouTube Data API v3](https://console.cloud.google.com/apis/library/youtube.googleapis.com) in it.
2. Open [Google Auth Platform](https://console.cloud.google.com/auth/overview), click *Get started*, and choose *External*. Then open *Audience* and add the Google account of your channel under *Test users*.
3. Under *Clients*, make one for a *Desktop app* and download its JSON file right away, because Google only offers it once.
4. Put that file next to `Crust.exe`. Keep its name, which starts with `client_secret`, and don't share it.

Every picture on the Clips page then has a YouTube button. The first click opens your browser to sign in. Google warns that it has not checked the app, because it is your own. After that one click uploads a clip, and another one copies the link.

- The videos are unlisted: anyone with the link can watch them, but they are not on your channel page or in the search. You can change that for each video in YouTube Studio.
- Google allows about 100 uploads a day for your project. YouTube also limits every channel, some to about 10 a day.
- Google ends the sign-in after 7 days, and the next click opens your browser again. Only a published project keeps it, and for that Google wants a website of your own with a privacy policy.
- Crust may only add videos. It can't see or delete any, so deleting a clip in Crust leaves its video on YouTube.
- Your sign-in is in `youtube-login.dat`, encrypted for your Windows user. `youtube.txt` lists what was uploaded. Remove a line there to upload that clip again.

## How light is it?

Measured in VALORANT on one PC (Ryzen 7 5800X, RTX 2060 Super, 1440p 60 FPS video, 60 second replay in RAM):

| | |
|---|---|
| RAM in use | 212 MB, nearly all of it the replay itself |
| CPU | 0.20% |
| FPS lost | 2.6% facing a wall (older version), 9.3% in a busier view |

Measured standing still in The Range at 28 Mbps. An older version used 259 MB. A longer or sharper replay takes more RAM: 5 minutes at 20 Mbps is up to 750 MB. Your PC and game will give different numbers.

### Compared with other recorders

| | RAM in use | CPU | Measured by |
|---|---|---|---|
| **Crust** | **212 MB** | **0.20%** | us, in VALORANT |
| NVIDIA instant replay | 383 MB | 0.44% | us, same PC and game |
| Medal | 1,269 MB | 1.78% | [Ascent](https://www.ascent.gg/blog/ascent-vs-medal-vs-outplayed-cpu-ram-deadlock), in Deadlock |
| Outplayed | 2,004 MB | 4.49% | [Ascent](https://www.ascent.gg/blog/ascent-vs-medal-vs-outplayed-cpu-ram-deadlock), in Deadlock |

- Crust and NVIDIA both held a full 60 seconds of video with the same settings (1440p, 60 FPS, 28 Mbps, no microphone). Each number is the average of two rounds. The NVIDIA numbers include its background programs, which keep running when its replay is off.
- The Medal and Outplayed numbers are only a rough guide. Ascent makes a clip app too, used another PC and game, and had both apps record full matches. Medal itself says it uses [100 to 400 MB](https://medal.tv/learn/low-cpu-game-recording).
- The 6x is the average (geometric mean) of how many times less RAM and CPU Crust used than each app in this table: 2x for NVIDIA, 7.3x for Medal and 14x for Outplayed. It leans on Ascent's numbers and leaves out FPS.
- We have not tested OBS or the Xbox Game Bar.
- This is about RAM and CPU. On FPS, Crust lost less than NVIDIA facing a wall (2.6% against 3.7%) and more in a busier view (9.3% against 4.4%).

## Good to know

- Needs 64-bit Windows 10 (version 2004 or newer) or 11. So far it has only been tested on Windows 11.
- It uses the video encoder of your graphics card, so NVIDIA, AMD and Intel should all work. Only NVIDIA has been tested. There Crust asks the driver directly, which takes less work, and on other cards it goes through Windows. If the encoder gives nothing back for 10 seconds, Crust tries another way, and records with the CPU as the last one, which can cost FPS.
- In some fullscreen games, such as older ones with OpenGL, the mouse can be missing for about a second when the game starts while Crust is already recording.
- The sharpest Discord copy (1080p 60 FPS) needs an NVIDIA card with B-frames for HEVC. Others get 1080p 30 FPS or 720p.
- The Discord status is on at first, so your friends see which game you play. A game that Crust doesn't know shows as *A game*, unless you chose it under *Capture*, because the title of an unknown app could be private. Turn it off in *Settings*, under *Discord*. Crust only tells the Discord app on your PC, and Discord loads the picture of the game.
- Clips longer than about 6 minutes do not fit into a Discord copy.
- Discord copies are deleted after a day. The clips themselves stay until you delete them.

Found a problem? Open the settings, go to *Help* and click *Open GitHub*. It opens a new issue here with your Windows version and graphics card filled in, and shows the `log.txt` to add. It can contain folder names, so have a look at it first. Nothing is sent by itself.

## License

[MIT](LICENSE). See also the [third-party notices](THIRD-PARTY.md).
