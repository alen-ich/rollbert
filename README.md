# Rollbert

[Rollbert website](https://imdemur.github.io/rollbert/)

<img src="branding/rollbert/rollbert.png" alt="" width="112" align="right">

Rollbert is a Windows overlay for Solo Hearthstone Battlegrounds. It compares heroes, highlights cards for your build and suggests how to spend your gold. During combat, it estimates your chances of winning, tying or losing.

After the match, open **History** to review your decisions turn by turn.

## Quick start

1. [Download Rollbert for Windows](https://imdemur.github.io/rollbert/en/#install) and run `rollbert-setup.exe`. Windows may warn you because the installer is unsigned.
2. Leave **Enable Hearthstone Power.log and remove the size limit** checked so tips keep working through long matches. Windows may ask for permission to update the game folder. If Hearthstone is open, restart it after your match.
3. Start a Solo Battlegrounds match. The overlay appears when Hearthstone has focus.

To switch to English, open **Настройки → Общие → Язык интерфейса**.

## Controls

| Key | Action |
| --- | --- |
| `1` | Show advice for the current phase |
| `2` | Browse builds |
| `3` | Show the turn plan and budget |
| `4` | Review which minions to sell |
| `Ctrl+Shift+O` | Show or hide the overlay |
| `Ctrl+Shift+M` | Show or hide the desktop window |
| `Ctrl+Shift+E` | Edit the overlay layout |
| `Ctrl+Shift+R` | Reset the layout |
| `Ctrl+Shift+Q` | Quit Rollbert |

## Game data

Rollbert reads `Power.log` and uses Windows text recognition to identify available minion types. Logs and match history stay on your PC. Rollbert never saves or uploads screenshots. Rollbert combines TavernCompass games with public Solo statistics from Manacost for hero picks, purchases, builds and Timewarp. The Builds tab combines guides from both sources and shows their shared S/A/B/C/D rating. Requests to Manacost contain no match details. Community guides are available in Russian and English. New guide translations use MyMemory by default. You can switch this off in Settings → General. Only public guide titles and advice are sent for translation. It checks the current patch with HSReplay and gets card data from HearthstoneJSON.

Rollbert never reads game memory or plays for you. This is an unofficial, experimental project.

[Full guide](GUIDE.md) · [Build and test](GUIDE.md#development) · [Replay analysis](GUIDE.md#offline-hsreplay-import-and-divergence-analysis)
