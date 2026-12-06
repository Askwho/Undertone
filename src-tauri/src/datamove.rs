//! Undertone's data folders were first named `com.askew.undertone`, after the PC it was
//! written on. They are now named after the app's identifier (`com.undertone.player`).
//! A library kept under the old name is moved across once, at launch, before anything
//! opens it. A test copy built with its own identifier (`com.undertone.player.dev`)
//! moves its own old folder (`com.askew.undertone.dev`) the same way.

use std::path::{Path, PathBuf};

const OLD_PREFIX: &str = "com.askew.undertone";
const NEW_PREFIX: &str = "com.undertone.player";

/// The name this identifier's data folder used to have, if it had another.
pub fn old_name(identifier: &str) -> Option<String> {
    identifier.strip_prefix(NEW_PREFIX).map(|rest| format!("{OLD_PREFIX}{rest}"))
}

#[derive(Debug)]
pub enum Moved {
    Nothing,
    Moved(PathBuf),
    Failed(PathBuf, std::io::Error),
}

/// Moves the folder `new` used to be kept in (its sibling under the old name) to `new`,
/// when `new` doesn't exist yet and the old one does.
pub fn move_old(new: &Path, identifier: &str) -> Moved {
    let (Some(parent), Some(old)) = (new.parent(), old_name(identifier)) else { return Moved::Nothing };
    let old = parent.join(old);
    if new.exists() || !old.is_dir() {
        return Moved::Nothing;
    }
    match std::fs::rename(&old, new) {
        Ok(()) => Moved::Moved(old),
        Err(e) => Moved::Failed(old, e),
    }
}

/// The old folder couldn't be moved, almost certainly because an older Undertone is still
/// running with it open. Starting with an empty library instead would leave the real one
/// behind for good, so say so and stop.
pub fn tell_and_exit(old: &Path, e: &std::io::Error) -> ! {
    let text = format!(
        "Undertone keeps its library in a new folder now, and couldn't move it from\n{}\n({e}).\n\n\
         An older copy of Undertone is probably still running. Quit it (right-click its tray icon, then Quit) \
         and start Undertone again.",
        old.display()
    );
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
        MessageBoxW(None, &HSTRING::from(text.as_str()), &HSTRING::from("Undertone"), MB_OK | MB_ICONWARNING);
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names() {
        assert_eq!(old_name("com.undertone.player").as_deref(), Some("com.askew.undertone"));
        assert_eq!(old_name("com.undertone.player.dev").as_deref(), Some("com.askew.undertone.dev"));
        assert_eq!(old_name("org.example.other"), None);
    }

    #[test]
    fn moves_once() {
        let base = std::env::temp_dir().join(format!("undertone-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let old = base.join("com.askew.undertone");
        let new = base.join("com.undertone.player");
        std::fs::create_dir_all(old.join("cache")).unwrap();
        std::fs::write(old.join("library.db"), b"db").unwrap();

        assert!(matches!(move_old(&new, "com.undertone.player"), Moved::Moved(_)));
        assert_eq!(std::fs::read(new.join("library.db")).unwrap(), b"db");
        assert!(new.join("cache").is_dir());
        assert!(!old.exists());

        // Already moved: nothing more happens, even if an old folder turns up again.
        std::fs::create_dir_all(&old).unwrap();
        assert!(matches!(move_old(&new, "com.undertone.player"), Moved::Nothing));
        assert!(old.exists());

        // A fresh install with no old folder: nothing to do.
        let fresh = base.join("fresh").join("com.undertone.player");
        assert!(matches!(move_old(&fresh, "com.undertone.player"), Moved::Nothing));

        std::fs::remove_dir_all(&base).unwrap();
    }
}
