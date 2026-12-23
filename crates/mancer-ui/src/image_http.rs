//! Bounded, SSRF-guarded HTTP client for loading remote Markdown images in GPUI.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use gpui::http_client::http::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, LOCATION};
use gpui::http_client::{
    AsyncBody, HttpClient, Method, RedirectPolicy, Request, RequestTimeout, Response, StatusCode,
    Url,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

const MAX_URL_BYTES: usize = 4096;
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;
const MAX_IN_FLIGHT: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const USER_AGENT: &str = "mancer/1.0";

/// HTTP client installed on GPUI for fetching remote public image assets.
///
/// Rejects non-HTTP schemes, embedded credentials, loopback/private/link-local
/// addresses (including after DNS resolution and across redirects), and oversized
/// or slow responses.
pub(crate) struct ImageHttpClient {
    runtime: Runtime,
    client: reqwest::Client,
    permits: Arc<Semaphore>,
    user_agent: HeaderValue,
}

impl ImageHttpClient {
    /// Build a dedicated runtime and SSRF-guarded `reqwest` client.
    pub(crate) fn new() -> io::Result<Self> {
        let runtime = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mancer-img-http")
            .build()?;
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(PublicDnsResolver))
            .build()
            .map_err(|err| io::Error::other(format!("http client init failed: {err}")))?;
        Ok(Self {
            runtime,
            client,
            permits: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            user_agent: HeaderValue::from_static(USER_AGENT),
        })
    }
}

impl HttpClient for ImageHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> Pin<Box<dyn Future<Output = gpui::Result<Response<AsyncBody>>> + Send>> {
        let method = req.method().clone();
        let raw_url = req.uri().to_string();
        let max_redirects = match req.extensions().get::<RedirectPolicy>() {
            Some(RedirectPolicy::NoFollow) => 0,
            Some(RedirectPolicy::FollowLimit(limit)) => (*limit).min(MAX_REDIRECTS),
            Some(RedirectPolicy::FollowAll) | None => MAX_REDIRECTS,
        };
        let timeout = req
            .extensions()
            .get::<RequestTimeout>()
            .map(|value| value.0.min(DEFAULT_REQUEST_TIMEOUT))
            .unwrap_or(DEFAULT_REQUEST_TIMEOUT);

        let client = self.client.clone();
        let permits = Arc::clone(&self.permits);
        let handle = self.runtime.spawn(async move {
            fetch_public_image(client, permits, method, raw_url, max_redirects, timeout).await
        });
        Box::pin(AbortOnDrop(handle))
    }
}

struct AbortOnDrop<T>(JoinHandle<gpui::Result<T>>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> Future for AbortOnDrop<T> {
    type Output = gpui::Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(result)) => Poll::Ready(result),
            Poll::Ready(Err(err)) => Poll::Ready(Err(io::Error::other(format!(
                "image fetch task failed: {err}"
            ))
            .into())),
        }
    }
}

async fn fetch_public_image(
    client: reqwest::Client,
    permits: Arc<Semaphore>,
    method: Method,
    raw_url: String,
    max_redirects: u32,
    timeout: Duration,
) -> gpui::Result<Response<AsyncBody>> {
    if method != Method::GET && method != Method::HEAD {
        return Err(io_err("only GET and HEAD image requests are allowed").into());
    }
    let mut current = validate_public_url(&raw_url)?;
    tokio::time::timeout(timeout, async move {
        let _permit = permits
            .acquire_owned()
            .await
            .map_err(|_| io_err("image fetcher is shutting down"))?;

        for hop in 0..=max_redirects {
            let reqwest_method = if method == Method::HEAD {
                reqwest::Method::HEAD
            } else {
                reqwest::Method::GET
            };
            let mut response = client
                .request(reqwest_method, current.as_str())
                .send()
                .await
                .map_err(|_| io_err("image request failed"))?;

            let status = response.status();
            if is_redirect(status.as_u16()) && hop < max_redirects {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| io_err("redirect response missing Location header"))?;
                let next = current
                    .join(location)
                    .map_err(|_| io_err("invalid redirect target"))?;
                current = validate_public_url(next.as_str())?;
                continue;
            }

            if let Some(len) = response.content_length()
                && len > MAX_IMAGE_BYTES as u64
            {
                return Err(io_err("image exceeds size limit").into());
            }

            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| HeaderValue::from_str(value).ok());

            let mut bytes = Vec::new();
            if method != Method::HEAD {
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| io_err("failed while reading image body"))?
                {
                    if bytes.len().saturating_add(chunk.len()) > MAX_IMAGE_BYTES {
                        return Err(io_err("image exceeds size limit").into());
                    }
                    bytes.extend_from_slice(&chunk);
                }
            }

            let status_code =
                StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut builder = Response::builder().status(status_code);
            if let Some(ct) = content_type {
                builder = builder.header(CONTENT_TYPE, ct);
            }
            if let Ok(len_header) = HeaderValue::from_str(&bytes.len().to_string()) {
                builder = builder.header(CONTENT_LENGTH, len_header);
            }
            return builder
                .body(AsyncBody::from(bytes))
                .map_err(|_| io_err("failed to build image response").into());
        }

        Err(io_err("too many image redirects").into())
    })
    .await
    .map_err(|_| io_err("image request timed out"))?
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn io_err(message: &'static str) -> io::Error {
    io::Error::other(message)
}

type DnsError = Box<dyn std::error::Error + Send + Sync>;

/// DNS resolver that rejects any hostname resolving to a non-public address.
struct PublicDnsResolver;

impl Resolve for PublicDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            if is_blocked_hostname(&host) {
                return Err(Box::new(io_err("blocked host")) as DnsError);
            }
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|err| Box::new(err) as DnsError)?
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(io_err("host resolved to no addresses")) as DnsError);
            }
            for addr in &addrs {
                if is_non_public_ip(addr.ip()) {
                    return Err(Box::new(io_err("blocked non-public address")) as DnsError);
                }
            }
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Validate that `raw` is a clean public `http://` or `https://` URL.
fn validate_public_url(raw: &str) -> gpui::Result<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES {
        return Err(io_err("invalid image URL length").into());
    }
    let url = Url::parse(trimmed).map_err(|_| io_err("invalid image URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(io_err("image URL scheme is not allowed").into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(io_err("image URL credentials are not allowed").into());
    }
    let raw_host = url
        .host_str()
        .ok_or_else(|| io_err("image URL has no host"))?;
    let host = strip_ipv6_brackets(raw_host);
    if url.port_or_known_default().is_none() {
        return Err(io_err("image URL has no network port").into());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_non_public_ip(ip) {
            return Err(io_err("blocked non-public image host").into());
        }
    } else if is_blocked_hostname(host) {
        return Err(io_err("blocked internal image host").into());
    }
    Ok(url)
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host)
}

fn is_blocked_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "metadata"
        || lower == "metadata.google.internal"
        || lower.ends_with(".internal")
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || octets[0] == 0
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
                || (octets[0] == 198 && matches!(octets[1], 18 | 19))
                || octets[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::http_client::{AsyncBody, HttpClient, Method, Request};

    use super::{ImageHttpClient, is_non_public_ip, validate_public_url};

    #[test]
    fn allows_public_https_and_http_image_urls() {
        assert!(
            validate_public_url(
                "https://images.unsplash.com/photo-1514888286974-6c03e2ca1dba?auto=format&w=900"
            )
            .is_ok()
        );
        assert!(validate_public_url("http://93.184.216.34/cat.png").is_ok());
    }

    #[test]
    fn rejects_non_http_schemes_credentials_and_oversized_urls() {
        assert!(validate_public_url("file:///etc/passwd").is_err());
        assert!(validate_public_url("javascript:alert(1)").is_err());
        assert!(validate_public_url("ftp://example.com/a.png").is_err());
        assert!(validate_public_url("https://user:secret@example.com/a.png").is_err());
        let huge = format!("https://example.com/{}", "a".repeat(5000));
        assert!(validate_public_url(&huge).is_err());
    }

    #[test]
    fn rejects_loopback_private_metadata_and_mapped_ipv6_hosts() {
        for url in [
            "http://127.0.0.1/img.png",
            "http://localhost:18088/img.png",
            "http://api.localhost/img.png",
            "http://10.0.0.1/img.png",
            "http://172.16.0.1/img.png",
            "http://192.168.1.1/img.png",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/img.png",
            "http://[::1]/img.png",
            "http://[fe80::1]/img.png",
            "http://[::ffff:127.0.0.1]/img.png",
            "http://[::ffff:169.254.169.254]/img.png",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://service.internal/img.png",
        ] {
            assert!(validate_public_url(url).is_err(), "{url} should be blocked");
        }
        assert!(is_non_public_ip(
            "2001:db8::1"
                .parse()
                .unwrap_or_else(|error| panic!("{error:?}"))
        ));
    }

    #[test]
    fn client_rejects_post_and_loopback_requests() {
        let client = ImageHttpClient::new().unwrap_or_else(|error| panic!("{error:?}"));
        let post = Request::builder()
            .method(Method::POST)
            .uri("https://example.com/img.png")
            .body(AsyncBody::empty())
            .unwrap_or_else(|error| panic!("{error:?}"));
        let post_result = gpui::block_on(client.send(post));
        assert!(post_result.is_err());

        let loopback = client.get("http://127.0.0.1:18088/img.png", AsyncBody::empty(), true);
        let loopback_result = gpui::block_on(loopback);
        assert!(loopback_result.is_err());
    }
}
