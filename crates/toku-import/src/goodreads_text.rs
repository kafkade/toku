//! Goodreads export values that need more than trimming: date-only fields and the HTML-ish
//! review text (`specs/001-lossless-goodreads-import`, research R7 and R8; ADR-018).

use chrono::{DateTime, NaiveDate, Utc};

/// Parse a Goodreads date (`YYYY/MM/DD`) as 12:00 UTC on that day (ADR-018). `None` for any
/// other shape, an impossible date, or a day after `today` (a date in the future).
pub(crate) fn parse_goodreads_date(value: &str, today: NaiveDate) -> Option<DateTime<Utc>> {
    let value = value.trim();
    let b = value.as_bytes();
    let shape_ok = b.len() == 10
        && b[4] == b'/'
        && b[7] == b'/'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape_ok {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(
        value[0..4].parse().ok()?,
        value[5..7].parse().ok()?,
        value[8..10].parse().ok()?,
    )?;
    if date > today {
        return None;
    }
    Some(date.and_hms_opt(12, 0, 0)?.and_utc())
}

/// Plain text from a Goodreads review: `<br>` variants become line breaks, other tags are
/// removed, entities are decoded, runs of blank lines collapse to one, and the result is
/// trimmed. `None` when nothing is left.
pub(crate) fn review_to_text(html: &str) -> Option<String> {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find(['<', '&']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with('<') {
            match tag_len(rest) {
                Some(len) => {
                    if is_line_break(&rest[..len]) {
                        out.push('\n');
                    }
                    rest = &rest[len..];
                }
                None => {
                    out.push('<');
                    rest = &rest[1..];
                }
            }
        } else {
            match decode_entity(rest) {
                Some((ch, len)) => {
                    out.push(ch);
                    rest = &rest[len..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    out.push_str(rest);

    let mut text = String::with_capacity(out.len());
    let mut blank_run = 0;
    for line in out.replace('\u{a0}', " ").lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        text.push_str(line);
        text.push('\n');
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Length of a tag at the start of `s` (`<` then a letter, `/`, or `!`, up to `>`).
fn tag_len(s: &str) -> Option<usize> {
    let next = s[1..].chars().next()?;
    if !(next.is_ascii_alphabetic() || next == '/' || next == '!') {
        return None;
    }
    s.find('>').map(|end| end + 1)
}

fn is_line_break(tag: &str) -> bool {
    let name: String = tag[1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    name.eq_ignore_ascii_case("br")
}

/// The character an entity at the start of `s` stands for, and the entity's length.
fn decode_entity(s: &str) -> Option<(char, usize)> {
    let end = s[1..].find(';')? + 1;
    if end > 12 {
        return None;
    }
    let name = &s[1..end];
    let ch = if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        char::from_u32(code)?
    } else {
        named_entity(name)?
    };
    Some((ch, end + 1))
}

/// HTML 4 Latin-1 entities (U+00A0 to U+00FF, in order) plus the common punctuation ones.
fn named_entity(name: &str) -> Option<char> {
    const LATIN1: [&str; 96] = [
        "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
        "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
        "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
        "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave",
        "Eacute", "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve",
        "Oacute", "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc",
        "Uuml", "Yacute", "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring",
        "aelig", "ccedil", "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc",
        "iuml", "eth", "ntilde", "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash",
        "ugrave", "uacute", "ucirc", "uuml", "yacute", "thorn", "yuml",
    ];
    if let Some(i) = LATIN1.iter().position(|n| *n == name) {
        return char::from_u32(0xA0 + i as u32);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "euro" => '€',
        "trade" => '™',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn goodreads_date_is_noon_utc_and_rejects_other_shapes() {
        let today = day(2026, 12, 14);
        assert_eq!(
            parse_goodreads_date("2024/03/15", today)
                .unwrap()
                .to_rfc3339(),
            "2024-03-15T12:00:00+00:00"
        );
        assert_eq!(
            parse_goodreads_date(" 2026/12/14 ", today).map(|d| d.date_naive()),
            Some(today),
            "today is not in the future, whatever the time of day"
        );
        for bad in [
            "2024-03-15",
            "2024/3/15",
            "2024/03",
            "2024",
            "15/03/2024",
            "2023/02/29",
            "2024/13/01",
            "2026/12/15",
            "",
            "２０２４/03/15",
        ] {
            assert_eq!(parse_goodreads_date(bad, today), None, "{bad:?}");
        }
    }

    #[test]
    fn review_html_becomes_plain_text() {
        assert_eq!(
            review_to_text("Line one<br/>Line two<br>Line three<BR />Four").as_deref(),
            Some("Line one\nLine two\nLine three\nFour")
        );
        assert_eq!(
            review_to_text(
                "G&ouml;del&#39;s proof.<br/><br/><br/><br/>Short &amp; <b>clear</b> &#x263A;"
            )
            .as_deref(),
            Some("Gödel's proof.\n\nShort & clear ☺")
        );
        assert_eq!(
            review_to_text("a < b &unknown; & c &lt;i&gt;").as_deref(),
            Some("a < b &unknown; & c <i>")
        );
        assert_eq!(
            review_to_text("&ldquo;pure joy&rdquo;&nbsp;&mdash; yes").as_deref(),
            Some("“pure joy” — yes")
        );
        assert_eq!(review_to_text("<br/><br />  <p></p>"), None);
        assert_eq!(review_to_text("   "), None);
    }
}
