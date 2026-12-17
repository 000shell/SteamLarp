# Changelog

## 2.2.0 - 2026-12-17

### Added
- **App icon on the exe.** SteamLarp.exe now carries its icon (the green play square from the tray), so it shows in Explorer, on the taskbar and on shortcuts.
- **Notice when SteamLarp goes to the tray.** Closing the window while games are idling now explains that farming continues in the tray, how to open it again and how to quit. Tick "Don't show this again" to hide it for good. A Windows notification from the tray icon also confirms it, when notifications are on in Windows.

### Fixed
- **Farming stopped after a short internet drop.** When Steam lost its connection to the Steam servers and reconnected (Wi-Fi blip, router restart), the idle processes stayed open but Steam could stop counting their playtime. Each idle now exits when Steam reports it lost or regained the server connection, and SteamLarp starts a fresh idle about 30 seconds later, so Steam registers the game again.

## 2.1.0 - 2026-12-16

### Fixed
- **Farming stopped for good after the exe was moved or deleted.** SteamLarp started every idle from the exe it was opened from. If that file was gone (moved, deleted, or the folder cleaned up), any idle that had to restart, for example after you played a game or Steam stopped it, failed and stayed paused forever. SteamLarp now keeps its own copy in `%LOCALAPPDATA%\SteamLarp\SteamLarp.exe` and runs idles and "Start with Windows" from it, so the downloaded exe can be moved or deleted.
- **Idles kept "running" after Steam restarted.** When Steam closed or restarted, the idle processes could stay open without counting as playing, while SteamLarp still showed the timer. Each idle now checks Steam every 5 seconds and exits when Steam is gone. The game shows **PAUSED** and starts idling again once Steam is back.
- Idle processes now clear Steam's callback queue, so it does not grow over days of farming.

## 2.0.0 - 2026-12-12

### Changed
- **New name: SteamLarp** (was SteamFarm). The exe is now `SteamLarp.exe`. Settings, game names and covers move over by themselves from the old SteamFarm folder.

### Added
- **Start with Windows, in the tray** (Startup menu). SteamLarp opens hidden in the tray at logon and starts farming right away. It keeps retrying while Steam is still starting.
- **Tray icon**: click to open the window. Right-click and pick **Quit** to stop farming and exit.
- **Saved farm list**: the games you idle are saved and start idling again whenever SteamLarp opens.
- While games are idling, the window's close button hides SteamLarp to the tray instead of stopping everything.
- App and tray icon.

### Fixed
- **CS2 "no Steam logon" error in the middle of a match.** SteamLarp could start a process acting as a game while the real game was running, for example when you opened the game's achievements or when an idle restarted. Steam then logged the real game out. Now SteamLarp checks for the real game first and never idles, lists or changes achievements for a game that is running. If the game starts while it is idling, SteamLarp steps aside at once.
- Auto-resume waits longer (30 seconds after a stop, 15 seconds after the game closes), so slow game launches are not interrupted.

### Notes
- While a game is idling, Steam lists it like a game on your PC and can show Uninstall in its menu. This is how Steam shows any running game; nothing is installed or downloaded. It goes back to normal when idling stops. See the README.

## 1.2.0 - 2026-12-11

### Fixed
- When Steam stopped an idle (the Stop button in Steam, or launching the real game), SteamFarm kept showing the game as idling and its timer kept running. It now notices right away and marks the game as **Paused**.

### Added
- **Auto-resume**: a paused game starts idling again by itself. SteamFarm waits while the game is running, then resumes about 10 seconds after you close it. If the game never starts, it resumes after 20 seconds. Use **Stop idling** in SteamFarm to stop for good.

## 1.1.0 - 2026-12-10

### Added
- **Quiet mode** menu, for farming overnight with less fan noise:
  - **Limit CPU to 40%**: lowers the maximum processor state of the current power plan. The old value comes back when you turn it off or close SteamFarm, or on the next start after a crash.
  - **Close other apps**: lists the open apps (Steam excluded) and closes the ones you pick, as if you clicked X. Apps can still ask to save.
  - **Turn screen off**: turns the monitor off.
- While any game idles, Windows no longer goes to sleep, because sleep would stop the hours from counting.

### Changed
- The top bar now has two rows, so the buttons no longer overlap on smaller windows.
- Cleaner credits under the title.
- The search and AppID fields have a visible background.

## 1.0.0 - 2026-12-09

First release.

- Idle one game, idle all (up to 32), stop all.
- Achievements: list, check and uncheck, apply, reset, unlock all remaining in a game, unlock all in every game.
- Protected achievements are detected and marked.
- Hide achievement popups: hides Steam's toast and mutes its sound while unlocking.
