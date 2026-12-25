//! Builds messages. Everything that reaches a header goes through [`line`] or
//! [`parse_address`], and the headers themselves are written by the mail library.

use std::str::FromStr;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::{Address, Message};

use crate::db::new_id;

const MAX_LINE: usize = 200;
const MAX_ADDRESS: usize = 254;
const MAX_FILE_NAME: usize = 100;

/// One line of text: no character that could end a header or start another.
pub fn line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .take(MAX_LINE)
        .collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One plain address, `someone@example.com`: no display name, no list, nothing quoted.
pub fn parse_address(raw: &str) -> Option<Address> {
    let raw = raw.trim();
    let plain = raw.len() <= MAX_ADDRESS
        && raw.bytes().all(|b| b.is_ascii_graphic() && !b"<>()[],;:\\\"".contains(&b))
        && raw.split_once('@').is_some_and(|(_, domain)| {
            domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
        });
    if !plain {
        return None;
    }
    Address::from_str(raw).ok()
}

/// A file name that is only ever a name.
pub fn file_name(title: &str, extension: &str) -> String {
    let kept: String = line(title)
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.,'()&".contains(c) { c } else { ' ' })
        .take(MAX_FILE_NAME)
        .collect();
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let kept = kept.trim_matches(['.', ' ']);
    let kept = if kept.is_empty() { "book" } else { kept };
    format!("{kept}.{extension}")
}

pub struct Sender {
    pub address: Address,
    pub name: String,
}

pub struct File {
    pub name: String,
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

pub fn build(from: &Sender, to: &str, subject: &str, text: &str, file: Option<File>) -> Option<Message> {
    let name = line(&from.name);
    let builder = Message::builder()
        .from(Mailbox::new((!name.is_empty()).then_some(name), from.address.clone()))
        .to(Mailbox::new(None, parse_address(to)?))
        .subject(line(subject))
        // Without it the library would name this computer.
        .message_id(Some(format!("<{}@{}>", new_id(), from.address.domain())));
    let body = SinglePart::plain(text.to_owned());
    match file {
        None => builder.singlepart(body).ok(),
        Some(file) => {
            let kind = ContentType::parse(file.content_type).ok()?;
            let attachment = Attachment::new(file.name).body(file.bytes, kind);
            builder.multipart(MultiPart::mixed().singlepart(body).singlepart(attachment)).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(to: &str, subject: &str, name: &str) -> Option<String> {
        let from = Sender { address: parse_address("books@example.com")?, name: name.into() };
        let message = build(&from, to, subject, "Hello.\r\n.\r\nMore.", None)?;
        Some(String::from_utf8_lossy(&message.formatted()).into_owned())
    }

    #[test]
    fn nothing_typed_can_add_a_header_or_a_recipient() {
        let text =
            built("ada@example.com", "Hi\r\nBcc: eve@example.com\u{2028}X: 1", "Me\r\nBcc: eve@example.com")
                .unwrap();
        let headers = text.split("\r\n\r\n").next().unwrap();
        assert!(!headers.lines().any(|l| l.starts_with("Bcc") || l.starts_with("X:")), "{headers}");
        for bad in [
            "",
            "ada",
            "ada@localhost",
            "ada@example.com\r\nBcc: eve@example.com",
            "ada@example.com, eve@example.com",
            "Ada <ada@example.com>",
            "\"a b\"@example.com",
            "ada@[127.0.0.1]",
            "ada@.example.com",
            "a@b@example.com",
            "ädä@example.com",
        ] {
            assert!(parse_address(bad).is_none(), "{bad:?}");
        }
        assert!(parse_address(" ada+books@example.co.uk ").is_some());
    }

    #[test]
    fn a_title_becomes_only_a_file_name() {
        assert_eq!(file_name("../..\\etc/passwd", "epub"), "etc passwd.epub");
        assert_eq!(file_name("A \"B\"\r\nC; d=e", "pdf"), "A B C d e.pdf");
        assert_eq!(file_name("...", "pdf"), "book.pdf");
        assert_eq!(file_name("Émile, ou (1762)", "epub"), "Émile, ou (1762).epub");
    }
}
