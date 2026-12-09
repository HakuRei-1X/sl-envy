//! Typefaces the Sl-Envy 2.1.1 editor offers and how the native caption pass finds them.
//!
//! Arial maps to the bundled, metric-compatible Liberation Sans so captions are identical
//! on every machine. The other system faces are copied from the Windows font folders into
//! the render's private `fonts` directory, which libass reads through `fontsdir`. A family
//! that is not on this list (for example a Google font) falls back to Liberation Sans.
use std::path::{Path, PathBuf};

pub const FALLBACK_FAMILY: &str = "Liberation Sans";

/// The reference editor's built-in font list, in its original order.
pub const SYSTEM_FONTS: [&str; 13] = [
    "Arial", "Segoe UI", "Calibri", "Verdana", "Tahoma", "Trebuchet MS", "Georgia",
    "Times New Roman", "Impact", "Comic Sans MS", "Courier New", "Arial Black", "Bahnschrift",
];

/// Windows file names for each family's regular, bold, italic and bold-italic faces.
const FILES: &[(&str, &[&str])] = &[
    ("Segoe UI", &["segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "segoeuiz.ttf"]),
    ("Calibri", &["calibri.ttf", "calibrib.ttf", "calibrii.ttf", "calibriz.ttf"]),
    ("Verdana", &["verdana.ttf", "verdanab.ttf", "verdanai.ttf", "verdanaz.ttf"]),
    ("Tahoma", &["tahoma.ttf", "tahomabd.ttf"]),
    ("Trebuchet MS", &["trebuc.ttf", "trebucbd.ttf", "trebucit.ttf", "trebucbi.ttf"]),
    ("Georgia", &["georgia.ttf", "georgiab.ttf", "georgiai.ttf", "georgiaz.ttf"]),
    ("Times New Roman", &["times.ttf", "timesbd.ttf", "timesi.ttf", "timesbi.ttf"]),
    ("Impact", &["impact.ttf"]),
    ("Comic Sans MS", &["comic.ttf", "comicbd.ttf", "comici.ttf", "comicz.ttf"]),
    ("Courier New", &["cour.ttf", "courbd.ttf", "couri.ttf", "courbi.ttf"]),
    ("Arial Black", &["ariblk.ttf"]),
    ("Bahnschrift", &["bahnschrift.ttf"]),
];

/// True for a name in the built-in font catalog.
pub fn is_supported(font: &str) -> bool {
    let font = font.trim();
    font.is_empty()
        || font.eq_ignore_ascii_case(FALLBACK_FAMILY)
        || SYSTEM_FONTS.iter().any(|family| family.eq_ignore_ascii_case(font))
}

/// The family name written into the ASS script.
pub fn ass_family(font: &str) -> &'static str {
    let font = font.trim();
    SYSTEM_FONTS
        .iter()
        .copied()
        .find(|family| !family.eq_ignore_ascii_case("Arial") && family.eq_ignore_ascii_case(font))
        .unwrap_or(FALLBACK_FAMILY)
}

fn font_directories() -> Vec<PathBuf> {
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut directories = vec![windows.join("Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        directories.push(PathBuf::from(local).join("Microsoft").join("Windows").join("Fonts"));
    }
    directories
}

pub fn is_available(font: &str) -> bool {
    if !is_supported(font) { return false; }
    let family = ass_family(font);
    family == FALLBACK_FAMILY || FILES.iter().find(|(name, _)| *name == family)
        .is_some_and(|(_, files)| font_directories().iter().any(|dir| files.iter().any(|file| dir.join(file).is_file())))
}

/// Copy the installed faces of one system family into `destination`.
/// The caller uses the bundled family if no face can be staged.
pub fn copy_system_faces(family: &str, destination: &Path) -> usize {
    let Some((_, files)) = FILES.iter().find(|(name, _)| name.eq_ignore_ascii_case(family)) else {
        return 0;
    };
    let mut copied = 0;
    for directory in font_directories() {
        for file in *files {
            let source = directory.join(file);
            if source.is_file() && std::fs::copy(&source, destination.join(file)).is_ok() {
                copied += 1;
            }
        }
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_map_to_bundled_or_system_faces() {
        assert_eq!(ass_family("Arial"), FALLBACK_FAMILY);
        assert_eq!(ass_family(""), FALLBACK_FAMILY);
        assert_eq!(ass_family("  impact "), "Impact");
        assert_eq!(ass_family("Arial Black"), "Arial Black");
        assert_eq!(ass_family("Montserrat"), FALLBACK_FAMILY);
        assert!(is_supported("Georgia") && is_supported("Liberation Sans"));
        assert!(!is_supported("Anton"));
    }

    #[test]
    fn every_listed_family_has_files_except_arial() {
        for family in SYSTEM_FONTS {
            let has_files = FILES.iter().any(|(name, _)| *name == family);
            assert_eq!(has_files, family != "Arial", "{family}");
        }
    }
}
