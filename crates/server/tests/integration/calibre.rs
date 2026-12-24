//! A Calibre library, laid out the way Calibre lays it out: `metadata.db` at the top and
//! `Author/Title (id)/` with the formats, `cover.jpg`, `metadata.opf` and extra files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::support::{Server, epub, png};

fn record(title: &str, extra: &str) -> String {
    format!(
        r#"<?xml version='1.0' encoding='utf-8'?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="uuid_id" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier opf:scheme="calibre" id="calibre_id">2041</dc:identifier>
    <dc:identifier opf:scheme="uuid" id="uuid_id">0f9a7c2e-1b3d-4e5f-8a9b-0c1d2e3f4a5b</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:creator opf:file-as="Austen, Jane" opf:role="aut">Jane Austen</dc:creator>
    <dc:contributor opf:file-as="calibre" opf:role="bkp">calibre (7.0.0) [https://calibre-ebook.com]</dc:contributor>
    <dc:date>0101-01-01T00:00:00+00:00</dc:date>
    <dc:publisher>John Murray</dc:publisher>
    <dc:identifier opf:scheme="ISBN">9780141439587</dc:identifier>
    <dc:identifier opf:scheme="AMAZON">B000FC11GW</dc:identifier>
    <dc:language>eng</dc:language>
    <dc:subject>Romance</dc:subject>
    <dc:subject>Classics</dc:subject>
    {extra}
    <meta name="calibre:series" content="Penguin Classics"/>
    <meta name="calibre:series_index" content="4.0"/>
    <meta name="calibre:title_sort" content="{title}"/>
  </metadata>
  <guide><reference type="cover" title="Cover" href="cover.jpg"/></guide>
</package>"#
    )
}

const DESCRIPTION: &str =
    "<dc:description>&lt;div&gt;&lt;p&gt;Handsome, clever, and rich.&lt;/p&gt;&lt;/div&gt;</dc:description>";
/// The number at the end would pass for a year in an ordinary library.
const BOOK: &str = "calibre/Jane Austen/Emma (2041)";

fn library(server: &Server) -> PathBuf {
    let folder = server.media(BOOK);
    epub(&folder.join("Emma - Jane Austen.epub"), "emma (converted)", "AUSTEN");
    std::fs::write(folder.join("Emma - Jane Austen.pdf"), b"%PDF-1.4 emma").unwrap();
    // Recognised by its content, as any cover is.
    std::fs::write(folder.join("cover.jpg"), png(500, 800)).unwrap();
    std::fs::write(folder.join("metadata.opf"), record("Emma", DESCRIPTION)).unwrap();
    std::fs::create_dir_all(folder.join("data")).unwrap();
    std::fs::write(folder.join("data/notes.pdf"), b"%PDF-1.4 notes").unwrap();
    let bin = server.media("calibre/.caltrash/b/7");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("Deleted.pdf"), b"%PDF-1.4 deleted").unwrap();
    std::fs::write(server.media("calibre/metadata.db"), b"SQLite format 3\0").unwrap();
    std::fs::write(server.media("calibre/metadata_db_prefs_backup.json"), b"{}").unwrap();
    folder
}

/// Every file, with its size and when it last changed.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                folders.push(entry.path());
                // NTFS brings a folder's own time up to date whenever it likes.
                found.insert(entry.path(), (0, SystemTime::UNIX_EPOCH));
            } else {
                found.insert(entry.path(), (meta.len(), meta.modified().unwrap()));
            }
        }
    }
    found
}

fn named(values: &Value) -> Vec<&str> {
    values.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn takes_calibres_record_of_each_book() {
    let server = Server::new().await;
    let folder = library(&server);
    let before = snapshot(&server.media("calibre"));
    let id = server.library("Calibre", "calibre").await;

    let work = server.only_work().await;
    assert_eq!(work["title"], "Emma");
    assert_eq!(named(&work["authors"]), ["Jane Austen"]);
    assert_eq!(work["series"][0]["name"], "Penguin Classics");
    assert_eq!(work["series"][0]["sequence"], "4");
    assert_eq!(named(&work["genres"]), ["Classics", "Romance"]);
    assert_eq!(work["description"], "Handsome, clever, and rich.");
    assert_eq!(work["published_year"], Value::Null, "neither year 101 nor the folder's number");
    assert_eq!((work["cover"]["width"].as_i64(), work["cover"]["height"].as_i64()), (Some(500), Some(800)));
    let editions = work["editions"].as_array().unwrap();
    assert_eq!(editions.len(), 2, "one for each format, none for extra or deleted files");
    for edition in editions {
        assert_eq!(edition["publisher"], "John Murray");
        assert_eq!(edition["isbn"], "9780141439587");
        assert_eq!(edition["asin"], "B000FC11GW");
        assert_eq!(edition["language"], "eng");
    }
    assert_eq!(snapshot(&server.media("calibre")), before, "nothing was written to the library");

    // A scan that finds nothing changed leaves the book alone.
    assert_eq!(server.scan(&id).await["progress"]["unchanged"], 1);

    // Calibre rewrites the record without touching the books.
    let work_id = work["id"].as_str().unwrap();
    server.patch(&format!("/works/{work_id}"), json!({ "genres": ["Mine"] })).await.ok();
    std::fs::write(folder.join("metadata.opf"), record("Emma, a Novel", "")).unwrap();
    std::fs::write(folder.join("cover.jpg"), png(600, 900)).unwrap();
    assert_eq!(server.scan(&id).await["progress"]["updated"], 1);
    let work = server.only_work().await;
    assert_eq!(work["title"], "Emma, a Novel");
    assert_eq!(work["description"], Value::Null, "removed in Calibre");
    assert_eq!(named(&work["genres"]), ["Mine"], "edited here, so Calibre no longer decides it");
    assert_eq!(work["cover"]["width"], 600);

    // Calibre renames folders when a title changes; the book stays the same one.
    std::fs::rename(&folder, server.media("calibre/Jane Austen/Emma, a Novel (2041)")).unwrap();
    server.scan(&id).await;
    let after = server.only_work().await;
    assert_eq!(after["id"], work_id);
    assert_eq!(after["editions"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_damaged_record_leaves_the_book_to_its_files() {
    let server = Server::new().await;
    let folder = library(&server);
    std::fs::write(folder.join("metadata.opf"), "<package><metadata><dc:title>x</oops>").unwrap();
    server.library("Calibre", "calibre").await;
    let work = server.only_work().await;
    assert_eq!(work["title"], "emma (converted)");
    assert_eq!(work["editions"].as_array().unwrap().len(), 2);
}
