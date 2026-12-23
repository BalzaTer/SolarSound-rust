//! Lancement automatique de SolarSound avec Windows.
//!
//! Comme la version Python (`core/startup.py`), on ajoute une valeur dans la
//! clé « Run » de l'utilisateur courant (aucun droit administrateur requis) :
//! Windows lance alors `"…\solarsound.exe" --startup` à l'ouverture de session.
//! L'argument `--startup` distingue ce lancement d'un lancement manuel : c'est
//! lui seul qui déclenche la lecture automatique choisie dans les paramètres.

use std::io;
use std::path::Path;

/// Argument ajouté à la commande de démarrage automatique.
pub const STARTUP_ARGUMENT: &str = "--startup";
#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "SolarSound";

/// Commande enregistrée dans le registre pour l'exécutable donné.
pub fn startup_command(executable: &Path) -> String {
    format!("\"{}\" {STARTUP_ARGUMENT}", executable.display())
}

/// `true` si le programme a été lancé par le démarrage de Windows.
pub fn launched_at_startup(arguments: impl IntoIterator<Item = String>) -> bool {
    arguments
        .into_iter()
        .any(|argument| argument == STARTUP_ARGUMENT)
}

/// Active ou désactive l'entrée de démarrage de l'utilisateur courant.
pub fn set_launch_at_startup(enabled: bool) -> io::Result<()> {
    platform::set_launch_at_startup(enabled)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    const ERROR_FILE_NOT_FOUND: u32 = 2;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn check(code: u32) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    pub fn set_launch_at_startup(enabled: bool) -> io::Result<()> {
        let key_name = wide(RUN_KEY);
        let value_name = wide(RUN_VALUE);
        let command = if enabled {
            Some(wide(&startup_command(&std::env::current_exe()?)))
        } else {
            None
        };
        let mut key: HKEY = null_mut();
        // SAFETY : `key_name` est une chaîne UTF-16 terminée par un zéro ; `key`
        // reçoit un handle qu'on referme toujours avant de sortir.
        check(unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        })?;
        let result = match &command {
            // SAFETY : `command` (UTF-16, zéro final inclus) vit pendant l'appel ;
            // la taille passée est en octets, terminateur compris.
            Some(command) => check(unsafe {
                RegSetValueExW(
                    key,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    command.as_ptr().cast(),
                    (command.len() * 2) as u32,
                )
            }),
            // SAFETY : `value_name` est terminée par un zéro.
            None => match unsafe { RegDeleteValueW(key, value_name.as_ptr()) } {
                // Déjà absente : l'état demandé est atteint.
                ERROR_FILE_NOT_FOUND => Ok(()),
                code => check(code),
            },
        };
        // SAFETY : `key` a été ouvert plus haut et n'est fermé qu'ici.
        unsafe {
            RegCloseKey(key);
        }
        result
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io;

    pub fn set_launch_at_startup(_enabled: bool) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "le démarrage automatique est disponible uniquement sous Windows",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_command_quotes_the_executable_and_adds_the_flag() {
        assert_eq!(
            startup_command(Path::new(r"C:\Program Files\SolarSound\solarsound.exe")),
            r#""C:\Program Files\SolarSound\solarsound.exe" --startup"#
        );
    }

    #[test]
    fn detects_the_startup_flag_among_arguments() {
        let arguments = |list: &[&str]| -> Vec<String> {
            list.iter().map(|argument| (*argument).to_owned()).collect()
        };
        assert!(launched_at_startup(arguments(&[
            "solarsound.exe",
            "--startup"
        ])));
        assert!(!launched_at_startup(arguments(&[
            "solarsound.exe",
            "musique.mp3"
        ])));
    }

    #[cfg(not(windows))]
    #[test]
    fn startup_registration_is_reported_unsupported_off_windows() {
        let error = set_launch_at_startup(true).expect_err("pas de registre ici");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
