// SPDX-License-Identifier: Apache-2.0
//! What the service tells about itself: one access log line per request, the correlation with CKAN, and an optional
//! export of traces over OTLP.
//!
//! The access log line (target `access_log`, event `http.request`) has: `request_id`, `trace_id`, `method`, `route` (the
//! matched route, never the path or the query), `status`, `latency_ms`, `client_ip`, `user_agent`, `origin`,
//! `accept_language`, `has_authorization` (a boolean, the header itself is never read into a log), `bytes`, `ckan_calls` and `ckan_ms` (the calls to CKAN of the request and their time added up), the `error` of a failed request (cut at 200 characters, credentials in URLs left out) and, for a
//! search, `query_len` and `query_hash` of the free text (never the text). A 4xx is logged at WARN, a 5xx at ERROR.
//!
//! Client addresses are personal data: they are shortened before they reach a log line or a span
//! (`LOG_CLIENT_IP_MODE`, see [`IpMode`]). The address is the one `TRUSTED_PROXY_COUNT` proxies in front of the
//! service say, see [`client_ip`].
//!
//! | variable | default | meaning |
//! |---|---|---|
//! | `LOG_FORMAT` | `json` | `json` (one JSON object per line) or `text` |
//! | `LOG_CLIENT_IP_MODE` | `truncate` | `truncate` (IPv4 /24, IPv6 /48), `full` or `none` |
//! | `TRUSTED_PROXY_COUNT` | `1` | the number of proxies in front of the service that append to `X-Forwarded-For`; `0` ignores the header |
//! | `OTLP_EXPORT_ENABLED` | `false` | export traces over OTLP/gRPC, see [`init_tracing`] |
//! | `OTEL_SERVICE_NAME` | `catalog-discovery` | the `service.name` of the traces |

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use axum::body::HttpBody;
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use rand::RngExt;
use sha2::{Digest, Sha256};
use tracing::field::Empty;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

pub const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
pub const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

/// The longest header value that is written to a log line.
const MAX_LOGGED: usize = 256;

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// How a client address is written to the log and to the traces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpMode {
    /// IPv4 with the last octet zero, IPv6 with the last 80 bits zero.
    Truncate,
    Full,
    /// No address at all.
    None,
}

impl IpMode {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("full") => IpMode::Full,
            Some("none") => IpMode::None,
            _ => IpMode::Truncate,
        }
    }

    /// The address as it may be logged, `None` for no address.
    pub fn apply(self, ip: Option<IpAddr>) -> Option<String> {
        let ip = ip?;
        match self {
            IpMode::None => None,
            IpMode::Full => Some(ip.to_string()),
            IpMode::Truncate => Some(truncate(ip).to_string()),
        }
    }
}

/// IPv4 /24, IPv6 /48. An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is shortened as the IPv4 address it is.
pub fn truncate(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            IpAddr::V4(Ipv4Addr::new(a, b, c, 0))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => truncate(IpAddr::V4(v4)),
            None => {
                let [a, b, c, ..] = v6.segments();
                IpAddr::V6(Ipv6Addr::new(a, b, c, 0, 0, 0, 0, 0))
            }
        },
    }
}

/// The client of a request: the entry of `X-Forwarded-For` that the first proxy we do not trust put there.
///
/// Each of the `trusted` proxies in front of the service appends the address it was called from, so the address of
/// the client is `trusted` entries from the right: with `a, b, c` and one trusted proxy it is `c`, with two it is
/// `b`. Entries further left are what the client said itself and are not used. The address of the connection is
/// used instead when `trusted` is 0, when the header is missing or has fewer entries than there are trusted proxies,
/// or when the entry is not an address.
pub fn client_ip(forwarded_for: Option<&str>, peer: Option<IpAddr>, trusted: usize) -> Option<IpAddr> {
    if trusted > 0 {
        if let Some(header) = forwarded_for {
            let entries: Vec<&str> = header.split(',').map(str::trim).collect();
            if entries.len() >= trusted {
                if let Some(ip) = parse_ip(entries[entries.len() - trusted]) {
                    return Some(ip);
                }
            }
        }
    }
    peer
}

/// An address as it stands in a header: `1.2.3.4`, `1.2.3.4:5678`, `::1`, `[::1]:5678`.
fn parse_ip(entry: &str) -> Option<IpAddr> {
    entry.parse::<IpAddr>().ok().or_else(|| entry.parse::<SocketAddr>().ok().map(|socket| socket.ip()))
}

/// What the middleware needs to know, from the environment.
#[derive(Debug, Clone)]
pub struct Observability {
    pub trusted_proxies: usize,
    pub ip_mode: IpMode,
    /// Spans are exported, so the traceparent sent to CKAN is the one of the span of the request.
    pub otel: bool,
}

impl Default for Observability {
    fn default() -> Self {
        Self { trusted_proxies: 1, ip_mode: IpMode::Truncate, otel: false }
    }
}

impl Observability {
    pub fn from_env() -> Self {
        Self {
            trusted_proxies: variable("TRUSTED_PROXY_COUNT").and_then(|v| v.parse().ok()).unwrap_or(1),
            ip_mode: IpMode::parse(variable("LOG_CLIENT_IP_MODE").as_deref()),
            otel: otlp_enabled() && otlp_endpoint().is_some(),
        }
    }
}

/// What the calls to CKAN of one request cost: how many, and the time of them added up (the calls of a request can
/// run at the same time, so this can be more than the request took).
#[derive(Debug, Default)]
pub struct CkanCalls {
    calls: std::sync::atomic::AtomicU64,
    micros: std::sync::atomic::AtomicU64,
}

/// The correlation of a request, sent on to CKAN.
#[derive(Debug, Clone)]
pub struct RequestContext {
    pub request_id: String,
    pub traceparent: String,
    pub ckan: std::sync::Arc<CkanCalls>,
}

/// Counts a call to CKAN for the request that is being handled, if there is one.
pub fn record_ckan_call(took: std::time::Duration) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = CONTEXT.try_with(|context| {
        context.ckan.calls.fetch_add(1, Relaxed);
        context.ckan.micros.fetch_add(took.as_micros() as u64, Relaxed);
    });
}

/// The id of the request that is being handled, for a log line that is not the access log.
pub fn current_request_id() -> Option<String> {
    CONTEXT.try_with(|context| context.request_id.clone()).ok()
}

/// A request that is answered, but with less than it should have: something it asked for could not be had. One line
/// with the request id, so that it can be found from the access log.
pub fn degraded(what: &str, error: &dyn std::fmt::Display) {
    tracing::warn!(
        event = "degraded",
        request_id = current_request_id().as_deref(),
        what,
        error = ErrorLog::of(&error.to_string()).0
    );
}

tokio::task_local! {
    static CONTEXT: RequestContext;
}

/// The headers that tie a call to CKAN to the request that caused it. Empty outside a request.
pub fn outgoing_headers() -> Vec<(HeaderName, HeaderValue)> {
    CONTEXT
        .try_with(|context| {
            let mut headers = Vec::new();
            if let Ok(value) = HeaderValue::from_str(&context.request_id) {
                headers.push((REQUEST_ID, value));
            }
            if let Ok(value) = HeaderValue::from_str(&context.traceparent) {
                headers.push((TRACEPARENT, value));
            }
            headers
        })
        .unwrap_or_default()
}

/// Gives a future that is spawned as a task of its own the context of the request that spawns it.
pub fn in_request_context<F: std::future::Future>(future: F) -> impl std::future::Future<Output = F::Output> {
    let context = CONTEXT.try_with(Clone::clone).ok();
    async move {
        match context {
            Some(context) => CONTEXT.scope(context, future).await,
            None => future.await,
        }
    }
}

/// The length and a hash of the free text of a search, which is what is logged of it. The hash is of the text
/// trimmed and in lower case, so that the same search is the same value; 16 hex digits of SHA-256.
#[derive(Debug, Clone)]
pub struct SearchLog {
    pub query_len: usize,
    pub query_hash: String,
}

impl SearchLog {
    pub fn of(text: Option<&str>) -> Self {
        let text = text.unwrap_or("");
        let digest = Sha256::digest(text.trim().to_lowercase().as_bytes());
        let query_hash = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
        Self { query_len: text.chars().count(), query_hash }
    }
}

/// What went wrong, for the access log line of the request: the answer's error, cut short. The error handler puts it
/// in the response, so a failed request is still one line.
#[derive(Debug, Clone)]
pub struct ErrorLog(pub String);

impl ErrorLog {
    /// Credentials in a URL (`https://user:password@host`) are not logged, and the text is cut at 200 characters.
    pub fn of(text: &str) -> Self {
        let mut clean = String::with_capacity(text.len().min(256));
        let mut rest = text;
        while let Some(at) = rest.find("://") {
            let (head, tail) = rest.split_at(at + 3);
            clean.push_str(head);
            let authority = tail.split(['/', ' ', ')', '"']).next().unwrap_or("");
            match authority.rfind('@') {
                Some(user_end) => {
                    clean.push_str("***@");
                    rest = &tail[user_end + 1..];
                }
                None => rest = tail,
            }
        }
        clean.push_str(rest);
        Self(clean.chars().take(200).collect())
    }
}

fn random_hex(bytes: usize) -> String {
    let mut rng = rand::rng();
    (0..bytes).map(|_| format!("{:02x}", rng.random::<u8>())).collect()
}

/// A request id from the caller is kept when it is short and made of characters that are safe in a log.
fn request_id(headers: &HeaderMap) -> String {
    headers
        .get(&REQUEST_ID)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|id| {
            !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/=+".contains(c))
        })
        .map(String::from)
        .unwrap_or_else(|| random_hex(16))
}

/// The trace id, the span id and the flags of a W3C `traceparent` (`00-<32 hex>-<16 hex>-<2 hex>`), when it is valid.
fn parse_traceparent(value: &str) -> Option<(String, String, String)> {
    let parts: Vec<&str> = value.trim().split('-').collect();
    let [version, trace, span, flags] = parts[..] else { return None };
    let hex = |s: &str, len: usize| s.len() == len && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let valid = hex(version, 2)
        && version != "ff"
        && hex(trace, 32)
        && trace.chars().any(|c| c != '0')
        && hex(span, 16)
        && span.chars().any(|c| c != '0')
        && hex(flags, 2);
    valid.then(|| (trace.to_string(), span.to_string(), flags.to_string()))
}

fn clipped(headers: &HeaderMap, name: impl axum::http::header::AsHeaderName) -> Option<String> {
    let value = headers.get(name)?;
    let text = String::from_utf8_lossy(value.as_bytes());
    Some(text.chars().take(MAX_LOGGED).collect())
}

/// The access log: one line per request, and the correlation with CKAN. Layer it so that it sees the matched route,
/// that is with `Router::layer` (which wraps every route and the fallback), not around the whole router.
pub async fn access_log(State(settings): State<Observability>, request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().to_string();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_string())
        .unwrap_or_else(|| "unmatched".to_string());
    let headers = request.headers();
    let id = request_id(headers);
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|ConnectInfo(addr)| addr.ip());
    let forwarded_for = headers.get(&FORWARDED_FOR).and_then(|v| v.to_str().ok());
    let client_ip = settings.ip_mode.apply(client_ip(forwarded_for, peer, settings.trusted_proxies));
    let user_agent = clipped(headers, axum::http::header::USER_AGENT);
    let origin = clipped(headers, axum::http::header::ORIGIN);
    let accept_language = clipped(headers, axum::http::header::ACCEPT_LANGUAGE);
    let has_authorization = headers.contains_key(axum::http::header::AUTHORIZATION);
    let incoming = headers.get(&TRACEPARENT).and_then(|v| v.to_str().ok()).and_then(parse_traceparent);

    let span = tracing::info_span!(
        "request",
        otel.name = %format!("{method} {route}"),
        otel.kind = "server",
        otel.status_code = Empty,
        http.request.method = %method,
        http.route = %route,
        http.response.status_code = Empty,
        client.address = client_ip.as_deref(),
        user_agent.original = user_agent.as_deref(),
        request_id = %id,
    );
    if settings.otel {
        set_parent(&span, incoming.as_ref());
    }
    let traceparent = outgoing_traceparent(&span, settings.otel, incoming.as_ref());
    let trace_id = traceparent.split('-').nth(1).map(String::from);
    let ckan_calls = std::sync::Arc::new(CkanCalls::default());
    let context = RequestContext { request_id: id.clone(), traceparent, ckan: ckan_calls.clone() };

    let mut response = {
        use tracing::Instrument;
        CONTEXT.scope(context, next.run(request)).instrument(span.clone()).await
    };

    let status = response.status().as_u16();
    let bytes = response
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| HttpBody::size_hint(response.body()).exact());
    if let Ok(value) = HeaderValue::from_str(&id) {
        response.headers_mut().insert(REQUEST_ID, value);
    }
    let search = response.extensions().get::<SearchLog>().cloned();
    let error = response.extensions().get::<ErrorLog>().map(|logged| logged.0.clone());
    let latency_ms = (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1000.0;

    span.record("http.response.status_code", status);
    if status >= 500 {
        span.record("otel.status_code", "ERROR");
    }
    let (ckan_n, ckan_micros) = {
        use std::sync::atomic::Ordering::Relaxed;
        (ckan_calls.calls.load(Relaxed), ckan_calls.micros.load(Relaxed))
    };
    let ckan_calls = (ckan_n > 0).then_some(ckan_n);
    let ckan_ms = (ckan_n > 0).then(|| (ckan_micros as f64 / 1000.0 * 10.0).round() / 10.0);
    let query_len = search.as_ref().map(|search| search.query_len as u64);
    let query_hash = search.as_ref().map(|search| search.query_hash.as_str());
    macro_rules! line {
        ($level:ident) => {
            tracing::$level!(
                target: "access_log",
                event = "http.request",
                request_id = %id,
                trace_id = trace_id.as_deref(),
                method = %method,
                route = %route,
                status,
                latency_ms,
                client_ip = client_ip.as_deref(),
                user_agent = user_agent.as_deref(),
                origin = origin.as_deref(),
                accept_language = accept_language.as_deref(),
                has_authorization,
                bytes,
                ckan_calls,
                ckan_ms,
                query_len,
                query_hash,
                error = error.as_deref(),
            )
        };
    }
    match status {
        500.. => line!(error),
        400..=499 => line!(warn),
        _ => line!(info),
    }
    drop(span);
    response
}

/// Makes the trace of the caller the parent of the span of the request.
fn set_parent(span: &tracing::Span, incoming: Option<&(String, String, String)>) {
    use opentelemetry::propagation::TextMapPropagator;
    use tracing_opentelemetry::OpenTelemetrySpanExt;

    let Some((trace, parent, flags)) = incoming else { return };
    let carrier =
        std::collections::HashMap::from([("traceparent".to_string(), format!("00-{trace}-{parent}-{flags}"))]);
    let parent = opentelemetry_sdk::propagation::TraceContextPropagator::new().extract(&carrier);
    let _ = span.set_parent(parent);
}

/// The `traceparent` for CKAN: with export on, the one of our own span (so that CKAN's spans hang under it); without,
/// the trace that came in with a span id of our own, or a new trace.
fn outgoing_traceparent(span: &tracing::Span, otel: bool, incoming: Option<&(String, String, String)>) -> String {
    if otel {
        use opentelemetry::trace::TraceContextExt;
        use tracing_opentelemetry::OpenTelemetrySpanExt;

        let context = span.context();
        let span_context = context.span().span_context().clone();
        if span_context.is_valid() {
            return format!(
                "00-{}-{}-{:02x}",
                span_context.trace_id(),
                span_context.span_id(),
                span_context.trace_flags().to_u8()
            );
        }
    }
    match incoming {
        Some((trace, _, flags)) => format!("00-{trace}-{}-{flags}", random_hex(8)),
        None => format!("00-{}-{}-01", random_hex(16), random_hex(8)),
    }
}

fn otlp_enabled() -> bool {
    variable("OTLP_EXPORT_ENABLED").is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
        && !variable("OTEL_SDK_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

/// The endpoint of the OTLP/gRPC export: the standard variables, else the one the Container Apps OpenTelemetry agent
/// puts in the environment.
fn otlp_endpoint() -> Option<String> {
    variable("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
        .or_else(|| variable("OTEL_EXPORTER_OTLP_ENDPOINT"))
        .or_else(|| variable("CONTAINERAPP_OTEL_TRACING_GRPC_ENDPOINT"))
}

/// A log layer that writes to `writer`: JSON with the fields of an event at the top level, or text.
pub fn log_layer<S, W>(json: bool, writer: W) -> Box<dyn Layer<S> + Send + Sync>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    if json {
        tracing_subscriber::fmt::layer()
            .json()
            .flatten_event(true)
            .with_current_span(false)
            .with_span_list(false)
            .with_target(false)
            .with_writer(writer)
            .boxed()
    } else {
        tracing_subscriber::fmt::layer().with_target(false).with_writer(writer).boxed()
    }
}

/// Sets up logging for the process, and the export of traces when `OTLP_EXPORT_ENABLED` is true and an endpoint is
/// known. Returns the provider, to flush on shutdown.
///
/// The Container Apps managed OpenTelemetry agent takes OTLP over gRPC only, on the endpoint it puts in
/// `OTEL_EXPORTER_OTLP_ENDPOINT` or `CONTAINERAPP_OTEL_TRACING_GRPC_ENDPOINT`.
pub fn init_tracing() -> Option<opentelemetry_sdk::trace::SdkTracerProvider> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let json = !variable("LOG_FORMAT").is_some_and(|v| v.eq_ignore_ascii_case("text"));
    let registry = tracing_subscriber::registry().with(filter).with(log_layer(json, std::io::stdout));

    let provider = if otlp_enabled() { otlp_provider() } else { None };
    match &provider {
        Some(provider) => {
            use opentelemetry::trace::TracerProvider;
            let tracer = provider.tracer("healthri-discovery-service");
            registry.with(tracing_opentelemetry::layer().with_tracer(tracer)).init();
        }
        None => registry.init(),
    }
    if otlp_enabled() && provider.is_none() {
        tracing::warn!(
            "OTLP_EXPORT_ENABLED is true but no OTLP endpoint is set or the exporter failed: no traces are exported"
        );
    }
    provider
}

fn otlp_provider() -> Option<opentelemetry_sdk::trace::SdkTracerProvider> {
    use opentelemetry_otlp::{SpanExporter, WithExportConfig};
    use opentelemetry_sdk::Resource;

    let endpoint = otlp_endpoint()?;
    let exporter = SpanExporter::builder().with_tonic().with_endpoint(endpoint).build().ok()?;
    let service_name = variable("OTEL_SERVICE_NAME").unwrap_or_else(|| "catalog-discovery".into());
    let resource = Resource::builder().with_service_name(service_name).build();
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(resource)
        .build();
    opentelemetry::global::set_tracer_provider(provider.clone());
    Some(provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> Option<IpAddr> {
        Some(text.parse().unwrap())
    }

    #[test]
    fn addresses_are_shortened_to_the_network() {
        assert_eq!(IpMode::Truncate.apply(ip("203.0.113.77")).as_deref(), Some("203.0.113.0"));
        assert_eq!(
            IpMode::Truncate.apply(ip("2001:db8:abcd:1234:5678:9abc:def0:1")).as_deref(),
            Some("2001:db8:abcd::")
        );
        assert_eq!(IpMode::Truncate.apply(ip("::ffff:203.0.113.77")).as_deref(), Some("203.0.113.0"));
        assert_eq!(IpMode::Full.apply(ip("203.0.113.77")).as_deref(), Some("203.0.113.77"));
        assert_eq!(IpMode::None.apply(ip("203.0.113.77")), None);
        assert_eq!(IpMode::Truncate.apply(None), None);
    }

    #[test]
    fn the_mode_is_truncate_unless_it_says_otherwise() {
        assert_eq!(IpMode::parse(None), IpMode::Truncate);
        assert_eq!(IpMode::parse(Some("garbage")), IpMode::Truncate);
        assert_eq!(IpMode::parse(Some("FULL")), IpMode::Full);
        assert_eq!(IpMode::parse(Some("none")), IpMode::None);
    }

    #[test]
    fn the_client_is_the_entry_the_first_untrusted_proxy_added() {
        let peer = ip("10.0.0.1");
        assert_eq!(client_ip(Some("a, 8.8.8.8, 9.9.9.9"), peer, 1), ip("9.9.9.9"));
        assert_eq!(client_ip(Some("7.7.7.7, 8.8.8.8, 9.9.9.9"), peer, 2), ip("8.8.8.8"));
        assert_eq!(client_ip(Some("1.2.3.4"), peer, 1), ip("1.2.3.4"));
        assert_eq!(client_ip(Some("1.2.3.4:5555"), peer, 1), ip("1.2.3.4"));
        assert_eq!(client_ip(Some("[2001:db8::1]:5555"), peer, 1), ip("2001:db8::1"));
    }

    #[test]
    fn what_the_client_says_itself_is_not_believed() {
        let peer = ip("10.0.0.1");
        assert_eq!(client_ip(Some("6.6.6.6, 1.2.3.4"), peer, 1), ip("1.2.3.4"));
        assert_eq!(client_ip(Some("6.6.6.6"), peer, 0), peer);
        assert_eq!(client_ip(Some("6.6.6.6"), peer, 2), peer, "fewer entries than trusted proxies");
        assert_eq!(client_ip(None, peer, 1), peer);
        assert_eq!(client_ip(Some("unknown"), peer, 1), peer);
        assert_eq!(client_ip(Some(""), None, 1), None);
    }

    #[test]
    fn a_traceparent_must_be_valid_to_be_used() {
        let valid = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        assert_eq!(
            parse_traceparent(valid),
            Some(("4bf92f3577b34da6a3ce929d0e0e4736".into(), "00f067aa0ba902b7".into(), "01".into()))
        );
        for invalid in [
            "",
            "00-abc-def-01",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra",
        ] {
            assert_eq!(parse_traceparent(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn an_error_is_cut_short_and_has_no_credentials_in_a_url() {
        let text =
            "error sending request for url (https://user:s3cr3t@ckan.internal:5000/api/3/action/x?id=1): refused";
        let ErrorLog(clean) = ErrorLog::of(text);
        assert_eq!(
            clean,
            "error sending request for url (https://***@ckan.internal:5000/api/3/action/x?id=1): refused"
        );
        assert_eq!(ErrorLog::of(&"x".repeat(500)).0.len(), 200);
        assert_eq!(ErrorLog::of("Dataset a@b not found").0, "Dataset a@b not found");
    }

    #[test]
    fn the_hash_of_a_search_does_not_show_the_text() {
        let logged = SearchLog::of(Some("  Diabetes "));
        assert_eq!(logged.query_len, 11);
        assert_eq!(logged.query_hash.len(), 16);
        assert!(!logged.query_hash.contains("diabetes"));
        assert_eq!(SearchLog::of(None).query_len, 0);
    }
}
