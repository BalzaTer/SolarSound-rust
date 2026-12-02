use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::domain::{PlaylistLibrary, SessionState};
use crate::paths::migrate_legacy_file;

const SESSION_FILENAME: &str = "solarsound_session.json";
const PLAYLISTS_FILENAME: &str = "solarsound_playlists.json";
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn json_error(error: serde_json::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

pub fn load_session(path: &Path) -> io::Result<SessionState> {
    let contents = fs::read_to_string(path)?;
    SessionState::from_json_str(&contents).map_err(json_error)
}

pub fn save_session(path: &Path, session: &SessionState) -> io::Result<()> {
    let contents = session.to_json_string().map_err(json_error)?;
    atomic_write(path, contents.as_bytes())
}

pub fn load_playlists(path: &Path) -> io::Result<PlaylistLibrary> {
    let contents = fs::read_to_string(path)?;
    serde_json::from_str(&contents).map_err(json_error)
}

pub fn save_playlists(path: &Path, library: &PlaylistLibrary) -> io::Result<()> {
    write_json(path, library)
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let contents = serde_json::to_vec_pretty(value).map_err(json_error)?;
    atomic_write(path, &contents)
}

fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let filename = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "le chemin du fichier de données ne possède pas de nom",
        )
    })?;
    fs::create_dir_all(parent)?;

    let (temporary_path, mut file) = loop {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary_name = format!(
            "{}.{}.{}.tmp",
            filename.to_string_lossy(),
            std::process::id(),
            sequence
        );
        let temporary_path = parent.join(temporary_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
        {
            Ok(file) => break (temporary_path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    let write_result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        return Err(cleanup_temp_file(&temporary_path, error));
    }
    if let Err(error) = replace_file(&temporary_path, path) {
        return Err(cleanup_temp_file(&temporary_path, error));
    }

    Ok(())
}

fn cleanup_temp_file(temporary_path: &Path, error: io::Error) -> io::Error {
    match fs::remove_file(temporary_path) {
        Ok(()) => error,
        Err(cleanup_error) if cleanup_error.kind() == io::ErrorKind::NotFound => error,
        Err(cleanup_error) => io::Error::new(
            error.kind(),
            format!("{error}; impossible de supprimer le fichier temporaire : {cleanup_error}"),
        ),
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let succeeded = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if succeeded == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub struct AppPersistence {
    session_path: PathBuf,
    playlists_path: PathBuf,
    session_writable: bool,
    playlists_writable: bool,
}

pub struct LoadedAppState {
    pub persistence: AppPersistence,
    pub session: SessionState,
    pub playlists: PlaylistLibrary,
    pub warnings: Vec<String>,
}

impl AppPersistence {
    pub fn load(data_dir: PathBuf, legacy_dir: Option<&Path>) -> io::Result<LoadedAppState> {
        fs::create_dir_all(&data_dir)?;

        let session_path = data_dir.join(SESSION_FILENAME);
        let playlists_path = data_dir.join(PLAYLISTS_FILENAME);
        let mut warnings = Vec::new();
        let session_migrated =
            migrate_if_needed(legacy_dir, &data_dir, SESSION_FILENAME, &mut warnings);
        let playlists_migrated =
            migrate_if_needed(legacy_dir, &data_dir, PLAYLISTS_FILENAME, &mut warnings);

        let (session, session_writable) =
            load_session_or_default(&session_path, session_migrated, &mut warnings);
        let (playlists, playlists_writable) =
            load_playlists_or_default(&playlists_path, playlists_migrated, &mut warnings);

        Ok(LoadedAppState {
            persistence: Self {
                session_path,
                playlists_path,
                session_writable,
                playlists_writable,
            },
            session,
            playlists,
            warnings,
        })
    }

    pub fn save_session(&self, session: &SessionState) -> io::Result<()> {
        ensure_writable(self.session_writable, &self.session_path)?;
        save_session(&self.session_path, session)
    }

    pub fn save_playlists(&self, playlists: &PlaylistLibrary) -> io::Result<()> {
        ensure_writable(self.playlists_writable, &self.playlists_path)?;
        save_playlists(&self.playlists_path, playlists)
    }
}

fn ensure_writable(writable: bool, path: &Path) -> io::Result<()> {
    if writable {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "le fichier {} n’a pas été modifié car son chargement ou sa migration a échoué",
                path.display()
            ),
        ))
    }
}

fn migrate_if_needed(
    legacy_dir: Option<&Path>,
    data_dir: &Path,
    filename: &str,
    warnings: &mut Vec<String>,
) -> bool {
    let Some(legacy_dir) = legacy_dir else {
        return true;
    };
    match migrate_legacy_file(legacy_dir, data_dir, filename) {
        Ok(_) => true,
        Err(error) => {
            warnings.push(format!(
                "impossible de migrer {} : {error}",
                legacy_dir.join(filename).display()
            ));
            false
        }
    }
}

fn load_session_or_default(
    path: &Path,
    migration_succeeded: bool,
    warnings: &mut Vec<String>,
) -> (SessionState, bool) {
    match load_session(path) {
        Ok(session) => (session, migration_succeeded),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            (SessionState::default(), migration_succeeded)
        }
        Err(error) => {
            warnings.push(format!(
                "impossible de charger la session {} : {error}; le fichier ne sera pas remplacé",
                path.display()
            ));
            (SessionState::default(), false)
        }
    }
}

fn load_playlists_or_default(
    path: &Path,
    migration_succeeded: bool,
    warnings: &mut Vec<String>,
) -> (PlaylistLibrary, bool) {
    match load_playlists(path) {
        Ok(playlists) => (playlists, migration_succeeded),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            (PlaylistLibrary::default(), migration_succeeded)
        }
        Err(error) => {
            warnings.push(format!(
                "impossible de charger les playlists {} : {error}; le fichier ne sera pas remplacé",
                path.display()
            ));
            (PlaylistLibrary::default(), false)
        }
    }
}

pub fn parse_json<T: DeserializeOwned>(contents: &str) -> serde_json::Result<T> {
    serde_json::from_str(contents)
}

#[cfg(test)]
mod tests {
    use super::{save_session, AppPersistence, LoadedAppState};
    use crate::domain::{CustomPlaylist, PlaylistLibrary, SessionState};
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "solarsound-persistence-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn load(data_dir: &Path, legacy_dir: Option<&Path>) -> LoadedAppState {
        AppPersistence::load(data_dir.to_path_buf(), legacy_dir).unwrap()
    }

    #[test]
    fn loads_and_atomically_saves_session_and_custom_playlists() {
        let temp = TestDirectory::new();
        let data_dir = temp.path().join("data");
        let state = load(&data_dir, None);
        assert!(state.warnings.is_empty());

        let mut session = SessionState {
            playlist_tracks: vec!["C:\\Music\\track.wav".to_owned()],
            current_index: 0,
            ..SessionState::default()
        };
        state.persistence.save_session(&session).unwrap();
        session.current_tab = 3;
        state.persistence.save_session(&session).unwrap();

        let playlists = PlaylistLibrary {
            playlists: vec![CustomPlaylist {
                id: "favorites".to_owned(),
                name: "Favoris".to_owned(),
                ..CustomPlaylist::default()
            }],
            ..PlaylistLibrary::default()
        };
        state.persistence.save_playlists(&playlists).unwrap();

        let reloaded = load(&data_dir, None);
        assert_eq!(reloaded.session, session);
        assert_eq!(reloaded.playlists, playlists);
    }

    #[test]
    fn migrates_legacy_files_without_changing_the_source_or_overwriting_data() {
        let temp = TestDirectory::new();
        let legacy_dir = temp.path().join("legacy");
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&legacy_dir).unwrap();

        let session = SessionState {
            current_tab: 3,
            ..SessionState::default()
        };
        let session_contents = session.to_json_string().unwrap();
        fs::write(
            legacy_dir.join("solarsound_session.json"),
            &session_contents,
        )
        .unwrap();
        fs::write(
            legacy_dir.join("solarsound_playlists.json"),
            r#"{"version":1,"playlists":[],"folders":[]}"#,
        )
        .unwrap();

        let migrated = load(&data_dir, Some(&legacy_dir));
        assert_eq!(migrated.session.current_tab, 3);
        assert_eq!(
            fs::read_to_string(data_dir.join("solarsound_session.json")).unwrap(),
            session_contents
        );
        assert_eq!(
            fs::read_to_string(legacy_dir.join("solarsound_session.json")).unwrap(),
            session_contents
        );

        fs::write(
            data_dir.join("solarsound_session.json"),
            "existing destination",
        )
        .unwrap();
        let second_load = load(&data_dir, Some(&legacy_dir));
        assert_eq!(
            fs::read_to_string(data_dir.join("solarsound_session.json")).unwrap(),
            "existing destination"
        );
        assert!(second_load
            .warnings
            .iter()
            .any(|warning| warning.contains("impossible de charger la session")));
    }

    #[test]
    fn malformed_files_are_not_overwritten() {
        let temp = TestDirectory::new();
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let session_path = data_dir.join("solarsound_session.json");
        let playlists_path = data_dir.join("solarsound_playlists.json");
        fs::write(&session_path, "{invalid json").unwrap();
        fs::write(&playlists_path, "{invalid json").unwrap();

        let loaded = load(&data_dir, None);
        assert_eq!(loaded.warnings.len(), 2);
        assert_eq!(
            loaded
                .persistence
                .save_session(&SessionState::default())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            loaded
                .persistence
                .save_playlists(&PlaylistLibrary::default())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(session_path).unwrap(), "{invalid json");
        assert_eq!(fs::read_to_string(playlists_path).unwrap(), "{invalid json");
    }

    #[test]
    fn failed_atomic_replacement_keeps_the_existing_destination() {
        let temp = TestDirectory::new();
        let destination = temp.path().join("existing-directory.json");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("keep.txt"), "keep").unwrap();

        assert!(save_session(&destination, &SessionState::default()).is_err());
        assert_eq!(
            fs::read_to_string(destination.join("keep.txt")).unwrap(),
            "keep"
        );
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
