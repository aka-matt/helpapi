//! Sequential request plans, shared by the CLI and TUI.
mod config;
use anyhow::{Context, Result};
use base64::Engine;
pub use config::Loaded;
use config::{OnError, Plan, Step, Vars};
use mock_http::outbound::Reply;
use std::{
    io::Write,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, SystemTime},
};
use tokio::time::{Instant, sleep_until};

pub fn schema() -> String {
    use serde_json::json;
    let mut schema = json!(schemars::schema_for!(Plan));
    schema["properties"]["start_at"]["format"] = json!("date-time");
    schema["not"] = json!({"required":["interval_ms","period_ms"]});
    schema["definitions"]["Step"]["allOf"] = json!([
        {"not":{"required":["body","json_body"]}},
        {"not":{"required":["body","body_file"]}},
        {"not":{"required":["json_body","body_file"]}},
        {"if":{"required":["soap"],"properties":{"soap":{"type":"string"}}},
         "then":{"anyOf":[{"required":["body"]},{"required":["body_file"]}]}}
    ]);
    serde_json::to_string_pretty(&schema).expect("serializable schema")
}

pub async fn run_file(path: PathBuf, check: bool, tui: bool) -> Result<ExitCode> {
    let loaded = Loaded::load(&path)
        .await
        .map_err(|e| anyhow::anyhow!("{}: {e:#}", path.display()))?;
    if check {
        println!(
            "Valid send plan: {} requests per round",
            loaded
                .plan
                .requests
                .iter()
                .map(|s| u64::from(s.times()))
                .sum::<u64>()
        );
        return Ok(ExitCode::SUCCESS);
    }
    if tui {
        crate::tui::run_plan(loaded).await?;
        return Ok(ExitCode::SUCCESS);
    }
    tokio::select! {
        result = loaded.run(print_event) => {
            let totals = result?;
            eprintln!("{} attempts, {} failed requests", totals.attempts, totals.failed);
            Ok(if totals.failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        signal = tokio::signal::ctrl_c() => {
            signal?;
            eprintln!("Plan cancelled");
            Ok(ExitCode::from(130))
        }
    }
}

pub enum Event<'a> {
    Wait(&'a str, Duration),
    Sending {
        round: u64,
        id: &'a str,
        index: u32,
        attempt: u64,
    },
    Response {
        round: u64,
        id: &'a str,
        index: u32,
        attempt: u64,
        reply: Option<&'a Reply>,
        error: Option<&'a str>,
    },
}

fn print_event(event: Event<'_>) -> Result<()> {
    match event {
        Event::Wait(label, d) => eprintln!("{label}: waiting {} ms", d.as_millis()),
        Event::Sending { .. } => {}
        Event::Response {
            round,
            id,
            index,
            attempt,
            reply,
            error,
        } => {
            let mut row = serde_json::json!({"round":round,"id":id,"index":index,"attempt":attempt,"ok":error.is_none(),"error":error});
            if let Some(r) = reply {
                row["status"] = r.status.into();
                row["elapsed_ms"] = (r.elapsed.as_millis() as u64).into();
                row["headers"] = serde_json::to_value(&r.headers)?;
                match std::str::from_utf8(&r.body) {
                    Ok(body) => row["body"] = body.into(),
                    Err(_) => {
                        row["body_base64"] = base64::engine::general_purpose::STANDARD
                            .encode(&r.body)
                            .into()
                    }
                }
            }
            writeln!(std::io::stdout().lock(), "{row}")?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Totals {
    pub attempts: u64,
    pub failed: u64,
}

fn ms(n: u32) -> Duration {
    Duration::from_millis(n.into())
}

async fn wait(
    label: &str,
    deadline: Instant,
    report: &mut impl FnMut(Event<'_>) -> Result<()>,
) -> Result<()> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if !duration.is_zero() {
        report(Event::Wait(label, duration))?;
        sleep_until(deadline).await;
    }
    Ok(())
}

// Advance directly to the first slot at or after now without replaying missed ticks.
fn next_slot(previous: Instant, period: Duration, now: Instant) -> Instant {
    let elapsed = now.saturating_duration_since(previous);
    if elapsed <= period {
        return previous + period;
    }
    let remainder = elapsed.as_nanos() % period.as_nanos();
    if remainder == 0 {
        now
    } else {
        now + period - Duration::from_nanos(remainder as u64)
    }
}

impl Loaded {
    pub async fn run(&self, mut report: impl FnMut(Event<'_>) -> Result<()>) -> Result<Totals> {
        let p = &self.plan;
        let start_delay = self
            .start
            .and_then(|t| t.duration_since(SystemTime::now()).ok())
            .unwrap_or_default();
        let mut scheduled = Instant::now()
            .checked_add(start_delay + ms(p.delay_ms))
            .context("Start time out of range")?;
        let mut totals = Totals::default();
        let mut round = 0u64;
        loop {
            wait("Next round", scheduled, &mut report).await?;
            round += 1;
            let mut vars = Vars::new();
            for step in &p.requests {
                wait(&step.id, Instant::now() + ms(step.delay_ms), &mut report).await?;
                for index in 1..=step.times() {
                    if index > 1 {
                        wait(&step.id, Instant::now() + ms(step.interval_ms), &mut report).await?
                    }
                    // Never expose values from a failed repetition.
                    for key in step.capture.keys() {
                        vars.remove(key);
                    }
                    let mut success = false;
                    for attempt in 1..=u64::from(step.retries) + 1 {
                        if attempt > 1 {
                            wait(
                                "Retry",
                                Instant::now() + ms(step.retry_delay_ms),
                                &mut report,
                            )
                            .await?
                        }
                        report(Event::Sending {
                            round,
                            id: &step.id,
                            index,
                            attempt,
                        })?;
                        // A continued local error may complete without polling the network.
                        tokio::task::yield_now().await;
                        totals.attempts += 1;
                        let (reply, error, retryable) = self.attempt(step, &mut vars).await;
                        report(Event::Response {
                            round,
                            id: &step.id,
                            index,
                            attempt,
                            reply: reply.as_ref(),
                            error: error.as_deref(),
                        })?;
                        if error.is_none() {
                            success = true;
                            break;
                        }
                        if !retryable {
                            break;
                        }
                    }
                    if !success {
                        totals.failed += 1;
                        if p.on_error == OnError::Stop {
                            return Ok(totals);
                        }
                    }
                }
            }
            if p.repeat.count().is_some_and(|n| round >= u64::from(n)) {
                break;
            }
            let now = Instant::now();
            scheduled = match p.period_ms {
                Some(period) => next_slot(scheduled, ms(period.get()), now),
                None => now + ms(p.interval_ms.unwrap_or(0)),
            };
        }
        Ok(totals)
    }

    async fn attempt(&self, step: &Step, vars: &mut Vars) -> (Option<Reply>, Option<String>, bool) {
        let mut prepared = match step.render(vars) {
            Ok(p) => p,
            Err(e) => return (None, Some(e.to_string()), false),
        };
        let reply = match self
            .client
            .send(step.outbound(&mut prepared, self.plan.timeout()))
            .await
        {
            Ok(reply) => reply,
            Err(e) => return (None, Some(e), true),
        };
        let ok = step
            .expect_status
            .map_or((200..300).contains(&reply.status), |n| reply.status == n);
        if !ok {
            let error = format!("Unexpected HTTP {}", reply.status);
            return (Some(reply), Some(error), true);
        }
        match step.extract(&reply) {
            Ok(values) => {
                vars.extend(values);
                (Some(reply), None, false)
            }
            Err(e) => (Some(reply), Some(e.to_string()), false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn period_skips_missed_slots() {
        let start = Instant::now();
        for (elapsed, next) in [(0, 100), (80, 100), (100, 100), (101, 200), (350, 400)] {
            assert_eq!(
                next_slot(start, ms(100), start + ms(elapsed)),
                start + ms(next)
            )
        }
    }
}
