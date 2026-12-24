//! Talks to the OpenID Connect provider. The protocol and every check of the ID token are
//! the `openidconnect` library's; its requests go through the guarded outbound client.

use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod, CoreIdTokenVerifier, CoreJwsSigningAlgorithm,
    CoreProviderMetadata,
};
use openidconnect::{
    AccessTokenHash, AuthType, AuthorizationCode, ClaimsVerificationError, ClientId, ClientSecret, CsrfToken,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use shelfphonic_storage::{Outbound, OutboundError};
use tokio::sync::{Mutex, Semaphore};

/// Nothing a provider has to say is anywhere near this long.
const MAX_ANSWER: u64 = 1024 * 1024;
const TIME: Duration = Duration::from_secs(15);
/// How long what a provider says about itself, its keys included, is believed.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// A provider that fails, or a token with an unknown key, doesn't make us ask again at once.
const PATIENCE: Duration = Duration::from_secs(30);
const MAX_SUBJECT: usize = 255;
/// Codes being exchanged at once. Anyone can send the server one, and each waits on the
/// provider.
const EXCHANGES: usize = 8;

/// Who the server is to the provider.
#[derive(Clone)]
pub struct Registered {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect: String,
}

/// What has to be kept to check the answer when the person comes back.
pub struct Sent {
    pub state: String,
    nonce: String,
    verifier: String,
}

/// What a checked ID token says.
pub struct Identity {
    pub subject: String,
    pub username: Option<String>,
    /// Only if the provider says it has verified it.
    pub email: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The provider could not be asked.
    #[error("{0}")]
    Unreachable(String),
    /// It answered, and the answer can't be accepted.
    #[error("{0}")]
    Rejected(String),
}

#[derive(Default)]
struct Known {
    issuer: String,
    /// The last answer, and when it came.
    found: Option<(Instant, Arc<CoreProviderMetadata>)>,
    failed: Option<Instant>,
}

pub struct Provider {
    outbound: Outbound,
    known: Arc<Mutex<Known>>,
    exchanges: Semaphore,
}

/// An error with its causes, which is where the useful part usually is.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        let next_text = next.to_string();
        if !text.contains(&next_text) {
            text.push_str(": ");
            text.push_str(&next_text);
        }
        cause = next.source();
    }
    text.chars().take(400).collect()
}

type Answer = Pin<Box<dyn Future<Output = Result<HttpResponse, OutboundError>> + Send>>;

type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

fn client(metadata: CoreProviderMetadata, registered: &Registered) -> Result<Client, Failure> {
    let methods = metadata.token_endpoint_auth_methods_supported();
    let offers = |method| methods.is_some_and(|all| all.contains(&method));
    // A secret goes in the header, the default, unless the provider only takes it in the
    // body. Without a secret there is only the body to name the client in.
    let in_body = registered.client_secret.is_none()
        || (offers(CoreClientAuthMethod::ClientSecretPost)
            && !offers(CoreClientAuthMethod::ClientSecretBasic));
    let redirect = RedirectUrl::new(registered.redirect.clone()).map_err(|e| Failure::Rejected(chain(&e)))?;
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(registered.client_id.clone()),
        registered.client_secret.clone().map(ClientSecret::new),
    )
    .set_redirect_uri(redirect);
    Ok(if in_body { client.set_auth_type(AuthType::RequestBody) } else { client })
}

/// Public-key signatures only: a token signed with the shared client secret is refused.
fn verifier(client: &Client) -> CoreIdTokenVerifier<'_> {
    use CoreJwsSigningAlgorithm as A;
    client.id_token_verifier().set_allowed_algs([
        A::RsaSsaPkcs1V15Sha256,
        A::RsaSsaPkcs1V15Sha384,
        A::RsaSsaPkcs1V15Sha512,
        A::RsaSsaPssSha256,
        A::RsaSsaPssSha384,
        A::RsaSsaPssSha512,
        A::EcdsaP256Sha256,
        A::EcdsaP384Sha384,
        A::EdDsa,
    ])
}

impl Provider {
    pub fn new(outbound: Outbound) -> Self {
        Self { outbound, known: Arc::default(), exchanges: Semaphore::new(EXCHANGES) }
    }

    fn http(&self) -> impl Fn(HttpRequest) -> Answer + Send + Sync + use<> {
        let outbound = self.outbound.clone();
        move |request| {
            let outbound = outbound.clone();
            Box::pin(async move { outbound.exchange(request, MAX_ANSWER, TIME).await })
        }
    }

    /// What the provider says about itself, asked for again if older than `no_older_than`.
    async fn metadata(
        &self,
        issuer: &str,
        no_older_than: Duration,
    ) -> Result<Arc<CoreProviderMetadata>, Failure> {
        // Held while asking, so that many people arriving at once cause one request.
        let mut known = self.known.clone().lock_owned().await;
        if known.issuer != issuer {
            *known = Known { issuer: issuer.to_owned(), ..Known::default() };
        }
        // Zero asks for the provider as it is now, so what was learnt before won't do.
        let settle = !no_older_than.is_zero();
        if let Some((since, metadata)) = &known.found
            && since.elapsed() < no_older_than
        {
            return Ok(metadata.clone());
        }
        if settle && known.failed.is_some_and(|at| at.elapsed() < PATIENCE) {
            let silent = || Failure::Unreachable("the provider didn't answer a moment ago".into());
            return known.found.as_ref().map(|(_, metadata)| metadata.clone()).ok_or_else(silent);
        }
        let url = IssuerUrl::new(issuer.to_owned()).map_err(|e| Failure::Rejected(chain(&e)))?;
        let http = self.http();
        // On its own task, so that a visitor who leaves can't cut the question short.
        let asked = tokio::spawn(async move {
            match CoreProviderMetadata::discover_async(url, &http).await {
                Ok(found) => {
                    let found = Arc::new(found);
                    known.found = Some((Instant::now(), found.clone()));
                    known.failed = None;
                    Ok(found)
                }
                Err(error) => {
                    known.failed = Some(Instant::now());
                    let kept = known.found.as_ref().filter(|_| settle).map(|(_, metadata)| metadata.clone());
                    kept.ok_or_else(|| Failure::Unreachable(chain(&error)))
                }
            }
        });
        asked.await.map_err(|e| Failure::Unreachable(chain(&e)))?
    }

    /// Reads the provider's settings afresh, to tell an administrator whether they work.
    pub async fn check(&self, issuer: &str) -> Result<(), Failure> {
        let metadata = self.metadata(issuer, Duration::ZERO).await?;
        if metadata.token_endpoint().is_none() {
            return Err(Failure::Rejected("the provider names no token endpoint".into()));
        }
        Ok(())
    }

    /// The address at the provider to send someone to.
    pub async fn authorize(&self, registered: &Registered) -> Result<(String, Sent), Failure> {
        let metadata = self.metadata(&registered.issuer, FRESH).await?;
        let endpoint = metadata.authorization_endpoint().url();
        let plain = registered.issuer.starts_with("http://");
        if endpoint.scheme() != "https" && !(plain && endpoint.scheme() == "http") {
            return Err(Failure::Rejected("the provider's sign-in page is not an https address".into()));
        }
        let client = client(metadata.as_ref().clone(), registered)?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scope(Scope::new("profile".to_owned()))
            .add_scope(Scope::new("email".to_owned()))
            .set_pkce_challenge(challenge)
            .url();
        let sent = Sent {
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
        };
        Ok((url.to_string(), sent))
    }

    /// Exchanges the code for an ID token and checks it: signature, issuer, audience,
    /// expiry and nonce.
    pub async fn identify(
        &self,
        registered: &Registered,
        sent: Sent,
        code: String,
    ) -> Result<Identity, Failure> {
        let _turn = self
            .exchanges
            .try_acquire()
            .map_err(|_| Failure::Unreachable("too many sign-ins are waiting on the provider".into()))?;
        let metadata = self.metadata(&registered.issuer, FRESH).await?;
        let client = client(metadata.as_ref().clone(), registered)?;
        let response = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|e| Failure::Rejected(chain(&e)))?
            .set_pkce_verifier(PkceCodeVerifier::new(sent.verifier))
            .request_async(&self.http())
            .await
            .map_err(|e| Failure::Rejected(chain(&e)))?;
        let token = response
            .id_token()
            .ok_or_else(|| Failure::Rejected("the provider returned no ID token".into()))?;
        let nonce = Nonce::new(sent.nonce);
        let unknown_key = matches!(
            token.claims(&verifier(&client), &nonce),
            Err(ClaimsVerificationError::SignatureVerification(_))
        );
        // The provider may have changed its keys since we last asked.
        let client = if unknown_key {
            let metadata = self.metadata(&registered.issuer, PATIENCE).await?;
            self::client(metadata.as_ref().clone(), registered)?
        } else {
            client
        };
        let verifier = verifier(&client);
        let claims = token.claims(&verifier, &nonce).map_err(|e| Failure::Rejected(chain(&e)))?;
        // Where the token vouches for the access token too, it must be the one that came.
        if let Some(expected) = claims.access_token_hash() {
            let algorithm = token.signing_alg().map_err(|e| Failure::Rejected(chain(&e)))?;
            let key = token.signing_key(&verifier).map_err(|e| Failure::Rejected(chain(&e)))?;
            let actual = AccessTokenHash::from_token(response.access_token(), algorithm, key)
                .map_err(|e| Failure::Rejected(chain(&e)))?;
            if actual != *expected {
                return Err(Failure::Rejected("the access token doesn't match the ID token".into()));
            }
        }
        let subject = claims.subject().as_str();
        if subject.is_empty() || subject.len() > MAX_SUBJECT {
            return Err(Failure::Rejected("the ID token has no usable subject".into()));
        }
        Ok(Identity {
            subject: subject.to_owned(),
            username: claims.preferred_username().map(|name| name.as_str().to_owned()),
            email: claims
                .email()
                .filter(|_| claims.email_verified() == Some(true))
                .map(|email| email.as_str().to_owned()),
        })
    }
}
