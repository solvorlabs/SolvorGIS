//! Text normalization shared by the search index builder and the query side.
//!
//! The same function runs when the index is built and when a query is parsed, so a query
//! matches regardless of accents, case, punctuation or repeated whitespace. Original spellings
//! are kept separately in the index for display.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Lower-case, accent-free, punctuation-free text with single spaces.
///
/// * Unicode compatibility decomposition (NFKD), then combining marks are dropped
///   (`Café` → `cafe`, `Ĳssel` → `ijssel`).
/// * Letters without a decomposition are spelled out (`ß` → `ss`, `æ` → `ae`, `ø` → `o`, …).
/// * Apostrophes are removed (`'s-Gravenhage` → `s gravenhage`); every other non-alphanumeric
///   character separates words.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.nfkd() {
        if is_combining_mark(c) {
            continue;
        }
        let spelled = match c {
            'ß' => "ss",
            'æ' | 'Æ' => "ae",
            'ø' | 'Ø' => "o",
            'œ' | 'Œ' => "oe",
            'ł' | 'Ł' => "l",
            'đ' | 'Đ' => "d",
            'þ' | 'Þ' => "th",
            'ı' => "i",
            _ => "",
        };
        if !spelled.is_empty() {
            out.push_str(spelled);
            space = false;
        } else if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
            space = false;
        } else if matches!(c, '\'' | '\u{2019}' | '\u{2018}' | '`') {
            // dropped: "Delft's" → "delfts", "'s-Gravenhage" → "s gravenhage"
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Words of the normalized text.
pub fn tokens(s: &str) -> Vec<String> {
    normalize(s).split(' ').filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// True when the token looks like a house number (`95`, `95a`, `12-14`, `3bis`).
pub fn is_housenumber(t: &str) -> bool {
    let mut chars = t.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_digit()) && t.len() <= 8
}

/// Dutch-style postcode split across two tokens (`2611 hd`) or joined (`2611hd`).
pub fn postcode_at(tokens: &[String], i: usize) -> Option<(String, usize)> {
    let t = tokens.get(i)?;
    let digits = t.len() == 4 && t.chars().all(|c| c.is_ascii_digit());
    if digits
        && let Some(n) = tokens.get(i + 1)
        && n.len() == 2
        && n.chars().all(|c| c.is_ascii_alphabetic())
    {
        return Some((format!("{t}{n}"), 2));
    }
    if t.len() == 6
        && t[..4].chars().all(|c| c.is_ascii_digit())
        && t[4..].chars().all(|c| c.is_ascii_alphabetic())
    {
        return Some((t.clone(), 1));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_case_and_spacing() {
        assert_eq!(normalize("  Café   de  la Paix "), "cafe de la paix");
        assert_eq!(normalize("CAFÉ"), "cafe");
        assert_eq!(normalize("Straße"), "strasse");
        assert_eq!(normalize("Ĳsselmonde"), "ijsselmonde");
        assert_eq!(normalize("'s-Gravenhage"), "s gravenhage");
        assert_eq!(normalize("Oude Delft 95-A"), "oude delft 95 a");
        assert_eq!(normalize("Ørsted/Æbleø"), "orsted aebleo");
        assert_eq!(normalize("Prinsenhof\tMuseum"), "prinsenhof museum");
        assert_eq!(normalize("Łódź"), "lodz");
        assert_eq!(normalize("---"), "");
    }

    #[test]
    fn helpers() {
        assert_eq!(tokens("Markt 87, Delft"), vec!["markt", "87", "delft"]);
        assert!(is_housenumber("87"));
        assert!(is_housenumber("12a"));
        assert!(!is_housenumber("markt"));
        let t = tokens("2611 HD Delft");
        assert_eq!(postcode_at(&t, 0), Some(("2611hd".into(), 2)));
        assert_eq!(postcode_at(&tokens("2611HD"), 0), Some(("2611hd".into(), 1)));
        assert_eq!(postcode_at(&tokens("2611 Delft"), 0), None);
    }
}
