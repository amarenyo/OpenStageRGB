use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SetupPersisted {
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub completed: bool,
    pub openrgb_installed: bool,
    pub pawnio_installed: bool,
    pub winget_available: bool,
}

pub struct SetupStore {
    file_path: PathBuf,
}

impl SetupStore {
    pub fn new(file_path: PathBuf) -> Self {
        if let Some(parent) = file_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        Self { file_path }
    }

    pub fn default_path() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("OpenStageRGB").join("setup.json");
        }
        PathBuf::from("setup.json")
    }

    pub fn is_completed(&self) -> bool {
        fs::read_to_string(&self.file_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<SetupPersisted>(&txt).ok())
            .map(|s| s.completed)
            .unwrap_or(false)
    }

    pub fn mark_completed(&self) -> Result<(), String> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ordner-Fehler: {}", e))?;
        }
        let json = serde_json::to_string_pretty(&SetupPersisted { completed: true })
            .map_err(|e| format!("Setup-Speicherfehler: {}", e))?;
        let tmp = self.file_path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("Schreibfehler: {}", e))?;
        fs::rename(&tmp, &self.file_path)
            .or_else(|_| {
                let _ = fs::remove_file(&self.file_path);
                fs::rename(&tmp, &self.file_path)
            })
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("Speicherfehler: {}", e)
            })
    }
}

fn any_path_exists(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.exists())
}

pub fn detect_openrgb_installed() -> bool {
    let mut candidates = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(env_key) {
            let root = Path::new(&base);
            candidates.push(root.join("OpenRGB").join("OpenRGB.exe"));
            candidates.push(root.join("Programs").join("OpenRGB").join("OpenRGB.exe"));
        }
    }
    if any_path_exists(&candidates) {
        return true;
    }
    // Check if OpenRGB SDK server is already listening locally on default port 6742
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], 6742)),
        std::time::Duration::from_millis(80),
    )
    .is_ok()
}

pub fn detect_pawnio_installed() -> bool {
    let mut candidates = vec![PathBuf::from(r"C:\Windows\System32\drivers\PawnIO.sys")];
    if let Ok(sys_root) = std::env::var("SystemRoot") {
        candidates.push(Path::new(&sys_root).join("System32").join("drivers").join("PawnIO.sys"));
    }
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(env_key) {
            candidates.push(Path::new(&base).join("PawnIO"));
            candidates.push(Path::new(&base).join("PawnIO").join("PawnIOUtil.exe"));
        }
    }
    any_path_exists(&candidates)
}

pub fn detect_winget_available() -> bool {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let winget_alias = Path::new(&local)
                .join("Microsoft")
                .join("WindowsApps")
                .join("winget.exe");
            if winget_alias.exists() {
                return true;
            }
        }
        Command::new("where")
            .arg("winget")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn inspect_setup_status(store: &SetupStore) -> SetupStatus {
    SetupStatus {
        completed: store.is_completed(),
        openrgb_installed: detect_openrgb_installed(),
        pawnio_installed: detect_pawnio_installed(),
        winget_available: detect_winget_available(),
    }
}

/// Strict allowlist mapping companion IDs to verified Windows Package Manager (`winget`) IDs.
pub fn resolve_companion_package(app_id: &str) -> Option<(&'static str, &'static str)> {
    match app_id {
        "openrgb" => Some(("OpenRGB", "OpenRGB.OpenRGB")),
        "pawnio" => Some(("PawnIO", "namazso.PawnIO")),
        _ => None,
    }
}

/// Strict allowlist for official companion download URLs.
pub fn resolve_allowed_external_url(key: &str) -> Option<&'static str> {
    match key {
        "openrgb" => Some("https://openrgb.org/"),
        "pawnio" => Some("https://github.com/namazso/PawnIO.Setup/releases"),
        _ => None,
    }
}

pub fn install_companion_via_winget(app_id: &str) -> Result<String, String> {
    let (display_name, pkg_id) = resolve_companion_package(app_id)
        .ok_or_else(|| "Unbekanntes Companion-Paket.".to_string())?;

    #[cfg(not(windows))]
    {
        let _ = (display_name, pkg_id);
        return Err("Automatische Installation über winget ist nur unter Windows verfügbar.".to_string());
    }

    #[cfg(windows)]
    {
        let output = Command::new("winget")
            .args([
                "install",
                "--id",
                pkg_id,
                "-e",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ])
            .output()
            .map_err(|e| {
                format!(
                    "winget konnte nicht gestartet werden ({}). Bitte nutze den Download-Link.",
                    e
                )
            })?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{}\n{}", stdout, stderr);

        // winget returns 0 on success, or 0x8A15002B / "already installed" when already up to date
        let already_installed = combined.to_lowercase().contains("already installed")
            || combined.to_lowercase().contains("bereits installiert")
            || combined.to_lowercase().contains("no applicable upgrade");

        if output.status.success() || already_installed {
            Ok(format!("{} ist installiert und einsatzbereit.", display_name))
        } else {
            let summary = combined
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Installation abgebrochen oder fehlgeschlagen.")
                .trim();
            Err(format!("{} Installation fehlgeschlagen: {}", display_name, summary))
        }
    }
}

pub fn open_allowed_url(key: &str) -> Result<(), String> {
    let url = resolve_allowed_external_url(key)
        .ok_or_else(|| "URL nicht erlaubt.".to_string())?;

    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|e| format!("Browser konnte nicht geöffnet werden: {}", e))?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = url;
        Err("URL-Öffnen ist nur unter Windows implementiert.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlists_accept_only_verified_companions() {
        assert_eq!(
            resolve_companion_package("openrgb"),
            Some(("OpenRGB", "OpenRGB.OpenRGB"))
        );
        assert_eq!(
            resolve_companion_package("pawnio"),
            Some(("PawnIO", "namazso.PawnIO"))
        );
        assert_eq!(resolve_companion_package("arbitrary; calc"), None);

        assert_eq!(resolve_allowed_external_url("openrgb"), Some("https://openrgb.org/"));
        assert_eq!(
            resolve_allowed_external_url("pawnio"),
            Some("https://github.com/namazso/PawnIO.Setup/releases")
        );
        assert_eq!(resolve_allowed_external_url("https://evil.example"), None);
    }

    #[test]
    fn setup_store_persists_completion_flag() {
        let tmp = std::env::temp_dir().join("openstagergb-test-setup.json");
        let _ = fs::remove_file(&tmp);
        let store = SetupStore::new(tmp.clone());
        assert!(!store.is_completed());
        store.mark_completed().unwrap();
        assert!(store.is_completed());
        let _ = fs::remove_file(&tmp);
    }
}
