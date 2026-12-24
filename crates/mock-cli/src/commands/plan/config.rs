//! The versioned send format is independent of the mock-server config.
use anyhow::{Context, Result, bail, ensure};
use mock_http::outbound::{BODY_LIMIT, Outbound, OutboundClient, Reply, Soap};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::SystemTime,
};
use tokio::io::AsyncReadExt;

pub type Vars = BTreeMap<String, String>;

#[derive(Deserialize, serde::Serialize, JsonSchema)]
pub enum Forever {
    #[serde(rename = "forever")]
    Forever,
}

#[derive(Deserialize, serde::Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Repeat {
    Count(NonZeroU32),
    Unlimited(Forever),
}
impl Default for Repeat {
    fn default() -> Self {
        Self::Count(NonZeroU32::MIN)
    }
}
impl Repeat {
    pub fn count(&self) -> Option<u32> {
        match self {
            Self::Count(n) => Some(n.get()),
            Self::Unlimited(_) => None,
        }
    }
}

#[derive(Deserialize, serde::Serialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    #[default]
    Stop,
    Continue,
}

#[derive(Deserialize, serde::Serialize, JsonSchema)]
pub enum Version {
    #[serde(rename = "1.1")]
    V11,
    #[serde(rename = "1.2")]
    V12,
}

#[derive(Deserialize, serde::Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Optional editor schema reference. Never fetched by the client.
    #[serde(rename = "$schema")]
    pub schema_ref: Option<String>,
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// RFC 3339 timestamp with Z or a numeric UTC offset.
    pub start_at: Option<String>,
    /// One-time delay from launch or start_at.
    #[serde(default)]
    pub delay_ms: u32,
    #[serde(default)]
    pub repeat: Repeat,
    /// Wait after a round completes.
    pub interval_ms: Option<u32>,
    /// Fixed start cadence. Missed slots are skipped.
    pub period_ms: Option<NonZeroU32>,
    pub timeout_ms: Option<NonZeroU32>,
    #[serde(default)]
    pub on_error: OnError,
    #[schemars(length(min = 1))]
    pub requests: Vec<Step>,
}

#[derive(Deserialize, serde::Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[schemars(regex(pattern = r"^[A-Za-z0-9_-]+$"))]
    pub id: String,
    pub url: String,
    pub method: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub soap: Option<Version>,
    pub action: Option<String>,
    pub body: Option<String>,
    pub json_body: Option<Value>,
    pub body_file: Option<PathBuf>,
    #[serde(skip)]
    file_bytes: Option<Vec<u8>>,
    pub timeout_ms: Option<NonZeroU32>,
    /// Wait once on entering this step in each round.
    #[serde(default)]
    pub delay_ms: u32,
    pub repeat: Option<NonZeroU32>,
    #[serde(default)]
    pub interval_ms: u32,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub retry_delay_ms: u32,
    #[schemars(range(min = 100, max = 599))]
    pub expect_status: Option<u16>,
    /// Variable name to JSON Pointer in the successful response.
    #[serde(default)]
    pub capture: BTreeMap<String, String>,
}

pub struct Loaded {
    pub plan: Plan,
    pub client: OutboundClient,
    pub start: Option<SystemTime>,
}

async fn read(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        tokio::fs::metadata(path)
            .await
            .with_context(|| format!("Cannot read {}", path.display()))?
            .is_file(),
        "Expected a regular file: {}",
        path.display()
    );
    let file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("Cannot open {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(BODY_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= BODY_LIMIT,
        "File exceeds 8 MiB: {}",
        path.display()
    );
    Ok(bytes)
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

impl Loaded {
    pub async fn load(path: &Path) -> Result<Self> {
        let mut plan: Plan =
            serde_json::from_slice(&read(path).await?).context("Invalid send JSON")?;
        ensure!(plan.version == 1, "Expected send version 1");
        ensure!(!plan.requests.is_empty(), "requests must not be empty");
        ensure!(
            plan.interval_ms.is_none() || plan.period_ms.is_none(),
            "Choose interval_ms or period_ms"
        );
        let start = plan
            .start_at
            .as_deref()
            .map(|s| chrono::DateTime::parse_from_rfc3339(s).map(SystemTime::from))
            .transpose()
            .context("start_at requires RFC 3339 with timezone")?;
        let mut ids = std::collections::HashSet::new();
        let mut vars = Vars::new();
        let client = OutboundClient::new().map_err(anyhow::Error::msg)?;
        let default_timeout = plan.timeout();
        for step in &mut plan.requests {
            ensure!(
                valid_name(&step.id) && ids.insert(step.id.clone()),
                "Invalid or duplicate request id {:?}",
                step.id
            );
            step.prepare(path, &client, &mut vars, default_timeout)
                .await
                .with_context(|| format!("Request {}", step.id))?;
        }
        Ok(Self {
            plan,
            client,
            start,
        })
    }
}
impl Plan {
    pub fn timeout(&self) -> u32 {
        self.timeout_ms.map_or(10000, NonZeroU32::get)
    }
}

pub struct Prepared {
    pub url: String,
    pub headers: Vec<String>,
    pub body: Option<Vec<u8>>,
}
impl Step {
    pub fn times(&self) -> u32 {
        self.repeat.map_or(1, NonZeroU32::get)
    }
    pub fn method(&self) -> &str {
        self.method
            .as_deref()
            .unwrap_or(if self.soap.is_some() { "POST" } else { "GET" })
    }

    async fn prepare(
        &mut self,
        path: &Path,
        client: &OutboundClient,
        vars: &mut Vars,
        timeout: u32,
    ) -> Result<()> {
        ensure!(
            [
                self.body.is_some(),
                self.json_body.is_some(),
                self.body_file.is_some()
            ]
            .into_iter()
            .filter(|b| *b)
            .count()
                <= 1,
            "Choose one of body, json_body, body_file"
        );
        ensure!(
            self.soap.is_none() || self.json_body.is_none(),
            "SOAP requires XML"
        );
        ensure!(
            self.expect_status.is_none_or(|s| (100..=599).contains(&s)),
            "Invalid expect_status"
        );
        let (scheme, rest) = self
            .url
            .split_once("://")
            .context("Expected absolute HTTP(S) URL")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        ensure!(
            !authority.trim().is_empty()
                && !authority.contains("{{")
                && !scheme.contains("{{")
                && !rest.contains(['#', '\\']),
            "Use a fixed HTTP(S) host and put variables only in the URL path or query"
        );
        if let Some(file) = &self.body_file {
            self.file_bytes =
                Some(read(&path.parent().unwrap_or(Path::new(".")).join(file)).await?);
        }
        for name in self.headers.keys() {
            ensure!(!name.contains(':'), "Invalid header name")
        }
        let mut prepared = self.render(vars)?;
        client
            .validate(self.outbound(&mut prepared, timeout))
            .map_err(anyhow::Error::msg)?;
        for (key, pointer) in &self.capture {
            ensure!(
                valid_name(key) && !vars.contains_key(key),
                "Invalid or duplicate capture name {key:?}"
            );
            ensure!(
                pointer.is_empty() || pointer.starts_with('/'),
                "Expected JSON Pointer for {key}"
            );
            let mut chars = pointer.chars();
            while let Some(c) = chars.next() {
                ensure!(
                    c != '~' || matches!(chars.next(), Some('0' | '1')),
                    "Invalid JSON Pointer escape for {key}"
                );
            }
            vars.insert(key.clone(), "sample".into());
        }
        Ok(())
    }

    pub fn render(&self, vars: &Vars) -> Result<Prepared> {
        let url = expand(&self.url, vars, true)?;
        let mut headers = Vec::new();
        for (name, value) in &self.headers {
            headers.push(format!("{name}: {}", expand(value, vars, false)?));
        }
        let body = if let Some(json) = &self.json_body {
            let mut json = json.clone();
            let mut budget = BODY_LIMIT;
            expand_json(&mut json, vars, &mut budget)?;
            Some(serde_json::to_vec(&json)?)
        } else if let Some(text) = &self.body {
            Some(expand(text, vars, false)?.into_bytes())
        } else {
            self.file_bytes.clone()
        };
        Ok(Prepared { url, headers, body })
    }

    pub fn outbound<'a>(&'a self, p: &'a mut Prepared, timeout: u32) -> Outbound<'a> {
        Outbound {
            url: &p.url,
            method: self.method(),
            headers: &p.headers,
            body: p.body.take(),
            soap: self.soap.as_ref().map(|v| match v {
                Version::V11 => Soap::V11,
                Version::V12 => Soap::V12,
            }),
            action: self.action.as_deref(),
            timeout_ms: self.timeout_ms.map_or(timeout, NonZeroU32::get).into(),
        }
    }

    pub fn extract(&self, reply: &Reply) -> Result<Vars> {
        let mut values = Vars::new();
        let mut remaining = BODY_LIMIT;
        if self.capture.is_empty() {
            return Ok(values);
        }
        let json: Value = serde_json::from_slice(&reply.body).context("Capture requires JSON")?;
        for (name, pointer) in &self.capture {
            let value = match json.pointer(pointer) {
                Some(Value::String(s)) => s.clone(),
                Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
                _ => bail!("Missing or non-scalar capture {name}"),
            };
            remaining = remaining
                .checked_sub(value.len())
                .context("Captured values exceed 8 MiB")?;
            values.insert(name.clone(), value);
        }
        Ok(values)
    }
}

fn expand(mut text: &str, vars: &Vars, url: bool) -> Result<String> {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let mut result = String::new();
    while let Some((prefix, rest)) = text.split_once("{{") {
        result.push_str(prefix);
        let (name, tail) = rest.split_once("}}").context("Unclosed variable")?;
        let value = vars
            .get(name)
            .with_context(|| format!("Unknown or unavailable variable {name:?}"))?;
        if url {
            result.extend(utf8_percent_encode(value, NON_ALPHANUMERIC));
        } else {
            result.push_str(value);
        }
        ensure!(result.len() <= BODY_LIMIT, "Expanded value exceeds 8 MiB");
        text = tail;
    }
    result.push_str(text);
    Ok(result)
}
fn expand_json(json: &mut Value, vars: &Vars, budget: &mut usize) -> Result<()> {
    match json {
        Value::String(s) => {
            *s = expand(s, vars, false)?;
            *budget = budget
                .checked_sub(s.len())
                .context("Expanded JSON exceeds 8 MiB")?;
        }
        Value::Array(items) => {
            for v in items {
                expand_json(v, vars, budget)?
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                expand_json(v, vars, budget)?
            }
        }
        _ => {}
    }
    Ok(())
}
