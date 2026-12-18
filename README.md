# SteamLarp

> Formerly **SteamFarm**. Same app, new name since 2.0.0.

Idle your Steam games to add playtime, and manage their achievements, from one small Windows app.

Made by **mzeera** (Discord: `8gwg`).

## Download

Get `SteamLarp.exe` from the [Releases](../../releases) page. It is a single file: no installer, no extra DLLs.

Requirements:

- Windows 10 or 11, 64-bit
- The Steam client open and logged in

## What it does

### Playtime (hour farming)

- **Idle this game**: Steam shows you as playing the game and adds the time to your hours, without launching the game.
- **Idle all**: idles up to 32 games at once. That is the most Steam counts at the same time.
- **Stop all**: stops every idling game.
- Each idling game shows a timer on its card.
- **Saved list**: the games you idle are saved. They start idling again the next time SteamLarp opens.
- **Safe to move the exe**: SteamLarp copies itself to `%LOCALAPPDATA%\SteamLarp\SteamLarp.exe` and farms from there, so you can move or delete the downloaded exe.
- **Steam restarts**: if Steam closes or restarts, the games show **PAUSED** and start idling again once Steam is back.
- **Play while farming**: SteamLarp never runs next to a game you are really playing. If you start a game it is idling, it steps aside at once and the card shows **PAUSED**. About 15 seconds after you close the game, it idles again by itself. To stop for good, use **Stop idling** in SteamLarp.

### Tray and startup

- **Startup > Start with Windows, in the tray**: SteamLarp opens hidden in the system tray when you log in to Windows and starts idling your saved games right away. If Steam is still starting, it keeps retrying.
- While games are idling, the window's close button hides SteamLarp to the tray instead of quitting. The first time, a notice explains this (tick "Don't show this again" to skip it). Click the tray icon to open it again. Right-click it and pick **Quit** to stop farming and exit.
- With nothing idling, the close button quits as usual.
- Only one SteamLarp runs at a time. Opening `SteamLarp.exe` again brings the window that is already open to the front, from the tray, minimized or behind other windows.

The time is recorded by Steam itself, the same way as real play. For example, 4 minutes of idling Far Cry 3 added 4 minutes to its playtime.

### Achievements

- Click a game to see all its achievements, with unlock dates.
- **Unlock all N remaining**: unlocks every achievement you do not have yet in that game.
- **Check all / Uncheck all / Reset**: change the checkboxes, then press **Apply** to save them to Steam. **Reset** discards changes you have not applied. Unchecking an unlocked achievement and applying it locks it again.
- **Unlock all achievements in every game**: runs the unlock on every game in your library, one game at a time. It asks for confirmation first.
- **Protected** achievements are marked in red. Some games, many from Ubisoft for example, only allow their own servers to unlock achievements. Steam refuses any other tool, so SteamLarp shows them but cannot change them.

### Notes on how Steam shows idled games

While a game is idling, Steam treats it as running. That is how the hours count. Steam's library then lists it like a game that is on your PC, and its menu can show options such as Uninstall even when the game is not installed. Nothing is installed or downloaded, and SteamLarp does not write to Steam's library files. The game goes back to normal in Steam as soon as idling stops.

### Hide achievement popups

With this option on, SteamLarp hides the "achievement unlocked" notification and mutes Steam's sound while it unlocks achievements. Everything goes back to normal about 8 seconds after the last notification. Other Steam notifications that arrive in that short window are hidden too.

### Quiet mode

For farming overnight with less fan noise:

- **Limit CPU to 40%**: lowers the "maximum processor state" of your current power plan, which stops turbo boost and keeps the CPU cool. Your old value comes back when you turn it off or close SteamLarp.
- **Close other apps**: lists your open apps (Steam excluded) and closes the ones you pick, as if you clicked X. Apps can still ask to save.
- **Turn screen off**: turns the monitor off. Move the mouse to wake it up.
- While any game idles, SteamLarp stops Windows from going to sleep, because sleep would stop the hours from counting.

## How it works

- The library comes from your local Steam files (installed games plus Steam's library cache). Game names come from the Steam store.
- Steam only lets one process act as one game. So for every game, SteamLarp starts a hidden copy of itself with that game's AppID, using Valve's Steamworks API (`steam_api64.dll`, embedded in the exe):
  - `--idle` stays open while the game is being idled.
  - `--ach-list` reads the achievements.
  - `--ach-apply` sets or clears the achievements you picked.
  - `--ach-unlock-all` unlocks all of them.
- Achievement protection is read from Steam's cached stats schema (`appcache/stats`).
- Hiding the popups uses Windows APIs: a window event hook makes Steam's toast window transparent and hidden, and the Windows audio mixer mutes Steam for a moment.

Nothing is injected into any game, and no game is launched.

## Is it safe?

- **VAC**: VAC scans running games for cheats. SteamLarp never runs or touches a game process, so VAC has nothing to detect.
- **Online games**: SteamLarp checks for the real game before it does anything. It never idles, lists or unlocks achievements for a game that is running, because a second process acting as the same game makes Steam log that game out (CS2 shows a "no Steam logon" error).
- **Your account**: idling and achievement tools like this have been around for years (Idle Master, Steam Achievement Manager, ArchiSteamLarp). Valve does not usually ban for them. Still, it is a gray area of the Steam rules, so use it at your own risk.
- **Achievements**: unlocks are public on your profile. Sites like AStats or Completionist can flag a game where everything was unlocked in the same second. Some games with their own anti-cheat or leaderboards may react to this too. Prefer single-player games.
- **Ranks and drops**: idled hours do not count toward ranks, drops or rewards.

## Build from source

You need Rust (stable). On the GNU toolchain, MinGW must also be on PATH, because the `windows` crates need `dlltool`.

```
cargo build --release
```

The exe is written to `target/release/steamlarp.exe`.

Project layout:

```
src/main.rs     entry point: starts the window, or runs a child mode
src/app.rs      the window (egui)
src/steam.rs    Steamworks calls, achievement list and protection
src/library.rs  finds your games, names and covers
src/win.rs      registry, process list, popup hiding and Steam mute
src/quiet.rs    quiet mode: CPU limit, close apps, screen off, keep awake
src/tray.rs     tray icon and start with Windows
assets/         steam_api64.dll (Steamworks SDK redistributables), app icon, Varela Round font
```

## Credits

Made by **mzeera**. Discord: `8gwg`.

Built with [egui](https://github.com/emilk/egui). UI font: [Varela Round](https://fonts.google.com/specimen/Varela+Round), SIL Open Font License 1.1 (assets/OFL-VarelaRound.txt). Uses Valve's Steamworks API. Steam is a trademark of Valve Corporation. This project is not affiliated with or endorsed by Valve.

## License

MIT. See [LICENSE](LICENSE).
