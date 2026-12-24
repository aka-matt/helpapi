//! Direct API requests. These never pass through the mock routing engine.
use reqwest::{
    Client, Method, Request, Url,
    header::{CONTENT_TYPE, HeaderName, HeaderValue},
};
use std::time::{Duration, Instant};

pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Soap {
    V11,
    V12,
}

pub struct Outbound<'a> {
    pub url: &'a str,
    pub method: &'a str,
    pub headers: &'a [String],
    pub body: Option<Vec<u8>>,
    pub soap: Option<Soap>,
    pub action: Option<&'a str>,
    pub timeout_ms: u64,
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub elapsed: Duration,
}

fn transport_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "Request timed out".into()
    } else {
        err.without_url().to_string()
    }
}

impl Outbound<'_> {
    fn build(self, client: &Client) -> Result<Request, String> {
        let url = Url::parse(self.url).map_err(|_| "Expected an absolute HTTP(S) URL")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Use HTTP(S) without embedded credentials".into());
        }
        let method = Method::from_bytes(self.method.to_ascii_uppercase().as_bytes())
            .map_err(|_| "Invalid HTTP method")?;
        if self.timeout_ms == 0 {
            return Err("Timeout must be positive".into());
        }
        let mut req = client
            .request(method.clone(), url)
            .timeout(Duration::from_millis(self.timeout_ms))
            .build()
            .map_err(transport_error)?;
        for (i, line) in self.headers.iter().enumerate() {
            let invalid = || format!("Invalid header #{} (expected Name: value)", i + 1);
            if line.contains(['\r', '\n']) {
                return Err(invalid());
            }
            let (name, value) = line.split_once(':').ok_or_else(invalid)?;
            let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| invalid())?;
            if matches!(name.as_str(), "content-length" | "transfer-encoding") {
                return Err("Body framing headers are managed automatically".into());
            }
            if self.soap.is_some() && matches!(name.as_str(), "content-type" | "soapaction") {
                return Err("SOAP sets Content-Type and SOAPAction automatically".into());
            }
            let mut value = HeaderValue::from_str(value.trim()).map_err(|_| invalid())?;
            value.set_sensitive(matches!(
                name.as_str(),
                "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
            ));
            req.headers_mut().append(name, value);
        }
        if let Some(version) = self.soap {
            if method != Method::POST {
                return Err("SOAP requires POST".into());
            }
            let xml = self
                .body
                .as_deref()
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("");
            if xml.trim().is_empty() {
                return Err("Provide a complete UTF-8 SOAP envelope".into());
            }
            let action = self.action.unwrap_or("");
            if action.contains(['"', '\\']) || action.chars().any(char::is_control) {
                return Err("Invalid SOAP action".into());
            }
            let content_type = match version {
                Soap::V11 => {
                    let quoted = HeaderValue::from_str(&format!("\"{action}\""))
                        .map_err(|_| "Invalid SOAP action")?;
                    req.headers_mut().insert("soapaction", quoted);
                    "text/xml; charset=utf-8".to_owned()
                }
                Soap::V12 => {
                    let mut ct = String::from("application/soap+xml; charset=utf-8");
                    if !action.is_empty() {
                        ct.push_str(&format!("; action=\"{action}\""))
                    }
                    ct
                }
            };
            req.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_str(&content_type).map_err(|_| "Invalid SOAP action")?,
            );
        } else if self.action.is_some() {
            return Err("SOAP action requires SOAP mode".into());
        } else if let Some(body) = &self.body {
            let ct = if serde_json::from_slice::<serde_json::Value>(body).is_ok() {
                "application/json"
            } else if std::str::from_utf8(body).is_ok() {
                "text/plain; charset=utf-8"
            } else {
                "application/octet-stream"
            };
            req.headers_mut()
                .entry(CONTENT_TYPE)
                .or_insert(HeaderValue::from_static(ct));
        }
        if let Some(body) = self.body {
            if body.len() > BODY_LIMIT {
                return Err("Request exceeds 8 MiB".into());
            }
            *req.body_mut() = Some(body.into());
        }
        Ok(req)
    }

    pub async fn send(self) -> Result<Reply, String> {
        OutboundClient::new()?.send(self).await
    }
}

/// One connection pool per plan. No cookies or automatic redirects between steps.
#[derive(Clone)]
pub struct OutboundClient(Client);
impl OutboundClient {
    pub fn new() -> Result<Self, String> {
        Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map(Self)
            .map_err(transport_error)
    }

    pub fn validate(&self, request: Outbound<'_>) -> Result<(), String> {
        request.build(&self.0).map(drop)
    }

    pub async fn send(&self, request: Outbound<'_>) -> Result<Reply, String> {
        let request = request.build(&self.0)?;
        let start = Instant::now();
        let mut response = self.0.execute(request).await.map_err(transport_error)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = match name.as_str() {
                    "authorization" | "proxy-authorization" | "cookie" | "set-cookie" => {
                        "***MASKED***"
                    }
                    _ => value.to_str().unwrap_or("<binary>"),
                };
                (name.to_string(), value.to_string())
            })
            .collect();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len() + chunk.len() > BODY_LIMIT {
                return Err("Response exceeds 8 MiB".into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Reply {
            status,
            headers,
            body,
            elapsed: start.elapsed(),
        })
    }
}
