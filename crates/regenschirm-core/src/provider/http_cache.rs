//! Revalidating HTTP cache for providers whose terms require honouring
//! `Expires`/`Last-Modified` (MET Norway) or whose national feed is large
//! and rarely changes (GeoSphere WarnAPI `getWarnstatus`).

use crate::api::ApiResult;
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct CacheEntry {
    expires_at: Instant,
    inserted_at: Instant,
    last_modified: Option<String>,
    body: String,
}

static HTTP_CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
const MAX_HTTP_CACHE: usize = 64;
const MAX_HTTP_CACHE_BYTES: usize = 32 * 1024 * 1024;

fn http_date_to_instant(s: &str) -> Option<Instant> {
    let dt = DateTime::parse_from_rfc2822(s).ok()?
        .with_timezone(&Utc);
    let secs = dt.signed_duration_since(Utc::now()).num_seconds();
    // A past Expires header means the entry is stale right away, not fresh
    // for a clamped minimum.
    if secs <= 0 {
        return Some(Instant::now());
    }
    Some(Instant::now() + Duration::seconds(secs).to_std().ok()?)
}

fn evict_http_cache(map: &mut HashMap<String, CacheEntry>, incoming_bytes: usize) {
    if map.len() >= MAX_HTTP_CACHE {
        map.retain(|_, entry| entry.expires_at > Instant::now());
    }
    let mut total: usize = map.values().map(|e| e.body.len()).sum();
    while !map.is_empty()
        && (map.len() >= MAX_HTTP_CACHE || total + incoming_bytes > MAX_HTTP_CACHE_BYTES)
    {
        let Some(oldest) = map.iter().min_by_key(|(_, e)| e.inserted_at).map(|(k, _)| k.clone())
        else { break };
        if let Some(removed) = map.remove(&oldest) {
            total = total.saturating_sub(removed.body.len());
        }
    }
}

/// GET with an `Expires`-aware cache and `If-Modified-Since` revalidation.
/// A 304 refreshes the expiry and serves the cached body; without an
/// `Expires` header the entry lives for 10 minutes.
pub(crate) fn revalidating_get(url: &str, limit: u64) -> ApiResult<String> {
    let cell = HTTP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let (cached_body, last_modified) = {
        let guard = cell.lock().unwrap();
        match guard.get(url) {
            Some(e) if e.expires_at > Instant::now() => return Ok(e.body.clone()),
            Some(e) => (Some(e.body.clone()), e.last_modified.clone()),
            None => (None, None),
        }
    };
    let mut req = crate::api::http_agent().get(url);
    if let Some(lm) = &last_modified {
        req = req.header("If-Modified-Since", lm.as_str());
    }
    let mut resp = req
        .call()
        .map_err(|e| format!("request failed: {e}"))?;
    if resp.status().as_u16() == 304 {
        if let Some(body) = cached_body {
            // Refresh expiry from the 304 response when offered.
            let expires = resp.headers().get("Expires")
                .and_then(|v| v.to_str().ok())
                .and_then(http_date_to_instant)
                .unwrap_or_else(|| Instant::now() + Duration::seconds(600).to_std().unwrap());
            if let Some(entry) = cell.lock().unwrap().get_mut(url) {
                entry.expires_at = expires;
            }
            return Ok(body);
        }
        return Err("request failed: 304 without cache".into());
    }
    let expires_hdr = resp.headers().get("Expires")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let lastmod_hdr = resp.headers().get("Last-Modified")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let body = resp.body_mut()
        .with_config()
        .limit(limit)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|e| format!("read failed: {e}"))?;
    let expires = expires_hdr.as_deref()
        .and_then(http_date_to_instant)
        .unwrap_or_else(|| Instant::now() + Duration::seconds(600).to_std().unwrap());
    if body.len() <= MAX_HTTP_CACHE_BYTES {
        let mut map = cell.lock().unwrap();
        evict_http_cache(&mut map, body.len());
        map.insert(url.to_string(), CacheEntry {
            expires_at: expires,
            inserted_at: Instant::now(),
            last_modified: lastmod_hdr,
            body: body.clone(),
        });
    }
    Ok(body)
}

#[cfg(test)]
fn expire_cached(url: &str) {
    let cell = HTTP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(entry) = cell.lock().unwrap().get_mut(url) {
        entry.expires_at = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn past_expires_headers_are_not_clamped_fresh() {
        let past = http_date_to_instant("Wed, 21 Oct 2015 07:28:00 GMT").expect("date");
        assert!(past <= Instant::now());
        let future = http_date_to_instant("Wed, 21 Oct 2099 07:28:00 GMT").expect("date");
        assert!(future > Instant::now() + Duration::hours(1).to_std().unwrap());
    }

    #[test]
    fn cache_reuses_expires_and_revalidates_with_304() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 { break; }
                    head.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&head).to_ascii_lowercase();
                assert_eq!(i == 1, request.contains("if-modified-since"));
                if i == 0 {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nExpires: Wed, 21 Oct 2099 07:28:00 GMT\r\nConnection: close\r\n\r\npayload",
                    );
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 304 Not Modified\r\nExpires: Wed, 21 Oct 2099 07:28:00 GMT\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        assert_eq!(revalidating_get(&url, 1024).unwrap(), "payload");
        // Still inside Expires: no second request.
        assert_eq!(revalidating_get(&url, 1024).unwrap(), "payload");
        expire_cached(&url);
        assert_eq!(revalidating_get(&url, 1024).unwrap(), "payload");
        server.join().unwrap();
    }
}
