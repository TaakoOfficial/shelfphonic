//! Against a stand-in that answers with whatever a test wants it to.

use std::sync::Mutex;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

struct Asked {
    method: String,
    path: String,
    head: String,
    body: Vec<u8>,
}

impl Asked {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (found, value) = line.split_once(':')?;
            found.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

struct Answer {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Answer {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self { status, headers: String::new(), body: body.into() }
    }

    fn header(mut self, line: &str) -> Self {
        self.headers = format!("{}{line}\r\n", self.headers);
        self
    }

    fn redirect(to: &str) -> Self {
        Self::new(302, "").header(&format!("Location: {to}"))
    }
}

type Log = Arc<Mutex<Vec<String>>>;

/// Starts a server and returns its address and what it has been asked.
async fn serve(answer: impl Fn(&Asked) -> Answer + Send + Sync + 'static) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let log = Log::default();
    let (answer, seen) = (Arc::new(answer), log.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (answer, seen) = (answer.clone(), seen.clone());
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut piece = [0; 4096];
                let end = loop {
                    let read = socket.read(&mut piece).await.unwrap_or(0);
                    request.extend_from_slice(&piece[..read]);
                    let end = request.windows(4).position(|w| w == b"\r\n\r\n");
                    if read == 0 || end.is_some() {
                        break end;
                    }
                };
                let Some(end) = end else { return };
                let head = String::from_utf8_lossy(&request[..end]).into_owned();
                let mut first = head.split_whitespace();
                let method = first.next().unwrap_or_default().to_owned();
                let path = first.next().unwrap_or_default().to_owned();
                let mut asked = Asked { method, path, head, body: Vec::new() };
                let length: usize = asked.header("content-length").map_or(0, |v| v.parse().unwrap());
                while request.len() < end + 4 + length {
                    let read = socket.read(&mut piece).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&piece[..read]);
                }
                asked.body = request.split_off(end + 4);
                seen.lock().unwrap().push(format!("{} {}", asked.method, asked.path));
                let found = answer(&asked);
                let head = format!(
                    "HTTP/1.1 {} X\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    found.status,
                    found.headers,
                    found.body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&found.body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (address, log)
}

fn folder(href: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/>\
         </d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn file(href: &str, size: usize) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype/>\
         <d:getcontentlength>{size}</d:getcontentlength></d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn multistatus(entries: &[String]) -> Answer {
    let entries = entries.concat();
    Answer::new(207, format!("<d:multistatus xmlns:d=\"DAV:\">{entries}</d:multistatus>"))
}

fn lan() -> Outbound {
    Outbound::new(vec!["127.0.0.1/32".parse().unwrap()])
}

fn config(address: &str) -> WebDavConfig {
    WebDavConfig { address: address.to_owned(), username: "ann".into(), password: "very secret".into() }
}

fn storage(address: &str) -> WebDavStorage {
    WebDavStorage::new(&config(address), &lan()).unwrap()
}

fn key(name: &str) -> ObjectKey {
    ObjectKey::new(name).unwrap()
}

async fn listed(storage: &WebDavStorage) -> (Vec<String>, Vec<Option<String>>) {
    let mut entries = storage.list().await.unwrap();
    let (mut files, mut gaps) = (Vec::new(), Vec::new());
    while let Some(entry) = entries.next().await {
        match entry {
            ListEntry::Object(found) => files.push(found.key.to_string()),
            ListEntry::Unreadable { prefix, .. } => gaps.push(prefix),
        }
    }
    files.sort();
    (files, gaps)
}

async fn bytes(mut stream: ByteStream) -> std::io::Result<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(piece) = stream.next().await {
        all.extend_from_slice(&piece?);
    }
    Ok(all)
}

#[tokio::test]
async fn walks_the_folders_and_keeps_to_the_root() {
    let (address, log) = serve(|asked| match asked.path.as_str() {
        "/dav/" if asked.header("depth") == Some("0") => multistatus(&[folder("/dav/")]),
        "/dav/" => multistatus(&[
            folder("/dav/"),
            folder("/dav/Ann%20%26%20Co/"),
            folder("/dav/Shut/"),
            folder("/dav/.hidden/"),
            file("/dav/a.mp3", 3),
            file("/dav/a.mp3", 3),
        ]),
        "/dav/Ann%20&%20Co/" => multistatus(&[
            folder("/dav/Ann%20%26%20Co/"),
            file("/dav/Ann%20%26%20Co/100%25.mp3", 4),
            // None of these is inside the folder, and none may be asked for.
            file("/etc/passwd", 1),
            file("http://169.254.169.254/latest", 1),
            folder("/dav/"),
            file("/dav/Ann%20%26%20Co/..%2F..%2Fx", 1),
        ]),
        _ => Answer::new(403, ""),
    })
    .await;
    let storage = storage(&format!("{address}/dav"));
    let (files, gaps) = listed(&storage).await;
    assert_eq!(files, ["Ann & Co/100%.mp3", "a.mp3"]);
    assert_eq!(gaps.len(), 2, "{gaps:?}");
    assert!(gaps.contains(&Some("Ann & Co".into())) && gaps.contains(&Some("Shut".into())), "{gaps:?}");
    let asked = log.lock().unwrap().clone();
    assert!(asked.iter().all(|line| line.starts_with("PROPFIND /dav/")), "{asked:?}");
}

#[tokio::test]
async fn gives_up_on_a_server_that_keeps_failing_and_on_endless_trees() {
    let (address, log) = serve(|asked| {
        if asked.path == "/" && asked.header("depth") == Some("0") {
            return multistatus(&[folder("/")]);
        }
        if asked.path == "/" {
            let below: Vec<String> = (0..50).map(|n| folder(&format!("/{n}/"))).collect();
            return multistatus(&[&[folder("/")][..], &below].concat());
        }
        Answer::new(500, "secret details")
    })
    .await;
    let (files, gaps) = listed(&storage(&address)).await;
    assert!(files.is_empty());
    assert_eq!(gaps.last(), Some(&None));
    assert_eq!(gaps.len(), GIVE_UP_AFTER + 1);
    assert_eq!(log.lock().unwrap().len(), 2 + GIVE_UP_AFTER);

    // Every folder holds another, as a link back up would.
    let (address, _log) = serve(|asked| {
        let here = &asked.path;
        multistatus(&[folder(here), folder(&format!("{here}again/"))])
    })
    .await;
    let bounds = Bounds { depth: 5, ..BOUNDS };
    let endless = WebDavStorage::bounded(&config(&address), &lan(), bounds).unwrap();
    let (_, gaps) = listed(&endless).await;
    assert_eq!(gaps, [Some(["again"; 5].join("/"))]);
    let bounds = Bounds { folders: 3, ..BOUNDS };
    let many = WebDavStorage::bounded(&config(&address), &lan(), bounds).unwrap();
    assert_eq!(listed(&many).await.1, [None]);

    let (address, _log) = serve(|asked| {
        let inside: Vec<String> = (0..10).map(|n| file(&format!("/{n}.mp3"), 1)).collect();
        match asked.header("depth") {
            Some("0") => multistatus(&[folder("/")]),
            _ => multistatus(&[&[folder("/")][..], &inside].concat()),
        }
    })
    .await;
    let bounds = Bounds { files: 4, ..BOUNDS };
    let many = WebDavStorage::bounded(&config(&address), &lan(), bounds).unwrap();
    let (files, gaps) = listed(&many).await;
    assert_eq!((files.len(), gaps), (4, vec![None]));
}

#[tokio::test]
async fn hostile_folders_cannot_pile_up() {
    // Every folder is full of folders, or of files that can't be used.
    for inside in
        [folder as fn(&str) -> String, |href| format!("<d:response><d:href>{href}</d:href></d:response>")]
    {
        let (address, log) = serve(move |asked| {
            let here = asked.path.as_str();
            let below: Vec<String> = (0..2000).map(|n| inside(&format!("{here}{n}/"))).collect();
            multistatus(&[&[folder(here)][..], &below].concat())
        })
        .await;
        let bounds = Bounds { folders: 100, ..BOUNDS };
        let storage = WebDavStorage::bounded(&config(&address), &lan(), bounds).unwrap();
        let (files, gaps) = listed(&storage).await;
        assert!(files.is_empty());
        assert_eq!(gaps.last(), Some(&None));
        assert!(gaps.len() <= MOST_GAPS + 1, "{}", gaps.len());
        assert_eq!(log.lock().unwrap().len(), 2);
    }
}

#[tokio::test]
async fn takes_nothing_but_a_listing_for_a_listing() {
    for (answer, said) in [
        (Answer::new(200, "<html>Welcome</html>"), "doesn't answer as a WebDAV folder"),
        (Answer::new(207, "<html>Welcome</html>"), "isn't a complete WebDAV listing"),
        (multistatus(&[]), "other paths"),
        (multistatus(&[folder("/somewhere/else/")]), "other paths"),
        (multistatus(&[file("/dav/", 3)]), "is a file"),
        (Answer::new(401, ""), "refused the user name or password"),
        (Answer::new(404, ""), "no such folder"),
        (Answer::new(207, vec![b' '; LARGEST_ANSWER + 1]), "too large"),
        (Answer::new(503, "secret details"), "status 503"),
    ] {
        let answer = Mutex::new(Some(answer));
        let (address, _log) = serve(move |_| answer.lock().unwrap().take().unwrap()).await;
        let error = storage(&format!("{address}/dav")).health().await.unwrap_err().to_string();
        assert!(error.contains(said) && !error.contains("secret"), "{said}: {error}");
    }
}

#[tokio::test]
async fn reads_parts_also_from_a_server_that_only_sends_whole_files() {
    let (address, _log) = serve(|asked| match asked.path.as_str() {
        "/ranged" => Answer::new(206, "234").header("Content-Range: bytes 2-4/10"),
        "/shifted" => Answer::new(206, "012").header("Content-Range: bytes 0-2/10"),
        "/short" => Answer::new(206, "2").header("Content-Range: bytes 2-4/10"),
        "/zipped" => Answer::new(200, "x").header("Content-Encoding: gzip"),
        "/whole" => Answer::new(200, "0123456789"),
        _ => Answer::new(404, ""),
    })
    .await;
    let storage = storage(&address);
    let middle = Some(ByteRange { start: 2, end: 5 });
    let read = async |name: &str| bytes(storage.read(&key(name), middle).await.unwrap()).await;
    assert_eq!(read("ranged").await.unwrap(), b"234");
    assert!(storage.capabilities().range_reads);
    assert!(matches!(storage.read(&key("shifted"), middle).await, Err(StorageError::Unavailable(_))));
    assert!(matches!(storage.read(&key("zipped"), None).await, Err(StorageError::Unavailable(_))));
    assert!(read("short").await.is_err());
    assert_eq!(read("whole").await.unwrap(), b"234");
    assert!(!storage.capabilities().range_reads);
}

#[tokio::test]
async fn follows_downloads_elsewhere_without_the_password() {
    let (elsewhere, there) = serve(|asked| match asked.header("authorization") {
        Some(_) => Answer::new(500, "given the password"),
        None => Answer::new(200, "data"),
    })
    .await;
    let target = elsewhere.clone();
    let (address, log) = serve(move |asked| {
        assert!(asked.header("authorization").is_some_and(|v| v.starts_with("Basic ")));
        match asked.path.as_str() {
            "/away" => Answer::redirect(&format!("{target}/signed?token=1")),
            "/here" => Answer::redirect("/moved"),
            "/moved" => Answer::new(200, "data"),
            "/private" => Answer::redirect("http://10.0.0.1/x"),
            "/loop" => Answer::redirect("/loop"),
            "/dav/" => Answer::redirect(&format!("{target}/dav/")),
            _ => Answer::new(404, ""),
        }
    })
    .await;
    let storage = storage(&address);
    for name in ["away", "here"] {
        assert_eq!(bytes(storage.read(&key(name), None).await.unwrap()).await.unwrap(), b"data");
    }
    for name in ["private", "loop"] {
        let result = storage.read(&key(name), None).await.map(|_| ());
        assert!(matches!(result, Err(StorageError::Unavailable(_))), "{name}: {result:?}");
    }
    assert_eq!(there.lock().unwrap().len(), 1);

    // A listing is never fetched from somewhere else.
    let listing = WebDavStorage::new(&config(&format!("{address}/dav")), &lan()).unwrap();
    let error = listing.health().await.unwrap_err().to_string();
    assert!(error.contains("redirects to another address"), "{error}");
    assert_eq!(there.lock().unwrap().len(), 1, "{log:?}");
}

#[tokio::test]
async fn a_missing_file_is_told_from_a_missing_folder() {
    let (address, _log) = serve(|asked| match (asked.path.as_str(), asked.method.as_str()) {
        ("/dav/", _) => multistatus(&[folder("/dav/")]),
        ("/dav/a.mp3", "PROPFIND") => multistatus(&[file("/dav/a.mp3", 3)]),
        ("/dav/sub", "PROPFIND") => multistatus(&[folder("/dav/sub/")]),
        ("/dav/shut", _) => Answer::new(403, ""),
        _ => Answer::new(404, ""),
    })
    .await;
    let there = storage(&format!("{address}/dav"));
    assert_eq!(there.stat(&key("a.mp3")).await.unwrap().size, 3);
    for gone in ["gone.mp3", "sub"] {
        assert!(matches!(there.stat(&key(gone)).await, Err(StorageError::NotFound)), "{gone}");
    }
    assert!(matches!(there.stat(&key("shut")).await, Err(StorageError::Denied)));
    let unmounted = storage(&format!("{address}/elsewhere"));
    assert!(matches!(unmounted.stat(&key("a.mp3")).await, Err(StorageError::Unavailable(_))));
    assert!(matches!(unmounted.read(&key("a.mp3"), None).await, Err(StorageError::Unavailable(_))));
}

#[test]
fn refuses_addresses_that_would_give_the_password_away() {
    let strict = Outbound::default();
    let with = |address: &str| WebDavStorage::new(&config(address), &strict).map(|_| ());
    assert!(with("https://cloud.example.com/dav").is_ok());
    assert!(matches!(with("http://93.184.216.34/dav"), Err(WebDavError::Insecure)));
    assert!(with("http://169.254.169.254/").is_err());
    assert!(with("https://ann:pw@cloud.example.com/dav").is_err());
    assert!(with("https://cloud.example.com/dav?x=1").is_err());
    let mut anonymous = config("http://93.184.216.34/dav");
    anonymous.username.clear();
    anonymous.password.clear();
    assert!(WebDavStorage::new(&anonymous, &strict).is_ok());
    let mut colon = config("https://cloud.example.com/dav");
    colon.username = "a:b".into();
    assert!(matches!(WebDavStorage::new(&colon, &strict), Err(WebDavError::Invalid)));
    assert!(!format!("{:?}", config("https://x.example")).contains("very secret"));
}

/// A folder that takes writes, holding what it was sent. `short` makes it drop the end of
/// what it is given.
async fn writable(short: bool) -> (String, Log, Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>>) {
    let files: Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>> = Arc::default();
    let held = files.clone();
    let (address, log) = serve(move |asked| {
        if asked.header("authorization").is_none() {
            return Answer::new(401, "");
        }
        let mut files = held.lock().unwrap();
        let name = asked.path.trim_start_matches("/dav/").to_owned();
        match asked.method.as_str() {
            "PUT" => {
                let mut body = asked.body.clone();
                if short {
                    body.pop();
                }
                files.insert(name, body);
                Answer::new(201, "")
            }
            "MOVE" => {
                let to = asked.header("destination").unwrap().rsplit('/').next().unwrap().to_owned();
                match files.remove(&name) {
                    Some(body) => {
                        files.insert(to, body);
                        Answer::new(201, "")
                    }
                    None => Answer::new(404, ""),
                }
            }
            "DELETE" => Answer::new(if files.remove(&name).is_some() { 204 } else { 404 }, ""),
            _ if name.is_empty() => {
                let mut entries = vec![folder("/dav/"), folder("/dav/deeper/")];
                entries.extend(files.iter().map(|(n, b)| file(&format!("/dav/{n}"), b.len())));
                multistatus(&entries)
            }
            _ => match files.get(&name) {
                Some(body) => multistatus(&[file(&asked.path, body.len())]),
                None => Answer::new(404, ""),
            },
        }
    })
    .await;
    (format!("{address}/dav"), log, files)
}

#[tokio::test]
async fn a_file_is_sent_under_another_name_and_renamed_when_whole() {
    let (address, log, files) = writable(false).await;
    let storage = storage(&address);
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("copy");
    let bytes: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
    std::fs::write(&local, &bytes).unwrap();

    storage.upload("a.age", &local).await.unwrap();
    assert_eq!(files.lock().unwrap()["a.age"], bytes);
    assert_eq!(files.lock().unwrap().len(), 1);
    let asked = log.lock().unwrap().clone();
    assert_eq!(asked[..2], ["PUT /dav/a.age.part", "MOVE /dav/a.age.part"]);
    assert_eq!(storage.names().await.unwrap(), ["a.age"]);
    storage.remove("a.age").await.unwrap();
    // Gone already, which is what was wanted.
    storage.remove("a.age").await.unwrap();
    assert!(files.lock().unwrap().is_empty());
    for name in ["../a", "a/b", ""] {
        assert!(storage.upload(name, &local).await.is_err(), "{name:?}");
        assert!(storage.remove(name).await.is_err(), "{name:?}");
    }
}

#[tokio::test]
async fn a_cut_off_upload_and_a_refused_one_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("copy");
    std::fs::write(&local, b"all of it").unwrap();
    let (address, _, files) = writable(true).await;
    let error = storage(&address).upload("a.age", &local).await.unwrap_err();
    assert!(error.to_string().contains("only part"), "{error}");
    assert!(files.lock().unwrap().is_empty());

    for (status, said) in [(507, "out of room"), (403, "doesn't allow writing"), (401, "password")] {
        let (address, log) = serve(move |_| Answer::new(status, "")).await;
        let error = storage(&address).upload("a.age", &local).await.unwrap_err();
        assert!(error.to_string().contains(said), "{status}: {error}");
        assert!(log.lock().unwrap().iter().all(|asked| !asked.starts_with("MOVE")));
    }
}
