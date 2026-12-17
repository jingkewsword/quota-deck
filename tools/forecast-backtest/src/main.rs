mod replay;

use serde_json::{Value, json};
use std::{env, path::Path, process::ExitCode};

const USAGE: &str = "forecast-backtest --demo | --weekly | --profile <Quota Deck directory> --auth <Codex auth.json>";

#[cfg(windows)]
fn read(profile: &Path, auth: &Path) -> Result<Vec<Value>, &'static str> {
    use std::{fs::File, io::Read, time::SystemTime};

    let invalid = "Cannot establish account from the selected Codex login file.";
    let file = File::open(auth).map_err(|_| invalid)?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 65536)
    {
        return Err(invalid);
    }
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid)?;
    if bytes.len() > 65536 {
        return Err(invalid);
    }
    let login: Value = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    let tokens = &login["tokens"];
    let workspace = tokens["account_id"].as_str().ok_or(invalid)?.trim();
    let member = quota_deck_core::history_member(tokens, workspace).ok_or(invalid)?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| "Check system clock.")?
        .as_millis() as u64;
    quota_deck_core::history::read_only(profile, workspace, &member, now)
        .map_err(|_| "Cannot read scoped history. Check the selected profile and Windows user.")
}

#[cfg(not(windows))]
fn read(_: &Path, _: &Path) -> Result<Vec<Value>, &'static str> {
    Err("Local profiles require Windows.")
}

fn demo() -> Vec<Value> {
    let start = 1_800_000_000_000_u64;
    (0_u64..60)
        .map(|step| {
            json!({
                "provider": "codex", "timestampMs": start + step * 300_000_u64,
                "sampleIntervalMs": 300_000,
                "data": {"windows": [{"id": "primary_window", "periodMs":18_000_000,
                    "resetAt": start + 18_000_000, "usedPercent":step + step.saturating_sub(24)}]}
            })
        })
        .collect()
}

fn run() -> Result<(), &'static str> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (source, rows) = match args.as_slice() {
        [arg] if arg == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [arg] if arg == "--weekly" => {
            println!("{:#}", replay::weekly::report());
            return Ok(());
        }
        [arg] if arg == "--demo" => ("synthetic", demo()),
        [a, profile, b, auth]
            if a == "--profile" && b == "--auth" && !profile.is_empty() && !auth.is_empty() =>
        {
            ("profile", read(Path::new(profile), Path::new(auth))?)
        }
        _ => return Err(USAGE),
    };
    let reports = replay::evaluate(&rows);
    if reports.is_empty() {
        return Err("No supported Codex observations. Check account, profile and recent history.");
    }
    let report = json!({"source":source, "rows":rows.len(), "reports":reports});
    println!("{report:#}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
