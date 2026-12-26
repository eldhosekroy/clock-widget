<img src="logo/Logo.png" width="112" alt="Clock Widget logo">

# Clock Widget

[![Total downloads](https://img.shields.io/github/downloads/eldhosekroy/clock-widget/total?label=downloads&color=FF5A36)](https://github.com/eldhosekroy/clock-widget/releases/latest)

A minimal clock for the Windows desktop. It looks like a piece of glass lying on your wallpaper, and takes its colours from it. When the wallpaper changes, so does the clock. The date sits above large, bold digits, like the lock screen of a Mac.

![The clock on three wallpapers](Preview.png)

[**⬇ Download ClockWidget.exe**](https://github.com/eldhosekroy/clock-widget/releases/latest/download/ClockWidget.exe) (377 KB, for 64-bit Windows 11, no installer)

## Watch the video

https://github.com/user-attachments/assets/2fc1ba61-77a2-4e48-9096-bbc858d0c369

Turn the sound on. The [full-quality video](https://github.com/eldhosekroy/clock-widget/raw/main/Promo_Video/Clock_Widget_Instagram_Reel.mp4) (39 MB download) is in `Promo_Video/`.

## Use it

Move `ClockWidget.exe` to a folder where you will keep it, then double-click it. The clock appears at the top right of the desktop, behind your apps. Press **Windows + D** to see it.

- **Move it:** drag it anywhere.
- **Options:** right-click it for size, 24-hour time, date, lock position, start with Windows, and exit.

If you turn on **Start with Windows**, keep the `.exe` where it is. After moving it, turn the option off and on again.

Windows may warn that the app is from an unknown publisher, because it isn't signed. All the code is here, and you can [build it yourself](#build-it).

## What it uses

Memory and processor use were measured with v0.1.0, over almost three minutes on a 14-thread laptop at 1920 x 1200, starting the app included, with a slideshow changing the wallpaper every minute:

| | |
|---|---|
| Memory in Task Manager | about 0.3 MB (3.3 MB reserved; up to 11 MB for a moment while it reads a new wallpaper) |
| Processor | about 0.03% of the PC |
| File size | 377 KB, nothing to install |

It sleeps between minutes. The glass is only worked out again when the wallpaper, the size or the position changes.

## Good to know

- Animated wallpapers from other apps are not followed; the clock uses the normal Windows wallpaper behind them.
- The soft shadow around the glass also catches clicks.
- It never goes online. Settings are kept in the registry under `HKEY_CURRENT_USER\Software\ClockWidget`.

**Remove it:** right-click, turn off **Start with Windows**, choose **Exit**, then delete the file.

## Build it

Needs [Rust](https://rustup.rs). From this folder:

```powershell
cargo build --release
```

The app is then at `target\release\ClockWidget.exe`. Run the tests with `cargo test --release`.

To see the clock on any picture without starting it:

```powershell
cargo run --release --example preview -- C:\path\to\picture.jpg out.png
```

## Change the look

| File | What it holds |
|---|---|
| `src/glass.rs` | The theme: shape, blur, light and shadow. Replace this for a different style. |
| `src/color.rs` | How colours are picked from the wallpaper and kept readable |
| `src/clock.rs` | Text sizes, spacing and the change of digits |
| `src/text.rs` | The font, and drawing its letters |
| `src/wallpaper.rs` | Finding and reading the wallpaper |
| `src/main.rs` | The window, dragging and the menu |
| `logo/` | The logo. `ClockWidget.ico` is the app icon, which `build.rs` puts into the app. |

## Font

The text is set in [Inter](https://rsms.me/inter/) SemiBold by The Inter Project Authors, under the SIL Open Font License ([fonts/OFL.txt](fonts/OFL.txt)). It is built into the app, so nothing is installed in Windows. The copy here holds only the characters the clock needs. Dates in other scripts, such as Cyrillic, use Segoe UI.
