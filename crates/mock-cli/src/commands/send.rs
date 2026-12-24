//! Input and output shared by the command line and request editor.
use clap::Args;
use mock_http::outbound::{BODY_LIMIT, Outbound, Reply, Soap};
use std::{io::Write, path::PathBuf, process::ExitCode};
use tokio::io::AsyncReadExt;

#[derive(Args, Debug, Clone, Default)]
pub struct SendArgs {
    /// Run a JSON request plan instead of a single request.
    #[arg(short,long,value_name="PATH", conflicts_with_all=["url","method","headers","body","body_file","soap","action","timeout_ms"])]
    pub config: Option<PathBuf>,
    /// Validate the entire plan and referenced body files without sending.
    #[arg(long, requires = "config", conflicts_with = "tui")]
    pub check: bool,
    /// Print the JSON Schema for send plans.
    #[arg(long, exclusive = true)]
    pub schema: bool,
    /// Absolute HTTP(S) URL, including any query string.
    #[arg(required_unless_present_any = ["tui","config","schema"])]
    pub url: Option<String>,
    /// REST method (default GET). SOAP uses POST.
    #[arg(short = 'X', long)]
    pub method: Option<String>,
    /// Request header, repeatable.
    #[arg(short = 'H', long = "header", value_name = "NAME: VALUE")]
    pub headers: Vec<String>,
    /// Inline body or complete SOAP XML envelope.
    #[arg(short = 'd', long, conflicts_with = "body_file")]
    pub body: Option<String>,
    /// Read the request body from a file.
    #[arg(long, value_name = "PATH")]
    pub body_file: Option<PathBuf>,
    /// Send a SOAP envelope instead of REST.
    #[arg(long,value_parser=["1.1","1.2"])]
    pub soap: Option<String>,
    /// SOAP action URI without surrounding quotes.
    #[arg(long)]
    pub action: Option<String>,
    /// Overall HTTP timeout in milliseconds.
    #[arg(long, default_value_t = 10000)]
    pub timeout_ms: u64,
    /// Open the interactive editor without starting a server.
    #[arg(long)]
    pub tui: bool,
}

impl SendArgs {
    pub async fn execute(&self) -> Result<Reply, String> {
        let soap = match self.soap.as_deref() {
            Some("1.1") => Some(Soap::V11),
            Some("1.2") => Some(Soap::V12),
            None => None,
            _ => return Err("Expected SOAP 1.1 or 1.2".into()),
        };
        let method = self
            .method
            .as_deref()
            .unwrap_or(if soap.is_some() { "POST" } else { "GET" });
        let body = match (&self.body, &self.body_file) {
            (Some(_), Some(_)) => return Err("Clear either Body or File".into()),
            (_, Some(path)) => {
                let mut buf = Vec::new();
                let file = tokio::fs::File::open(path)
                    .await
                    .map_err(|e| format!("Cannot open body file: {e}"))?;
                file.take(BODY_LIMIT as u64 + 1)
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| format!("Cannot read body file: {e}"))?;
                Some(buf)
            }
            (body, None) => body.as_ref().map(|s| s.as_bytes().to_vec()),
        };
        Outbound {
            url: self.url.as_deref().unwrap_or(""),
            method,
            headers: &self.headers,
            body,
            soap,
            action: self.action.as_deref(),
            timeout_ms: self.timeout_ms,
        }
        .send()
        .await
    }

    pub fn run(self) -> ExitCode {
        let result = tokio::runtime::Runtime::new()
            .map_err(|e| e.to_string())
            .and_then(|rt| {
                rt.block_on(async {
                    if self.schema {
                        println!("{}", super::plan::schema());
                        return Ok(ExitCode::SUCCESS);
                    }
                    if let Some(path) = self.config {
                        return super::plan::run_file(path, self.check, self.tui)
                            .await
                            .map_err(|e| e.to_string());
                    }
                    if self.tui {
                        crate::tui::run_client(self)
                            .await
                            .map_err(|e| e.to_string())?;
                        return Ok(ExitCode::SUCCESS);
                    }
                    let reply = self.execute().await?;
                    eprintln!(
                        "HTTP {}  {} ms  {} bytes",
                        reply.status,
                        reply.elapsed.as_millis(),
                        reply.body.len()
                    );
                    for (name, value) in reply.headers {
                        eprintln!("{name}: {value}")
                    }
                    std::io::stdout()
                        .lock()
                        .write_all(&reply.body)
                        .map_err(|e| e.to_string())?;
                    Ok(if reply.status >= 400 {
                        ExitCode::FAILURE
                    } else {
                        ExitCode::SUCCESS
                    })
                })
            });
        result.unwrap_or_else(|error| {
            eprintln!("Request failed: {error}");
            ExitCode::FAILURE
        })
    }
}
