use std::env;
use std::io;
use std::path::{Path, PathBuf};

const APP_NAME: &str = "SolarSound";

pub fn user_data_dir() -> io::Result<PathBuf> {
    #[cfg(target_os = "windows")]
    let root = non_empty_env("APPDATA")
        .or_else(|| non_empty_env("LOCALAPPDATA"))
        .or_else(|| {
            non_empty_env("USERPROFILE").map(|profile| {
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Roaming")
                    .into_os_string()
            })
        })
        .map(PathBuf::from);

    #[cfg(target_os = "macos")]
    let root = non_empty_env("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
    });

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let root = non_empty_env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            non_empty_env("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        });

    let root = root.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "impossible de déterminer le répertoire de données utilisateur",
        )
    })?;
    data_dir_under(&root)
}

fn non_empty_env(name: &str) -> Option<std::ffi::OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

pub fn data_dir_under(root: &Path) -> io::Result<PathBuf> {
    let app_dir = root.join(APP_NAME);
    std::fs::create_dir_all(&app_dir)?;
    Ok(app_dir)
}

pub fn migrate_legacy_file(legacy_dir: &Path, data_dir: &Path, filename: &str) -> io::Result<bool> {
    let source = legacy_dir.join(filename);
    if !source.is_file() {
        return Ok(false);
    }

    let destination = data_dir.join(filename);
    if destination.exists() {
        return Ok(false);
    }

    std::fs::copy(source, destination)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{data_dir_under, migrate_legacy_file};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("solarsound-paths-{}-{nonce}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_app_data_directory_and_copies_legacy_file_without_overwrite() {
        let temp = TestDirectory::new();
        let legacy = temp.path().join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("solarsound_session.json"), "legacy").unwrap();

        let app_data = data_dir_under(temp.path()).unwrap();
        assert!(migrate_legacy_file(&legacy, &app_data, "solarsound_session.json").unwrap());
        assert_eq!(
            std::fs::read_to_string(app_data.join("solarsound_session.json")).unwrap(),
            "legacy"
        );

        std::fs::write(app_data.join("solarsound_session.json"), "new").unwrap();
        assert!(!migrate_legacy_file(&legacy, &app_data, "solarsound_session.json").unwrap());
        assert_eq!(
            std::fs::read_to_string(app_data.join("solarsound_session.json")).unwrap(),
            "new"
        );
    }
}
