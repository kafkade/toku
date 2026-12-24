//! The recovery kit for the iCloud sync key (#273; `contracts/recovery-kit-format.md`).
//!
//! The **code** is what the reader types: `TKS1-` + the 256-bit key as 52 RFC 4648 base32
//! characters + 2 check characters, grouped in fives. The check characters are a two-symbol
//! linear code over GF(32) (`x⁵ + x² + 1`): `c1 = ⊕ sᵢ` and `c2 = ⊕ αⁱ·sᵢ` over the 52 key
//! symbols, which catches every single-character error and every swap of two adjacent
//! characters (research R1). The **document** adds the library's short id, the date, and what
//! the kit is for. This module is pure (no I/O).

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::crypto::SyncKey;

/// The kit format this build writes and reads.
pub const KIT_VERSION: u8 = 1;
const PREFIX: &str = "TKS";
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// Base32 symbols carrying the key (`ceil(256 / 5)`); the last 4 bits are zero.
const KEY_SYMBOLS: usize = 52;
const CODE_SYMBOLS: usize = KEY_SYMBOLS + 2;
const GROUP: usize = 5;

/// Why a typed code isn't a usable kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KitError {
    /// Doesn't start with `TKS`.
    NotAKit,
    /// A kit format this build doesn't know (made by a newer toku).
    NewerVersion,
    /// Wrong length, a character outside the alphabet, or a checksum mismatch; `group` is the
    /// 1-based group of five (after `TKS1`) when it can be pinned down.
    Typo { group: Option<usize> },
}

impl std::fmt::Display for KitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAKit => f.write_str("This isn't a toku recovery kit."),
            Self::NewerVersion => {
                f.write_str("This recovery kit was made by a newer toku. Update toku to use it.")
            }
            Self::Typo { group: Some(g) } => write!(
                f,
                "The recovery kit has a typo in group {g}. Check it against your saved copy."
            ),
            Self::Typo { group: None } => {
                f.write_str("The recovery kit has a typo. Check it against your saved copy.")
            }
        }
    }
}

// -- GF(32) with x^5 + x^2 + 1 ------------------------------------------------------------------

const fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        b >>= 1;
        a <<= 1;
        if a & 0b10_0000 != 0 {
            a ^= 0b10_0101;
        }
    }
    r
}

/// The powers of α = 2 (order 31): `ALPHA_POWERS[i] = αⁱ`.
const ALPHA_POWERS: [u8; 31] = {
    let mut table = [0u8; 31];
    let mut x = 1;
    let mut i = 0;
    while i < 31 {
        table[i] = x;
        x = gf_mul(x, 2);
        i += 1;
    }
    table
};

/// αⁱ for α = 2.
fn alpha_pow(i: usize) -> u8 {
    ALPHA_POWERS[i % 31]
}

fn check_symbols(key_symbols: &[u8]) -> (u8, u8) {
    key_symbols
        .iter()
        .enumerate()
        .fold((0, 0), |(c1, c2), (i, &s)| {
            (c1 ^ s, c2 ^ gf_mul(alpha_pow(i), s))
        })
}

// -- base32 --------------------------------------------------------------------------------------

fn bytes_to_symbols(bytes: &[u8]) -> Vec<u8> {
    let mut symbols = Vec::with_capacity(bytes.len() * 8 / 5 + 1);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            symbols.push(((buffer >> bits) & 0x1F) as u8);
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        symbols.push(((buffer << (5 - bits)) & 0x1F) as u8);
    }
    symbols
}

fn symbols_to_key(symbols: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(32);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &s in symbols {
        buffer = (buffer << 5) | u32::from(s);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    // 260 bits carried 256: the 4 leftover bits must be zero.
    (bits == 4 && buffer == 0 && bytes.len() == 32).then_some(bytes)
}

fn symbol_char(s: u8) -> char {
    ALPHABET[usize::from(s)] as char
}

fn char_symbol(c: char) -> Option<u8> {
    let c = match c {
        '0' => 'O',
        '1' => 'I',
        '8' => 'B',
        c => c,
    };
    ALPHABET
        .iter()
        .position(|&a| a as char == c)
        .map(|p| p as u8)
}

// -- code ----------------------------------------------------------------------------------------

/// The kit code for `key`: `TKS1-XXXXX-…-XXXX`.
pub fn encode(key: &SyncKey) -> String {
    let mut symbols = bytes_to_symbols(key.as_exported_bytes());
    let (c1, c2) = check_symbols(&symbols);
    symbols.extend([c1, c2]);
    let body: Vec<String> = symbols
        .chunks(GROUP)
        .map(|chunk| chunk.iter().map(|&s| symbol_char(s)).collect())
        .collect();
    format!("{PREFIX}{KIT_VERSION}-{}", body.join("-"))
}

/// Decode a typed code: case, spaces, dashes, and line breaks don't matter; `0`, `1`, and `8`
/// are read as `O`, `I`, and `B`.
pub fn decode(code: &str) -> Result<SyncKey, KitError> {
    let compact: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect();
    let Some(rest) = compact.strip_prefix(PREFIX) else {
        return Err(KitError::NotAKit);
    };
    let mut chars = rest.chars();
    match chars.next() {
        Some('1' | 'I') => {}
        Some(d) if d.is_ascii_digit() => return Err(KitError::NewerVersion),
        _ => return Err(KitError::NotAKit),
    }
    let mut symbols = Vec::with_capacity(CODE_SYMBOLS);
    for (i, c) in chars.enumerate() {
        match char_symbol(c) {
            Some(s) => symbols.push(s),
            None => {
                return Err(KitError::Typo {
                    group: Some(i / GROUP + 1),
                });
            }
        }
    }
    if symbols.len() != CODE_SYMBOLS {
        return Err(KitError::Typo { group: None });
    }
    let (key_symbols, check) = symbols.split_at(KEY_SYMBOLS);
    let (c1, c2) = check_symbols(key_symbols);
    if (c1, c2) != (check[0], check[1]) {
        return Err(KitError::Typo {
            group: typo_group(c1 ^ check[0], c2 ^ check[1]),
        });
    }
    let bytes = symbols_to_key(key_symbols).ok_or(KitError::Typo {
        group: Some((KEY_SYMBOLS - 1) / GROUP + 1),
    })?;
    SyncKey::from_exported_bytes(&bytes).map_err(|_| KitError::Typo { group: None })
}

/// The group a single substitution would be in, from the syndrome, when every position that
/// explains it is in the same group.
fn typo_group(d1: u8, d2: u8) -> Option<usize> {
    let positions: Vec<usize> = match (d1, d2) {
        (0, 0) => return None,
        (0, _) => vec![KEY_SYMBOLS + 1],
        (_, 0) => vec![KEY_SYMBOLS],
        (e, f) => (0..KEY_SYMBOLS)
            .filter(|&i| gf_mul(alpha_pow(i), e) == f)
            .collect(),
    };
    let groups: std::collections::BTreeSet<usize> =
        positions.iter().map(|p| p / GROUP + 1).collect();
    match groups.len() {
        1 => groups.first().copied(),
        _ => None,
    }
}

// -- document ------------------------------------------------------------------------------------

/// The kit as the reader sees it: the code, the library's short id, the date, and what it's for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitDocument {
    pub code: String,
    pub library_short_id: String,
    pub created_at: String,
    pub text: String,
    pub html: String,
}

/// The first 8 base32 characters of the library id, to tell kits apart.
pub fn library_short_id(library_id: &Uuid) -> String {
    bytes_to_symbols(library_id.as_bytes())
        .iter()
        .take(8)
        .map(|&s| symbol_char(s))
        .collect()
}

const PURPOSE: &str = "Use this code to turn on sync on a new device when the key isn't in \
your iCloud Keychain. toku has no copy of it and no server: without this code and without one \
of your devices, the synced copy can't be read. Anyone with this code and access to your \
iCloud data can read your library, so keep it offline and private.";

/// Render the kit for `key` and its library.
pub fn render(key: &SyncKey, library_id: &Uuid, created_at: DateTime<Utc>) -> KitDocument {
    let code = encode(key);
    let library = library_short_id(library_id);
    let date = created_at.format("%Y-%m-%d").to_string();
    let text = format!(
        "toku recovery kit\n\nLibrary {library} · created {date}\n\nRecovery code:\n{code}\n\n{PURPOSE}\n"
    );
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<title>toku recovery kit</title><style>body{{font-family:-apple-system,system-ui,sans-serif;\
max-width:40em;margin:2em auto;}}code{{font-size:1.4em;letter-spacing:0.05em;\
word-break:break-all;}}</style></head><body><h1>toku recovery kit</h1>\
<p>Library {library} · created {date}</p><h2>Recovery code</h2><p><code>{code}</code></p>\
<p>{PURPOSE}</p></body></html>"
    );
    KitDocument {
        code,
        library_short_id: library,
        created_at: date,
        text,
        html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_key() -> SyncKey {
        SyncKey::generate().unwrap()
    }

    #[test]
    fn round_trip() {
        for _ in 0..200 {
            let k = random_key();
            let code = encode(&k);
            assert!(code.starts_with("TKS1-"));
            assert_eq!(
                decode(&code).unwrap().as_exported_bytes(),
                k.as_exported_bytes()
            );
        }
    }

    #[test]
    fn layout_is_ten_groups_of_five_then_four() {
        let code = encode(&random_key());
        let groups: Vec<&str> = code.split('-').collect();
        assert_eq!(groups[0], "TKS1");
        assert_eq!(groups.len(), 12);
        assert!(groups[1..11].iter().all(|g| g.len() == 5));
        assert_eq!(groups[11].len(), 4);
    }

    /// Fixed once released: changing these breaks every kit already printed. The expected codes
    /// were computed by a separate implementation of `contracts/recovery-kit-format.md`.
    #[test]
    fn test_vectors_never_change() {
        let zero = SyncKey::from_exported_bytes(&[0u8; 32]).unwrap();
        assert_eq!(
            encode(&zero),
            "TKS1-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-AAAA"
        );
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = i as u8;
        }
        let counting = SyncKey::from_exported_bytes(&bytes).unwrap();
        assert_eq!(
            encode(&counting),
            "TKS1-AAAQE-AYEAU-DAOCA-JBIFQ-YDIOB-4IBCE-QTCQK-RMFYY-DENBW-HA5DY-PQJ7"
        );
        assert_eq!(
            decode(&encode(&counting)).unwrap().as_exported_bytes(),
            &bytes[..]
        );
    }

    fn body_positions(code: &str) -> Vec<usize> {
        code.char_indices()
            .filter(|&(i, c)| i >= 5 && c != '-')
            .map(|(i, _)| i)
            .collect()
    }

    /// The guarantee itself, on the 54 code symbols (key + check), for 1,000 random keys:
    /// every substitution and every swap of unequal neighbours breaks the checksum.
    #[test]
    fn check_symbols_catch_every_single_error_and_adjacent_swap() {
        let valid = |symbols: &[u8]| {
            let (c1, c2) = check_symbols(&symbols[..KEY_SYMBOLS]);
            (c1, c2) == (symbols[KEY_SYMBOLS], symbols[KEY_SYMBOLS + 1])
        };
        for _ in 0..1000 {
            let mut symbols = bytes_to_symbols(random_key().as_exported_bytes());
            let (c1, c2) = check_symbols(&symbols);
            symbols.extend([c1, c2]);
            assert!(valid(&symbols));
            for p in 0..CODE_SYMBOLS {
                for s in 0..32u8 {
                    if s == symbols[p] {
                        continue;
                    }
                    let mut changed = symbols.clone();
                    changed[p] = s;
                    assert!(!valid(&changed), "missed a substitution at {p}");
                }
                if p + 1 < CODE_SYMBOLS && symbols[p] != symbols[p + 1] {
                    let mut swapped = symbols.clone();
                    swapped.swap(p, p + 1);
                    assert!(!valid(&swapped), "missed a swap at {p}");
                }
            }
        }
    }

    /// The same through `decode` on typed codes (parsing, grouping, normalization).
    #[test]
    fn detects_every_single_error_and_adjacent_swap() {
        for _ in 0..50 {
            let code = encode(&random_key());
            let positions = body_positions(&code);
            let chars: Vec<char> = code.chars().collect();
            for &p in &positions {
                for &a in ALPHABET {
                    let a = a as char;
                    if a == chars[p] {
                        continue;
                    }
                    let mut changed = chars.clone();
                    changed[p] = a;
                    let changed: String = changed.into_iter().collect();
                    assert!(
                        matches!(decode(&changed), Err(KitError::Typo { .. })),
                        "missed {changed}"
                    );
                }
            }
            for pair in positions.windows(2) {
                let (i, j) = (pair[0], pair[1]);
                if chars[i] == chars[j] {
                    continue;
                }
                let mut swapped = chars.clone();
                swapped.swap(i, j);
                let swapped: String = swapped.into_iter().collect();
                assert!(
                    matches!(decode(&swapped), Err(KitError::Typo { .. })),
                    "missed swap {swapped}"
                );
            }
        }
    }

    #[test]
    fn lenient_input() {
        let k = random_key();
        let code = encode(&k);
        let messy = format!(" {} \n", code.to_lowercase().replace('-', " "));
        assert_eq!(
            decode(&messy).unwrap().as_exported_bytes(),
            k.as_exported_bytes()
        );
        let compact = code.replace('-', "");
        assert_eq!(
            decode(&compact).unwrap().as_exported_bytes(),
            k.as_exported_bytes()
        );
        // 0/1/8 read as O/I/B.
        let lookalikes = code[5..]
            .replace('O', "0")
            .replace('I', "1")
            .replace('B', "8");
        assert_eq!(
            decode(&format!("TKS1-{lookalikes}"))
                .unwrap()
                .as_exported_bytes(),
            k.as_exported_bytes()
        );
    }

    #[test]
    fn versions_and_foreign_input() {
        let code = encode(&random_key());
        assert_eq!(
            decode(&code.replacen("TKS1", "TKS2", 1)).err(),
            Some(KitError::NewerVersion)
        );
        assert_eq!(decode("TK-ABCDEF").err(), Some(KitError::NotAKit));
        assert_eq!(decode("hello").err(), Some(KitError::NotAKit));
        assert_eq!(decode("").err(), Some(KitError::NotAKit));
        assert_eq!(
            decode("TKS1-AAAAA").err(),
            Some(KitError::Typo { group: None })
        );
        assert_eq!(
            decode(&code.replacen("TKS1-", "TKS1-!", 1)).err(),
            Some(KitError::Typo { group: Some(1) })
        );
    }

    #[test]
    fn nonzero_tail_bits_are_a_typo() {
        // The last key symbol with its low (padding) bits set, and a matching checksum.
        let mut symbols = bytes_to_symbols(&[0u8; 32]);
        symbols[KEY_SYMBOLS - 1] = 1;
        let (c1, c2) = check_symbols(&symbols);
        symbols.extend([c1, c2]);
        let body: String = symbols.iter().map(|&s| symbol_char(s)).collect();
        assert!(matches!(
            decode(&format!("TKS1{body}")),
            Err(KitError::Typo { .. })
        ));
    }

    #[test]
    fn a_check_character_typo_names_the_last_group() {
        let code = encode(&random_key());
        let mut chars: Vec<char> = code.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
        let typo: String = chars.into_iter().collect();
        assert_eq!(
            decode(&typo).err(),
            Some(KitError::Typo { group: Some(11) })
        );
    }

    #[test]
    fn document_shows_code_library_and_date_only() {
        let k = random_key();
        let library = Uuid::from_bytes([0x5A; 16]);
        let date = DateTime::parse_from_rfc3339("2026-12-22T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let doc = render(&k, &library, date);
        assert_eq!(doc.code, encode(&k));
        assert_eq!(doc.library_short_id.len(), 8);
        assert_eq!(doc.created_at, "2026-12-22");
        for body in [&doc.text, &doc.html] {
            assert!(body.contains(&doc.code));
            assert!(body.contains(&doc.library_short_id));
            assert!(body.contains("2026-12-22"));
            assert!(!body.contains("http"), "no server URL");
            assert!(!body.contains('@'), "no account");
            assert!(!body.contains(&library.to_string()));
        }
    }
}
