//! What is learned about mail that did not arrive, and the addresses nothing more is sent to.
//! See ADR 0041.
//!
//! There are two ways to learn it: the mail server refuses the recipient while being given the
//! message, or a delivery report (RFC 3464) arrives in the bounce mailbox. A report is only
//! believed if it names a message this server sent, to the address it was sent to, so that
//! nobody can stop someone's mail by writing a report.

use mail_parser::{Message, MessageParser, MimeHeaders, PartType};
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use super::message;
use super::smtp::Failure;
use crate::db::{self, Db, now_ms};
use crate::error::Result;

/// How long the name of a sent message is kept, and so how late a report may come.
const REMEMBERED_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_DETAIL: usize = 300;

/// An address that mail did not reach.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct Bounce {
    pub address: String,
    /// `refused` by the mail server when given the message, or a delivery `report` that came
    /// back later.
    pub source: String,
    /// The delivery status code, such as `5.1.1`, where one was given.
    pub code: Option<String>,
    /// What was said about it. Only administrators are shown this.
    pub detail: String,
    /// Whether nothing more is sent to the address until this is cleared.
    pub blocked: bool,
    pub first_at: i64,
    pub last_at: i64,
    pub times: i64,
}

const SELECT: &str = "SELECT address, source, code, detail, blocked, first_at, last_at, times
                      FROM email_bounces";

fn key(address: &str) -> String {
    address.trim().to_ascii_lowercase()
}

pub async fn all(db: &Db) -> Result<Vec<Bounce>> {
    Ok(db::query_as(sqlx::AssertSqlSafe(format!("{SELECT} ORDER BY last_at DESC, address LIMIT 500")))
        .fetch_all(&db.read)
        .await?)
}

pub async fn of(db: &Db, address: &str) -> Result<Option<Bounce>> {
    Ok(db::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE address = ?")))
        .bind(key(address))
        .fetch_optional(&db.read)
        .await?)
}

pub async fn blocked(db: &Db, address: &str) -> Result<bool> {
    Ok(of(db, address).await?.is_some_and(|bounce| bounce.blocked))
}

/// Forgets what is known about an address, so that mail is sent to it again.
pub async fn clear(db: &Db, address: &str) -> Result<bool> {
    let gone = db::query("DELETE FROM email_bounces WHERE address = ?")
        .bind(key(address))
        .execute(&db.write)
        .await?;
    Ok(gone.rows_affected() > 0)
}

/// Notes that mail to an address failed for good. Once blocked it stays blocked.
async fn note(
    db: &Db,
    address: &str,
    source: &str,
    code: Option<&str>,
    detail: &str,
    blocked: bool,
) -> Result<()> {
    let now = now_ms();
    let detail: String = message::line(detail).chars().take(MAX_DETAIL).collect();
    db::query(
        "INSERT INTO email_bounces (address, source, code, detail, blocked, first_at, last_at, times)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 1)
         ON CONFLICT (address) DO UPDATE SET source = ?2, code = ?3, detail = ?4, last_at = ?6,
             blocked = email_bounces.blocked OR ?5,
             times = email_bounces.times + 1",
    )
    .bind(key(address))
    .bind(source)
    .bind(code)
    .bind(detail)
    .bind(blocked)
    .bind(now)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// The first permanent delivery status (RFC 3463) in a text, such as `5.1.1`.
fn status(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).map(|word| word.trim_matches('.')).find(|word| {
        let mut parts = word.split('.');
        parts.next() == Some("5")
            && parts.clone().count() == 2
            && parts.all(|part| (1..=3).contains(&part.len()))
    })
}

/// Whether a status says that the address itself can't take mail: it does not exist, its
/// domain does not, or the mailbox is shut. A refusal for spam, size or a rule says nothing
/// about the next message.
fn address_is_gone(status: &str) -> bool {
    matches!(status, "5.1.1" | "5.1.2" | "5.1.3" | "5.1.6" | "5.1.10" | "5.2.1" | "5.4.4")
}

/// Takes note if the mail server refused this recipient for good. Other refusals are about
/// the message or the server, not the address.
pub async fn refused(db: &Db, address: &str, failure: &Failure) -> Result<()> {
    let Failure::Refused { permanent: true, code, reply } = failure else { return Ok(()) };
    let found = status(reply);
    let gone = found.is_some_and(address_is_gone);
    // Without a status, only the replies that are about a mailbox are worth showing.
    let shown = gone || (found.is_none() && matches!(code.as_deref(), Some("550" | "551" | "553")));
    if shown {
        note(db, address, "refused", found, reply, gone).await?;
    }
    Ok(())
}

/// Remembers a message the mail server took, so that a report about it can be told from an
/// invented one. `send_id` is the book it carried, if it carried one.
pub async fn sent(db: &Db, message: &lettre::Message, to: &str, send_id: Option<&str>) -> Result<()> {
    let Some(id) = message.headers().get_raw("Message-ID") else { return Ok(()) };
    let now = now_ms();
    db::query("DELETE FROM email_sent WHERE sent_at < ?")
        .bind(now - REMEMBERED_MS)
        .execute(&db.write)
        .await?;
    db::query(
        "INSERT INTO email_sent (message_id, address, send_id, sent_at) VALUES (?, ?, ?, ?)
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(bare(id))
    .bind(key(to))
    .bind(send_id)
    .bind(now)
    .execute(&db.write)
    .await?;
    Ok(())
}

fn bare(message_id: &str) -> &str {
    message_id.trim().trim_start_matches('<').trim_end_matches('>')
}

/// One recipient of a delivery report.
#[derive(Debug, Default, PartialEq)]
struct Recipient {
    addresses: Vec<String>,
    failed: bool,
    status: String,
    diagnostic: String,
}

#[derive(Debug, Default)]
struct Report {
    recipients: Vec<Recipient>,
    /// Of the message that the report is about.
    message_id: Option<String>,
}

/// The `Name: value` lines of one block, with folded lines joined.
fn fields(block: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for line in block.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(last) = found.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            found.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    found
}

fn recipients(body: &str) -> Vec<Recipient> {
    // Blocks are separated by empty lines. The first is about the message and names nobody.
    body.replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|block| {
            let mut recipient = Recipient::default();
            for (name, value) in fields(block) {
                match name.as_str() {
                    // Written as `rfc822; someone@example.com`.
                    "final-recipient" | "original-recipient" => {
                        let address = value.split_once(';').map_or(value.as_str(), |(_, a)| a);
                        recipient.addresses.push(key(bare(address)));
                    }
                    "action" => recipient.failed = value.eq_ignore_ascii_case("failed"),
                    "status" => recipient.status = value.split_whitespace().next().unwrap_or("").to_owned(),
                    "diagnostic-code" => recipient.diagnostic = value,
                    _ => {}
                }
            }
            (!recipient.addresses.is_empty()).then_some(recipient)
        })
        .collect()
}

fn gather(mail: &Message<'_>, report: &mut Report) {
    for part in &mail.parts {
        let kind = part
            .content_type()
            .map(|kind| format!("{}/{}", kind.ctype(), kind.subtype().unwrap_or("")).to_ascii_lowercase());
        match (kind.as_deref(), &part.body) {
            (Some("message/delivery-status" | "message/global-delivery-status"), _) => {
                report.recipients.extend(recipients(&String::from_utf8_lossy(part.contents())));
            }
            (Some("text/rfc822-headers" | "message/global-headers"), _) => {
                let text = String::from_utf8_lossy(part.contents());
                let id = fields(&text).into_iter().find(|(name, _)| name == "message-id");
                report.message_id = report.message_id.take().or(id.map(|(_, v)| bare(&v).to_owned()));
            }
            (_, PartType::Message(original)) => {
                let id = original.message_id().map(|id| bare(id).to_owned());
                report.message_id = report.message_id.take().or(id);
            }
            _ => {}
        }
    }
}

fn read_report(raw: &[u8]) -> Option<Report> {
    let mail = MessageParser::default().parse(raw)?;
    let mut report = Report::default();
    gather(&mail, &mut report);
    (!report.recipients.is_empty()).then_some(report)
}

/// Reads one message of the bounce mailbox and notes what it says, if it is a report of a
/// failure about something this server sent. Whether it was.
pub async fn take(db: &Db, raw: &[u8]) -> Result<bool> {
    let Some(report) = read_report(raw) else { return Ok(false) };
    let Some(message_id) = report.message_id else { return Ok(false) };
    let found: Option<(String, Option<String>)> =
        db::query_as("SELECT address, send_id FROM email_sent WHERE message_id = ?")
            .bind(&message_id)
            .fetch_optional(&db.read)
            .await?;
    let Some((address, send_id)) = found else { return Ok(false) };
    let Some(recipient) = report.recipients.iter().find(|r| r.failed && r.addresses.contains(&address))
    else {
        return Ok(false);
    };
    let code = status(&recipient.status);
    let detail = if recipient.diagnostic.is_empty() { &recipient.status } else { &recipient.diagnostic };
    note(db, &address, "report", code, detail, code.is_some_and(address_is_gone)).await?;
    if let Some(send_id) = send_id {
        let why = match code {
            Some(code) => format!("It came back as undelivered ({code})."),
            None => "It came back as undelivered.".to_owned(),
        };
        db::query("UPDATE ereader_sends SET state = 'failed', error = ? WHERE id = ?")
            .bind(why)
            .bind(send_id)
            .execute(&db.write)
            .await?;
    }
    // One report for each message: reading it again changes nothing.
    db::query("DELETE FROM email_sent WHERE message_id = ?").bind(&message_id).execute(&db.write).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_status_about_the_address_blocks_it() {
        for (text, found, gone) in [
            ("550 5.1.1 <a@b.com>: user unknown", Some("5.1.1"), true),
            ("permanent error (550): 5.2.1 mailbox disabled.", Some("5.2.1"), true),
            ("554 5.7.1 relay access denied", Some("5.7.1"), false),
            ("552 5.3.4 message too big", Some("5.3.4"), false),
            ("550 5.1.8 bad sender address", Some("5.1.8"), false),
            ("550 no such user", None, false),
            ("refused by 192.5.1.1", None, false),
            ("451 4.2.2 mailbox full", None, false),
        ] {
            assert_eq!(status(text), found, "{text}");
            assert_eq!(status(text).is_some_and(address_is_gone), gone, "{text}");
        }
    }

    /// As Postfix writes one, with the original's headers.
    fn report(extra: &str) -> String {
        format!(
            "From: MAILER-DAEMON@mx.example.com\r\nSubject: Undelivered\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/report; report-type=delivery-status; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nIt failed.\r\n\
             --b\r\nContent-Type: message/delivery-status\r\n\r\n\
             Reporting-MTA: dns; mx.example.com\r\n\r\n\
             Final-Recipient: rfc822; Ada@Example.com\r\nAction: failed\r\nStatus: 5.1.1\r\n\
             Diagnostic-Code: smtp; 550 5.1.1 <ada@example.com>:\r\n user unknown\r\n\r\n\
             --b\r\n{extra}\r\n--b--\r\n"
        )
    }

    #[test]
    fn a_report_names_who_failed_and_which_message() {
        for original in [
            "Content-Type: text/rfc822-headers\r\n\r\nSubject: Hi\r\nMessage-ID: <abc@example.com>\r\n",
            "Content-Type: message/rfc822\r\n\r\nSubject: Hi\r\nMessage-Id: <abc@example.com>\r\n\r\nText\r\n",
        ] {
            let found = read_report(report(original).as_bytes()).expect("a report");
            assert_eq!(found.message_id.as_deref(), Some("abc@example.com"), "{original}");
            assert_eq!(found.recipients.len(), 1);
            let recipient = &found.recipients[0];
            assert_eq!(recipient.addresses, ["ada@example.com"]);
            assert!(recipient.failed);
            assert_eq!(recipient.status, "5.1.1");
            assert!(recipient.diagnostic.ends_with("user unknown"), "{}", recipient.diagnostic);
        }
        assert!(read_report(b"Subject: Hello\r\n\r\nFinal-Recipient: rfc822; a@b.com\r\n").is_none());
    }
}
