use std::sync::Arc;

use tauri::http::{Method, Request, Response, StatusCode};

use crate::host::Host;

pub fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

pub fn serve<F>(host: Arc<Host>, request: Request<Vec<u8>>, reply: F)
where
    F: FnOnce(Response<Vec<u8>>) + Send + 'static,
{
    #[cfg(debug_assertions)]
    if let Some(response) = crate::plugins::serve::dev_report_response(&request) {
        reply(response);
        return;
    }
    tauri::async_runtime::spawn_blocking(move || reply(respond(&host, &request)));
}

fn respond(host: &Host, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    if !matches!(request.method(), &Method::GET | &Method::HEAD) || request.uri().query().is_some()
    {
        return not_found();
    }
    let Ok((mime, bytes)) = host.media_response(request.uri().path()) else {
        return not_found();
    };
    let head_only = request.method() == Method::HEAD;
    let policy = content_security_policy(&mime);
    let total = bytes.len();

    if let Some(range_header) = request
        .headers()
        .get("range")
        .and_then(|value| value.to_str().ok())
    {
        let Some((start, end)) = parse_byte_range(range_header, total) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("Content-Range", format!("bytes */{total}"))
                .header("Accept-Ranges", "bytes")
                .header("Cache-Control", "no-store")
                .header("X-Content-Type-Options", "nosniff")
                .body(Vec::new())
                .unwrap_or_else(|_| not_found());
        };
        let len = end - start + 1;
        let body = if head_only {
            Vec::new()
        } else {
            bytes[start..=end].to_vec()
        };
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header("Content-Type", mime)
            .header("Content-Length", len.to_string())
            .header("Content-Range", format!("bytes {start}-{end}/{total}"))
            .header("Accept-Ranges", "bytes")
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .header("Referrer-Policy", "no-referrer")
            .header("Content-Security-Policy", policy)
            .body(body)
            .unwrap_or_else(|_| not_found());
    }

    let body = if head_only { Vec::new() } else { bytes };
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", mime)
        .header("Content-Length", total.to_string())
        .header("Accept-Ranges", "bytes")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", policy)
        .body(body)
        .unwrap_or_else(|_| not_found())
}

fn parse_byte_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();
    if start_str.is_empty() {
        let suffix: usize = end_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: usize = start_str.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_str.is_empty() {
        total - 1
    } else {
        end_str.parse::<usize>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

pub const HTML_REPORT_POLICY: &str = "sandbox allow-scripts; default-src 'none'; \
     script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; \
     media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; \
     base-uri 'none'; form-action 'none'";

pub const MEDIA_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

pub fn content_security_policy(mime: &str) -> &'static str {
    if mime.starts_with("text/html") {
        HTML_REPORT_POLICY
    } else {
        MEDIA_POLICY
    }
}

#[cfg(test)]
mod tests {
    use super::parse_byte_range;

    #[test]
    fn parses_standard_open_and_suffix_byte_ranges() {
        assert_eq!(parse_byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(parse_byte_range("bytes=-200", 1000), Some((800, 999)));
        assert_eq!(parse_byte_range("bytes=0-5000", 1000), Some((0, 999)));
        assert_eq!(parse_byte_range("bytes=1000-", 1000), None);
        assert_eq!(parse_byte_range("bytes=50-10", 1000), None);
        assert_eq!(parse_byte_range("bytes=0-10, 20-30", 1000), None);
        assert_eq!(parse_byte_range("bytes=-0", 1000), None);
        assert_eq!(parse_byte_range("bytes=0-0", 0), None);
    }
}
