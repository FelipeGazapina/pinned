//! Installs Google's own `agy`, from where its updater gets it, for a user who has none.

use serde_json::Value;
use sha2::{Digest, Sha512};
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

const MANIFESTS: &str = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
const RELEASES: &str = "https://storage.googleapis.com/antigravity-public/antigravity-cli/";
const DOWNLOAD_WAIT: Duration = Duration::from_secs(15 * 60);

/// Asks on the terminal, then puts the newest release at `agy`.
pub fn offer(agy: &Path) -> Result<(), String> {
    println!("Antigravity's CLI, agy, is not installed on this machine.\n");
    println!("pinned can download Google's official release to {}.", agy.display());
    println!("Google's terms for Antigravity apply to it: https://antigravity.google/terms\n");
    print!("Press Enter to download it, or Ctrl-C to leave it. ");
    let _ = std::io::stdout().flush();
    let read = std::io::stdin().lock().read_line(&mut String::new()).map_err(|e| e.to_string())?;
    if read == 0 {
        return Err("agy was not installed".into());
    }
    newest(agy)
}

/// Downloads the newest release, checks it and puts it at `agy`, with no question asked.
pub fn newest(agy: &Path) -> Result<(), String> {
    let release = Release::newest()?;
    println!("Downloading agy {}…", release.version);
    release.install(agy)
}

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    sha512: String,
}

impl Release {
    fn newest() -> Result<Release, String> {
        let target = target(musl()).ok_or("Google has no agy for this kind of machine")?;
        let manifest = get(&format!("{MANIFESTS}/{target}.json"), Duration::from_secs(30))?;
        let manifest: Value = serde_json::from_slice(&manifest).map_err(|e| format!("Google's list of releases is not as expected: {e}"))?;
        Release::read(&manifest).ok_or_else(|| "Google's list of releases is not as expected".into())
    }

    /// The release a manifest names, if it is one of Google's own.
    fn read(manifest: &Value) -> Option<Release> {
        let text = |key: &str| manifest[key].as_str().map(str::to_owned);
        let release = Release { version: text("version")?, url: text("url")?, sha512: text("sha512")?.to_ascii_lowercase() };
        let numbered = release.version.split('.').count() == 3 && release.version.split('.').all(|n| n.parse::<u32>().is_ok());
        let hashed = release.sha512.len() == 128 && release.sha512.bytes().all(|b| b.is_ascii_hexdigit());
        (numbered && hashed && release.url.starts_with(&format!("{RELEASES}{}-", release.version)) && !release.url.contains("..")).then_some(release)
    }

    fn install(&self, agy: &Path) -> Result<(), String> {
        self.land(&get(&self.url, DOWNLOAD_WAIT)?, agy)
    }

    /// Puts `bytes` at `agy` when they are the file this release names. Otherwise nothing is written.
    fn land(&self, bytes: &[u8], agy: &Path) -> Result<(), String> {
        checked(bytes, &self.sha512)?;
        let dir = agy.parent().ok_or("agy has no folder to go in")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
        place(bytes, dir, agy)
    }
}

/// Whether `bytes` hash to `sha512`, the lowercase hex a manifest names.
fn checked(bytes: &[u8], sha512: &str) -> Result<(), String> {
    let hash: String = Sha512::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    if hash == sha512 {
        Ok(())
    } else {
        Err("the download is not the file Google published, so it was not installed".into())
    }
}

/// Unpacks the release beside `agy` and moves it there whole.
#[cfg(unix)]
fn place(archive: &[u8], dir: &Path, agy: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
    let packed = tmp.path().join("agy.tar.gz");
    std::fs::write(&packed, archive).map_err(|e| e.to_string())?;
    let unpacked = crate::process::command("tar").arg("-xzf").arg(&packed).arg("-C").arg(tmp.path()).arg("antigravity").status();
    let program = tmp.path().join("antigravity");
    if !unpacked.is_ok_and(|s| s.success()) || !program.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("could not unpack the download".into());
    }
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    std::fs::rename(&program, agy).map_err(|e| format!("could not write {}: {e}", agy.display()))
}

#[cfg(windows)]
fn place(program: &[u8], dir: &Path, agy: &Path) -> Result<(), String> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(program).map_err(|e| e.to_string())?;
    tmp.persist(agy).map(drop).map_err(|e| format!("could not write {}: {e}", agy.display()))
}

fn get(url: &str, wait: Duration) -> Result<Vec<u8>, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::blocking::Client::builder().https_only(true).timeout(wait).build().map_err(|e| e.to_string())?;
    let failed = |e: reqwest::Error| format!("could not download {url}: {e}");
    Ok(client.get(url).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()).map_err(failed)?.to_vec())
}

/// Google's name for this machine's kind.
fn target(musl: bool) -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os @ ("linux" | "windows") => os,
        _ => return None,
    };
    let cpu = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("{os}_{cpu}{}", if musl { "_musl" } else { "" }))
}

fn musl() -> bool {
    cfg!(target_os = "linux") && std::fs::read_dir("/lib").is_ok_and(|dir| dir.flatten().any(|f| f.file_name().to_string_lossy().starts_with("ld-musl-")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_release_of_googles_own_is_taken() {
        let hash = "AB".repeat(64);
        let manifest = |version: &str, url: &str, hash: &str| json!({ "version": version, "url": url, "sha512": hash });
        let url = format!("{RELEASES}1.5.21-99/darwin-arm/cli_mac_arm64.tar.gz");
        let release = Release::read(&manifest("1.5.21", &url, &hash)).unwrap();
        assert_eq!((release.version.as_str(), release.sha512), ("1.5.21", "ab".repeat(64)));
        assert_eq!(Release::read(&manifest("1.5.22", &url, &hash)), None, "another release's file");
        assert_eq!(Release::read(&manifest("1.5.21", "https://example.com/agy.tar.gz", &hash)), None);
        assert_eq!(Release::read(&manifest("1.5.21", &format!("{RELEASES}1.5.21-99/../../other"), &hash)), None);
        assert_eq!(Release::read(&manifest("1.5.21", &url, "ab")), None);
        assert_eq!(Release::read(&manifest("latest", &url, &hash)), None);
    }

    #[test]
    fn a_download_is_placed_only_when_its_sha512_is_the_manifests() {
        // The sha512 of the bytes "abc", from FIPS 180-2.
        let abc = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
        assert_eq!(checked(b"abc", abc), Ok(()));
        let dir = tempfile::tempdir().unwrap();
        let agy = dir.path().join("bin/agy");
        let release = Release { version: "1.5.21".into(), url: String::new(), sha512: abc.into() };
        assert_eq!(release.land(b"abd", &agy), Err("the download is not the file Google published, so it was not installed".into()));
        assert!(!dir.path().join("bin").exists(), "nothing is written, not even the folder");
    }

    #[cfg(unix)]
    #[test]
    fn a_release_is_unpacked_and_replaces_what_was_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("antigravity"), "#!/bin/sh\necho new\n").unwrap();
        let packed = dir.path().join("a.tgz");
        assert!(crate::process::command("tar").arg("-czf").arg(&packed).arg("-C").arg(dir.path()).arg("antigravity").status().unwrap().success());
        let bytes = std::fs::read(&packed).unwrap();
        let agy = dir.path().join("bin/agy");
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::write(&agy, "old").unwrap();
        place(&bytes, agy.parent().unwrap(), &agy).unwrap();
        assert_eq!(std::fs::read_to_string(&agy).unwrap(), "#!/bin/sh\necho new\n");
        assert_eq!(agy.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::read_dir(agy.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
    }
}
