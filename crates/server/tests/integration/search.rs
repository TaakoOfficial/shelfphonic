use std::time::{Duration, Instant};

use axum::http::Method;
use serde_json::{Value, json};
use shelfphonic_server::db::{self, QueryBuilder};

use super::support::{Server, audio, epub};

async fn find(server: &Server, query: &str) -> Value {
    server.get(&format!("/works?q={query}")).await.ok()
}

fn titles(page: &Value) -> Vec<&str> {
    page["items"].as_array().unwrap().iter().map(|w| w["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_misspelled_title_or_author_still_finds_the_book() {
    let server = Server::new().await;
    epub(&server.media("lib/a/hobbit.epub"), "The Hobbit", "J. R. R. Tolkien");
    epub(&server.media("lib/b/emma.epub"), "Emma", "Jane Austen");
    audio(&server.media("lib/Brandon Sanderson/Elantris/1.mp3"), 1, &[]);
    let library = server.library("Books", "lib").await;

    for (typed, title) in [
        ("tolkein", "The Hobbit"),
        ("hobit", "The Hobbit"),
        ("the+hobbitt", "The Hobbit"),
        ("sandreson+elantirs", "Elantris"),
        ("Austin", "Emma"),
    ] {
        let page = find(&server, typed).await;
        assert_eq!(titles(&page), [title], "{typed}");
        assert_eq!((&page["total"], &page["close_matches"]), (&json!(1), &json!(true)), "{typed}");
    }
    // As typed, or the start of a word: nothing is added.
    for typed in ["hobbit", "tolk", "emma+aus"] {
        let page = find(&server, typed).await;
        assert_eq!((&page["total"], &page["close_matches"]), (&json!(1), &json!(false)), "{typed}");
    }
    // Too short to guess at, too far from anything, and numbers.
    for typed in ["emm+xq", "elephantine", "9780306406158", "%22*()"] {
        assert_eq!(find(&server, typed).await["total"], 0, "{typed}");
    }

    // Corrections never reach into libraries the viewer may not see.
    let outsider = server.user("outsider", &[], false).await;
    let page = server.send(Method::GET, "/works?q=tolkein", &outsider, None).await.ok();
    assert_eq!(page["total"], 0);

    // Apps search the same way.
    let path = format!("/api/libraries/{library}/search?q=hobit");
    let found = server.app(Method::GET, &path, &server.admin, None).await.ok();
    assert_eq!(found["book"][0]["libraryItem"]["media"]["metadata"]["title"], "The Hobbit");
}

#[tokio::test]
async fn exact_matches_come_before_close_ones() {
    let server = Server::new().await;
    for n in 0..11 {
        epub(&server.media(&format!("lib/{n}/b.epub")), &format!("Volume {n}"), "J. R. R. Tolkien");
    }
    // One book with its author typed wrongly must not hide all the others.
    epub(&server.media("lib/wrong/b.epub"), "Zebra", "J. R. R. Tolkein");
    server.library("Books", "lib").await;

    let page = find(&server, "tolkein").await;
    assert_eq!((&page["total"], &page["close_matches"]), (&json!(12), &json!(true)));
    assert_eq!(titles(&page)[0], "Zebra");

    // Spelled right, the common word stays as typed.
    let page = find(&server, "tolkien").await;
    assert_eq!((&page["total"], &page["close_matches"]), (&json!(11), &json!(false)));
}

#[tokio::test]
async fn hidden_books_cannot_crowd_out_a_correction() {
    let server = Server::new().await;
    epub(&server.media("mine/emma.epub"), "Emma", "Jane Austen");
    // More near neighbours of "austin", each commoner than "austen", than a search takes on.
    for (n, end) in ["a", "b", "c", "d", "f", "g", "h", "j", "k"].iter().enumerate() {
        for copy in 0..2 {
            let title = format!("Other {n} {copy}");
            epub(&server.media(&format!("theirs/{n}-{copy}.epub")), &title, &format!("Austi{end}"));
        }
    }
    let mine = server.library("Mine", "mine").await;
    server.library("Theirs", "theirs").await;
    let reader = server.user("reader", &[&mine], false).await;

    let page = server.send(Method::GET, "/works?q=austin", &reader, None).await.ok();
    assert_eq!(titles(&page), ["Emma"]);
}

/// A made-up word, the same for the same number.
fn word(mut n: u64) -> String {
    const PARTS: [&str; 20] = [
        "ka", "ri", "mo", "ten", "sal", "bru", "vi", "dor", "an", "el", "qui", "fa", "nor", "esh", "ly",
        "gu", "pra", "ost", "zen", "hal",
    ];
    let mut out = String::new();
    for _ in 0..4 {
        out.push_str(PARTS[(n % 20) as usize]);
        n /= 20;
    }
    out
}

/// Writes books straight into the database; scanning 100,000 files is not what is timed.
async fn fill(server: &Server, library: &str, books: u64) {
    let db = &server.inner.db.write;
    let location: String = db::query_scalar("SELECT id FROM storage_locations WHERE library_id = ?")
        .bind(library)
        .fetch_one(db)
        .await
        .unwrap();
    let mut tx = db.begin().await.unwrap();
    let ids: Vec<u64> = (0..books).collect();
    for batch in ids.chunks(500) {
        // Titles of three words out of 40,000; 5,000 authors.
        let title = |n: u64| {
            let pick = |salt: u64| word((n * salt) % 40_000);
            format!("{} {} {}", pick(7), pick(11_003), pick(23_017))
        };
        let author = |n: u64| format!("{} {}", word(40_000 + n % 5_000), word(90_000 + n % 5_000));

        let mut works = QueryBuilder::new(
            "INSERT INTO works (seq, id, library_id, title, sort_title, author_sort, created_at, updated_at) ",
        );
        works.push_values(batch, |mut row, &n| {
            row.push_bind(n as i64 + 1)
                .push_bind(format!("w{n}"))
                .push_bind(library)
                .push_bind(title(n))
                .push_bind(title(n))
                .push_bind(author(n))
                .push_bind(n as i64)
                .push_bind(n as i64);
        });
        works.build().execute(&mut *tx).await.unwrap();

        let mut editions = QueryBuilder::new(
            "INSERT INTO editions (id, work_id, location_id, root_path, kind, size, fingerprint, created_at, updated_at) ",
        );
        editions.push_values(batch, |mut row, &n| {
            row.push_bind(format!("e{n}"))
                .push_bind(format!("w{n}"))
                .push_bind(&location)
                .push_bind(format!("{n}"))
                .push_bind("audiobook")
                .push_bind(1_i64)
                .push_bind(format!("{n}"))
                .push_bind(0_i64)
                .push_bind(0_i64);
        });
        editions.build().execute(&mut *tx).await.unwrap();

        let isbn = |n: u64| format!("{}", 9_780_000_000_000_u64 + n);
        if server.inner.db.is_postgres() {
            // These words are plain letters and digits, which PostgreSQL splits as the server does.
            let mut index = QueryBuilder::new("INSERT INTO works_fts (rowid, doc) VALUES ");
            for (i, &n) in batch.iter().enumerate() {
                index.push(if i == 0 { "(" } else { ", (" }).push_bind(n as i64 + 1);
                for (text, weight) in [(title(n), "A"), (author(n), "B"), (isbn(n), "D")] {
                    index.push(if weight == "A" { ", " } else { " || " });
                    index.push("setweight(to_tsvector('simple', ").push_bind(text);
                    index.push(format!("), '{weight}')"));
                }
                index.push(")");
            }
            index.build().execute(&mut *tx).await.unwrap();
        } else {
            let mut index = QueryBuilder::new("INSERT INTO works_fts (rowid, title, people, series, other) ");
            index.push_values(batch, |mut row, &n| {
                row.push_bind(n as i64 + 1)
                    .push_bind(title(n))
                    .push_bind(author(n))
                    .push_bind("")
                    .push_bind(isbn(n));
            });
            index.build().execute(&mut *tx).await.unwrap();
        }
    }
    tx.commit().await.unwrap();
}

/// `cargo test --release -p shelfphonic-server --test integration -- --ignored search_at --nocapture`
#[tokio::test]
#[ignore = "takes a while; for measuring"]
async fn search_at_100000_books() {
    let server = Server::new().await;
    std::fs::create_dir_all(server.media("lib")).unwrap();
    let library = server.library("Books", "lib").await;
    fill(&server, &library, 100_000).await;

    let title = find(&server, "").await["items"][0]["title"].as_str().unwrap().to_owned();
    let words: Vec<&str> = title.split(' ').collect();
    // Drop a letter from the first word; swap two in the second.
    let dropped: String = words[0].chars().enumerate().filter(|(i, _)| *i != 2).map(|(_, c)| c).collect();
    let mut swapped: Vec<char> = words[1].chars().collect();
    swapped.swap(1, 2);
    let swapped: String = swapped.into_iter().collect();

    for (name, query) in [
        ("exact, one word", words[0].to_owned()),
        ("exact, two words", format!("{}+{}", words[0], words[1])),
        ("first letters", words[0].chars().take(4).collect()),
        ("one word misspelled", dropped.clone()),
        ("two words misspelled", format!("{dropped}+{swapped}")),
        ("nothing like it", "xylophonic".to_owned()),
    ] {
        let mut times = Vec::new();
        let mut total = Value::Null;
        for _ in 0..15 {
            let begun = Instant::now();
            total = find(&server, &query).await["total"].clone();
            times.push(begun.elapsed());
        }
        times.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        println!("{name}: median {:.0} ms, slowest {:.0} ms, {total} found", ms(times[7]), ms(times[14]));
        assert_eq!(total == 0, name == "nothing like it", "{query}");
    }
}
