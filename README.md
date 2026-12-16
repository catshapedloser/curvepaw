# CurvePaw

A Windows mouse curve editor, written in Rust, that learns how you aim and keeps tuning the curve to you, in Practice and while you play.

**Early version.** The tuning is tested against simulated players on a Mac, the game reader on two real Valorant recordings, and the settings it writes against Raw Accel's own code. It has not been run on a real Windows PC yet. Please report what breaks.

## Use it

1. Install [Raw Accel 1.7](https://github.com/RawAccelOfficial/rawaccel/releases): unzip it, run `installer.exe`, and restart. It is the free, signed driver that lets games feel the curve.
2. If you use Custom Curve, set it to a flat line at 1.00, press Apply there, and close it. Otherwise the two curves stack.
3. Run `CurvePaw.exe`, answer six questions, and play a round or two of Practice.

After that it runs by itself. Closing the window only minimizes it. Use File, Exit to quit. Windows may warn about the file because it isn't signed.

## What it does

- **Learns from your mouse.** For each shot it compares how far your first move went with how far it had to go, and learns how short you like to stop.
- **Watches your game, if you allow it.** It sees hit markers and kill badges like Valorant's, works out how far off you were from the move that fixed it, and spots your real sensitivity, scopes and replays. Shots it can't read stay unknown.
- **Tunes the curve.** Steps of up to 3%, at least five minutes apart, never in a fight or while you are moving. A change that makes you worse is undone.
- **Replays your misses.** In Practice it tells you if a slower or faster curve would have hit, or if it wasn't the curve.
- **Runs fair tests.** Practice switches between your curve and a small variation, target by target, and keeps the variation only if it is clearly better.
- **Questions your choices.** It tells you when your shots argue against the curve, limit, focus or sensitivity you picked.
- **Rewards good aim.** Points for clean and quick hits and for staying on target, personal bests, skill levels, and drills built from your own best shots.
- **Reads gameplay clips.** H.264 MP4 only, first 10 minutes. Your clips teach the tuner. Other players' clips are for comparison only.

## Watching your game, exactly

- It uses Desktop Duplication, the same Windows feature screen recorders use. It is asked about during setup and has its own switch in Options.
- It runs only while a window fills the screen and has the mouse, and reads up to 60 pictures a second to see how the view turns. To tell how a shot went, it goes by the game's own hit marker or kill badge.
- Each picture is measured on your PC and dropped within a second. None are saved or sent. CurvePaw never goes online.
- It never opens, reads or changes the game, never draws over it, never shows you where anyone is, and never moves the mouse or shoots.
- Nobody can promise how every anti-cheat treats a program that reads the screen. Check your game's rules, and turn watching off if you are unsure. It still learns from the mouse alone.

Everything it learns stays in `%APPDATA%\CurvePaw`.

## Build it

On Windows: `cargo build --release`. A C and C++ compiler is needed for the screen reader and the video decoder.

From a Mac, with [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild): `bash release.sh`.

## Test it

`cargo test --release`. Set `RAWACCEL_SRC` to a checkout of Raw Accel to also run our settings through the driver's own code.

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
| `src/driver.rs` | Talks to Raw Accel |
| `src/windows.rs` | Mouse listener and other Windows calls |
| `src/video.rs` | Reads aim from clips |
| `src/practice.rs` | Practice screen |
| `src/rewards.rs` | Points and personal bests |
| `src/app.rs` | Window, menus and pages |

## Where the ideas come from

- [AutoGain](https://arxiv.org/abs/1611.08154): tuning a pointer curve from the errors of single strokes
- [Mouse sensitivity and first-person targeting](https://arxiv.org/abs/2203.12050): aim was best at about 20 to 80 cm per full turn
- [Practice and Aim Lab players](https://www.frontiersin.org/articles/10.3389/fnhum.2021.777779/full): warm-ups, and how much practice in a day helps

MIT license. Raw Accel is a separate project by its own authors.
