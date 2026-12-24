//! Turns a request into a verified caller.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts, MatchedPath};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use ipnet::IpNet;

use super::{Viewer, api_keys};
use crate::App;
use crate::error::AppError;

pub const ACCESS_COOKIE: &str = "shelfphonic_access";
pub const REFRESH_COOKIE: &str = "shelfphonic_refresh";

impl FromRequestParts<Arc<App>> for Viewer {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, AppError> {
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        if let Some(key) = bearer.filter(|token| token.starts_with(api_keys::PREFIX)) {
            let route = parts.extensions.get::<MatchedPath>().map_or("", MatchedPath::as_str);
            return app.auth.authenticate_key(key, &parts.method, route).await;
        }
        // The cookie exists for <img> and <audio>. Limiting it to reads means another
        // site cannot use it to change anything.
        let token = match bearer {
            Some(token) => Some(token),
            None if matches!(parts.method, Method::GET | Method::HEAD) => {
                cookie(&parts.headers, ACCESS_COOKIE)
            }
            None => None,
        };
        app.auth.authenticate(token.ok_or_else(AppError::unauthorized)?).await
    }
}

/// A caller who is an administrator.
pub struct Admin(pub Viewer);

impl FromRequestParts<Arc<App>> for Admin {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, AppError> {
        let viewer = Viewer::from_request_parts(parts, app).await?;
        if viewer.is_admin() {
            Ok(Self(viewer))
        } else if viewer.held_back {
            Err(AppError::two_factor_needed())
        } else {
            Err(AppError::forbidden())
        }
    }
}

/// Who is on the other end of the connection.
#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub ip: IpAddr,
    pub https: bool,
    pub name: String,
}

impl FromRequestParts<Arc<App>> for ClientInfo {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |info| info.0.ip());
        let trusted = &app.config.trusted_proxies;
        let name =
            parts.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("Unknown client");
        Ok(Self {
            ip: client_ip(peer, &parts.headers, trusted),
            https: is_trusted(peer, trusted)
                && parts.headers.get("x-forwarded-proto").is_some_and(|v| v == "https"),
            name: name.chars().take(200).collect(),
        })
    }
}

fn is_trusted(ip: IpAddr, trusted: &[IpNet]) -> bool {
    let ip = ip.to_canonical();
    trusted.iter().any(|net| net.contains(&ip))
}

/// Walks X-Forwarded-For from the right, past proxies we trust. Everything further left
/// was supplied by the client and proves nothing.
fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[IpNet]) -> IpAddr {
    let mut ip = peer.to_canonical();
    let hops: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .collect();
    for hop in hops.iter().rev() {
        if !is_trusted(ip, trusted) {
            break;
        }
        match hop.trim().parse::<IpAddr>() {
            Ok(next) => ip = next.to_canonical(),
            Err(_) => break,
        }
    }
    ip
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_addresses_need_a_trusted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "6.6.6.6, 203.0.113.9, 10.0.0.2".parse().unwrap());
        let trusted: Vec<IpNet> = vec!["10.0.0.0/8".parse().unwrap()];
        let ip =
            |peer: &str, trusted: &[IpNet]| client_ip(peer.parse().unwrap(), &headers, trusted).to_string();
        assert_eq!(ip("10.0.0.1", &trusted), "203.0.113.9");
        assert_eq!(ip("198.51.100.1", &trusted), "198.51.100.1");
        assert_eq!(ip("10.0.0.1", &[]), "10.0.0.1");
    }

    #[test]
    fn reads_the_right_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, "a=1; shelfphonic_access=tok; b=2".parse().unwrap());
        assert_eq!(cookie(&headers, ACCESS_COOKIE), Some("tok"));
        assert_eq!(cookie(&headers, REFRESH_COOKIE), None);
    }
}
