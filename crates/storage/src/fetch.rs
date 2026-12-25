//! Fetching a resource from an address that a feed or a person gave. Redirects are followed
//! here, one checked step at a time, because the guarded client follows none.

use std::net::IpAddr;
use std::time::Duration;

use bytes::Bytes;
use reqwest::Url;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, HeaderName, LOCATION, USER_AGENT};

use crate::{Outbound, OutboundError};

/// Podcast addresses often pass through several counting services.
const MAX_REDIRECTS: usize = 8;
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
const MAX_ADDRESS: usize = 4096;

/// Why a resource could not be fetched. No variant holds the address, which may carry the
/// secret of a private feed.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error(transparent)]
    Refused(#[from] OutboundError),
    #[error("the server redirected too many times")]
    TooManyRedirects,
    #[error("the server redirected from a secure address to an insecure one")]
    Downgrade,
    #[error("the server did not answer in time")]
    TimedOut,
    #[error("the server sent a compressed answer that wasn't asked for")]
    Encoded,
    #[error("the server could not be reached")]
    Unreachable,
    #[error("the connection broke off")]
    Broken,
}

/// An answer whose body has not been read yet.
#[derive(Debug)]
pub struct Fetched {
    response: reqwest::Response,
}

impl Fetched {
    pub fn status(&self) -> u16 {
        self.response.status().as_u16()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.response.headers().get(name).and_then(|value| value.to_str().ok())
    }

    /// The next piece of the body, or `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, FetchError> {
        self.response.chunk().await.map_err(|_| FetchError::Broken)
    }
}

impl Outbound {
    /// Checks the address of something to fetch. Unlike [`Outbound::check`] it may have a
    /// query, as feed addresses often do. It may not hold a user name or password.
    pub fn check_resource(&self, address: &str) -> Result<Url, OutboundError> {
        if address.len() > MAX_ADDRESS {
            return Err(OutboundError::BadAddress);
        }
        let mut url = Url::parse(address).map_err(|_| OutboundError::BadAddress)?;
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some()
        {
            return Err(OutboundError::BadAddress);
        }
        url.set_fragment(None);
        let host = url.host_str().ok_or(OutboundError::BadAddress)?;
        // A literal address is never looked up, so it has to be checked here.
        if let Ok(literal) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>()
            && !self.permits(literal)
        {
            return Err(OutboundError::NotAllowed(host.to_owned()));
        }
        Ok(url)
    }

    /// Asks for a resource, following redirects. Every step is checked like the first, and
    /// none may go from HTTPS to HTTP. `headers` are sent at every step, so they must not
    /// hold anything secret.
    pub async fn fetch(&self, address: &str, headers: &[(&str, &str)]) -> Result<Fetched, FetchError> {
        self.fetch_within(address, "Shelfphonic", headers, &|_| true).await
    }

    /// Sends one request and hands back the answer before its body is read, so that a large
    /// one can be taken a piece at a time. No redirect is followed: what is sent may hold
    /// secrets. As with [`Outbound::exchange`], plain `http` only reaches listed networks.
    pub async fn send(&self, request: http::Request<Vec<u8>>) -> Result<Fetched, FetchError> {
        let url = Url::parse(&request.uri().to_string()).map_err(|_| OutboundError::BadAddress)?;
        let rules = if url.scheme() == "http" { self.only_listed() } else { self.clone() };
        rules.reachable(&url)?;
        let mut request = reqwest::Request::try_from(request).map_err(|_| OutboundError::BadAddress)?;
        request.headers_mut().insert(ACCEPT_ENCODING, reqwest::header::HeaderValue::from_static("identity"));
        let response = tokio::time::timeout(ANSWER_WITHIN, rules.client(&url)?.execute(request))
            .await
            .map_err(|_| FetchError::TimedOut)?
            .map_err(|error| {
                // The resolver refuses names that lead somewhere private.
                if format!("{error:?}").contains("NotAllowed") {
                    let host = url.host_str().unwrap_or_default().to_owned();
                    FetchError::Refused(OutboundError::NotAllowed(host))
                } else {
                    FetchError::Unreachable
                }
            })?;
        if response.headers().get(CONTENT_ENCODING).is_some_and(|value| value != "identity") {
            return Err(FetchError::Encoded);
        }
        Ok(Fetched { response })
    }

    /// Like [`Outbound::fetch`], under the given `User-Agent`, and following a redirect
    /// only where `follow` allows.
    pub async fn fetch_within(
        &self,
        address: &str,
        agent: &str,
        headers: &[(&str, &str)],
        follow: &(dyn Fn(&Url) -> bool + Send + Sync),
    ) -> Result<Fetched, FetchError> {
        let mut url = self.check_resource(address)?;
        for _ in 0..=MAX_REDIRECTS {
            let mut request = self
                .client(&url)?
                .get(url.clone())
                .header(USER_AGENT, agent)
                .header(ACCEPT_ENCODING, "identity");
            for (name, value) in headers {
                if let Ok(name) = name.parse::<HeaderName>() {
                    request = request.header(name, *value);
                }
            }
            let response = tokio::time::timeout(ANSWER_WITHIN, request.send())
                .await
                .map_err(|_| FetchError::TimedOut)?
                .map_err(|error| {
                    // The resolver refuses names that lead somewhere private.
                    if format!("{error:?}").contains("NotAllowed") {
                        let host = url.host_str().unwrap_or_default().to_owned();
                        FetchError::Refused(OutboundError::NotAllowed(host))
                    } else {
                        FetchError::Unreachable
                    }
                })?;
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let next = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| url.join(value).ok())
                    .ok_or(FetchError::Unreachable)?;
                if url.scheme() == "https" && next.scheme() != "https" {
                    return Err(FetchError::Downgrade);
                }
                if !follow(&next) {
                    let host = next.host_str().unwrap_or("there").to_owned();
                    return Err(FetchError::Refused(OutboundError::NotAllowed(host)));
                }
                url = self.check_resource(next.as_str())?;
                continue;
            }
            let plain = response.headers().get(CONTENT_ENCODING).is_none_or(|value| value == "identity");
            if !plain {
                return Err(FetchError::Encoded);
            }
            return Ok(Fetched { response });
        }
        Err(FetchError::TooManyRedirects)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// Answers every request with the same bytes.
    async fn answering(reply: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        address
    }

    fn redirect(to: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn only_this_machine() -> Outbound {
        Outbound::new(vec!["127.0.0.1/32".parse().unwrap()])
    }

    #[test]
    fn a_resource_may_have_a_query_but_no_password() {
        let strict = Outbound::default();
        assert!(strict.check_resource("https://example.com/feed?key=1#x").is_ok());
        for bad in ["file:///etc/passwd", "https://me:pw@example.com/feed", "gopher://example.com"] {
            assert!(strict.check_resource(bad).is_err(), "{bad}");
        }
        assert!(strict.check_resource("http://127.0.0.1/feed?a=1").is_err());
    }

    #[tokio::test]
    async fn follows_redirects_only_to_places_that_may_be_reached() {
        let body = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi".to_owned();
        let there = answering(body).await;
        let here = answering(redirect(&format!("{there}/next?q=1"))).await;
        let mut found = only_this_machine().fetch(&here, &[]).await.unwrap();
        assert_eq!(found.status(), 200);
        assert_eq!(found.chunk().await.unwrap().unwrap().as_ref(), b"hi");

        for elsewhere in ["http://127.0.0.2/x", "http://10.0.0.1/x", "http://[::1]/x", "file:///etc/passwd"] {
            let away = answering(redirect(elsewhere)).await;
            let error = only_this_machine().fetch(&away, &[]).await.unwrap_err();
            assert!(matches!(error, FetchError::Refused(_)), "{elsewhere}: {error:?}");
        }
    }

    #[tokio::test]
    async fn gives_up_on_a_loop_and_refuses_compression() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let reply = redirect(&address);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let error = only_this_machine().fetch(&address, &[]).await.unwrap_err();
        assert!(matches!(error, FetchError::TooManyRedirects), "{error:?}");
        let zipped = "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\
                      Connection: close\r\n\r\n";
        let error = only_this_machine().fetch(&answering(zipped.into()).await, &[]).await.unwrap_err();
        assert!(matches!(error, FetchError::Encoded), "{error:?}");
    }
}
