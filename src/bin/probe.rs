//! Console probe for the Fortnite cloud storage endpoints, used to check them by hand before
//! trusting the app.
//!
//!   fst-probe [--data-dir DIR] <sign-in> <command>
//!
//! Sign-in (pick one):
//!   --slot source|target    the app's saved sign-in (session_<slot>.dat in the data dir)
//!   --ffc-session PATH      Fortnite Friend Cleaner's saved sign-in (session.dat), read only
//!   --login [--save-as source|target]
//!                           browser device-code sign-in; optionally saved for the app
//!
//! Commands:
//!   list                    list cloud files on every Fortnite host (prints raw JSON too)
//!   download [NAME] [--out DIR]
//!                           download NAME (default ClientSettings.Sav) to DIR
//!                           (default <data dir>/backups/probe)
//!   upload FILE --as NAME --i-understand-this-overwrites [--close-game]
//!                           back up the account's NAME, upload FILE as NAME, verify;
//!                           refuses while Fortnite runs here unless --close-game
//!
//! Offline (no sign-in):
//!   view FILE [--all]       show what a downloaded .Sav contains, tab by tab
//!
//! The data dir defaults to the current directory.

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use fst::epic_api::{
    AuthSession, CLIENT_SETTINGS_FILE, EpicClient, FORTNITE_SERVICE_BASES, find_cloud_file,
    parse_cloud_file_list,
};
use fst::storage::{AppStorage, BackupReason, SavedLogin, Slot, sha256_hex};
use fst::transfer::{Cloud, EpicCloud};

fn usage() -> ExitCode {
    eprintln!("{}", USAGE.trim());
    ExitCode::from(2)
}

const USAGE: &str = r#"
fst-probe [--data-dir DIR] <sign-in> <command>

sign-in:  --slot source|target | --ffc-session PATH | --login [--save-as source|target]
command:  list
          download [NAME] [--out DIR]
          upload FILE --as NAME --i-understand-this-overwrites [--close-game]
offline:  fst-probe view FILE [--all]
"#;

struct Args {
    data_dir: PathBuf,
    slot: Option<Slot>,
    ffc_session: Option<PathBuf>,
    login: bool,
    save_as: Option<Slot>,
    command: Vec<String>,
    out: Option<PathBuf>,
    upload_as: Option<String>,
    confirmed: bool,
    close_game: bool,
}

fn parse_slot(s: &str) -> Option<Slot> {
    match s {
        "source" => Some(Slot::Source),
        "target" => Some(Slot::Target),
        _ => None,
    }
}

fn parse_args() -> Option<Args> {
    let mut a = Args {
        data_dir: PathBuf::from("."),
        slot: None,
        ffc_session: None,
        login: false,
        save_as: None,
        command: Vec::new(),
        out: None,
        upload_as: None,
        confirmed: false,
        close_game: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data-dir" => a.data_dir = PathBuf::from(it.next()?),
            "--slot" => a.slot = Some(parse_slot(&it.next()?)?),
            "--ffc-session" => a.ffc_session = Some(PathBuf::from(it.next()?)),
            "--login" => a.login = true,
            "--save-as" => a.save_as = Some(parse_slot(&it.next()?)?),
            "--out" => a.out = Some(PathBuf::from(it.next()?)),
            "--as" => a.upload_as = Some(it.next()?),
            "--i-understand-this-overwrites" => a.confirmed = true,
            "--close-game" => a.close_game = true,
            "-h" | "--help" => return None,
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}");
                return None;
            }
            _ => a.command.push(arg),
        }
    }
    let sign_ins = a.slot.is_some() as u8 + a.ffc_session.is_some() as u8 + a.login as u8;
    (sign_ins == 1 && !a.command.is_empty()).then_some(a)
}

fn sign_in_saved(client: &EpicClient, saved: &SavedLogin) -> Result<AuthSession, String> {
    match saved {
        SavedLogin::DeviceAuth { auth, .. } => client.login_with_device_auth(auth),
        SavedLogin::Refresh {
            display_name,
            account_id,
            refresh_token,
        } => client.refresh_session(&AuthSession {
            access_token: String::new(),
            refresh_token: refresh_token.clone(),
            account_id: account_id.clone(),
            display_name: display_name.clone(),
            expires_at_unix: 0.0,
            refresh_expires_at: String::new(),
        }),
    }
    .map_err(|e| format!("saved sign-in rejected: {e}"))
}

fn sign_in_browser(client: &EpicClient) -> Result<AuthSession, String> {
    let prompt = client.start_device_login().map_err(|e| e.to_string())?;
    println!(
        "Open {} and confirm code {}",
        prompt.verification_uri_complete, prompt.user_code
    );
    let _ = open::that(&prompt.verification_uri_complete);
    let deadline = Instant::now() + Duration::from_secs(prompt.expires_in);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_secs(prompt.interval));
        if let Some(sess) = client
            .poll_device_login_once(&prompt.device_code)
            .map_err(|e| e.to_string())?
        {
            return Ok(sess);
        }
    }
    Err("activation code expired".into())
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("view") {
        return view(&raw[1..]);
    }
    let Some(args) = parse_args() else {
        return usage();
    };
    let storage = AppStorage::new(args.data_dir.clone());
    let client = match EpicClient::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    let session = if let Some(slot) = args.slot {
        let Some(saved) = storage.load_login(slot) else {
            eprintln!(
                "No saved sign-in at {}",
                storage.session_path(slot).display()
            );
            return ExitCode::FAILURE;
        };
        sign_in_saved(&client, &saved)
    } else if let Some(path) = &args.ffc_session {
        std::fs::read(path)
            .map_err(|e| format!("{}: {e}", path.display()))
            .and_then(|c| {
                fst::secure_store::unprotect_with(&c, fst::secure_store::FRIEND_CLEANER_ENTROPY)
                    .ok_or_else(|| "could not decrypt (other Windows user?)".to_string())
            })
            .and_then(|plain| {
                serde_json::from_slice::<SavedLogin>(&plain).map_err(|e| e.to_string())
            })
            .and_then(|saved| sign_in_saved(&client, &saved))
    } else {
        sign_in_browser(&client)
    };
    let mut session = match session {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Sign-in failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "Signed in as {} ({})",
        session.display_name, session.account_id
    );
    println!(
        "Refresh token expires at: {}",
        if session.refresh_expires_at.is_empty() {
            "(not given)"
        } else {
            &session.refresh_expires_at
        }
    );
    // Keep the session alive when it is saved (or reused) for later runs.
    let mut keep_session = args.slot.is_some();
    if let (true, Some(slot)) = (args.login, args.save_as) {
        let saved = match client.create_device_auth(&session) {
            Ok(auth) => SavedLogin::DeviceAuth {
                display_name: session.display_name.clone(),
                auth,
            },
            Err(e) => {
                println!("deviceAuth create failed ({e}); saving the refresh token instead.");
                SavedLogin::Refresh {
                    display_name: session.display_name.clone(),
                    account_id: session.account_id.clone(),
                    refresh_token: session.refresh_token.clone(),
                }
            }
        };
        match storage.save_login(slot, &saved) {
            Ok(()) => {
                println!("Saved as the app's {} sign-in.", slot.key());
                keep_session = true;
            }
            Err(e) => eprintln!("Could not save sign-in: {e}"),
        }
    }

    let code = run(&client, &mut session, &storage, &args);
    if keep_session {
        // A refresh rotates the token: store the newest one for the next run.
        if let Some(slot) = args
            .slot
            .or(args.save_as)
            .filter(|s| matches!(storage.load_login(*s), Some(SavedLogin::Refresh { .. })))
        {
            {
                let _ = storage.save_login(
                    slot,
                    &SavedLogin::Refresh {
                        display_name: session.display_name.clone(),
                        account_id: session.account_id.clone(),
                        refresh_token: session.refresh_token.clone(),
                    },
                );
            }
        }
    } else {
        client.logout(&session.access_token);
    }
    code
}

fn run(
    client: &EpicClient,
    session: &mut AuthSession,
    storage: &AppStorage,
    args: &Args,
) -> ExitCode {
    let cmd = args.command[0].as_str();
    match cmd {
        "list" => {
            let mut ok = false;
            for base in FORTNITE_SERVICE_BASES {
                print!("GET {base}/fortnite/api/cloudstorage/user/{{id}} -> ");
                match client.cloud_request_at(base, session, reqwest::Method::GET, None, None) {
                    Ok(resp) => {
                        let status = resp.status();
                        let body = resp.text().unwrap_or_default();
                        println!("{status}");
                        let json: serde_json::Value =
                            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json).unwrap_or(body.clone())
                        );
                        for f in parse_cloud_file_list(&json) {
                            println!(
                                "  {:<32} {:>9} bytes  uploaded {}  unique={}",
                                f.filename,
                                f.length,
                                f.uploaded_short(),
                                f.unique_filename
                            );
                        }
                        ok = true;
                    }
                    Err(e) => println!(
                        "ERROR {:?} {:?}: {e}",
                        e.status_code,
                        e.error_code.as_deref().unwrap_or("-")
                    ),
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        "download" => {
            let name = args
                .command
                .get(1)
                .map(String::as_str)
                .unwrap_or(CLIENT_SETTINGS_FILE);
            let files = match client.list_cloud_files(session) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("list failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let Some(file) = find_cloud_file(&files, name).cloned() else {
                eprintln!("{name} is not in this account's cloud storage");
                return ExitCode::FAILURE;
            };
            let bytes = match client.download_cloud_file(session, &file.unique_filename) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("download failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let sha = sha256_hex(&bytes);
            println!(
                "Downloaded {} bytes (listing said {}), sha256 {sha}, listing hash256 {}",
                bytes.len(),
                file.length,
                if file.hash256.is_empty() {
                    "-"
                } else {
                    &file.hash256
                }
            );
            let verdict = |ok: bool| if ok { "MATCH" } else { "MISMATCH" };
            if !file.hash256.is_empty() {
                println!("SHA-256 vs listing: {}", verdict(file.hash256 == sha));
            }
            if !file.hash.is_empty() {
                println!(
                    "SHA-1 vs listing:   {}",
                    verdict(file.hash == fst::storage::sha1_hex(&bytes))
                );
            }
            let dir = args
                .out
                .clone()
                .unwrap_or_else(|| storage.backups_dir.join("probe"));
            let path = dir.join(format!(
                "{}_{}_{}",
                chrono::Local::now().format("%Y%m%d_%H%M%S"),
                fst::storage::file_safe(&session.display_name),
                fst::storage::file_safe(&file.filename)
            ));
            match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &bytes)) {
                Ok(()) => {
                    println!("Saved to {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("could not save: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "upload" => {
            let (Some(file), Some(name)) = (args.command.get(1), args.upload_as.as_deref()) else {
                return usage();
            };
            if !args.confirmed {
                eprintln!(
                    "upload overwrites {name} on {}; add --i-understand-this-overwrites",
                    session.display_name
                );
                return ExitCode::from(2);
            }
            // A running game uploads its own settings on exit and would undo the upload.
            if !fst::game_process::find_running().is_empty() {
                if !args.close_game {
                    eprintln!(
                        "Fortnite is running on this PC; add --close-game to force-close it first"
                    );
                    return ExitCode::from(2);
                }
                match fst::game_process::close_all(Duration::from_secs(15)) {
                    Ok(closed) => println!("Closed {} Fortnite process(es).", closed.len()),
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            let bytes = match std::fs::read(file) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("{file}: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let mut cloud = EpicCloud { client, session };
            // Back up whatever the account has now.
            let current = cloud
                .list()
                .map(|files| find_cloud_file(&files, name).cloned());
            let unique = match current {
                Ok(Some(f)) => {
                    let old = match cloud.download(&f.unique_filename) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("backup download failed, nothing changed: {e}");
                            return ExitCode::FAILURE;
                        }
                    };
                    let (id, dn) = (
                        cloud.account_id().to_string(),
                        cloud.display_name().to_string(),
                    );
                    match storage.write_backup(
                        BackupReason::BeforeRestore,
                        &id,
                        &dn,
                        &f.filename,
                        &f.unique_filename,
                        &old,
                    ) {
                        Ok(p) => println!("Backed up current {} to {}", f.filename, p.display()),
                        Err(e) => {
                            eprintln!("backup failed, nothing changed: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                    f.unique_filename
                }
                Ok(None) => {
                    println!("Account has no {name} yet, nothing to back up.");
                    name.to_string()
                }
                Err(e) => {
                    eprintln!("list failed, nothing changed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = cloud.upload(&unique, &bytes) {
                eprintln!("PUT failed: {e}");
                return ExitCode::FAILURE;
            }
            println!("PUT ok ({} bytes)", bytes.len());
            match cloud.download(&unique) {
                Ok(back) if back == bytes => {
                    println!("Verified: downloaded copy is byte-identical.");
                    ExitCode::SUCCESS
                }
                Ok(back) => {
                    eprintln!("VERIFY MISMATCH: got {} bytes back", back.len());
                    ExitCode::FAILURE
                }
                Err(e) => {
                    eprintln!("verify download failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => usage(),
    }
}

/// `view FILE [--all]`: prints the preset viewer's tabs for a local file.
fn view(args: &[String]) -> ExitCode {
    let Some(path) = args.iter().find(|a| !a.starts_with("--")) else {
        return usage();
    };
    let all = args.iter().any(|a| a == "--all");
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let data = match fst::sav::parse(&bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Could not read {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let v = fst::settings_view::build(&data);
    println!(
        "{} · {} settings · {} key profiles",
        v.version,
        data.props.len(),
        data.key_profiles.len()
    );
    for tab in fst::settings_view::Tab::ALL {
        if tab == fst::settings_view::Tab::All && !all {
            continue;
        }
        println!("\n=== {} ===", tab.title());
        for g in v.tab(tab) {
            println!("-- {}", g.title);
            if let Some(n) = &g.note {
                println!("   ({n})");
            }
            for r in &g.rows {
                println!("   {:<40} {}", r.label, r.value);
            }
        }
    }
    ExitCode::SUCCESS
}
