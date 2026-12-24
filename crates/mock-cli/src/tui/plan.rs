//! A bounded live view. F5 arms a run, F6 drops the active future.
use crate::commands::plan::{Event, Loaded};
use crossterm::event::{self, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Default)]
struct View {
    status: String,
    until: Option<Instant>,
    history: VecDeque<String>,
    preview: String,
    scroll: u16,
}
impl View {
    fn update(&mut self, event: Event<'_>) {
        self.until = None;
        match event {
            Event::Wait(label, d) => {
                self.status = label.into();
                self.until = Instant::now().checked_add(d);
            }
            Event::Sending {
                round,
                id,
                index,
                attempt,
            } => self.status = format!("Round {round}  {id} #{index}  attempt {attempt}"),
            Event::Response {
                round,
                id,
                index,
                attempt,
                reply,
                error,
            } => {
                let status = reply
                    .map(|r| format!("HTTP {}  {} ms", r.status, r.elapsed.as_millis()))
                    .unwrap_or_default();
                if self.history.len() == 100 {
                    self.history.pop_front();
                }
                self.history.push_back(format!(
                    "{round}  {id} #{index}  try {attempt}  {status}  {}",
                    error.unwrap_or("OK")
                ));
                self.preview = reply
                    .map(|r| {
                        let bytes = &r.body[..r.body.len().min(4096)];
                        String::from_utf8_lossy(bytes)
                            .chars()
                            .filter(|c| !c.is_control() || *c == '\n')
                            .collect()
                    })
                    .unwrap_or_else(|| error.unwrap_or_default().into());
                self.scroll = 0;
            }
        }
    }

    fn draw(&self, f: &mut Frame<'_>, summary: &str) {
        let [title, steps, status, history, body, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Max(6),
            Constraint::Length(1),
            Constraint::Percentage(32),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(f.area());
        let panel = |t| Block::default().borders(Borders::ALL).title(t);
        f.render_widget(
            Paragraph::new(" HTTP request plan").style(Style::default().fg(Color::Cyan)),
            title,
        );
        f.render_widget(
            Paragraph::new(summary)
                .wrap(Wrap { trim: false })
                .block(panel(" Schedule ")),
            steps,
        );
        let message = match self.until {
            Some(t) => format!(
                "{} in {:.1}s",
                self.status,
                t.saturating_duration_since(Instant::now()).as_secs_f64()
            ),
            None => self.status.clone(),
        };
        f.render_widget(
            Paragraph::new(message).style(Style::default().fg(Color::Yellow)),
            status,
        );
        let skip = self
            .history
            .len()
            .saturating_sub(history.height.saturating_sub(2) as usize + self.scroll as usize);
        let lines = self
            .history
            .iter()
            .skip(skip)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        f.render_widget(
            Paragraph::new(lines).block(panel(" Attempts · latest 100 ")),
            history,
        );
        f.render_widget(
            Paragraph::new(self.preview.as_str())
                .block(panel(" Latest response · first 4 KiB "))
                .wrap(Wrap { trim: false }),
            body,
        );
        f.render_widget(
            Paragraph::new(" F5 start   F6 stop   PgUp/PgDn history   Esc quit"),
            help,
        );
    }
}

pub async fn run_plan(loaded: Loaded) -> anyhow::Result<()> {
    let (mut terminal, _guard) = super::app::screen()?;
    let p = &loaded.plan;
    let cadence = p
        .period_ms
        .map(|n| format!("period {n} ms"))
        .unwrap_or_else(|| format!("gap {} ms", p.interval_ms.unwrap_or(0)));
    let summary = format!(
        "Start {} + {} ms · {} rounds · {cadence}\n{}",
        p.start_at.as_deref().unwrap_or("now"),
        p.delay_ms,
        p.repeat
            .count()
            .map_or("unlimited".into(), |n| n.to_string()),
        p.requests
            .iter()
            .map(|s| format!("{} {} ×{}", s.method(), s.id, s.times()))
            .collect::<Vec<_>>()
            .join(" → ")
    );
    let view = RefCell::new(View {
        status: "Ready".into(),
        ..Default::default()
    });
    let mut active = None;
    let mut ticker = tokio::time::interval(Duration::from_millis(50));
    loop {
        let running = active.is_some();
        tokio::select! {
            result = async { active.as_mut().expect("active plan").await }, if running => {
                let totals: crate::commands::plan::Totals = result?;
                active = None;
                let mut v = view.borrow_mut();
                v.status = format!(
                    "Finished · {} attempts · {} failed requests", totals.attempts, totals.failed
                );
                v.until = None;
                continue;
            }
            _ = ticker.tick() => {}
        }
        terminal.draw(|f| view.borrow().draw(f, &summary))?;
        if !event::poll(Duration::ZERO)? {
            continue;
        }
        let event::Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::F(5) if !running => {
                view.replace(View::default());
                active = Some(Box::pin(loaded.run(|e| {
                    view.borrow_mut().update(e);
                    Ok(())
                })));
            }
            KeyCode::F(6) if running => {
                active = None;
                let mut v = view.borrow_mut();
                v.status = "Stopped locally".into();
                v.until = None;
            }
            KeyCode::PageUp => {
                let mut v = view.borrow_mut();
                v.scroll = (v.scroll + 4).min(v.history.len() as u16);
            }
            KeyCode::PageDown => {
                let mut v = view.borrow_mut();
                v.scroll = v.scroll.saturating_sub(4);
            }
            _ => {}
        }
    }
    Ok(())
}
