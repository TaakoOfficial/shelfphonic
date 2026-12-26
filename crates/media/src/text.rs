//! Small, forgiving parsers for human-entered metadata.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Collapses whitespace, drops control characters, and turns blank text into `None`.
pub fn clean(raw: &str) -> Option<String> {
    let text: String = raw
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then_some(text)
}

/// The most bytes of a name or title that is indexed. PostgreSQL refuses index entries
/// much larger than two of these, so what is sorted or matched by is kept within it.
pub const MAX_KEY: usize = 1_000;

/// `text` up to the last whole character within `bytes`.
pub fn cut(mut text: String, bytes: usize) -> String {
    if text.len() > bytes {
        let mut end = bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Splits a credit line. Commas are ambiguous ("Le Guin, Ursula K."), so they separate
/// people only when every piece looks like a full name, and not like "Ursula K.".
pub fn split_people(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split([';', '/', '\0']).flat_map(|p| p.split(" & ")) {
        let pieces: Vec<&str> = part.split(',').map(str::trim).collect();
        let full_names = pieces.len() > 1 && pieces.iter().all(|p| p.contains(' ') && !p.ends_with('.'));
        let names = if full_names { pieces } else { vec![part] };
        for name in names.into_iter().filter_map(clean) {
            if !out.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                out.push(name);
            }
        }
    }
    out
}

/// Lower case without accents, so "Émile" files under E.
pub fn fold(text: &str) -> String {
    text.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}

/// Accented letters as one character each, as they are usually written. Library catalogues
/// send them as a letter followed by its mark.
pub fn composed(text: &str) -> String {
    text.nfc().collect()
}

/// Sort key for a person: "Mary Shelley" -> "shelley, mary".
pub fn sort_name(name: &str) -> String {
    let key = match name.rsplit_once(' ') {
        Some((rest, last)) if !name.contains(',') => fold(&format!("{last}, {rest}")),
        _ => fold(name),
    };
    // Taking accents apart can make text several times as long.
    cut(key, MAX_KEY)
}

/// Sort key for a title. A leading English article moves to the end: "hobbit, the".
pub fn sort_title(title: &str) -> String {
    cut(title_key(title), MAX_KEY)
}

fn title_key(title: &str) -> String {
    for article in ["The ", "A ", "An "] {
        if let Some((head, rest)) = title.split_at_checked(article.len())
            && head.eq_ignore_ascii_case(article)
            && !rest.trim().is_empty()
        {
            return fold(&format!("{}, {}", rest.trim(), article.trim()));
        }
    }
    fold(title)
}

/// Case- and punctuation-insensitive form used to recognise the same name twice.
pub fn name_key(name: &str) -> String {
    let key: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    cut(if key.is_empty() { name.trim().to_owned() } else { key }, MAX_KEY)
}

/// The first plausible year in a date-like string.
pub fn year(raw: &str) -> Option<i32> {
    raw.split(|c: char| !c.is_ascii_digit())
        .filter(|run| run.len() == 4 || run.len() == 8)
        .filter_map(|run| run[..4].parse().ok())
        .find(|y| (1000..=2200).contains(y))
}

/// Accepts ISBN-10 or ISBN-13 with a valid check digit; returns bare digits.
pub fn isbn(raw: &str) -> Option<String> {
    let digits: String = raw
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, 'x' | 'X'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let value = |c: char| c.to_digit(10).or((c == 'X').then_some(10)).unwrap_or(0);
    let valid = match digits.len() {
        10 => {
            !digits[..9].contains('X')
                && digits.chars().zip((1..=10).rev()).map(|(c, w)| value(c) * w).sum::<u32>() % 11 == 0
        }
        13 => {
            !digits.contains('X')
                && (digits.starts_with("978") || digits.starts_with("979"))
                && digits.chars().zip([1, 3].into_iter().cycle()).map(|(c, w)| value(c) * w).sum::<u32>() % 10
                    == 0
        }
        _ => false,
    };
    valid.then_some(digits)
}

pub fn asin(raw: &str) -> Option<String> {
    let raw = raw.trim().to_ascii_uppercase();
    (raw.len() == 10 && raw.chars().all(|c| c.is_ascii_alphanumeric())).then_some(raw)
}

/// Reduces an HTML fragment to plain text with paragraph breaks. The result is still
/// escaped on display; this exists so descriptions read well.
pub fn html_to_text(html: &str) -> Option<String> {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        // A bare "<" (as in "3 < 4") is text, not a tag.
        if !after.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            out.push('<');
            rest = after;
            continue;
        }
        let Some(close) = after.find('>') else {
            rest = "";
            break;
        };
        let tag = after[..close].trim_start_matches('/').to_ascii_lowercase();
        let name: String = tag.chars().take_while(char::is_ascii_alphanumeric).collect();
        if matches!(name.as_str(), "p" | "br" | "div" | "li" | "h1" | "h2" | "h3") {
            out.push('\n');
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);

    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&mdash;", "\u{2014}")
        .replace("&ndash;", "\u{2013}")
        .replace("&hellip;", "\u{2026}")
        .replace("&rsquo;", "\u{2019}")
        .replace("&lsquo;", "\u{2018}")
        .replace("&ldquo;", "\u{201c}")
        .replace("&rdquo;", "\u{201d}")
        .replace("&amp;", "&");
    let paragraphs: Vec<String> = decoded.lines().filter_map(clean).collect();
    (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n"))
}

/// Compares strings the way people number things: "Track 2" before "Track 10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<Result<(usize, String), String>> {
        let mut out = Vec::new();
        let mut chars = s.chars().flat_map(char::to_lowercase).peekable();
        while let Some(&c) = chars.peek() {
            let digit = c.is_ascii_digit();
            let mut run = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() != digit {
                    break;
                }
                run.push(c);
                chars.next();
            }
            out.push(if digit {
                let trimmed = run.trim_start_matches('0').to_owned();
                // Length first, so numbers of any size compare without parsing.
                Ok((trimmed.len(), trimmed))
            } else {
                Err(run)
            });
        }
        out
    }
    chunks(a).cmp(&chunks(b)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people() {
        assert_eq!(split_people("Neil Gaiman & Terry Pratchett"), ["Neil Gaiman", "Terry Pratchett"]);
        assert_eq!(split_people("Neil Gaiman, Terry Pratchett"), ["Neil Gaiman", "Terry Pratchett"]);
        assert_eq!(split_people("Le Guin, Ursula"), ["Le Guin, Ursula"]);
        assert_eq!(split_people("Le Guin, Ursula K."), ["Le Guin, Ursula K."]);
        assert_eq!(split_people("A B; a b;  "), ["A B"]);
        assert_eq!(sort_name("Mary Shelley"), "shelley, mary");
        assert_eq!(sort_name("Homer"), "homer");
    }

    #[test]
    fn titles() {
        assert_eq!(sort_title("The Hobbit"), "hobbit, the");
        assert_eq!(sort_title("Theory"), "theory");
        assert_eq!(sort_title("Émile"), "emile");
        assert_eq!(name_key("J.R.R. Tolkien"), name_key("J. R. R. Tolkien"));
        assert_eq!(name_key("???"), "???");
    }

    #[test]
    fn identifiers() {
        assert_eq!(isbn("978-0-306-40615-7").as_deref(), Some("9780306406157"));
        assert_eq!(isbn("0-8044-2957-X").as_deref(), Some("080442957X"));
        assert_eq!(isbn("978-0-306-40615-8"), None);
        assert_eq!(asin("b002v0qk4c").as_deref(), Some("B002V0QK4C"));
        assert_eq!(year("2011-05-04"), Some(2011));
        assert_eq!(year("20110504"), Some(2011));
        assert_eq!(year("n/a"), None);
    }

    #[test]
    fn html() {
        let html = "<p>One &amp; <b>two</b></p><script>x</script><p>3 < 4</p>";
        assert_eq!(html_to_text(html).as_deref(), Some("One & two\n\nx\n\n3 < 4"));
        assert_eq!(html_to_text("<p> </p>"), None);
        assert_eq!(html_to_text("&amp;lt;b&amp;gt;").as_deref(), Some("&lt;b&gt;"));
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["Track 10", "track 2", "Track 1", "Track 02b"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["Track 1", "track 2", "Track 02b", "Track 10"]);
    }
}
