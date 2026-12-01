use std::fs;
use std::io;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::domain::{PlaylistLibrary, SessionState};

fn json_error(error: serde_json::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

pub fn load_session(path: &Path) -> io::Result<SessionState> {
    let contents = fs::read_to_string(path)?;
    SessionState::from_json_str(&contents).map_err(json_error)
}

pub fn save_session(path: &Path, session: &SessionState) -> io::Result<()> {
    let contents = session.to_json_string().map_err(json_error)?;
    fs::write(path, contents)
}

pub fn load_playlists(path: &Path) -> io::Result<PlaylistLibrary> {
    let contents = fs::read_to_string(path)?;
    serde_json::from_str(&contents).map_err(json_error)
}

pub fn save_playlists(path: &Path, library: &PlaylistLibrary) -> io::Result<()> {
    write_json(path, library)
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let contents = serde_json::to_string_pretty(value).map_err(json_error)?;
    fs::write(path, contents)
}

pub fn parse_json<T: DeserializeOwned>(contents: &str) -> serde_json::Result<T> {
    serde_json::from_str(contents)
}
