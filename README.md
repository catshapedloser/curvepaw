# CurvePaw

A Windows mouse curve editor, written in Rust, that learns how you aim and keeps tuning the curve to you, in Practice and while you play.

**Status:** early version. On one gaming PC, clicks stuck, came late or went missing while version 0.3.0 was running. The cause isn't proven. Since 0.4.1 the two things that could have added to it are gone, and every click that goes wrong is written down for the doctor. Please report what you see.

## Install it

1. **[Download CurvePaw.exe](https://github.com/catshapedloser/curvepaw/releases/latest/download/CurvePaw.exe)** and open it. It is one file, it needs nothing else, and it sets itself up.
2. Press **Set it up**. It fills in your game and sensitivity by itself where it can. Say Yes when Windows asks about the mouse driver.
3. Press **Restart now**. After the restart it opens once to tell you it works, and from then on it runs by itself.

The curve starts out close to a normal mouse. It reads your sensitivity from the settings files of Call of Duty, Valorant, Counter-Strike 2 and Apex Legends, and never changes them. To pick the curve, the limits and the rest yourself, press Choose everything myself.

**If Windows says it doesn't know the app,** choose More info, then Run anyway. It says that because the file isn't signed. You can compare the file's SHA-256 with the one on the release page.

**If you use Custom Curve,** set it to a flat line at 1.00, press Apply there, and uninstall it. Two curves stack, and its driver stays in the mouse's path even when it is closed.

| | |
| --- | --- |
| Needs | Windows 10 or 11. The mouse driver is for Intel and AMD PCs only. |
| Update | By itself, never during a game. Turn it off under Options, or open a newer CurvePaw.exe. |
| Something wrong? | Help, Doctor, or CurvePaw Doctor in the Start menu. It works even when the window won't open. |
| Remove | Windows Settings, Apps, CurvePaw. `uninstaller.exe` in `C:\Program Files\Raw Accel driver` removes the driver. |
| Without installing | `CurvePaw.exe --portable` |

The driver is [Raw Accel](https://github.com/RawAccelOfficial/rawaccel), which is free and signed. CurvePaw gets version 1.7.1 from its own page and checks that it is exactly the file it was tested with.

After that it runs by itself. Closing the window only minimizes it. Use File, Exit to quit.

## Get better with it

1. **Practice a few rounds.** Ten to twenty minutes a day does more than hours at once.
2. **Open My aim.** It splits every shot into four parts: before you move, the first move, fixing it, and before you click. Then it compares your quick hits with your others and shows which part has the most to gain. The next rounds train that part.
3. **Do an aim check once or twice a week.** It is the same minute of targets every time. It only says you improved when the difference is bigger than luck and good days explain.

## What it does

- **Learns from your mouse.** For each shot it compares how far your first move went with how far it had to go, and learns how short you like to stop.
- **Watches your game, if you allow it.** It sees hit markers and kill badges like Valorant's, works out how far off you were from the move that fixed it, and spots your real sensitivity, scopes and replays. Shots it can't read stay unknown.
- **Tunes the curve.** Small steps of up to 1%, at most every 45 seconds, in the moments you aren't moving or shooting, and only when your shots show a real difference. A change that makes you worse is undone.
- **Finds your game and settings.** It knows Call of Duty (including Modern Warfare 4 and Warzone), Valorant, Counter-Strike 2, Apex, Overwatch, Fortnite and Siege by themselves. It asks Logitech and Razer mice for the DPI they are really set to, whatever software set it, and measures others with a bank card.
- **Replays your misses.** In Practice it tells you if a slower or faster curve would have hit, or if it wasn't the curve.
- **Runs fair tests.** Practice switches between your curve and a small variation, target by target, and keeps the variation only if it is clearly better.
- **Questions your choices.** It tells you when your shots argue against the curve, limit, focus or sensitivity you picked.
- **Tells you when to slow down.** It weighs what quick clicks save against what your misses cost, and says so when rushing makes you slower.
- **Feels like your game.** Practice uses your sensitivity and field of view, and judges each click at the moment the mouse sent it, not at the next frame.
- **Rewards good aim.** Points for clean and quick hits and for staying on target, personal bests, skill levels, and drills built from your own best shots.
- **Reads gameplay clips.** H.264 MP4 only, first 10 minutes. Your clips teach the tuner. Other players' clips are for comparison only.

## Watching your game, exactly

- It uses Desktop Duplication, the same Windows feature screen recorders use. It is off until you tick it, during setup or in Options.
- It runs only while a window fills the screen and has the mouse, and reads up to 60 pictures a second to see how the view turns. To tell how a shot went, it goes by the game's own hit marker or kill badge.
- Each picture is measured on your PC and dropped within a second. None are saved or sent. CurvePaw goes online only to get the mouse driver, when you tell it to, and to look at its own GitHub page for a new version.
- It never opens, reads or changes the game, never draws over it, never shows you where anyone is, and never moves the mouse or shoots.
- In Call of Duty it doesn't look at the screen unless you turn that on. Its anti-cheat looks for cheats that read the screen, and its bans can be permanent. CurvePaw still learns there from the mouse.
- Nobody can promise how every anti-cheat treats a program that reads the screen. Check your game's rules, and turn watching off if you are unsure. It still learns from the mouse alone.

Everything it learns stays in `%APPDATA%\CurvePaw`.

## Build it

On Windows: `cargo build --release`. A C and C++ compiler is needed for the screen reader and the video decoder.

From a Mac, with [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild): `bash release.sh`.

## Publish it

Set the version in `Cargo.toml` and `assets/app.rc`, make `assets/app.res` again, and push a tag such as `v0.5.0`. GitHub tests that version on a real Windows machine, and publishes it only if everything passes. Every installed copy then updates itself.

## Test it

`cargo test --release`. Set `RAWACCEL_SRC` to a checkout of Raw Accel to also run our settings through the driver's own code.

`tests/windows.ps1` installs, uses, updates and removes the app on a throwaway Windows machine. It downloads and installs the mouse driver there. GitHub runs it for every change.

`cargo run --release --example speed` times the parts that run while you play. To try a build next to the installed one, set `CURVEPAW_DATA` to an empty folder and `CURVEPAW_NO_DRIVER` to 1.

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
| `src/cod.rs` | Reads the sensitivity and field of view from Call of Duty's settings |
| `src/driver.rs` | Talks to Raw Accel |
| `src/windows.rs` | Mouse listener and other Windows calls |
| `src/install.rs` | Installing, shortcuts, taskbar pin, mouse driver |
| `src/doctor.rs` | Finds and fixes problems |
| `src/video.rs` | Reads aim from clips |
| `src/practice.rs` | Practice screen and aim check |
| `src/potential.rs` | Where your shots lose time, and whether aim has changed |
| `src/rewards.rs` | Points and personal bests |
| `src/app.rs` | Window, menus and pages |

## Where the ideas come from

- [AutoGain](https://arxiv.org/abs/1611.08154): tuning a pointer curve from the errors of single strokes
- [Mouse sensitivity and first-person targeting](https://arxiv.org/abs/2203.12050): aim was best at about 20 to 80 cm per full turn
- [Practice and Aim Lab players](https://www.frontiersin.org/articles/10.3389/fnhum.2021.777779/full): warm-ups, and how much practice in a day helps

MIT license. Raw Accel is a separate project by its own authors.
