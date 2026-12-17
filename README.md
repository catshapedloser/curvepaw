# CurvePaw

A Windows mouse curve editor, written in Rust, that learns how you aim and keeps tuning the curve to you, in Practice and while you play.

**Status:** early version. A script installs, uses, updates and removes it on GitHub's Windows Server 2025 (Intel/AMD) and Windows 11 (ARM) machines. On the first, the curve reached the real Raw Accel driver, started by hand because those machines can't restart. On the second, the taskbar pin worked. It is being tried on a first gaming PC now. Version 0.3.0 was running there when clicks stuck, came late or went missing. The cause isn't proven, so 0.4.1 removes the two things it did that could have added to it, and keeps a note of every click that goes wrong. Please report what you see.

## Install it

1. Download [CurvePaw.exe](https://github.com/catshapedloser/curvepaw/releases) and open it. It installs itself, adds Start menu and desktop shortcuts, and starts.
2. Answer six questions and press Finish. It then asks Windows to pin it to your taskbar, installs the Raw Accel mouse driver, and starts with Windows from then on. Say Yes when Windows asks.
3. Press Restart now. After that, games feel your curve.

Windows may say it doesn't know the app, because it isn't signed. Choose More info, then Run anyway. If you use Custom Curve, set it to a flat line at 1.00, press Apply there, and close it, or the two curves stack. Its driver stays in the mouse's path even when it is closed, so uninstall it if clicks stick or come late.

- **Taskbar:** Windows always shows its own yes or no box for a pin. Older versions don't let apps ask at all. There, right-click CurvePaw on the taskbar and choose Pin to taskbar.
- **Mouse driver:** [Raw Accel](https://github.com/RawAccelOfficial/rawaccel) is free and signed. CurvePaw gets version 1.7.1 from its own page, checks that it is exactly the file it was tested with, and runs its installer. Intel and AMD PCs only.
- **Doctor:** if something is wrong, use Help, Doctor, or open CurvePaw Doctor from the Start menu. It checks everything CurvePaw needs and fixes what it can, even when the window won't open.
- **Update:** from 0.4.1 it updates itself, never during a game, and keeps what it learned. Turn that off under Options. Opening a newer CurvePaw.exe works too.
- **Remove:** Windows Settings, Apps, CurvePaw. The driver stays, and `uninstaller.exe` in `C:\Program Files\Raw Accel driver` removes it.

To run it without installing, use `CurvePaw.exe --portable`.

After that it runs by itself. Closing the window only minimizes it. Use File, Exit to quit.

## What it does

- **Learns from your mouse.** For each shot it compares how far your first move went with how far it had to go, and learns how short you like to stop.
- **Watches your game, if you allow it.** It sees hit markers and kill badges like Valorant's, works out how far off you were from the move that fixed it, and spots your real sensitivity, scopes and replays. Shots it can't read stay unknown.
- **Tunes the curve.** Small steps of up to 1%, as often as every 45 seconds while you play, in the moments you aren't moving or shooting. A change that makes you worse is undone.
- **Finds your game and settings.** It knows Call of Duty (including Modern Warfare 4 and Warzone), Valorant, Counter-Strike 2, Apex, Overwatch, Fortnite and Siege by themselves. It asks Logitech and Razer mice for the DPI they are really set to, whatever software set it, and measures others with a bank card.
- **Replays your misses.** In Practice it tells you if a slower or faster curve would have hit, or if it wasn't the curve.
- **Runs fair tests.** Practice switches between your curve and a small variation, target by target, and keeps the variation only if it is clearly better.
- **Questions your choices.** It tells you when your shots argue against the curve, limit, focus or sensitivity you picked.
- **Rewards good aim.** Points for clean and quick hits and for staying on target, personal bests, skill levels, and drills built from your own best shots.
- **Reads gameplay clips.** H.264 MP4 only, first 10 minutes. Your clips teach the tuner. Other players' clips are for comparison only.

## Watching your game, exactly

- It uses Desktop Duplication, the same Windows feature screen recorders use. It is asked about during setup and has its own switch in Options.
- It runs only while a window fills the screen and has the mouse, and reads up to 60 pictures a second to see how the view turns. To tell how a shot went, it goes by the game's own hit marker or kill badge.
- Each picture is measured on your PC and dropped within a second. None are saved or sent. CurvePaw goes online only to get the mouse driver, when you tell it to, and to look at its own GitHub page for a new version.
- It never opens, reads or changes the game, never draws over it, never shows you where anyone is, and never moves the mouse or shoots.
- In Call of Duty it doesn't look at the screen unless you turn that on. Its anti-cheat looks for cheats that read the screen, and its bans can be permanent. CurvePaw still learns there from the mouse.
- Nobody can promise how every anti-cheat treats a program that reads the screen. Check your game's rules, and turn watching off if you are unsure. It still learns from the mouse alone.

Everything it learns stays in `%APPDATA%\CurvePaw`.

## Build it

On Windows: `cargo build --release`. A C and C++ compiler is needed for the screen reader and the video decoder.

From a Mac, with [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild): `bash release.sh`.

## Test it

`cargo test --release`. Set `RAWACCEL_SRC` to a checkout of Raw Accel to also run our settings through the driver's own code.

`tests/windows.ps1` installs, uses, updates and removes the app on a throwaway Windows machine. It downloads and installs the mouse driver there. GitHub runs it for every change.

To see what it makes of a recording: `cargo run --release --example replay clip.mp4 shots.bmp 0 120` goes through a Valorant clip shot by shot, and `--example aim` shows how well it follows the view.

## Where things are

| File | Job |
| --- | --- |
| `src/curve.rs` | The curve and the table the driver reads |
| `src/learn.rs` | Strokes, landing errors, and the model |
| `src/tuner.rs` | When to change, undo, test and give advice |
| `src/engine.rs` | Background work |
| `src/capture.c` | Gets the screen from Windows |
| `src/sight.rs` | Measures pictures: turning, hit markers, kill badges |
| `src/watch.rs` | Works out how each shot went |
| `src/mouse.rs` | Asks the mouse for its DPI |
| `src/cod.rs` | Reads the sensitivity from Call of Duty's settings |
| `src/driver.rs` | Talks to Raw Accel |
| `src/windows.rs` | Mouse listener and other Windows calls |
| `src/install.rs` | Installing, shortcuts, taskbar pin, mouse driver |
| `src/doctor.rs` | Finds and fixes problems |
| `src/video.rs` | Reads aim from clips |
| `src/practice.rs` | Practice screen |
| `src/rewards.rs` | Points and personal bests |
| `src/app.rs` | Window, menus and pages |

## Where the ideas come from

- [AutoGain](https://arxiv.org/abs/1611.08154): tuning a pointer curve from the errors of single strokes
- [Mouse sensitivity and first-person targeting](https://arxiv.org/abs/2203.12050): aim was best at about 20 to 80 cm per full turn
- [Practice and Aim Lab players](https://www.frontiersin.org/articles/10.3389/fnhum.2021.777779/full): warm-ups, and how much practice in a day helps

MIT license. Raw Accel is a separate project by its own authors.
