//! Against a real S3 server. Run with `SHELFPHONIC_TEST_S3=http://127.0.0.1:PORT` pointing at
//! one with the keys below and an empty bucket named `books`; see the CI workflow.

#![allow(clippy::unwrap_used)]

use futures::StreamExt;
use object_store::aws::AmazonS3Builder;
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use shelfphonic_storage::{
    ByteRange, ListEntry, ObjectKey, Outbound, S3Config, S3Storage, StorageError, StorageProvider,
};

fn config(endpoint: &str) -> S3Config {
    S3Config {
        endpoint: endpoint.into(),
        region: "us-east-1".into(),
        bucket: "books".into(),
        prefix: "audio".into(),
        access_key: "testkey".into(),
        secret_key: "testsecret".into(),
    }
}

/// More than one page of a listing, and names that need escaping in an address.
const ODD: [&str; 4] =
    ["Ann Author/A Book #1/01 100% é.mp3", "Bo/plus+sign.mp3", "Bo/q?a=b&c.mp3", "x/y.epub"];

async fn fill(endpoint: &str) {
    // The provider only reads, so the test writes by itself.
    let store = AmazonS3Builder::new()
        .with_endpoint(endpoint)
        .with_allow_http(true)
        .with_region("us-east-1")
        .with_bucket_name("books")
        .with_access_key_id("testkey")
        .with_secret_access_key("testsecret")
        .build()
        .unwrap();
    let many = (0..1005).map(|n| format!("audio/many/{n:04}.mp3"));
    let others = ["outside.mp3".to_owned(), "audio/.hidden".to_owned()];
    futures::stream::iter(ODD.iter().map(|name| format!("audio/{name}")).chain(many).chain(others))
        .for_each_concurrent(32, |name| {
            let store = &store;
            async move {
                let path = Path::parse(&name).unwrap();
                store.put(&path, PutPayload::from(format!("content of {name}"))).await.unwrap();
            }
        })
        .await;
}

async fn text(storage: &S3Storage, key: &ObjectKey, range: Option<ByteRange>) -> String {
    let mut stream = storage.read(key, range).await.unwrap();
    let mut out = Vec::new();
    while let Some(piece) = stream.next().await {
        out.extend_from_slice(&piece.unwrap());
    }
    String::from_utf8(out).unwrap()
}

#[tokio::test]
#[ignore = "needs an S3 server"]
async fn reads_a_bucket() {
    let endpoint = std::env::var("SHELFPHONIC_TEST_S3").expect("SHELFPHONIC_TEST_S3 is not set");
    let lan = Outbound::new(vec!["127.0.0.0/8".parse().unwrap(), "::1/128".parse().unwrap()]);
    let storage = S3Storage::new(&config(&endpoint), &lan).unwrap();
    fill(&endpoint).await;
    storage.health().await.unwrap();

    let entries: Vec<_> = storage.list().await.unwrap().collect().await;
    let mut keys: Vec<String> = entries
        .iter()
        .map(|entry| match entry {
            ListEntry::Object(meta) => {
                assert!(meta.modified_ms > 0 && meta.size > 0);
                meta.key.to_string()
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(keys.len(), 1009);
    keys.retain(|key| !key.starts_with("many/"));
    keys.sort();
    assert_eq!(keys, ODD);

    for name in ODD {
        let key = ObjectKey::new(name).unwrap();
        let whole = format!("content of audio/{name}");
        assert_eq!(storage.stat(&key).await.unwrap().size, whole.len() as u64, "{name}");
        assert_eq!(text(&storage, &key, None).await, whole);
        assert_eq!(text(&storage, &key, Some(ByteRange { start: 3, end: 10 })).await, &whole[3..10]);
    }
    let gone = ObjectKey::new("Bo/gone.mp3").unwrap();
    assert!(matches!(storage.stat(&gone).await, Err(StorageError::NotFound)));
    assert!(matches!(storage.read(&gone, None).await, Err(StorageError::NotFound)));

    // Neither a missing bucket nor wrong keys may look like files that were deleted.
    for change in
        [|c: &mut S3Config| c.bucket = "nowhere".into(), |c: &mut S3Config| c.secret_key = "no".into()]
    {
        let mut wrong = config(&endpoint);
        change(&mut wrong);
        let storage = S3Storage::new(&wrong, &lan).unwrap();
        assert!(matches!(storage.health().await, Err(StorageError::Unavailable(_))), "{wrong:?}");
        assert!(storage.list().await.is_err());
    }

    // Without permission to reach this computer, nothing is sent at all.
    assert!(S3Storage::new(&config(&endpoint), &Outbound::default()).is_err());
}

#[tokio::test]
#[ignore = "needs an S3 server"]
async fn keeps_files_in_a_bucket() {
    let endpoint = std::env::var("SHELFPHONIC_TEST_S3").expect("SHELFPHONIC_TEST_S3 is not set");
    let lan = Outbound::new(vec!["127.0.0.0/8".parse().unwrap(), "::1/128".parse().unwrap()]);
    let mut settings = config(&endpoint);
    settings.prefix = "kept".into();
    let storage = S3Storage::new(&settings, &lan).unwrap();
    let dir = tempfile::tempdir().unwrap();

    // One small enough for a single request, and one that goes in three pieces.
    for (name, size) in [("small.age", 10_usize), ("large.age", 20 * 1024 * 1024 + 7)] {
        let bytes: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        let file = dir.path().join(name);
        std::fs::write(&file, &bytes).unwrap();
        storage.upload(name, &file).await.unwrap();
        let key = ObjectKey::new(name).unwrap();
        let mut stream = storage.read(&key, None).await.unwrap();
        let mut back = Vec::new();
        while let Some(piece) = stream.next().await {
            back.extend_from_slice(&piece.unwrap());
        }
        assert!(back == bytes, "{name} came back changed");
    }
    let mut names = storage.names().await.unwrap();
    names.sort();
    assert_eq!(names, ["large.age", "small.age"]);
    storage.remove("small.age").await.unwrap();
    storage.remove("large.age").await.unwrap();
    assert!(storage.names().await.unwrap().is_empty());
}
