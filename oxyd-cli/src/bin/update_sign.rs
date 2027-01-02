//! Release-Werkzeug fuer Oxyds signierten Update-Kanal. Nicht Teil des Bundles.

#[path = "../update_url.rs"]
mod update_url;

use ed25519_dalek::{Signer, SigningKey};
use rand_core::OsRng;
use semver::Version;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

const PACKAGE_LIMIT: u64 = 512 * 1024 * 1024;
const USAGE: &str = "oxyd-update-sign keygen --out <private.key> | oxyd-update-sign pubkey --key <private.key> | oxyd-update-sign manifest --key <private.key> --setup <setup.exe> --version <version> --url <https-url> [--notes <text>] --out <update.json>";

fn take_opt(args: &mut Vec<OsString>, name: &str) -> Result<OsString, String> {
    let Some(index) = args.iter().position(|arg| arg == name) else {
        return Err(format!("Option {name} fehlt\n{USAGE}"));
    };
    if index + 1 >= args.len() {
        return Err(format!("Option {name} braucht einen Wert"));
    }
    let value = args.remove(index + 1);
    args.remove(index);
    if value.is_empty() {
        return Err(format!("Option {name} braucht einen Wert"));
    }
    Ok(value)
}

fn optional_opt(args: &mut Vec<OsString>, name: &str) -> Result<Option<OsString>, String> {
    if !args.iter().any(|arg| arg == name) {
        return Ok(None);
    }
    take_opt(args, name).map(Some)
}

fn text(value: OsString, label: &str) -> Result<String, String> {
    value
        .into_string()
        .map_err(|_| format!("{label} muss UTF-8 sein"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn public_key_hex(signing: &SigningKey) -> String {
    hex(&signing.verifying_key().to_bytes())
}

fn decode_key(text: &str) -> Result<[u8; 32], String> {
    let text = text.trim();
    if text.len() != 64 {
        return Err("Privater Update-Schlüssel muss 64 Hex-Zeichen haben".into());
    }
    if !text.is_ascii() {
        return Err("Privater Update-Schlüssel ist ungültig".into());
    }
    let mut key = [0u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Privater Update-Schlüssel ist ungültig")?;
    }
    Ok(key)
}

fn read_key(path: &Path) -> Result<SigningKey, String> {
    let bytes = std::fs::read(path).map_err(|error| {
        format!(
            "Update-Schlüssel nicht lesbar ({}): {error}",
            path.display()
        )
    })?;
    if bytes.len() > 128 {
        return Err("Update-Schlüsseldatei ist zu gross".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "Update-Schlüssel ist nicht UTF-8")?;
    Ok(SigningKey::from_bytes(&decode_key(&text)?))
}

fn keygen(mut args: Vec<OsString>) -> Result<(), String> {
    let out = PathBuf::from(take_opt(&mut args, "--out")?);
    if !args.is_empty() {
        return Err(USAGE.into());
    }
    if out.exists() {
        return Err(format!(
            "Schlüsseldatei existiert bereits: {}",
            out.display()
        ));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Schlüsselordner anlegen: {error}"))?;
    }
    let signing = SigningKey::generate(&mut OsRng);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(&out)
        .map_err(|error| format!("Schlüsseldatei anlegen: {error}"))?;
    use std::io::Write;
    file.write_all(hex(&signing.to_bytes()).as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("Schlüsseldatei schreiben: {error}"))?;
    // Nur der oeffentliche Schluessel darf im Terminal und spaeter im Client stehen.
    println!("{}", public_key_hex(&signing));
    Ok(())
}

fn pubkey(mut args: Vec<OsString>) -> Result<(), String> {
    let key = PathBuf::from(take_opt(&mut args, "--key")?);
    if !args.is_empty() {
        return Err(USAGE.into());
    }
    println!("{}", public_key_hex(&read_key(&key)?));
    Ok(())
}

fn setup_hash(path: &Path) -> Result<(u64, String), String> {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("Installer nicht lesbar: {error}"))?
        .len();
    if size == 0 {
        return Err("Installer ist leer".into());
    }
    if size > PACKAGE_LIMIT {
        return Err("Installer ueberschreitet das Groessenlimit von 512 MiB".into());
    }
    let mut file =
        std::fs::File::open(path).map_err(|error| format!("Installer nicht lesbar: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Installer lesen: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok((size, hex(&hasher.finalize())))
}

fn manifest(mut args: Vec<OsString>) -> Result<(), String> {
    let key = PathBuf::from(take_opt(&mut args, "--key")?);
    let setup = PathBuf::from(take_opt(&mut args, "--setup")?);
    let version = text(take_opt(&mut args, "--version")?, "Version")?;
    let url = text(take_opt(&mut args, "--url")?, "Paket-URL")?;
    let notes = optional_opt(&mut args, "--notes")?
        .map(|value| text(value, "Hinweise"))
        .transpose()?
        .unwrap_or_default();
    let out = PathBuf::from(take_opt(&mut args, "--out")?);
    if !args.is_empty() {
        return Err(USAGE.into());
    }
    let parsed = Version::parse(&version).map_err(|error| format!("Version ungültig: {error}"))?;
    if parsed.to_string() != version || !parsed.build.is_empty() {
        return Err("Version muss dem Release-Format ohne Build-Metadaten entsprechen".into());
    }
    if notes.len() > 4096 || notes.chars().any(char::is_control) {
        return Err("Hinweise sind zu lang oder enthalten Steuerzeichen".into());
    }
    let filename = format!("oxyd_{version}_win64_setup.exe");
    if setup
        .file_name()
        .is_none_or(|name| name != filename.as_str())
    {
        return Err(format!("Installer-Dateiname muss {filename} sein"));
    }
    let production =
        format!("https://github.com/domi7602/oxyd/releases/download/v{version}/{filename}");
    let expected_path = format!("/domi7602/oxyd/releases/download/v{version}/{filename}");
    let loopback = update_url::is_loopback_release(&url, &expected_path);
    if url != production && !loopback {
        return Err("Paket-URL gehört nicht zum erwarteten Oxyd-Release".into());
    }
    let (size, sha256) = setup_hash(&setup)?;
    let document = json!({
        "schema": "oxyd.update.v1",
        "version": version,
        "notes": notes,
        "setup": {"url": url, "sha256": sha256, "size": size},
    });
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("Manifest erzeugen: {error}"))?;
    let signature = read_key(&key)?.sign(&bytes).to_bytes();
    std::fs::write(&out, &bytes).map_err(|error| format!("Manifest schreiben: {error}"))?;
    let signature_path = out.with_extension("json.sig");
    std::fs::write(&signature_path, signature)
        .map_err(|error| format!("Signatur schreiben: {error}"))?;
    println!("{}", out.display());
    Ok(())
}

fn run() -> Result<(), String> {
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return Err(USAGE.into());
    }
    let command = args.remove(0);
    match command.to_str() {
        Some("keygen") => keygen(args),
        Some("pubkey") => pubkey(args),
        Some("manifest") => manifest(args),
        _ => Err(USAGE.into()),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("oxyd-update-sign: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_key, setup_hash};

    #[test]
    fn oversized_installer_is_rejected_before_hashing() {
        let path = std::env::temp_dir().join(format!(
            "oxyd-update-sign-{}-{}.exe",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(512 * 1024 * 1024 + 1).unwrap();
        drop(file);
        let result = setup_hash(&path);
        let _ = std::fs::remove_file(&path);
        let error = result.unwrap_err();
        assert!(error.contains("512 MiB"), "{error}");
    }

    #[test]
    fn non_ascii_key_is_rejected_without_panicking() {
        let text = format!("{}é0", "0".repeat(61));
        assert_eq!(text.len(), 64);
        assert!(decode_key(&text).is_err());
    }
}
