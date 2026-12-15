<div align="center">

<img src="docs/icon.png" width="96" alt="Fortnite Settings Transfer icon">

# Fortnite Settings Transfer

**Copy your Fortnite settings from one Epic account to another, or keep named presets and switch between them: keybinds, sensitivity, HUD, build and edit options.**
Native Windows app · single `.exe` · no install · no passwords typed into the app

[**⬇ Download the latest release**](https://github.com/zxcozonofficial-dev/FortniteSettingsTransfer/releases/latest)

</div>

> [!WARNING]
> **Unofficial tool. Use at your own risk.**
> This app talks to Epic's account and Fortnite cloud-storage services through Epic's own
> **internal** OAuth client (the one the Fortnite Switch client uses). That client is not a
> public API: Epic did not make it for third-party apps and can change or disable it at any
> time, and the app will then stop working until it is updated. Fortnite Settings Transfer is
> not affiliated with, endorsed by or supported by Epic Games, Inc. It overwrites a settings
> file on the target account. A backup is always taken first, but try it on an account you
> don't mind experimenting with before you trust it with your main.

---

## What it does

Fortnite keeps your in-game settings in Epic's cloud, per account, in a file called
`ClientSettings.Sav`. If you play on more than one account (an alt, a smurf, a new account),
Epic gives you no way to copy them over: you set every keybind again by hand.

This app signs in to both accounts and copies that file from one to the other, as a whole.
It can also keep named **presets** on your PC, for example when two people share one PC and
one account and each wants their own keybinds.

<img src="docs/both.png" alt="Main window with a source and a target account">

- **Two accounts side by side.** *Source* is only read. *Target* gets the settings.
- **Sign in through Epic's own website.** The app opens `epicgames.com/activate`; you log in
  there (2FA works as usual). Epic asks you to log in every time, so you can pick a different
  account for each side. The app never sees your password.
- **Whole-file copy.** The `.Sav` file is copied byte for byte and never edited. The app can
  *read* it to show you what's inside, but it never writes a changed version.
- **Per-platform files.** Fortnite stores one file per platform (`ClientSettings.Sav` for PC,
  plus files such as `ClientSettingsPS4.Sav` or `ClientSettingsXSX.Sav`). PC is picked by
  default; you can pick another file.
- **Backup first, always.** Before anything is written, the target's current file is
  downloaded, checked against Epic's checksum, and saved to `backups/` with the date and
  account name. If that fails, nothing is uploaded. A copy of the source file is kept as well.
- **Verified.** After the upload the app downloads the file again and compares it byte for byte.
- **Restore.** Pick any backup and put it back on its own account, for example to undo a copy.
  The file it replaces is backed up too.
- **Closes Fortnite for you.** The game uploads its own settings when it exits, which would
  undo the copy. If Fortnite runs on this PC, the app force-closes it before writing anything
  (a force-closed game gets no chance to upload). If it can't be closed, nothing is written.
- **Clear confirmations.** Every overwrite shows exactly what replaces what, warns when
  Fortnite is about to be closed, and needs a tick saying the game is closed on your other
  devices (console, phone, another PC), which the app can't see.

### Presets

<img src="docs/presets.png" alt="Presets page comparing a preset with an account">

- **Save** any signed-in account's current settings as a named preset ("Mine", "Brother",
  "Controller"). Presets live on this PC in `presets/`.
- **See what's inside**, tab by tab: Overview, Sensitivity, Keybinds, Build & Edit,
  HUD & Visuals, Audio, and every stored value with a search box.
- **Compare** a preset with an account's current settings: changed rows are marked with
  *now → preset*, and each tab shows how many settings differ.
- **Apply** a preset to any signed-in account, with the same backup, game-closing and
  verification as a copy.
- **Re-save, rename, delete.** Re-saving or deleting moves the old version to
  `presets/deleted/`, so nothing is lost by a misclick.

Two players, one PC and one account? Save each player's settings once. Before you play, open
**Presets**, pick yours and press **Apply to …**.

<table>
<tr>
<td><img src="docs/confirm.png" alt="Confirmation dialog"></td>
<td><img src="docs/restore.png" alt="Restore a backup dialog"></td>
</tr>
<tr>
<td align="center">Every overwrite is confirmed</td>
<td align="center">Any backup can be restored to its own account</td>
</tr>
</table>

## How to use

1. **Close Fortnite on the target account** on consoles, phones and other PCs. The game uploads
   its settings when it exits and would overwrite the copy. On this PC the app closes it for you
   (a match in progress is lost).
2. Run `FortniteSettingsTransfer.exe`. Windows SmartScreen may warn because the file is not
   code-signed: **More info → Run anyway**.
3. **Source:** click *Sign in with Epic* and log in with the account whose settings you want.
4. **Target:** click *Sign in with Epic* and log in with the other account.
5. Check the file (`ClientSettings.Sav` for PC) and press **Copy to …**. Read the dialog,
   tick the box, and confirm.
6. Start Fortnite on the target account. Your settings are there.

Made a mistake? **Restore backup…** in the title bar puts the previous file back.

**Presets:** switch to **Presets** in the title bar. Press **+ From …** under *Save current
settings* to save an account's settings under a name. Pick a preset to look through it, or
compare it with an account. **Apply to …** puts it on that account (backup first, as always).

## Is it safe?

| Question | Answer |
| --- | --- |
| Does it ask for my password? | No. Login happens on Epic's own website using the standard *device code* flow. The app only receives a session token. |
| Where does my data go? | Only to Epic's servers (`account-public-service-prod.ol.epicgames.com`, `fortnite-public-service-prod11.ol.epicgames.com`, and `fngw-mcp-gc-livefn.ol.epicgames.com` as a fallback). No analytics, no telemetry, no third-party servers. |
| What does it change? | Only the settings file you pick, on the target account (or, for a restore or preset, on the account you chose). The source account is never written to. On this PC it also force-closes a running Fortnite (`FortniteClient-*.exe`, `FortniteLauncher.exe`, `FortniteBootstrapper.exe`) right before writing. |
| Is my login saved? | Yes, encrypted with Windows DPAPI in `session_source.dat` / `session_target.dat`: only your Windows user on this PC can decrypt it. Epic does not allow this client to create a permanent *device auth*, so the app keeps Epic's refresh token instead. Epic expires it after about a day, and then you sign in again. **Sign out** deletes the file and ends the session. |
| What is stored on disk? | `settings.json`, the two encrypted session files, `backups/` (every settings file the app downloaded before an overwrite, each with a `.json` note holding the account, date and SHA-256) and `presets/` (your presets, the same way). |
| Can I get banned? | The app reads and writes your own settings file, which the game itself does every time it exits. Nobody can promise how Epic treats unofficial clients. |
| Can I verify the `.exe`? | Yes. Releases are built by [GitHub Actions](.github/workflows/release.yml) straight from this source, with a SHA-256 checksum attached. You can also build it yourself (below). |

## FAQ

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

**The target still has its old settings.**
Fortnite was probably running on that account on another device (a console, or another PC) and
uploaded its own copy on exit. Close it there, copy again, then start the game.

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
