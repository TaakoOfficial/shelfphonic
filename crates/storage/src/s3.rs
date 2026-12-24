//! Media in a bucket of Amazon S3 or a server that speaks the same protocol, and the few things
//! needed to keep backups in one.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{BoxStream, StreamExt, TryStreamExt};
use http_body_util::{BodyExt, Limited};
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::client::{
    HttpClient, HttpConnector, HttpError, HttpErrorKind, HttpRequest, HttpResponse, HttpService,
};
use object_store::path::Path;
use object_store::{
    ClientOptions, GetOptions, GetRange, ObjectStore, ObjectStoreExt, PutPayload, RetryConfig, WriteMultipart,
};
use quick_xml::events::Event;
use tokio::io::AsyncReadExt;

use crate::{
    ByteRange, ByteStream, Capabilities, ListEntry, ObjectKey, ObjectMeta, Outbound, OutboundError,
    StorageError, StorageProvider,
};

#[derive(Clone)]
pub struct S3Config {
    /// Such as `https://s3.eu-central-1.amazonaws.com` or a server of your own.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// The folder in the bucket that holds the media, or "" for all of it.
    pub prefix: String,
    /// Always needed. Without them the client would ask the cloud provider for some.
    pub access_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The keys are secrets, and configurations end up in logs.
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

/// Makes the store use our client instead of one without rules.
#[derive(Debug)]
struct Connector(reqwest::Client);

impl HttpConnector for Connector {
    fn connect(&self, _: &ClientOptions) -> object_store::Result<HttpClient> {
        Ok(HttpClient::new(Checked(self.0.clone())))
    }
}

/// A page of a listing holds at most 1000 keys of at most 1024 bytes.
const LARGEST_PAGE: usize = 16 * 1024 * 1024;
/// How much of a file is sent in one request. S3 takes no smaller pieces than 5 MiB, and a
/// piece has to be sent before the client gives up waiting for its answer, after a minute.
const PART: usize = 8 * 1024 * 1024;

/// Looks at every page of a listing before the store does. The store takes a web page for an
/// empty bucket, and a cut-off page without a way to continue for the whole bucket. Either
/// would make a scan think that files were deleted.
#[derive(Debug)]
struct Checked(reqwest::Client);

#[derive(Debug, thiserror::Error)]
#[error("the answer isn't a complete S3 listing")]
struct NotAListing;

#[async_trait]
impl HttpService for Checked {
    async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let query = request.uri().query().unwrap_or_default().to_owned();
        let response = HttpService::call(&self.0, request).await?;
        if !query.split('&').any(|part| part == "list-type=2") || !response.status().is_success() {
            return Ok(response);
        }
        let refused = || HttpError::new(HttpErrorKind::Decode, NotAListing);
        let (parts, body) = response.into_parts();
        let body = Limited::new(body, LARGEST_PAGE).collect().await.map_err(|_| refused())?.to_bytes();
        let sent = reqwest::Url::parse(&format!("http://query/?{query}")).ok().and_then(|url| {
            url.query_pairs().find(|(name, _)| name == "continuation-token").map(|(_, v)| v.into_owned())
        });
        if !complete(&body, sent.as_deref()) {
            return Err(refused());
        }
        Ok(HttpResponse::from_parts(parts, body.into()))
    }
}

/// Whether this is a whole page of a listing that either ends it or says how to go on.
fn complete(page: &[u8], sent: Option<&str>) -> bool {
    let Ok(text) = std::str::from_utf8(page) else { return false };
    let mut reader = quick_xml::Reader::from_str(text);
    let mut open: Vec<String> = Vec::new();
    let (mut listing, mut closed, mut truncated) = (false, false, None);
    let mut next = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) => {
                let name = tag.local_name().as_ref().to_owned();
                if open.is_empty() {
                    listing = name == "ListBucketResult";
                }
                open.push(name);
            }
            Ok(Event::End(_)) => {
                open.pop();
                closed = open.is_empty();
            }
            Ok(Event::Text(value)) if open.len() == 2 => {
                let value: &str = value.as_ref();
                match open[1].as_str() {
                    "IsTruncated" => truncated = value.trim().parse::<bool>().ok(),
                    "NextContinuationToken" => next.push_str(value),
                    _ => {}
                }
            }
            // A token may hold characters written as references.
            Ok(Event::GeneralRef(name)) if open.len() == 2 && open[1] == "NextContinuationToken" => {
                next.push('&');
                next.push_str(name.as_ref());
                next.push(';');
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    listing
        && closed
        && match truncated {
            Some(false) => true,
            // The same token again would go round for ever.
            Some(true) => !next.is_empty() && sent != Some(next.as_str()),
            None => false,
        }
}

pub struct S3Storage {
    store: Arc<AmazonS3>,
    prefix: Path,
}

#[derive(Debug, thiserror::Error)]
pub enum S3Error {
    #[error(transparent)]
    Outbound(#[from] OutboundError),
    #[error("the bucket, region, folder or keys aren't valid")]
    Invalid,
}

impl S3Storage {
    pub fn new(config: &S3Config, outbound: &Outbound) -> Result<Self, S3Error> {
        let url = outbound.check(&config.endpoint)?;
        let empty = [&config.region, &config.bucket, &config.access_key, &config.secret_key]
            .iter()
            .any(|value| value.trim().is_empty());
        // A bucket name becomes part of the address.
        if empty || !config.bucket.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) {
            return Err(S3Error::Invalid);
        }
        // The address as it was checked, not as it was typed.
        let endpoint = url.as_str().trim_end_matches('/').to_owned();
        let prefix = Path::parse(config.prefix.trim_matches('/')).map_err(|_| S3Error::Invalid)?;
        let store = AmazonS3Builder::new()
            .with_http_connector(Connector(outbound.client(&url)?))
            .with_endpoint(endpoint)
            .with_region(&config.region)
            .with_bucket_name(&config.bucket)
            .with_access_key_id(&config.access_key)
            .with_secret_access_key(&config.secret_key)
            .with_virtual_hosted_style_request(false)
            // Not every server takes the request that removes many at once, and one is enough.
            .with_disable_bulk_delete(true)
            .with_retry(RetryConfig {
                max_retries: 2,
                retry_timeout: Duration::from_secs(30),
                ..RetryConfig::default()
            })
            .build()
            .map_err(|_| S3Error::Invalid)?;
        Ok(Self { store: Arc::new(store), prefix })
    }

    fn path(&self, key: &ObjectKey) -> Result<Path, StorageError> {
        let full = if self.prefix.as_ref().is_empty() {
            key.as_str().to_owned()
        } else {
            format!("{}/{key}", self.prefix)
        };
        // Not `Path::from`, which would rename objects with characters such as # or %.
        Path::parse(full).map_err(|_| StorageError::NotFound)
    }
}

/// What one listed object is to a scan.
#[derive(Debug, PartialEq)]
enum Listed {
    Key(ObjectKey),
    /// Outside the folder, or hidden. These are never imported.
    Skipped,
    /// A name that can't be used here. Its folder is reported as unreadable, so that nothing
    /// in it is taken for deleted.
    Unusable(Option<String>),
}

fn key_below(prefix: &Path, path: &Path) -> Listed {
    let Some(below) = path.as_ref().strip_prefix(prefix.as_ref()) else { return Listed::Skipped };
    let below = if prefix.as_ref().is_empty() { Some(below) } else { below.strip_prefix('/') };
    let Some(below) = below else { return Listed::Skipped };
    if below.split('/').any(|part| part.starts_with('.')) {
        return Listed::Skipped;
    }
    match ObjectKey::new(below) {
        Ok(key) => Listed::Key(key),
        Err(_) => Listed::Unusable(below.rsplit_once('/').map(|(folder, _)| folder.to_owned())),
    }
}

fn meta(key: ObjectKey, found: &object_store::ObjectMeta) -> ObjectMeta {
    ObjectMeta { key, size: found.size, modified_ms: found.last_modified.timestamp_millis() }
}

fn failure(error: object_store::Error) -> StorageError {
    use object_store::Error;
    match error {
        Error::NotFound { .. } => StorageError::NotFound,
        Error::PermissionDenied { .. } | Error::Unauthenticated { .. } => StorageError::Denied,
        other => StorageError::Unavailable(reason(&other.to_string())),
    }
}

/// What may be shown and logged about a failure. The full text holds whatever the other side
/// sent, which could be anything.
fn reason(error: &str) -> String {
    let code = error
        .split_once("<Code>")
        .and_then(|(_, rest)| rest.split_once("</Code>"))
        .map(|(code, _)| code)
        .filter(|code| code.len() <= 64 && code.bytes().all(|b| b.is_ascii_alphanumeric()));
    match code {
        Some(code) => format!("the storage server answered {code}"),
        None if error.contains(&NotAListing.to_string()) => NotAListing.to_string(),
        None => "the storage server can't be reached or answered wrongly".into(),
    }
}

impl S3Storage {
    /// A missing bucket answers like a missing object. Only a bucket that can be listed
    /// shows that the object is what's gone.
    async fn object_failure(&self, error: object_store::Error) -> StorageError {
        match failure(error) {
            StorageError::NotFound => self.health().await.err().unwrap_or(StorageError::NotFound),
            other => other,
        }
    }
}

/// Writing, which no library ever does: these are for keeping backups in a bucket.
impl S3Storage {
    fn named(&self, name: &str) -> Result<Path, StorageError> {
        self.path(&ObjectKey::new(name).map_err(|_| StorageError::NotFound)?)
    }

    /// The objects directly in the folder, not in folders below it.
    pub async fn names(&self) -> Result<Vec<String>, StorageError> {
        let prefix = (!self.prefix.as_ref().is_empty()).then_some(&self.prefix);
        let found = self.store.list_with_delimiter(prefix).await.map_err(failure)?;
        Ok(found
            .objects
            .iter()
            .filter_map(|object| match key_below(&self.prefix, &object.location) {
                Listed::Key(key) if !key.as_str().contains('/') => Some(key.as_str().to_owned()),
                _ => None,
            })
            .collect())
    }

    /// Sends a file, a piece at a time if it is large. The object appears only once it is whole.
    pub async fn upload(&self, name: &str, file: &std::path::Path) -> Result<(), StorageError> {
        let path = self.named(name)?;
        let local = |error: std::io::Error| StorageError::Io(error);
        let mut file = tokio::fs::File::open(file).await.map_err(local)?;
        if file.metadata().await.map_err(local)?.len() <= PART as u64 {
            let mut all = Vec::new();
            file.read_to_end(&mut all).await.map_err(local)?;
            self.store.put(&path, PutPayload::from(all)).await.map_err(failure)?;
            return Ok(());
        }
        let upload = self.store.put_multipart(&path).await.map_err(failure)?;
        let mut parts = WriteMultipart::new_with_chunk_size(upload, PART);
        let mut piece = vec![0; 256 * 1024];
        let sent: Result<(), StorageError> = async {
            loop {
                let read = file.read(&mut piece).await.map_err(local)?;
                if read == 0 {
                    return Ok(());
                }
                // One piece on its way at a time, so that only that much is held.
                parts.wait_for_capacity(1).await.map_err(failure)?;
                parts.write(&piece[..read]);
            }
        }
        .await;
        match sent {
            Ok(()) => parts.finish().await.map(drop).map_err(failure),
            Err(error) => {
                // What was sent would otherwise stay in the bucket, unseen and paid for.
                let _ = parts.abort().await;
                Err(error)
            }
        }
    }

    pub async fn remove(&self, name: &str) -> Result<(), StorageError> {
        self.store.delete(&self.named(name)?).await.map_err(failure)
    }
}

#[async_trait]
impl StorageProvider for S3Storage {
    fn capabilities(&self) -> Capabilities {
        Capabilities { range_reads: true, local_paths: false, change_events: false, copies: false }
    }

    async fn health(&self) -> Result<(), StorageError> {
        // Listing one page proves the address, the bucket and the keys. A bucket that isn't
        // there must not look like a missing object.
        match self.store.list(Some(&self.prefix)).next().await {
            // Said in words that help whoever typed the settings in.
            Some(Err(error)) => Err(StorageError::Unavailable(match failure(error) {
                StorageError::NotFound => "there is no such bucket".into(),
                StorageError::Denied => "the storage server refused the keys".into(),
                StorageError::Unavailable(reason) => reason,
                other => other.to_string(),
            })),
            _ => Ok(()),
        }
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        self.health().await?;
        let prefix = self.prefix.clone();
        // A listing that stops part way could be missing anything.
        let entries = self
            .store
            .list(Some(&self.prefix))
            .scan(false, move |failed, item| {
                let entry = match item {
                    _ if *failed => None,
                    Ok(found) => Some(match key_below(&prefix, &found.location) {
                        Listed::Key(key) => Some(ListEntry::Object(meta(key, &found))),
                        Listed::Skipped => None,
                        Listed::Unusable(prefix) => Some(ListEntry::Unreadable {
                            prefix,
                            reason: "a name there can't be used on this system".into(),
                        }),
                    }),
                    Err(error) => {
                        *failed = true;
                        let reason = failure(error).to_string();
                        Some(Some(ListEntry::Unreadable { prefix: None, reason }))
                    }
                };
                futures::future::ready(entry)
            })
            .filter_map(futures::future::ready);
        Ok(entries.boxed())
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        match self.store.head(&self.path(key)?).await {
            Ok(found) => Ok(meta(key.clone(), &found)),
            Err(error) => Err(self.object_failure(error).await),
        }
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        let options =
            GetOptions { range: range.map(|r| GetRange::Bounded(r.start..r.end)), ..GetOptions::default() };
        match self.store.get_opts(&self.path(key)?, options).await {
            Ok(found) => Ok(found.into_stream().map_err(std::io::Error::other).boxed()),
            Err(error) => Err(self.object_failure(error).await),
        }
    }

    async fn local_path(&self, _: &ObjectKey) -> Result<Option<std::path::PathBuf>, StorageError> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> S3Config {
        S3Config {
            endpoint: "https://s3.example.com".into(),
            region: "auto".into(),
            bucket: "books".into(),
            prefix: "/audio/".into(),
            access_key: "key".into(),
            secret_key: "very secret".into(),
        }
    }

    #[test]
    fn refuses_what_could_lead_elsewhere_and_hides_secrets() {
        let strict = Outbound::default();
        assert!(S3Storage::new(&config(), &strict).is_ok());
        for change in [
            |c: &mut S3Config| c.access_key.clear(),
            |c: &mut S3Config| c.bucket = "../other".into(),
            |c: &mut S3Config| c.prefix = "a/../b".into(),
            |c: &mut S3Config| c.endpoint = "http://169.254.169.254".into(),
        ] {
            let mut config = config();
            change(&mut config);
            assert!(S3Storage::new(&config, &strict).is_err(), "{config:?}");
        }
        assert!(!format!("{:?}", config()).contains("very secret"));
    }

    #[test]
    fn names_objects_below_the_folder_only() {
        let prefix = Path::parse("audio").unwrap();
        let listed = |path: &str| key_below(&prefix, &Path::parse(path).unwrap());
        let key = |name: &str| Listed::Key(ObjectKey::new(name).unwrap());
        assert_eq!(listed("audio/A/1.mp3"), key("A/1.mp3"));
        assert_eq!(listed("audiobooks/1.mp3"), Listed::Skipped);
        assert_eq!(listed("audio/.trash/1.mp3"), Listed::Skipped);
        assert_eq!(key_below(&Path::default(), &Path::parse("1.mp3").unwrap()), key("1.mp3"));
        if cfg!(windows) {
            assert_eq!(listed("audio/Dune: One/1.mp3"), Listed::Unusable(Some("Dune: One".into())));
        }
    }

    /// Lists against a server that answers every request with this.
    async fn listing(body: &'static str) -> Result<Vec<ListEntry>, StorageError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut connection, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0; 4096];
                    let _ = connection.read(&mut request).await;
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/xml\r\nconnection: close\r\n\
                         content-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = connection.write_all(answer.as_bytes()).await;
                });
            }
        });
        let lan = Outbound::new(vec!["127.0.0.0/8".parse().unwrap()]);
        let storage =
            S3Storage::new(&S3Config { endpoint, prefix: String::new(), ..config() }, &lan).unwrap();
        Ok(storage.list().await?.collect().await)
    }

    #[tokio::test]
    async fn only_a_whole_listing_counts() {
        const ONE: &str = "<Contents><Key>a.mp3</Key><Size>1</Size><LastModified>2026-01-01T00:00:00Z</LastModified></Contents>";
        let page = |inside: &str| -> &'static str {
            format!("<?xml version=\"1.0\"?><ListBucketResult>{ONE}{inside}</ListBucketResult>").leak()
        };
        let whole = listing(page("<IsTruncated>false</IsTruncated>")).await.unwrap();
        assert!(matches!(whole.as_slice(), [ListEntry::Object(_)]), "{whole:?}");

        for wrong in [
            "<html><body>Welcome</body></html>",
            "<ListAllMyBucketsResult></ListAllMyBucketsResult>",
            "<Error><Code>InternalError</Code></Error>",
            "",
            "<ListBucketResult><IsTruncated>false</IsTruncated>",
            page(""),
            // Cut off, as servers of the older kind answer.
            page("<IsTruncated>true</IsTruncated><NextMarker>a.mp3</NextMarker>"),
        ] {
            assert!(listing(wrong).await.is_err(), "{wrong}");
        }

        // The same token again stops after the first page, and says it is incomplete.
        let round =
            listing(page("<IsTruncated>true</IsTruncated><NextContinuationToken>t</NextContinuationToken>"))
                .await
                .unwrap();
        assert!(matches!(round.last(), Some(ListEntry::Unreadable { prefix: None, .. })), "{round:?}");
    }

    #[test]
    fn says_little_about_what_the_other_side_sent() {
        let said =
            reason("Client error: 400 <Error><Code>NoSuchBucket</Code><Message>secret</Message></Error>");
        assert_eq!(said, "the storage server answered NoSuchBucket");
        assert!(!reason("500: internal page with secrets").contains("secrets"));
    }
}
