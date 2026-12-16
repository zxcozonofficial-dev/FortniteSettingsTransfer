<div align="center">

<img src="docs/icon.png" width="96" alt="Fortnite Settings Transfer icon">

# Fortnite Settings Transfer

**See your Fortnite settings tab by tab, keep a copy of them on your PC, and put them back after a reset, a bad change or someone else's game. Keybinds, sensitivity, HUD, build and edit options, with presets and copying to another account.**
Native Windows app · single `.exe` · no install · no passwords typed into the app

[**⬇ Download the latest release**](https://github.com/zxcozonofficial-dev/FortniteSettingsTransfer/releases/latest)

</div>

> [!WARNING]
> **Unofficial tool. Use at your own risk.**
> This app talks to Epic's account and Fortnite cloud-storage services through Epic's own
> **internal** OAuth client (the one the Fortnite Switch client uses). That client is not a
> public API: Epic did not make it for third-party apps and can change or disable it at any
> time, and the app will then stop working until it is updated. Fortnite Settings Transfer is
> not affiliated with, endorsed by or supported by Epic Games, Inc. Restoring, applying a
> preset or copying overwrites a settings file on your account. A backup is always taken first,
> but try it on an account you don't mind experimenting with before you trust it with your main.

---

## What it does

Fortnite keeps your in-game settings in Epic's cloud, per account, in a file called
`ClientSettings.Sav`. Press *Reset to default* by accident, let a friend play on your account,
or change something you can't find again, and your old keybinds are gone: Epic keeps no
history and has no undo.

This app signs in to your account, shows you what's in that file, and keeps a copy of it on
your PC every time it changes. Any copy goes back on your account with one click. On top of
that it keeps named **presets** and can **copy** your settings to another account.

### My settings

<img src="docs/home.png" alt="My settings: an account's settings, tab by tab, with the copy kept on this PC">

- **One account is all you need.** Sign in and you land here.
- **Every setting, by tab:** Overview, Sensitivity, Keybinds, Build & Edit, HUD & Visuals,
  Audio, and every stored value with a search box, in plain words.
- **A copy on this PC, automatically.** Each time the app sees your settings changed since
  the last copy, it saves a new one in `backups/`. Nothing to remember to press.
- **Undo a reset.** *Restore a copy…* lists your copies newest first. The one that matches
  your settings right now is greyed out, and the newest one before it is picked for you.
- **Sign in through Epic's own website.** The app opens `epicgames.com/activate`; you log in
  there (2FA works as usual). The app never sees your password.

<table>
<tr>
<td><img src="docs/restore.png" alt="Restore a copy dialog"></td>
<td><img src="docs/confirm.png" alt="Confirmation dialog"></td>
</tr>
<tr>
<td align="center">Undo a reset: the copy from before it is picked for you</td>
<td align="center">Every overwrite is confirmed</td>
</tr>
</table>

### Presets

<img src="docs/presets.png" alt="Presets page comparing a preset with an account">

- **Save** your current settings as a named preset ("Mine", "Brother", "Controller").
  Presets live on this PC in `presets/`.
- **See what's inside**, tab by tab: Overview, Sensitivity, Keybinds, Build & Edit,
  HUD & Visuals, Audio, and every stored value with a search box.
- **Compare** a preset with an account's current settings: changed rows are marked with
  *now → preset*, and each tab shows how many settings differ.
- **Apply** a preset to any signed-in account, with the same backup, game-closing and
  verification as a copy.
- **Re-save, rename, delete.** Re-saving or deleting moves the old version to
  `presets/deleted/`, so nothing is lost by a misclick.

For example: two players share one PC and one account. Each saves their settings once;
before playing, open **Presets**, pick yours and press **Apply to …**.

### Copy to another account

<img src="docs/both.png" alt="Transfer page with a source and a target account">

Play on more than one account (an alt, a new account)? The **Transfer** page signs in to a
second account and copies the whole file over.

- **Two accounts side by side.** *Source* is only read. *Target* gets the settings. Epic asks
  you to log in every time, so you can pick a different account for each side.
- **Per-platform files.** Fortnite stores one file per platform (`ClientSettings.Sav` for PC,
  plus files such as `ClientSettingsPS4.Sav` or `ClientSettingsXSX.Sav`). PC is picked by
  default; you can pick another file.

### Every write is careful

- **Whole file, never edited.** The `.Sav` file is written byte for byte as it was saved. The
  app can *read* it to show you what's inside, but it never writes a changed version.
- **Backup first, always.** Before anything is written, the account's current file is
  downloaded, checked against Epic's checksum, and saved to `backups/`. If that fails, nothing
  is uploaded.
- **Verified.** After the upload the app downloads the file again and compares it byte for byte.
- **Closes Fortnite for you.** The game uploads its own settings when it exits, which would
  undo the change. If Fortnite runs on this PC, the app force-closes it before writing anything
  (a force-closed game gets no chance to upload). If it can't be closed, nothing is written.
- **Clear confirmations.** Every overwrite shows exactly what replaces what, warns when
  Fortnite is about to be closed, and needs a tick saying the game is closed on your other
  devices (console, phone, another PC), which the app can't see.

## How to use

Run `FortniteSettingsTransfer.exe`. Windows SmartScreen may warn because the file is not
code-signed: **More info → Run anyway**. Then press **Sign in with Epic** and log in.

On the first start the app opens **How to use**, a step-by-step guide for each of the cases
below. It's always one click away in the title bar.

**Undo a reset or a bad change**

1. Close Fortnite everywhere you're signed in (console, phone, other PCs). On this PC the app
   closes it for you (a match in progress is lost).
2. On **My settings**, press **Restore a copy…**, pick the copy from before the change, and
   confirm.
3. Start Fortnite. Your settings are back.

This only works if the app saw your old settings at least once: open it now and then, and it
keeps the copies for you.

**Presets:** open **Presets**, press **+ From …** to save your current settings under a name.
Pick a preset to look through it or compare it with your account. **Apply to …** puts it on
your account (backup first, as always).

**Another account:** open **Transfer**. *Source* is the account whose settings you want;
*Target* is the other one (sign in to it too). Check the file (`ClientSettings.Sav` for PC),
press **Copy to …**, read the dialog, tick the box and confirm. Made a mistake?
**Restore backup…** in the title bar puts the previous file back.

## Is it safe?

| Question | Answer |
| --- | --- |
| Does it ask for my password? | No. Login happens on Epic's own website using the standard *device code* flow. The app only receives a session token. |
| Where does my data go? | Only to Epic's servers (`account-public-service-prod.ol.epicgames.com`, `fortnite-public-service-prod11.ol.epicgames.com`, and `fngw-mcp-gc-livefn.ol.epicgames.com` as a fallback). No analytics, no telemetry, no third-party servers. |
| What does it change? | Only the settings file you pick, on the target account (or, for a restore or preset, on the account you chose). The source account is never written to. On this PC it also force-closes a running Fortnite (`FortniteClient-*.exe`, `FortniteLauncher.exe`, `FortniteBootstrapper.exe`) right before writing. |
| Is my login saved? | Yes, encrypted with Windows DPAPI in `session_source.dat` / `session_target.dat`: only your Windows user on this PC can decrypt it. Epic does not allow this client to create a permanent *device auth*, so the app keeps Epic's refresh token instead. Every time the app uses it Epic renews it for about a day; leave the app closed longer than that and you sign in again. **Sign out** deletes the file and ends the session. |
| What is stored on disk? | `settings.json`, the two encrypted session files, `backups/` (the automatic copies of your settings and every file saved before an overwrite, each with a `.json` note holding the account, date and SHA-256) and `presets/` (your presets, the same way). |
| Can I get banned? | The app reads and writes your own settings file, which the game itself does every time it exits. Nobody can promise how Epic treats unofficial clients. |
| Can I verify the `.exe`? | Yes. Releases are built by [GitHub Actions](.github/workflows/release.yml) straight from this source, with a SHA-256 checksum attached. You can also build it yourself (below). |

## FAQ

**I reset my settings before I ever opened the app. Can it bring them back?**
No, sorry. Epic keeps only the current file, with no history, so the app can only restore
copies it saved itself. Open it once while your settings are the way you like them, and from
then on you're covered.

**Does it copy graphics settings too?**
No. Resolution, quality presets and other graphics options live in `GameUserSettings.ini` on
each PC, not in the cloud. This app copies what Epic stores per account.

**Can I copy only some settings, like keybinds?**
Not in this version. The file is Unreal Engine's binary save format. The app can read it to
show and compare settings, but it always copies the original bytes whole, so it can never
produce a broken file.

**Some settings show as raw names.**
The *All settings* tab lists everything the file stores under Fortnite's internal names. The
other tabs only show settings the app knows how to label. Keyboard keys you never changed
aren't stored at all: Fortnite uses its defaults for them.

**The account still has its old settings after a restore or copy.**
Fortnite was probably running on that account on another device (a console, or another PC) and
uploaded its own copy on exit. Close it there, do it again, then start the game.

**Where are my files?**
Next to the `.exe` (portable mode). If that folder is not writable, for example inside
`Program Files`, the app uses `%APPDATA%\FortniteSettingsTransfer` instead. The
**Backups folder** button opens the right folder.

**Login stopped working.**
Epic probably changed or disabled the internal client this app relies on. Check
[Releases](https://github.com/zxcozonofficial-dev/FortniteSettingsTransfer/releases) for an
update or open an issue.

## Endpoints

All calls use the bearer token of the signed-in account. Status as checked with the probe
below on 2026-12-16:

| Call | Purpose | Status |
| --- | --- | --- |
| `POST account/api/oauth/token`, `POST account/api/oauth/deviceAuthorization` | Sign-in (device code) and token refresh | works |
| `POST account/api/public/account/{id}/deviceAuth` | Permanent saved sign-in | **refused** for this client; the app falls back to the refresh token |
| `GET fortnite/api/cloudstorage/user/{accountId}` | List the account's cloud files | works on both hosts |
| `GET fortnite/api/cloudstorage/user/{accountId}/{file}` | Download a file (backup, copy, verification) | works; size and SHA-1 match the listing |
| `PUT fortnite/api/cloudstorage/user/{accountId}/{file}` | Upload a file (`application/octet-stream`) | **not yet confirmed live** |

## Probe

`fst-probe.exe` is a small console tool for checking these endpoints by hand:

```powershell
cargo run --bin fst-probe -- --login --save-as source list
cargo run --bin fst-probe -- --slot source download ClientSettings.Sav
cargo run --bin fst-probe -- --slot target upload backups\some.bak --as ClientSettings.Sav --i-understand-this-overwrites
```

`upload` backs up the account's current file before it writes, and verifies afterwards. It
refuses while Fortnite runs on this PC unless you add `--close-game`.

`view` needs no sign-in and prints what a downloaded file contains, tab by tab:

```powershell
cargo run --bin fst-probe -- view backups\probe\ClientSettings.Sav --all
```

## Build from source

Requires Rust 1.85+ with the MSVC toolchain:

```powershell
cargo build --release
```

The executable is written to `target\release\FortniteSettingsTransfer.exe`.
Run the tests with `cargo test`.

Releases: bump `version` in `Cargo.toml`, then push a matching tag (for example `v1.0.1`).
GitHub Actions builds, tests and publishes the release with the `.exe` and its checksum.

## License

[MIT](LICENSE). Fortnite and Epic Games are trademarks of Epic Games, Inc.
This project is not affiliated with Epic Games.
