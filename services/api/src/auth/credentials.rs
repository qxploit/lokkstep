//! Finding the access token in a request.
//!
//! Browsers send it in the httpOnly `lokkstep_session` cookie set by the
//! authentication front (apps/auth); desktop and mobile clients hold the token
//! themselves and send `Authorization: Bearer <token>`. Over WebSocket, clients
//! may also put it in the `connection_init` payload. The NestJS gateway reads
//! tokens with the same rules, so both layers agree on what a request carries.

use axum::http::{HeaderMap, Method, header};

/// Name of the session cookie set by apps/auth. Keep in sync with the
/// gateway (apps/api/src/auth/access-token.ts) and the auth front.
pub const SESSION_COOKIE: &str = "lokkstep_session";

/// Reads the token of an `Authorization: Bearer <token>` header (or `Bot
/// <token>`, the scheme bots use; bot tokens are recognised by their `lkb_`
/// prefix whatever the scheme). The scheme is case-insensitive (RFC 9110);
/// the token itself is not.
pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    let known_scheme = scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("bot");
    (known_scheme && !token.is_empty() && !token.contains(' ')).then(|| token.to_string())
}

/// Reads the `lokkstep_session` cookie from every `Cookie` header.
/// Parsed by hand: one cookie does not justify a cookie-jar dependency.
pub fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| name.trim() == SESSION_COOKIE)
        .map(|(_, value)| value.trim().trim_matches('"').to_string())
        .filter(|value| !value.is_empty())
}

/// Token of a plain HTTP request. The `Authorization` header wins over the
/// cookie: a client that sends a header chose that token explicitly.
///
/// CSRF guard: the cookie is only honoured on safe methods (GET/HEAD) or when
/// the body is JSON. A hostile page can make a browser send a cross-site
/// form POST *with* the cookie, but only as `text/plain`, `multipart/form-data`
/// or `application/x-www-form-urlencoded`; a JSON body needs a CORS preflight,
/// which only allowlisted origins pass. Bearer tokens are never sent
/// automatically by browsers, so they need no such check.
pub fn from_http_request(method: &Method, headers: &HeaderMap) -> Option<String> {
    if let Some(token) = bearer_token(headers) {
        return Some(token);
    }
    let is_safe_method = matches!(*method, Method::GET | Method::HEAD);
    if is_safe_method || has_json_body(headers) {
        session_cookie(headers)
    } else {
        None
    }
}

/// True when `Content-Type` is `application/json` (parameters allowed) or
/// `application/graphql-response+json`-style `+json` types.
fn has_json_body(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            let mime = value
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            mime == "application/json"
                || (mime.starts_with("application/") && mime.ends_with("+json"))
        })
        .unwrap_or(false)
}

/// Token sent in a GraphQL-over-WebSocket `connection_init` payload. Accepts
/// the shapes common clients use: `{"authorization": "Bearer <t>"}` (any key
/// case) or `{"token": "<t>"}`.
pub fn from_connection_init(payload: &serde_json::Value) -> Option<String> {
    let object = payload.as_object()?;
    for (key, value) in object {
        let Some(text) = value.as_str() else { continue };
        let text = text.trim();
        if key.eq_ignore_ascii_case("authorization") {
            let token = match text.split_once(' ') {
                Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer") => token.trim(),
                _ => text,
            };
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
        if key.eq_ignore_ascii_case("token") && !text.is_empty() {
            return Some(text.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use serde_json::json;

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(name.clone(), HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn reads_bearer_tokens_case_insensitively() {
        let h = headers(&[(header::AUTHORIZATION, "bearer abc.def.ghi")]);
        assert_eq!(bearer_token(&h).as_deref(), Some("abc.def.ghi"));
        let h = headers(&[(header::AUTHORIZATION, "Basic dXNlcjpwYXNz")]);
        assert_eq!(bearer_token(&h), None);
        let h = headers(&[(header::AUTHORIZATION, "Bearer ")]);
        assert_eq!(bearer_token(&h), None);
    }

    #[test]
    fn reads_the_session_cookie_among_others() {
        let h = headers(&[(
            header::COOKIE,
            "theme=dark; lokkstep_session=tok123; other=1",
        )]);
        assert_eq!(session_cookie(&h).as_deref(), Some("tok123"));
        let h = headers(&[(header::COOKIE, "lokkstep_session_old=nope")]);
        assert_eq!(session_cookie(&h), None);
    }

    #[test]
    fn header_wins_over_cookie() {
        let h = headers(&[
            (header::AUTHORIZATION, "Bearer from-header"),
            (header::COOKIE, "lokkstep_session=from-cookie"),
        ]);
        assert_eq!(
            from_http_request(&Method::POST, &h).as_deref(),
            Some("from-header")
        );
    }

    #[test]
    fn cookie_needs_a_json_body_on_unsafe_methods() {
        let cookie = (header::COOKIE, "lokkstep_session=tok");
        let json = headers(&[
            cookie.clone(),
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
        ]);
        assert_eq!(
            from_http_request(&Method::POST, &json).as_deref(),
            Some("tok")
        );

        // What a cross-site HTML form can send: the cookie is ignored.
        let form = headers(&[cookie.clone(), (header::CONTENT_TYPE, "text/plain")]);
        assert_eq!(from_http_request(&Method::POST, &form), None);
        let multipart = headers(&[
            cookie.clone(),
            (header::CONTENT_TYPE, "multipart/form-data; boundary=x"),
        ]);
        assert_eq!(from_http_request(&Method::POST, &multipart), None);

        // Reads are fine.
        let get = headers(&[cookie]);
        assert_eq!(
            from_http_request(&Method::GET, &get).as_deref(),
            Some("tok")
        );
    }

    #[test]
    fn reads_connection_init_payloads() {
        assert_eq!(
            from_connection_init(&json!({ "Authorization": "Bearer t1" })).as_deref(),
            Some("t1")
        );
        assert_eq!(
            from_connection_init(&json!({ "token": "t2" })).as_deref(),
            Some("t2")
        );
        assert_eq!(from_connection_init(&json!({})), None);
        assert_eq!(from_connection_init(&json!(null)), None);
    }
}
