//! Outgoing connections to addresses that someone typed in.
//!
//! Without rules, such an address could make the server talk to itself, to other machines on
//! its network, or to a cloud provider's metadata service. So only public addresses are
//! reached, plus networks the person running the server has listed.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use ipnet::IpNet;
use reqwest::Url;
use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::redirect::Policy;

/// Where the server may connect.
#[derive(Debug, Clone, Default)]
pub struct Outbound {
    /// Private networks that may be reached as well as public addresses.
    allowed: Arc<[IpNet]>,
    /// Nothing but those networks may be reached.
    only_allowed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum OutboundError {
    #[error("the address must begin with http:// or https://, and may not contain a user name")]
    BadAddress,
    #[error("connecting to {0} isn't allowed")]
    NotAllowed(String),
    #[error("cannot set up connections: {0}")]
    Client(#[from] reqwest::Error),
    #[error("the other server answered with status {0}")]
    Status(u16),
    #[error("the other server sent more than expected")]
    TooLarge,
    #[error("the other server took too long")]
    Slow,
}

/// How much to accept from the other side of a [`Outbound::download`].
pub struct Limits<'a> {
    /// Sent as `User-Agent`. Names the application and nothing about who runs it.
    pub agent: &'a str,
    pub max_bytes: u64,
    /// For the whole exchange, redirects included.
    pub time: Duration,
    /// Which redirects to go along with. Each is also checked like the first address.
    pub follow: &'a (dyn Fn(&Url) -> bool + Send + Sync),
}

const MAX_REDIRECTS: usize = 3;

impl Outbound {
    pub fn new(allowed: impl Into<Arc<[IpNet]>>) -> Self {
        Self { allowed: allowed.into(), only_allowed: false }
    }

    /// The same rules, but for the listed networks only.
    pub fn only_listed(&self) -> Self {
        Self { only_allowed: true, ..self.clone() }
    }

    pub fn permits(&self, address: IpAddr) -> bool {
        // An IPv4 address written as IPv6 is judged as what it is.
        let address = address.to_canonical();
        // A NAT64 address leads to the IPv4 address inside it.
        let inside = match address {
            IpAddr::V6(a) if a.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] => {
                let [.., a, b, c, d] = a.octets();
                IpAddr::from([a, b, c, d])
            }
            other => other,
        };
        let never = metadata(address)
            || metadata(inside)
            || match inside {
                // Link-local holds the metadata services of cloud providers.
                IpAddr::V4(a) => {
                    a.is_link_local() || a.is_unspecified() || a.is_multicast() || a.is_broadcast()
                }
                IpAddr::V6(a) => a.is_unicast_link_local() || a.is_unspecified() || a.is_multicast(),
            };
        let public = !self.only_allowed && public(address);
        !never && (public || self.allowed.iter().any(|net| net.contains(&address)))
    }

    /// Checks an address before it is stored or used. Names are checked again, at every
    /// connection, by what they resolve to then.
    pub fn check(&self, address: &str) -> Result<Url, OutboundError> {
        let url = Url::parse(address).map_err(|_| OutboundError::BadAddress)?;
        // A query or fragment would swallow whatever is added to the address later.
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(OutboundError::BadAddress);
        }
        self.reachable(&url)?;
        Ok(url)
    }

    /// Fetches a whole answer, within limits. A redirect is followed only where `follow`
    /// allows, never from https to http, and only to where the server may connect.
    pub async fn download(&self, url: Url, limits: &Limits<'_>) -> Result<Vec<u8>, OutboundError> {
        let exchange = async {
            let mut url = url;
            for _ in 0..=MAX_REDIRECTS {
                self.reachable(&url)?;
                // The address may say what someone searched for, so errors leave it out.
                let mut response = self
                    .client(&url)?
                    .get(url.clone())
                    .header(reqwest::header::USER_AGENT, limits.agent)
                    .send()
                    .await
                    .map_err(reqwest::Error::without_url)?;
                let status = response.status();
                if status.is_redirection() {
                    let next = response
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| url.join(v).ok())
                        .ok_or(OutboundError::BadAddress)?;
                    let downgrade = url.scheme() == "https" && next.scheme() != "https";
                    if downgrade || !(limits.follow)(&next) {
                        return Err(OutboundError::NotAllowed(next.host_str().unwrap_or("there").to_owned()));
                    }
                    url = next;
                    continue;
                }
                if !status.is_success() {
                    return Err(OutboundError::Status(status.as_u16()));
                }
                let mut body = Vec::new();
                while let Some(piece) = response.chunk().await.map_err(reqwest::Error::without_url)? {
                    if body.len() as u64 + piece.len() as u64 > limits.max_bytes {
                        return Err(OutboundError::TooLarge);
                    }
                    body.extend_from_slice(&piece);
                }
                return Ok(body);
            }
            Err(OutboundError::NotAllowed("another redirect".into()))
        };
        tokio::time::timeout(limits.time, exchange).await.map_err(|_| OutboundError::Slow)?
    }

    /// Sends one request and returns whatever comes back, error statuses included. No
    /// redirect is followed. What is sent may hold secrets, so plain `http` only reaches
    /// the networks that were listed, never an address on the open internet.
    pub async fn exchange(
        &self,
        request: http::Request<Vec<u8>>,
        max_bytes: u64,
        time: Duration,
    ) -> Result<http::Response<Vec<u8>>, OutboundError> {
        let url = Url::parse(&request.uri().to_string()).map_err(|_| OutboundError::BadAddress)?;
        let rules = if url.scheme() == "http" { self.only_listed() } else { self.clone() };
        rules.reachable(&url)?;
        let exchange = async {
            let request = reqwest::Request::try_from(request).map_err(reqwest::Error::without_url)?;
            let mut response =
                rules.client(&url)?.execute(request).await.map_err(reqwest::Error::without_url)?;
            let mut answer = http::Response::builder().status(response.status());
            if let Some(headers) = answer.headers_mut() {
                headers.clone_from(response.headers());
            }
            let mut body = Vec::new();
            while let Some(piece) = response.chunk().await.map_err(reqwest::Error::without_url)? {
                if body.len() as u64 + piece.len() as u64 > max_bytes {
                    return Err(OutboundError::TooLarge);
                }
                body.extend_from_slice(&piece);
            }
            answer.body(body).map_err(|_| OutboundError::BadAddress)
        };
        tokio::time::timeout(time, exchange).await.map_err(|_| OutboundError::Slow)?
    }

    /// What can be judged of an address before connecting. Names are judged on connecting.
    pub(crate) fn reachable(&self, url: &Url) -> Result<(), OutboundError> {
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some()
        {
            return Err(OutboundError::BadAddress);
        }
        let host = url.host_str().ok_or(OutboundError::BadAddress)?;
        // A literal address is never looked up, so it has to be checked here.
        match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
            Ok(literal) if !self.permits(literal) => Err(OutboundError::NotAllowed(host.to_owned())),
            _ => Ok(()),
        }
    }

    /// A client for one checked address. It follows no redirects and uses no proxy, so it
    /// only ever reaches what was checked.
    pub(crate) fn client(&self, url: &Url) -> Result<reqwest::Client, OutboundError> {
        Ok(reqwest::Client::builder()
            .dns_resolver(Resolver(self.clone()))
            .redirect(Policy::none())
            .no_proxy()
            .https_only(url.scheme() == "https")
            .connect_timeout(Duration::from_secs(10))
            // Between two pieces of an answer; a large file may take any time.
            .read_timeout(Duration::from_secs(60))
            .build()?)
    }

    /// As `client`, but without a limit on how long an answer may take to start, which for an
    /// upload is as long as sending it takes. The caller sets its own limit. `root` is where
    /// the settings lead, and nothing else is connected to.
    pub(crate) fn upload_client(&self, url: &Url, root: &Url) -> Result<reqwest::Client, OutboundError> {
        // As for every request that carries a sign-in in plain text.
        let listed;
        let rules = if root.scheme() == "http" {
            listed = self.only_listed();
            &listed
        } else {
            self
        };
        rules.reachable(url)?;
        Ok(reqwest::Client::builder()
            .dns_resolver(Resolver(rules.clone()))
            .redirect(Policy::none())
            .no_proxy()
            .https_only(url.scheme() == "https")
            .connect_timeout(Duration::from_secs(10))
            .build()?)
    }
}

/// Services of cloud providers that hand out credentials or control the machine, and that
/// don't have link-local addresses: Azure, Alibaba, and AWS and Google over IPv6.
fn metadata(address: IpAddr) -> bool {
    ["168.63.129.16", "100.100.100.200", "fd00:ec2::254", "fd20:ce::254"]
        .iter()
        .any(|service| service.parse() == Ok(address))
}

/// Whether an address is one on the open internet.
fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => public_v4(a),
        IpAddr::V6(a) => public_v6(a),
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        || address.is_multicast()
        || a == 0
        || a >= 240
        // Carrier-grade NAT, protocol assignments, the old 6to4 relay and benchmarking.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19)))
}

fn public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    // Only global unicast, without the ranges in it that lead somewhere else: Teredo and
    // other protocol assignments, documentation, and 6to4.
    (first & 0xe000) == 0x2000
        && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
        && first != 0x2002
        && !(first == 0x3fff && second < 0x1000)
}

struct Resolver(Outbound);

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let rules = self.0.clone();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let allowed: Vec<_> = found.filter(|found| rules.permits(found.ip())).collect();
            if allowed.is_empty() {
                return Err(OutboundError::NotAllowed(name.as_str().to_owned()).into());
            }
            Ok(Box::new(allowed.into_iter()) as Box<dyn Iterator<Item = _> + Send>)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan() -> Outbound {
        Outbound::new(vec!["127.0.0.0/8".parse().unwrap(), "192.168.1.0/24".parse().unwrap()])
    }

    #[test]
    fn reaches_the_internet_and_nothing_else_unless_told() {
        let strict = Outbound::default();
        for public in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(strict.permits(public.parse().unwrap()), "{public}");
        }
        for private in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.5",
            "100.64.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001::1",
            "2001:db8::1",
        ] {
            assert!(!strict.permits(private.parse().unwrap()), "{private}");
        }
    }

    #[test]
    fn a_listed_network_is_reached_but_never_a_metadata_service() {
        let lan = lan();
        assert!(lan.permits("192.168.1.5".parse().unwrap()));
        assert!(lan.permits("::ffff:192.168.1.5".parse().unwrap()));
        assert!(!lan.permits("192.168.2.5".parse().unwrap()));
        let everything = Outbound::new(vec!["0.0.0.0/0".parse().unwrap(), "::/0".parse().unwrap()]);
        for never in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "fe80::1",
            "0.0.0.0",
            "168.63.129.16",
            "100.100.100.200",
            "fd00:ec2::254",
            "fd20:ce::254",
        ] {
            assert!(!everything.permits(never.parse().unwrap()), "{never}");
        }
    }

    #[test]
    fn checks_typed_addresses() {
        let strict = Outbound::default();
        assert!(strict.check("https://s3.example.com").is_ok());
        for bad in [
            "ftp://example.com",
            "file:///etc/passwd",
            "https://me:pw@example.com",
            "example.com",
            "https://example.com/?a=1",
            "https://example.com/#/buckets",
        ] {
            assert!(matches!(strict.check(bad), Err(OutboundError::BadAddress)), "{bad}");
        }
        // Other ways of writing this computer are read as what they are.
        for local in ["http://127.0.0.1", "http://2130706433", "http://0x7f.1", "http://[::1]:9000"] {
            assert!(matches!(strict.check(local), Err(OutboundError::NotAllowed(_))), "{local}");
        }
        assert!(lan().check("http://127.0.0.1:9000").is_ok());
    }

    #[tokio::test]
    async fn plain_http_only_reaches_listed_networks() {
        let request = || http::Request::get("http://93.184.216.34/").body(Vec::new()).unwrap();
        let sent = lan().exchange(request(), 100, Duration::from_secs(5)).await;
        assert!(matches!(sent, Err(OutboundError::NotAllowed(_))), "{sent:?}");
    }

    #[tokio::test]
    async fn a_name_is_judged_by_where_it_leads() {
        let url = Url::parse("http://localhost:9").unwrap();
        let error = Outbound::default().client(&url).unwrap().get(url).send().await.unwrap_err();
        assert!(format!("{error:?}").contains("NotAllowed"), "{error:?}");
    }
}
