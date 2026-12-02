//! The archive name rule: lowercase words joined by hyphens, with one optional lowercase extension.

use unicode_normalization::UnicodeNormalization;

/// The name proposed when nothing usable is left of a dropped item's own name.
const FALLBACK: &str = "archive";

/// Whether `name` matches `^[a-z0-9]+(-[a-z0-9]+)*(\.[a-z0-9]+)?$`.
pub fn is_valid(name: &str) -> bool {
    let (words, extension) = match name.split_once('.') {
        Some((words, extension)) => (words, Some(extension)),
        None => (name, None),
    };
    let alphanumeric = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    };
    words.split('-').all(alphanumeric) && extension.is_none_or(alphanumeric)
}

/// The name the owner takes for the same archive: `x` for `x.zip`, `x.zip` for a name with no extension; `None` for any other.
pub fn twin(name: &str) -> Option<String> {
    match name.strip_suffix(".zip") {
        Some(bare) => Some(bare.to_string()),
        None if !name.contains('.') => Some(format!("{name}.zip")),
        None => None,
    }
}

/// Proposes a valid name for a dropped item called `original`; a file keeps its last extension.
pub fn propose(original: &str, is_folder: bool) -> String {
    let (stem, extension) = match original.rsplit_once('.') {
        Some((stem, extension)) if !is_folder && !stem.is_empty() => (stem, Some(extension)),
        _ => (original, None),
    };
    let words = hyphenate(stem);
    let words = if words.is_empty() {
        FALLBACK.to_string()
    } else {
        words
    };
    match extension.map(fold_alphanumeric) {
        Some(extension) if !extension.is_empty() => format!("{words}.{extension}"),
        _ => words,
    }
}

/// Folds diacritics and lowercases `text`, keeping only ASCII letters and digits.
fn fold_alphanumeric(text: &str) -> String {
    text.chars()
        .map(fold)
        .collect::<String>()
        .nfd()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase()
}

/// Folds diacritics and lowercases `text`, turning every run of other characters into one hyphen.
fn hyphenate(text: &str) -> String {
    let mut words = String::new();
    for character in text.chars().map(fold).collect::<String>().nfd() {
        if character.is_ascii_alphanumeric() {
            words.push(character.to_ascii_lowercase());
        } else if unicode_normalization::char::is_combining_mark(character) {
            continue;
        } else if !words.ends_with('-') {
            words.push('-');
        }
    }
    words.trim_matches('-').to_string()
}

/// Spells out the letters that have no decomposition into a base letter and a mark.
fn fold(character: char) -> char {
    match character {
        'ø' | 'Ø' => 'o',
        'ł' | 'Ł' => 'l',
        'đ' | 'Đ' => 'd',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_hyphenated_lowercase_words_and_one_extension() {
        for valid in [
            "a",
            "proiecte-vechi-2019",
            "report-final.pdf",
            "x.zip",
            "2019",
            "a-b-c.7z",
        ] {
            assert!(is_valid(valid), "{valid}");
        }
    }

    #[test]
    fn rejects_everything_else() {
        let invalid = [
            "",
            "Proiecte",
            "two words",
            "ăă",
            "-a",
            "a-",
            "a--b",
            "a.b.c",
            ".zip",
            "a.",
            "a.-b",
            "a_b",
            "../x",
            "a/b",
            "a.PDF",
        ];
        for name in invalid {
            assert!(!is_valid(name), "{name}");
        }
    }

    #[test]
    fn a_name_has_its_zip_or_bare_name_as_its_twin() {
        assert_eq!(twin("poze").as_deref(), Some("poze.zip"));
        assert_eq!(twin("poze.zip").as_deref(), Some("poze"));
        assert_eq!(twin("raport.pdf"), None);
    }

    #[test]
    fn proposes_a_name_from_a_folder() {
        assert_eq!(propose("Proiecte Vechi 2019", true), "proiecte-vechi-2019");
        assert_eq!(propose("  Școală  &  Țară!! ", true), "scoala-tara");
        assert_eq!(propose("Photos.2019", true), "photos-2019");
        assert_eq!(propose("Łódź — Øresund", true), "lodz-oresund");
    }

    #[test]
    fn a_file_keeps_its_last_extension_lowercased() {
        assert_eq!(propose("Raport Final.PDF", false), "raport-final.pdf");
        assert_eq!(propose("backup.tar.GZ", false), "backup-tar.gz");
        assert_eq!(propose(".bashrc", false), "bashrc");
        assert_eq!(propose("notes.c++", false), "notes.c");
        assert_eq!(propose("notes.++", false), "notes");
    }

    #[test]
    fn proposals_are_always_valid() {
        for original in ["日本語", "???", "", "Ünïcödé Fïlé.TXT", "a.b.c.d", "-.-"] {
            for folder in [true, false] {
                let name = propose(original, folder);
                assert!(is_valid(&name), "{original:?} -> {name:?}");
            }
        }
    }
}
