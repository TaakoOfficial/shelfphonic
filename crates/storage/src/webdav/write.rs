//! The few things needed to keep backups in a WebDAV folder. Writing is on the type, not on
//! the storage interface, so that nothing that reads a library can write to one.

use std::path::Path;
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Body, Method, Response};
use tokio_util::io::ReaderStream;

use super::{ANSWER_WITHIN, Place, WebDavStorage, refused_status, unavailable};
use crate::{ObjectKey, StorageError, StorageProvider};

/// For the whole of one upload, however large.
const SENDING_WITHIN: Duration = Duration::from_secs(6 * 60 * 60);
/// What a file is called while it is on its way. Nothing with this ending is taken for a copy.
const UNFINISHED: &str = ".part";

fn refused_write(status: u16) -> StorageError {
    match status {
        404 | 409 => unavailable("there is no such folder on the WebDAV server"),
        403 => unavailable("the WebDAV server doesn't allow writing there"),
        405 | 501 => unavailable("the WebDAV server doesn't allow this kind of write"),
        413 => unavailable("the file is larger than the WebDAV server takes"),
        507 => unavailable("the WebDAV server is out of room"),
        other => refused_status(other),
    }
}

fn name_of(name: &str) -> Result<Vec<String>, StorageError> {
    if name.contains('/') || ObjectKey::new(name).is_err() {
        return Err(StorageError::NotFound);
    }
    Ok(vec![name.to_owned()])
}

impl WebDavStorage {
    /// The names of the files directly in the folder.
    pub async fn names(&self) -> Result<Vec<String>, StorageError> {
        let entries = self.0.propfind(self.0.root.clone(), "1").await?;
        super::Inner::own(&entries)?;
        Ok(entries
            .into_iter()
            .filter(|entry| !entry.collection)
            .filter_map(|entry| match entry.place {
                Place::Child(name) => Some(name),
                _ => None,
            })
            .collect())
    }

    /// Sends one request that changes something. No redirect is followed: what was changed
    /// somewhere else would not be in this folder.
    async fn write(
        &self,
        method: Method,
        name: &str,
        headers: &[(reqwest::header::HeaderName, String)],
        body: Option<Body>,
        within: Duration,
    ) -> Result<Response, StorageError> {
        let url = self.0.address(&name_of(name)?, false)?;
        // The ordinary client gives up on an answer that takes a minute to start, which an
        // upload of any size does.
        let client = self
            .0
            .outbound
            .upload_client(&url, &self.0.root)
            .map_err(|_| unavailable("connecting to that address isn't allowed"))?;
        let mut request = client.request(method, url).header(reqwest::header::USER_AGENT, "Shelfphonic");
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some((username, password)) = &self.0.login {
            request = request.basic_auth(username, Some(password));
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = tokio::time::timeout(within, request.send())
            .await
            .map_err(|_| unavailable("the WebDAV server did not answer in time"))?
            .map_err(|_| unavailable("the WebDAV server can't be reached, or broke off"))?;
        if response.status().is_redirection() {
            return Err(unavailable(
                "the WebDAV server redirects to another address; enter that address instead",
            ));
        }
        Ok(response)
    }

    /// Removes a file. One that is already gone is not an error.
    pub async fn remove(&self, name: &str) -> Result<(), StorageError> {
        let method = Method::DELETE;
        let response = self.write(method, name, &[], None, ANSWER_WITHIN).await?;
        match response.status().as_u16() {
            200 | 202 | 204 | 404 => Ok(()),
            status => Err(refused_write(status)),
        }
    }

    /// Sends a file under a temporary name and renames it once the server has all of it, so
    /// that a file with the final name is a whole one. A file of that name is replaced.
    pub async fn upload(&self, name: &str, file: &Path) -> Result<(), StorageError> {
        let file = tokio::fs::File::open(file).await?;
        let length = file.metadata().await?.len();
        let unfinished = format!("{name}{UNFINISHED}");
        let sent = self.put_and_rename(&unfinished, name, file, length).await;
        if sent.is_err() {
            // What failed is what is worth saying; a leftover is never taken for a copy.
            let _ = self.remove(&unfinished).await;
        }
        sent
    }

    async fn put_and_rename(
        &self,
        unfinished: &str,
        name: &str,
        file: tokio::fs::File,
        length: u64,
    ) -> Result<(), StorageError> {
        // With the length, since many servers take no chunked upload.
        let headers =
            [(CONTENT_LENGTH, length.to_string()), (CONTENT_TYPE, "application/octet-stream".to_owned())];
        let body = Body::wrap_stream(ReaderStream::new(file));
        let response = self.write(Method::PUT, unfinished, &headers, Some(body), SENDING_WITHIN).await?;
        if !matches!(response.status().as_u16(), 200 | 201 | 204) {
            return Err(refused_write(response.status().as_u16()));
        }
        let destination = self.0.address(&name_of(name)?, false)?.to_string();
        let headers = [
            (reqwest::header::HeaderName::from_static("destination"), destination),
            (reqwest::header::HeaderName::from_static("overwrite"), "T".to_owned()),
        ];
        let method = Method::from_bytes(b"MOVE").map_err(|_| unavailable("cannot rename"))?;
        let response = self.write(method, unfinished, &headers, None, SENDING_WITHIN).await?;
        if !matches!(response.status().as_u16(), 201 | 204) {
            return Err(refused_write(response.status().as_u16()));
        }
        // A server that lost part of it on the way must not pass for a backup.
        let kept = self.stat(&ObjectKey::new(name).map_err(|_| StorageError::NotFound)?).await?;
        if kept.size != length {
            let _ = self.remove(name).await;
            return Err(unavailable("the WebDAV server kept only part of the file"));
        }
        Ok(())
    }
}
