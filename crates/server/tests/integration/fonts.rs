use std::io::Write;

use axum::body::Body;
use axum::http::{Method, Request};

use crate::support::{Reply, Server};

/// The smallest thing that counts as a TrueType font.
pub fn font() -> Vec<u8> {
    let mut head = vec![0; 54];
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    let mut maxp = vec![0; 6];
    maxp[5] = 1;
    let mut cmap = vec![0; 12];
    cmap[3] = 1;
    let tables: [(&[u8; 4], Vec<u8>); 7] = [
        (b"cmap", cmap),
        (b"glyf", vec![0; 4]),
        (b"head", head),
        (b"hhea", vec![0; 36]),
        (b"hmtx", vec![0; 4]),
        (b"loca", vec![0; 4]),
        (b"maxp", maxp),
    ];
    let mut out = 0x0001_0000u32.to_be_bytes().to_vec();
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut at = 12 + tables.len() * 16;
    let mut data = Vec::new();
    for (tag, table) in &tables {
        out.extend(*tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((table.len() as u32).to_be_bytes());
        data.extend(table);
        data.resize(data.len().next_multiple_of(4), 0);
        at = 12 + tables.len() * 16 + data.len();
    }
    out.extend(data);
    out
}

async fn upload(server: &Server, token: &str, name: &str, bytes: Vec<u8>) -> Reply {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/fonts?name={name}"))
        .header("content-type", "application/octet-stream");
    if !token.is_empty() {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    server.raw(request.body(Body::from(bytes)).unwrap()).await
}

#[tokio::test]
async fn fonts_are_each_persons_own_and_served_sealed() {
    let server = Server::new().await;
    let reader = server.user("reader", &[], false).await;
    let added = upload(&server, &reader, "%20My%20Font%20", font()).await.ok();
    assert_eq!(
        (&added["name"], &added["format"], added["size"].as_u64()),
        (&"My Font".into(), &"ttf".into(), Some(font().len() as u64))
    );
    let one = format!("/fonts/{}", added["id"].as_str().unwrap());

    let file = server.send(Method::GET, &format!("{one}/file"), &reader, None).await;
    assert_eq!((file.status.as_u16(), &file.bytes), (200, &font()));
    assert_eq!(file.headers["content-type"], "font/ttf");
    assert_eq!(
        file.headers["content-security-policy"],
        "sandbox; default-src 'none'; frame-ancestors 'none'"
    );
    assert_eq!(file.headers["content-disposition"], "attachment; filename=\"font.ttf\"");
    assert_eq!(file.headers["cache-control"], "no-store");

    // Nobody else's to list, read or remove, an administrator's included.
    assert_eq!(server.get("/fonts").await.ok(), serde_json::json!([]));
    server.get(&format!("{one}/file")).await.fails(404, "font_not_found");
    server.delete(&one).await.fails(404, "font_not_found");
    assert_eq!(server.send(Method::GET, &format!("{one}/file"), "", None).await.status, 401);
    assert_eq!(upload(&server, "", "Mine", font()).await.status, 401);

    assert_eq!(server.send(Method::DELETE, &one, &reader, None).await.status, 204);
    server.send(Method::GET, &format!("{one}/file"), &reader, None).await.fails(404, "font_not_found");
}

/// The same tables as [`font`], packed as WOFF2 packs them.
fn woff2() -> Vec<u8> {
    let plain = font();
    let number = |at: usize| u32::from_be_bytes(plain[at..at + 4].try_into().unwrap()) as usize;
    let mut directory = Vec::new();
    let mut tables = Vec::new();
    for record in plain[12..12 + 7 * 16].chunks(16) {
        let start = 12 + (record.as_ptr() as usize - plain[12..].as_ptr() as usize);
        let (offset, length) = (number(start + 8), number(start + 12));
        // 63: the tag follows. 3 as version says `glyf` and `loca` are as they were.
        let version = if matches!(&record[..4], b"glyf" | b"loca") { 0xc0 } else { 0 };
        directory.push(version | 63);
        directory.extend(&record[..4]);
        directory.push(length as u8);
        tables.extend(&plain[offset..offset + length]);
    }
    let mut stream = Vec::new();
    brotli::CompressorWriter::new(&mut stream, 4096, 9, 22).write_all(&tables).unwrap();
    let mut out = b"wOF2".to_vec();
    out.extend(0x0001_0000u32.to_be_bytes());
    out.extend(((48 + directory.len() + stream.len()) as u32).to_be_bytes());
    out.extend(7u16.to_be_bytes());
    out.extend([0; 6]);
    out.extend((stream.len() as u32).to_be_bytes());
    out.resize(48, 0);
    out.extend(directory);
    out.extend(stream);
    out
}

#[tokio::test]
async fn a_woff2_font_is_kept_and_served_as_one() {
    let server = Server::new().await;
    let token = server.admin.clone();
    let added = upload(&server, &token, "Small", woff2()).await.ok();
    assert_eq!(added["format"], "woff2");
    let file = server.get(&format!("/fonts/{}/file", added["id"].as_str().unwrap())).await;
    assert_eq!(file.headers["content-type"], "font/woff2");
    assert_eq!(file.bytes, woff2());
    let cut = woff2()[..woff2().len() - 4].to_vec();
    upload(&server, &token, "Cut", cut).await.fails(422, "not_a_font");
}

#[tokio::test]
async fn only_fonts_of_a_bounded_size_and_number_are_kept() {
    let server = Server::new().await;
    let token = server.admin.clone();
    for bytes in [b"<html><script>alert(1)</script>".to_vec(), Vec::new(), vec![0; 2 * 1024 * 1024]] {
        upload(&server, &token, "Bad", bytes).await.fails(422, "not_a_font");
    }
    upload(&server, &token, "Big", vec![0; 5 * 1024 * 1024 + 1]).await.fails(422, "font_too_large");
    for name in ["", "%20", "a%0Ab", &"a".repeat(81)] {
        upload(&server, &token, name, font()).await.fails(422, "invalid_font_name");
    }
    assert_eq!(server.get("/fonts").await.ok(), serde_json::json!([]));

    for n in 0..10 {
        upload(&server, &token, &format!("Font{n}"), font()).await.ok();
    }
    upload(&server, &token, "Eleventh", font()).await.fails(409, "too_many_fonts");
    // The limit is each account's.
    let other = server.user("other", &[], false).await;
    upload(&server, &other, "First", font()).await.ok();
}
