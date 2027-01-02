use crate::update_url::is_loopback_release;
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: Version,
    pub notes: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct Manifest {
    schema: String,
    version: String,
    #[serde(default)]
    notes: String,
    setup: Setup,
}

#[derive(Deserialize)]
struct Setup {
    url: String,
    sha256: String,
    size: u64,
}

const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/domi7602/oxyd/releases/download/updates/update.json";
const DEFAULT_PUBLIC_KEY: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MANIFEST_LIMIT: u64 = 64 * 1024;
const PACKAGE_LIMIT: u64 = 512 * 1024 * 1024;

pub fn run(args: Vec<String>) -> Result<(), String> {
    match args.as_slice() {
        [command] if command == "check" => check(),
        [command, flag, version] if command == "install" && flag == "--version" => install(version),
        _ => Err(
            "Nutzung: oxyd-cli update check | oxyd-cli update install --version <version>".into(),
        ),
    }
}

fn current_version() -> Result<Version, String> {
    Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| format!("Eigene Version: {error}"))
}

fn test_manifest_override() -> Option<String> {
    #[cfg(feature = "update-test")]
    {
        std::env::var("OXYD_UPDATE_MANIFEST_URL").ok()
    }
    #[cfg(not(feature = "update-test"))]
    {
        None
    }
}

fn select_manifest_url(test_override: Option<String>) -> String {
    if cfg!(feature = "update-test") {
        test_override.unwrap_or_else(|| DEFAULT_MANIFEST_URL.into())
    } else {
        DEFAULT_MANIFEST_URL.into()
    }
}

fn manifest_url() -> String {
    select_manifest_url(test_manifest_override())
}

fn test_public_key_override() -> Option<String> {
    #[cfg(feature = "update-test")]
    {
        std::env::var("OXYD_UPDATE_PUBLIC_KEY").ok()
    }
    #[cfg(not(feature = "update-test"))]
    {
        None
    }
}

fn select_public_key(test_override: Option<String>) -> Result<String, String> {
    let key = if cfg!(feature = "update-test") {
        test_override.unwrap_or_else(|| DEFAULT_PUBLIC_KEY.into())
    } else {
        DEFAULT_PUBLIC_KEY.into()
    };
    if key == DEFAULT_PUBLIC_KEY && DEFAULT_PUBLIC_KEY.bytes().all(|byte| byte == b'0') {
        return Err(
            "Produktiver Update-Signaturschlüssel ist noch nicht in oxyd-cli/src/update.rs eingerichtet"
                .into(),
        );
    }
    Ok(key)
}

fn public_key() -> Result<String, String> {
    select_public_key(test_public_key_override())
}

fn update_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("LOCALAPPDATA fehlt für den Update-Ordner")?;
    let dir = PathBuf::from(base).join("Oxyd").join("updates");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Update-Ordner anlegen ({}): {error}", dir.display()))?;
    Ok(dir)
}

fn ensure_package(dir: &Path, info: &UpdateInfo, loopback: bool) -> Result<PathBuf, String> {
    let package = dir.join(format!("oxyd_{}_win64_setup.exe", info.version));
    if package.is_file() && verify_package(&package, info).is_ok() {
        return Ok(package);
    }
    let partial = dir.join(format!(".oxyd-update-{}.part", std::process::id()));
    let result = (|| {
        download(&info.url, &partial, PACKAGE_LIMIT, loopback)?;
        verify_package(&partial, info)?;
        if package.exists() {
            std::fs::remove_file(&package)
                .map_err(|error| format!("Defektes Update-Paket ersetzen: {error}"))?;
        }
        std::fs::rename(&partial, &package)
            .map_err(|error| format!("Update-Paket bereitstellen: {error}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result.map(|()| package)
}

fn check() -> Result<(), String> {
    let current = current_version()?;
    let manifest_url = manifest_url();
    let loopback =
        cfg!(feature = "update-test") && is_loopback_release(&manifest_url, "/update.json");
    if manifest_url != DEFAULT_MANIFEST_URL && !loopback {
        return Err("Update-Manifest gehört nicht zum erwarteten Oxyd-Release".into());
    }
    let public_key = public_key()?;
    let dir = update_dir()?;
    let manifest_path = dir.join("update.json");
    let signature_path = dir.join("update.json.sig");
    download(&manifest_url, &manifest_path, MANIFEST_LIMIT, loopback)?;
    download(
        &format!("{manifest_url}.sig"),
        &signature_path,
        64,
        loopback,
    )?;
    let manifest = read_bounded(&manifest_path, MANIFEST_LIMIT)?;
    let signature = read_bounded(&signature_path, 64)?;
    let Some(info) = verify_manifest_inner(&manifest, &signature, &public_key, &current, loopback)?
    else {
        println!(
            "{}",
            json!({"status": "up_to_date", "current": current.to_string()})
        );
        return Ok(());
    };
    let package = ensure_package(&dir, &info, loopback)?;
    println!(
        "{}",
        json!({
            "status": "available",
            "current": current.to_string(),
            "version": info.version.to_string(),
            "notes": info.notes,
            "package": package,
            "size": info.size,
        })
    );
    Ok(())
}

fn install(expected: &str) -> Result<(), String> {
    let current = current_version()?;
    let expected = Version::parse(expected)
        .map_err(|error| format!("Angeforderte Update-Version ist ungültig: {error}"))?;
    let manifest_url = manifest_url();
    let public_key = public_key()?;
    let dir = update_dir()?;
    let manifest = read_bounded(&dir.join("update.json"), MANIFEST_LIMIT)?;
    let signature = read_bounded(&dir.join("update.json.sig"), 64)?;
    let Some(info) = verify_manifest_inner(
        &manifest,
        &signature,
        &public_key,
        &current,
        cfg!(feature = "update-test") && is_loopback_release(&manifest_url, "/update.json"),
    )?
    else {
        return Err("Das angeforderte Update ist nicht neuer als diese Installation".into());
    };
    if info.version != expected {
        return Err(format!(
            "Angeforderte Version {} stimmt nicht mit signiertem Manifest {} überein",
            expected, info.version
        ));
    }
    let package = dir.join(format!("oxyd_{}_win64_setup.exe", info.version));
    // Pruefung und Start verwenden denselben exklusiv geoeffneten Handle:
    // Schreiben oder Ersetzen der Datei ist bis nach CreateProcess gesperrt.
    let package_guard = PackageGuard::open(&package)?;
    package_guard.verify(&info)?;

    let executable = std::env::current_exe()
        .map_err(|error| format!("Eigener Programmpfad nicht bestimmbar: {error}"))?;
    let install_dir = executable
        .parent()
        .ok_or("Eigener Installationsordner nicht bestimmbar")?;
    if !install_dir.join("unins000.exe").is_file() {
        return Err(
            "Automatische Installation nur aus einer installierten Oxyd-Version; portable Builds bitte manuell per ZIP aktualisieren"
                .into(),
        );
    }
    let mut command = Command::new(&package);
    command
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/SP-",
            "/CLOSEAPPLICATIONS",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .spawn()
        .map_err(|error| format!("Update-Installer konnte nicht gestartet werden: {error}"))?;
    println!(
        "{}",
        json!({"status": "installing", "version": info.version.to_string()})
    );
    Ok(())
}

fn decode_hex<const N: usize>(text: &str, label: &str) -> Result<[u8; N], String> {
    if text.len() != N * 2 {
        return Err(format!(
            "{label}: erwartete Länge {}, erhalten {}",
            N * 2,
            text.len()
        ));
    }
    if !text.is_ascii() {
        return Err(format!("{label}: ungültiges Hex"));
    }
    let mut bytes = [0u8; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| format!("{label}: ungültiges Hex"))?;
    }
    Ok(bytes)
}

#[cfg(test)]
pub fn verify_manifest(
    manifest: &[u8],
    signature: &[u8],
    public_key_hex: &str,
    current: &Version,
) -> Result<Option<UpdateInfo>, String> {
    verify_manifest_inner(manifest, signature, public_key_hex, current, false)
}

fn verify_manifest_inner(
    manifest: &[u8],
    signature: &[u8],
    public_key_hex: &str,
    current: &Version,
    allow_loopback: bool,
) -> Result<Option<UpdateInfo>, String> {
    let public = decode_hex::<32>(public_key_hex, "Update-Signaturschlüssel")?;
    let public = VerifyingKey::from_bytes(&public)
        .map_err(|error| format!("Update-Signaturschlüssel ist ungültig: {error}"))?;
    let signature = Signature::from_slice(signature)
        .map_err(|error| format!("Update-Signatur ist ungültig: {error}"))?;
    public
        .verify_strict(manifest, &signature)
        .map_err(|_| "Update-Signatur stimmt nicht überein".to_owned())?;
    let manifest: Manifest = serde_json::from_slice(manifest)
        .map_err(|error| format!("Update-Manifest ist ungültig: {error}"))?;
    if manifest.schema != "oxyd.update.v1" {
        return Err("Update-Manifest hat ein unbekanntes Schema".into());
    }
    let version = Version::parse(&manifest.version)
        .map_err(|error| format!("Update-Version ist ungültig: {error}"))?;
    if &version <= current {
        return Ok(None);
    }
    let filename = format!("oxyd_{version}_win64_setup.exe");
    let expected_url =
        format!("https://github.com/domi7602/oxyd/releases/download/v{version}/{filename}");
    let expected_path = format!("/domi7602/oxyd/releases/download/v{version}/{filename}");
    let loopback_url = allow_loopback && is_loopback_release(&manifest.setup.url, &expected_path);
    if manifest.setup.url != expected_url && !loopback_url {
        return Err("Paket-URL gehört nicht zum erwarteten Oxyd-Release".into());
    }
    if manifest.setup.size == 0 || manifest.setup.size > PACKAGE_LIMIT {
        return Err(format!(
            "Paket-Größe muss zwischen 1 und {PACKAGE_LIMIT} Bytes liegen"
        ));
    }
    Ok(Some(UpdateInfo {
        version,
        notes: manifest.notes,
        url: manifest.setup.url,
        sha256: manifest.setup.sha256,
        size: manifest.setup.size,
    }))
}

#[cfg(windows)]
struct PackageGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl PackageGuard {
    fn open(path: &Path) -> Result<Self, String> {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;
        use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_EXISTING,
        };

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // Nur Lesezugriff freigeben: Schreiben, Kuerzen, Umbenennen und Loeschen
        // sind gesperrt, solange dieser Guard lebt. Der Installer selbst darf
        // die Datei weiterhin lesend ausfuehren.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Update-Paket konnte nicht exklusiv geoeffnet werden: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self { handle })
    }

    fn verify(&self, info: &UpdateInfo) -> Result<(), String> {
        use std::mem::ManuallyDrop;
        use std::os::windows::io::FromRawHandle;

        let expected = decode_hex::<32>(&info.sha256, "Paket-SHA-256")?;
        // ManuallyDrop verhindert, dass File den vom Guard gehaltenen Handle schliesst.
        let file = ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(self.handle) });
        let metadata = file
            .metadata()
            .map_err(|error| format!("Update-Paket ist nicht lesbar: {error}"))?;
        if !metadata.is_file() || metadata.len() != info.size {
            return Err(format!(
                "Update-Paketgröße stimmt nicht: erwartet {}, erhalten {}",
                info.size,
                metadata.len()
            ));
        }
        let mut reader: &std::fs::File = &file;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| format!("Update-Paket lesen: {error}"))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let actual = hasher.finalize();
        if actual[..] != expected {
            return Err("Update-Paket hat einen falschen SHA-256-Hash".into());
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for PackageGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("{} nicht lesbar: {error}", path.display()))?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!("{} ist zu gross oder keine Datei", path.display()));
    }
    std::fs::read(path).map_err(|error| format!("{} lesen: {error}", path.display()))
}

fn download(url: &str, destination: &Path, limit: u64, loopback: bool) -> Result<(), String> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Download-Ordner: {error}"))?;
    }
    let mut command = Command::new("curl.exe");
    command.args([
        "--fail",
        "--location",
        "--silent",
        "--show-error",
        "--connect-timeout",
        "15",
        "--max-time",
        "600",
        "--max-filesize",
        &limit.to_string(),
        "--output",
    ]);
    command.arg(destination).arg(url);
    if loopback {
        command.args(["--proto", "=http,https", "--proto-redir", "=http,https"]);
        command.args(["--noproxy", "*"]);
    } else {
        command.args(["--proto", "=https", "--proto-redir", "=https"]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("curl.exe für Update nicht startbar: {error}"))?;
    if !output.status.success() {
        let _ = std::fs::remove_file(destination);
        return Err(format!(
            "Update-Download fehlgeschlagen: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata = std::fs::metadata(destination)
        .map_err(|error| format!("Update-Download nicht lesbar: {error}"))?;
    if !metadata.is_file() || metadata.len() > limit {
        let _ = std::fs::remove_file(destination);
        return Err("Update-Download ueberschreitet das Groessenlimit".into());
    }
    Ok(())
}

pub fn verify_package(path: &Path, info: &UpdateInfo) -> Result<(), String> {
    let expected = decode_hex::<32>(&info.sha256, "Paket-SHA-256")?;
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("Update-Paket ist nicht lesbar: {error}"))?;
    if !metadata.is_file() || metadata.len() != info.size {
        return Err(format!(
            "Update-Paketgröße stimmt nicht: erwartet {}, erhalten {}",
            info.size,
            metadata.len()
        ));
    }
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("Update-Paket ist nicht lesbar: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Update-Paket lesen: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = hasher.finalize();
    if actual[..] != expected {
        return Err("Update-Paket hat einen falschen SHA-256-Hash".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{UpdateInfo, verify_manifest, verify_package};
    use ed25519_dalek::{Signer, SigningKey};
    use semver::Version;

    fn sign(manifest: &[u8]) -> (Vec<u8>, String) {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let signature = signing.sign(manifest).to_bytes().to_vec();
        let public = signing
            .verifying_key()
            .to_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        (signature, public)
    }

    fn signed_manifest() -> (Vec<u8>, Vec<u8>, String) {
        let manifest = br#"{
  "schema": "oxyd.update.v1",
  "version": "0.3.0-beta.2",
  "notes": "Sicherheitsupdate",
  "setup": {
    "url": "https://github.com/domi7602/oxyd/releases/download/v0.3.0-beta.2/oxyd_0.3.0-beta.2_win64_setup.exe",
    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "size": 123456
  }
}"#;
        let (signature, public) = sign(manifest);
        (manifest.to_vec(), signature, public)
    }

    #[test]
    fn valid_signed_manifest_offers_a_newer_version() {
        let (manifest, signature, public) = signed_manifest();
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let update = verify_manifest(&manifest, &signature, &public, &current)
            .unwrap()
            .expect("neueres Update erwartet");
        assert_eq!(update.version.to_string(), "0.3.0-beta.2");
        assert_eq!(update.notes, "Sicherheitsupdate");
        assert_eq!(update.size, 123456);
    }

    #[test]
    fn trust_overrides_only_apply_to_update_test_builds() {
        let url = super::select_manifest_url(Some("http://127.0.0.1:9/update.json".into()));
        let key = super::select_public_key(Some("bb".repeat(32)));
        if cfg!(feature = "update-test") {
            assert_eq!(url, "http://127.0.0.1:9/update.json");
            assert_eq!(key.unwrap(), "bb".repeat(32));
        } else {
            assert_eq!(url, super::DEFAULT_MANIFEST_URL);
            assert!(
                key.is_err(),
                "Produktionsbuild darf keinen Testschlüssel akzeptieren"
            );
        }
    }

    #[test]
    fn non_ascii_public_key_is_rejected_without_panicking() {
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let non_ascii = format!("{}é0", "0".repeat(61));
        assert_eq!(non_ascii.len(), 64);
        let result = verify_manifest(b"{}", &[0u8; 64], &non_ascii, &current);
        assert!(result.is_err());
    }

    #[test]
    fn tampered_signature_is_rejected() {
        let (manifest, mut signature, public) = signed_manifest();
        signature[0] ^= 1;
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let error = verify_manifest(&manifest, &signature, &public, &current).unwrap_err();
        assert!(error.contains("Signatur"), "{error}");
    }

    #[test]
    fn same_or_older_versions_are_not_updates() {
        let (manifest, signature, public) = signed_manifest();
        for current in ["0.3.0-beta.2", "0.3.0-beta.3", "0.3.0"] {
            let current = Version::parse(current).unwrap();
            assert!(
                verify_manifest(&manifest, &signature, &public, &current)
                    .unwrap()
                    .is_none(),
                "{current} darf kein Update auf 0.3.0-beta.2 anbieten"
            );
        }
    }

    #[test]
    fn setup_url_must_name_the_exact_oxyd_release_asset() {
        let (manifest, _, _) = signed_manifest();
        let manifest = String::from_utf8(manifest).unwrap().replace(
            "https://github.com/domi7602/oxyd/",
            "https://evil.example/oxyd/",
        );
        let (signature, public) = sign(manifest.as_bytes());
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let error =
            verify_manifest(manifest.as_bytes(), &signature, &public, &current).unwrap_err();
        assert!(error.contains("Paket-URL"), "{error}");
    }

    #[test]
    fn loopback_setup_url_rejects_userinfo_and_host_bypasses() {
        let (manifest, _, _) = signed_manifest();
        let original = "https://github.com/domi7602/oxyd/releases/download/v0.3.0-beta.2/oxyd_0.3.0-beta.2_win64_setup.exe";
        let path =
            "/domi7602/oxyd/releases/download/v0.3.0-beta.2/oxyd_0.3.0-beta.2_win64_setup.exe";
        for url in [
            format!("http://127.0.0.1:8080@evil.example{path}"),
            format!("http://localhost:8080.evil.example{path}"),
        ] {
            let manifest = String::from_utf8(manifest.clone())
                .unwrap()
                .replace(original, &url);
            let (signature, public) = sign(manifest.as_bytes());
            let current = Version::parse("0.3.0-beta.1").unwrap();
            let error = super::verify_manifest_inner(
                manifest.as_bytes(),
                &signature,
                &public,
                &current,
                true,
            )
            .unwrap_err();
            assert!(error.contains("Paket-URL"), "{error}");
        }
    }

    #[test]
    fn unknown_manifest_schema_is_rejected() {
        let (manifest, _, _) = signed_manifest();
        let manifest = String::from_utf8(manifest)
            .unwrap()
            .replace("oxyd.update.v1", "oxyd.update.v2");
        let (signature, public) = sign(manifest.as_bytes());
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let error =
            verify_manifest(manifest.as_bytes(), &signature, &public, &current).unwrap_err();
        assert!(error.contains("Schema"), "{error}");
    }

    #[test]
    fn empty_package_is_rejected_before_download() {
        let (manifest, _, _) = signed_manifest();
        let manifest = String::from_utf8(manifest)
            .unwrap()
            .replace("\"size\": 123456", "\"size\": 0");
        let (signature, public) = sign(manifest.as_bytes());
        let current = Version::parse("0.3.0-beta.1").unwrap();
        let error =
            verify_manifest(manifest.as_bytes(), &signature, &public, &current).unwrap_err();
        assert!(error.contains("Größe"), "{error}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_package_guard_verifies_and_denies_write_and_delete() {
        use sha2::{Digest, Sha256};

        let bytes = b"signiertes test-installationspaket";
        let path = std::env::temp_dir().join(format!(
            "oxyd-update-guard-{}-{}.exe",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, bytes).unwrap();
        let info = UpdateInfo {
            version: Version::parse("0.3.0-beta.2").unwrap(),
            notes: String::new(),
            url: String::new(),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            size: bytes.len() as u64,
        };
        let guard = super::PackageGuard::open(&path).unwrap();
        guard.verify(&info).unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(guard);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn package_with_expected_hash_and_size_is_accepted() {
        use sha2::{Digest, Sha256};

        let bytes = b"signiertes test-installationspaket";
        let path = std::env::temp_dir().join(format!(
            "oxyd-update-test-{}-{}.exe",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, bytes).unwrap();
        let info = UpdateInfo {
            version: Version::parse("0.3.0-beta.2").unwrap(),
            notes: String::new(),
            url: String::new(),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            size: bytes.len() as u64,
        };
        let result = verify_package(&path, &info);
        let _ = std::fs::remove_file(&path);
        result.unwrap();
    }
}
