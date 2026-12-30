//! `ferrite-settings-json part OUT`: this build's radio's entry (LINK-85) into OUT.
//! `ferrite-settings-json merge OUT PART...`: the parts into one settings.json.
//! `just settings-json` runs both radios' builds, then the merge: target/settings.json.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["part", out] => {
            let r = ferrite_settings_json::describe();
            let n: usize = r.groups.iter().map(|g| g.items.len()).sum();
            std::fs::write(out, ferrite_settings_json::radio_json(&r)).map(|_| println!("{out}: {} ({n} items)", r.key))
        }
        ["merge", out, ref parts @ ..] if !parts.is_empty() => parts
            .iter()
            .map(std::fs::read_to_string)
            .collect::<Result<Vec<_>, _>>()
            .and_then(|p| std::fs::write(out, ferrite_settings_json::file_json(&p)))
            .map(|_| println!("{out}: {} radios", parts.len())),
        _ => {
            eprintln!("usage: ferrite-settings-json part OUT | merge OUT PART...");
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ferrite-settings-json: {e}");
            ExitCode::FAILURE
        }
    }
}
