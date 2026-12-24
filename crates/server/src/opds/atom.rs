//! Writes Atom documents. Everything that comes from a book or a person goes through
//! [`escape`], so no file's metadata can change the shape of a feed.

use std::fmt::Write;

use crate::db::now_ms;

pub const NAVIGATION: &str = "application/atom+xml;profile=opds-catalog;kind=navigation";
pub const ACQUISITION: &str = "application/atom+xml;profile=opds-catalog;kind=acquisition";
pub const SEARCH_DESCRIPTION: &str = "application/opensearchdescription+xml";

/// Makes text safe inside an element or a quoted attribute. Characters that XML 1.0 does
/// not allow at all are dropped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

/// `2026-01-31T12:00:00Z`, from milliseconds since 1970.
pub fn timestamp(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    let (days, time) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's civil_from_days, counting from 1 March so that leap days come last.
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", time / 3600, time / 60 % 60, time % 60)
}

/// Appends `<link>`. Every value is escaped here.
pub fn link(out: &mut String, rel: &str, href: &str, kind: &str) {
    let _ =
        writeln!(out, r#"  <link rel="{}" href="{}" type="{}"/>"#, escape(rel), escape(href), escape(kind));
}

/// Appends an element holding only text.
pub fn element(out: &mut String, name: &str, text: &str) {
    let _ = writeln!(out, "  <{name}>{}</{name}>", escape(text));
}

pub struct Feed {
    body: String,
}

impl Feed {
    /// `own` is the address of this feed and `kind` its media type.
    pub fn new(id: &str, title: &str, own: &str, kind: &str, updated: i64) -> Self {
        let mut body = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/terms/\" \
             xmlns:opds=\"http://opds-spec.org/2010/catalog\" \
             xmlns:opensearch=\"http://a9.com/-/spec/opensearch/1.1/\">\n",
        );
        element(&mut body, "id", id);
        element(&mut body, "title", title);
        element(&mut body, "updated", &timestamp(updated));
        body.push_str("  <author><name>Shelfphonic</name></author>\n");
        link(&mut body, "self", own, kind);
        link(&mut body, "start", "/opds", NAVIGATION);
        link(&mut body, "search", "/opds/search.xml", SEARCH_DESCRIPTION);
        Self { body }
    }

    pub fn body(&mut self) -> &mut String {
        &mut self.body
    }

    /// An entry that leads to another feed.
    pub fn navigation(&mut self, id: &str, title: &str, summary: &str, rel: &str, href: &str, kind: &str) {
        self.body.push_str("  <entry>\n");
        element(&mut self.body, "id", id);
        element(&mut self.body, "title", title);
        element(&mut self.body, "updated", &timestamp(now_ms()));
        let _ = writeln!(self.body, r#"  <content type="text">{}</content>"#, escape(summary));
        link(&mut self.body, rel, href, kind);
        self.body.push_str("  </entry>\n");
    }

    pub fn finish(mut self) -> String {
        self.body.push_str("</feed>\n");
        self.body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_cannot_break_a_feed() {
        assert_eq!(escape("a<b>&\"'\u{0}\u{1b}\n"), "a&lt;b&gt;&amp;&quot;&apos;\n");
    }

    #[test]
    fn dates() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(timestamp(1_798_761_599_999), "2026-12-31T23:59:59Z");
    }
}
