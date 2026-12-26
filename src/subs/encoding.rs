//! Text encodings of subtitles. Russian ones are often in windows-1251.

/// The characters of windows-1251 from 0x80 to 0xBF; those from 0xC0 on are `А`-`я`. 0x98 is not
/// assigned.
const CP1251: [char; 64] = [
    'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ', //
    'ђ', '‘', '’', '“', '”', '•', '–', '—', '\u{FFFD}', '™', 'љ', '›', 'њ', 'ќ', 'ћ', 'џ', //
    '\u{A0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{AD}', '®', 'Ї', //
    '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
];

/// Reads text in UTF-8 or windows-1251, whichever it is, and removes the byte order mark.
pub fn decode(data: &[u8]) -> String {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    if let Ok(text) = std::str::from_utf8(data) {
        return text.to_owned();
    }
    let (mut good, mut bad) = (0, 0);
    for chunk in data.utf8_chunks() {
        good += chunk.valid().bytes().filter(|byte| !byte.is_ascii()).count();
        bad += chunk.invalid().len();
    }
    // UTF-8 with a few stray bytes; real windows-1251 hardly ever looks like this
    if good > 0 && bad * 10 <= good {
        return with_replacements(data);
    }
    data.iter().map(|byte| from_cp1251(*byte)).collect()
}

/// Puts one U+FFFD in place of each run of wrong bytes.
fn with_replacements(data: &[u8]) -> String {
    let (mut text, mut in_run) = (String::with_capacity(data.len()), false);
    for chunk in data.utf8_chunks() {
        if !chunk.valid().is_empty() {
            text += chunk.valid();
            in_run = false;
        }
        if !chunk.invalid().is_empty() && !in_run {
            text.push('\u{FFFD}');
            in_run = true;
        }
    }
    text
}

fn from_cp1251(byte: u8) -> char {
    match byte {
        0..0x80 => char::from(byte),
        0x80..0xC0 => CP1251[usize::from(byte - 0x80)],
        0xC0.. => char::from_u32(0x410 + u32::from(byte - 0xC0)).unwrap_or('\u{FFFD}'),
    }
}

/// `?` if windows-1251 does not have the character.
fn to_cp1251(char: char) -> u8 {
    match char {
        '\0'..'\u{80}' => char as u8,
        'А'..='я' => 0xC0 + (char as u32 - 0x410) as u8,
        '\u{FFFD}' => b'?',
        _ => CP1251.iter().position(|other| *other == char).map_or(b'?', |at| 0x80 + at as u8),
    }
}

/// The encoding of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Windows1251,
}

impl Encoding {
    pub fn parse(name: &str) -> Option<Self> {
        match &*name.trim().replace('_', "-").to_lowercase() {
            "" | "utf8" | "utf-8" => Some(Self::Utf8),
            "windows-1251" | "cp1251" | "win1251" | "1251" => Some(Self::Windows1251),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Windows1251 => "windows-1251",
        }
    }

    pub fn encode(self, text: String) -> Vec<u8> {
        match self {
            Self::Utf8 => text.into_bytes(),
            Self::Windows1251 => text.chars().map(to_cp1251).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_are_recognised() {
        assert_eq!(decode("\u{FEFF}Привет".as_bytes()), "Привет");
        assert_eq!(decode(b"\xCF\xF0\xE8\xE2\xE5\xF2, \xB9 1\x98"), "Привет, № 1\u{FFFD}");
        // a little damage does not turn UTF-8 into something else
        let damaged = [&b"\xFF\xFE"[..], "Привет, как твои дела".as_bytes(), b"\xD0"].concat();
        assert_eq!(decode(&damaged), "\u{FFFD}Привет, как твои дела\u{FFFD}");
        assert_eq!(decode(b"caf\xE9"), "cafй");
    }

    #[test]
    fn windows_1251_goes_both_ways() {
        let all: Vec<u8> = (0..=255).filter(|byte| *byte != 0x98).collect();
        let text: String = all.iter().map(|byte| from_cp1251(*byte)).collect();
        assert_eq!(Encoding::Windows1251.encode(text), all);
        assert_eq!(Encoding::Windows1251.encode("Ёж 日\u{FFFD}".into()), b"\xA8\xE6 ??");
        assert_eq!(Encoding::parse(" Windows_1251 "), Some(Encoding::Windows1251));
        assert_eq!((Encoding::parse(""), Encoding::parse("koi8-r")), (Some(Encoding::Utf8), None));
    }
}
