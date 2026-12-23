//! Who may use the API. Three doors: Home Assistant's own ingress proxy, the access token, and
//! this machine itself when the server listens on loopback only.
use axum::Json;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The Supervisor's ingress proxy. It has signed the person in before a request leaves it.
pub const INGRESS_PROXY: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 30, 32, 2));
/// A shorter token is refused: this API can run a pump.
pub const MIN_TOKEN: usize = 16;
const COOKIE: &str = "crop_steering_session";
const SESSION: Duration = Duration::from_secs(30 * 24 * 3600);
const WRONG_TOKEN_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct Auth {
    token: Option<Arc<str>>,
    /// Listening on loopback only.
    local: bool,
    /// Running as a Home Assistant add-on.
    ingress: bool,
    demo: bool,
    sessions: Arc<Mutex<HashMap<String, Instant>>>,
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// "host:port" of a Host header or an Origin, without a scheme's own port.
fn authority(value: &str) -> &str {
    let v = value
        .strip_prefix("http://")
        .map(|r| r.strip_suffix(":80").unwrap_or(r))
        .or_else(|| {
            value
                .strip_prefix("https://")
                .map(|r| r.strip_suffix(":443").unwrap_or(r))
        });
    v.unwrap_or(value)
}

fn is_loopback_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

impl Auth {
    pub fn new(token: Option<String>, local: bool, ingress: bool, demo: bool) -> Self {
        Self {
            token: token
                .map(|t| t.trim().to_string())
                .filter(|t| t.len() >= MIN_TOKEN)
                .map(Into::into),
            local,
            ingress,
            demo,
            sessions: Arc::default(),
        }
    }

    /// Nobody can pass: reachable from the network with no token set.
    pub fn is_locked(&self) -> bool {
        self.token.is_none() && !self.local && !self.ingress && !self.demo
    }

    fn session_ok(&self, headers: &HeaderMap) -> bool {
        let Some(id) = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        else {
            return false;
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.retain(|_, until| *until > Instant::now());
        sessions.contains_key(id)
    }

    fn check(&self, method: &Method, headers: &HeaderMap, peer: IpAddr) -> Result<(), Denied> {
        if self.ingress
            && peer.to_canonical() == INGRESS_PROXY
            && headers.contains_key("x-ingress-path")
        {
            return Ok(());
        }
        if let Some(token) = &self.token
            && let Some(given) =
                text(headers, header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer "))
        {
            return if same(given.trim(), token) {
                Ok(())
            } else {
                Err(Denied::WrongToken)
            };
        }

        // From here a browser may be sending what another site told it to.
        let host = text(headers, header::HOST).unwrap_or("");
        let upgrade = headers.contains_key(header::UPGRADE);
        let reads = matches!(*method, Method::GET | Method::HEAD);
        if (upgrade || !reads)
            && let Some(origin) = text(headers, header::ORIGIN)
            && !authority(origin).eq_ignore_ascii_case(authority(host))
        {
            return Err(Denied::OtherSite);
        }
        if self.token.is_some() {
            return if self.session_ok(headers) {
                Ok(())
            } else {
                Err(Denied::NoToken)
            };
        }
        if self.local {
            // Another site's name pointed at 127.0.0.1 is still another site.
            return if is_loopback_host(host) {
                Ok(())
            } else {
                Err(Denied::OtherSite)
            };
        }
        if self.demo {
            return Ok(());
        }
        Err(Denied::Locked)
    }
}

#[derive(Debug, PartialEq)]
enum Denied {
    NoToken,
    WrongToken,
    OtherSite,
    Locked,
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        let (status, code, msg) = match self {
            Self::NoToken => (
                StatusCode::UNAUTHORIZED,
                "login",
                "Sign in with the access token",
            ),
            Self::WrongToken => (StatusCode::UNAUTHORIZED, "login", "Wrong access token"),
            Self::OtherSite => (
                StatusCode::FORBIDDEN,
                "origin",
                "Refused: this request came from another site",
            ),
            Self::Locked => (
                StatusCode::UNAUTHORIZED,
                "locked",
                "This server can be reached from the network and has no access token. Set CROP_STEERING_TOKEN (16 characters or more) and restart it",
            ),
        };
        (status, Json(json!({ "error": msg, "code": code }))).into_response()
    }
}

pub async fn guard(
    State(auth): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    match auth.check(req.method(), req.headers(), peer.ip()) {
        Ok(()) => next.run(req).await,
        Err(denied) => {
            if denied == Denied::WrongToken {
                tokio::time::sleep(WRONG_TOKEN_DELAY).await;
            }
            denied.into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct Login {
    token: String,
}

/// Trades the token for a session cookie: a browser cannot put a header on a WebSocket.
pub async fn login(
    State(auth): State<Auth>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Response {
    let host = text(&headers, header::HOST).unwrap_or("");
    if text(&headers, header::ORIGIN)
        .is_some_and(|o| !authority(o).eq_ignore_ascii_case(authority(host)))
    {
        return Denied::OtherSite.into_response();
    }
    let Some(token) = &auth.token else {
        return Denied::Locked.into_response();
    };
    if !same(body.token.trim(), token) {
        tokio::time::sleep(WRONG_TOKEN_DELAY).await;
        return Denied::WrongToken.into_response();
    }
    let id = uuid::Uuid::new_v4().to_string();
    auth.sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone(), Instant::now() + SESSION);
    let cookie = format!(
        "{COOKIE}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        SESSION.as_secs()
    );
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "a-long-enough-test-token";
    const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10));

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| {
                (
                    header::HeaderName::from_bytes(k.as_bytes()).expect("header"),
                    v.parse().expect("value"),
                )
            })
            .collect()
    }

    #[test]
    fn a_network_address_without_a_token_lets_nobody_in() {
        let auth = Auth::new(None, false, false, false);
        assert!(auth.is_locked());
        let h = headers(&[("host", "box.lan:8080")]);
        assert_eq!(auth.check(&Method::GET, &h, LAN), Err(Denied::Locked));
        // Too short to stand between the network and a pump.
        assert!(Auth::new(Some("short".into()), false, false, false).is_locked());
    }

    #[test]
    fn the_token_must_match() {
        let auth = Auth::new(Some(TOKEN.into()), false, false, false);
        let with = |t: &str| {
            headers(&[
                ("host", "box.lan"),
                ("authorization", &format!("Bearer {t}")),
            ])
        };
        assert_eq!(auth.check(&Method::POST, &with(TOKEN), LAN), Ok(()));
        assert_eq!(
            auth.check(&Method::POST, &with("a-long-enough-test-tokem"), LAN),
            Err(Denied::WrongToken)
        );
        assert_eq!(
            auth.check(&Method::GET, &headers(&[("host", "box.lan")]), LAN),
            Err(Denied::NoToken)
        );
    }

    #[test]
    fn ingress_headers_count_only_from_the_supervisor_and_only_in_the_add_on() {
        let h = headers(&[("host", "x"), ("x-ingress-path", "/api/hassio_ingress/abc")]);
        let addon = Auth::new(None, false, true, false);
        assert_eq!(addon.check(&Method::POST, &h, INGRESS_PROXY), Ok(()));
        assert_eq!(addon.check(&Method::POST, &h, LAN), Err(Denied::Locked));
        assert_eq!(
            addon.check(&Method::POST, &headers(&[("host", "x")]), INGRESS_PROXY),
            Err(Denied::Locked)
        );
        let plain = Auth::new(None, false, false, false);
        assert_eq!(
            plain.check(&Method::POST, &h, INGRESS_PROXY),
            Err(Denied::Locked)
        );
    }

    #[test]
    fn another_site_in_the_same_browser_is_refused_on_loopback() {
        let auth = Auth::new(None, true, false, false);
        let me = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let own = headers(&[
            ("host", "127.0.0.1:8080"),
            ("origin", "http://127.0.0.1:8080"),
        ]);
        assert_eq!(auth.check(&Method::POST, &own, me), Ok(()));
        let cross = headers(&[
            ("host", "127.0.0.1:8080"),
            ("origin", "https://example.com"),
        ]);
        assert_eq!(
            auth.check(&Method::POST, &cross, me),
            Err(Denied::OtherSite)
        );
        let socket = headers(&[
            ("host", "127.0.0.1:8080"),
            ("origin", "https://example.com"),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            auth.check(&Method::GET, &socket, me),
            Err(Denied::OtherSite)
        );
        let rebound = headers(&[("host", "example.com:8080")]);
        assert_eq!(
            auth.check(&Method::GET, &rebound, me),
            Err(Denied::OtherSite)
        );
        assert_eq!(
            auth.check(&Method::GET, &headers(&[("host", "[::1]:8080")]), me),
            Ok(())
        );
    }
}
