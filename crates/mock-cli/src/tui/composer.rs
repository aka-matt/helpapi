//! Shared request editor for standalone use and the running server.
use crate::commands::send::SendArgs;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use mock_http::outbound::Reply;
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use tokio::task::JoinHandle;

const MODE: usize = 0;
const URL: usize = 1;
const METHOD: usize = 2;
const HEADERS: usize = 3;
const ACTION: usize = 4;
const BODY: usize = 5;
const FILE: usize = 6;
const TIMEOUT: usize = 7;
const LABELS: [&str; 8] = [
    "Mode",
    "URL",
    "Method",
    "Headers",
    "SOAP action",
    "Body",
    "Body file",
    "Timeout ms",
];
const MODES: [&str; 3] = ["REST", "SOAP 1.1", "SOAP 1.2"];

pub(super) struct Composer {
    fields: [String; 8],
    focus: usize,
    cursor: usize,
    pending: Option<JoinHandle<Result<Reply, String>>>,
    status: String,
    result: String,
    scroll: u16,
    success: bool,
}

impl Composer {
    pub fn new(args: SendArgs) -> Self {
        let mode = match args.soap.as_deref() {
            Some("1.1") => 1,
            Some("1.2") => 2,
            _ => 0,
        };
        let url = args.url.unwrap_or_default();
        let cursor = url.len();
        let fields = [
            MODES[mode].into(),
            url,
            args.method.unwrap_or_else(|| {
                if mode == 0 {
                    "GET".into()
                } else {
                    "POST".into()
                }
            }),
            args.headers.join("\n"),
            args.action.unwrap_or_default(),
            args.body.unwrap_or_default(),
            args.body_file
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            args.timeout_ms.to_string(),
        ];
        Self {
            fields,
            focus: URL,
            cursor,
            pending: None,
            status: "Ready".into(),
            result: String::new(),
            scroll: 0,
            success: true,
        }
    }

    fn request(&self) -> Result<SendArgs, String> {
        let optional = |i: usize| (!self.fields[i].is_empty()).then(|| self.fields[i].clone());
        let soap = match self.fields[MODE].as_str() {
            "SOAP 1.1" => Some("1.1".into()),
            "SOAP 1.2" => Some("1.2".into()),
            _ => None,
        };
        Ok(SendArgs {
            url: optional(URL),
            method: optional(METHOD),
            headers: self.fields[HEADERS]
                .lines()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .collect(),
            action: soap.as_ref().and_then(|_| optional(ACTION)),
            soap,
            body: optional(BODY),
            body_file: optional(FILE).map(Into::into),
            timeout_ms: self.fields[TIMEOUT]
                .parse()
                .map_err(|_| "Enter a positive timeout in ms")?,
            ..Default::default()
        })
    }

    fn send(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.scroll = 0;
        self.result.clear();
        match self.request() {
            Ok(args) => {
                self.status = "Sending…".into();
                self.success = true;
                self.pending = Some(tokio::spawn(async move { args.execute().await }));
            }
            Err(e) => {
                self.status = e;
                self.success = false;
            }
        }
    }

    pub async fn update(&mut self) {
        if !self.pending.as_ref().is_some_and(|task| task.is_finished()) {
            return;
        }
        let reply = self
            .pending
            .take()
            .unwrap()
            .await
            .unwrap_or_else(|_| Err("Request interrupted".into()));
        match reply {
            Err(message) => {
                self.status = message;
                self.success = false;
            }
            Ok(reply) => {
                self.success = reply.status < 400;
                self.status = format!(
                    "HTTP {}  ·  {} ms  ·  {} bytes",
                    reply.status,
                    reply.elapsed.as_millis(),
                    reply.body.len()
                );
                for (name, value) in reply.headers {
                    self.result.push_str(&format!("{name}: {value}\n"))
                }
                self.result.push('\n');
                let n = reply.body.len().min(65536);
                self.result.extend(
                    String::from_utf8_lossy(&reply.body[..n])
                        .chars()
                        .filter(|c| !c.is_control() || *c == '\n'),
                );
                if n < reply.body.len() {
                    self.result.push_str("\n[Preview limited to 64 KiB]")
                }
            }
        }
    }

    fn insert(&mut self, text: &str) {
        if self.focus == MODE {
            return;
        }
        let multiline = matches!(self.focus, HEADERS | BODY);
        let clean: String = text
            .replace("\r\n", "\n")
            .chars()
            .filter(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\t')))
            .collect();
        self.fields[self.focus].insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    fn select(&mut self, index: usize) {
        self.focus = index;
        self.cursor = self.fields[index].len();
    }

    /// Returns true when the editor should close.
    pub fn handle(&mut self, event: Event) -> bool {
        let key = match event {
            Event::Paste(text) => {
                self.insert(&text);
                return false;
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            _ => return false,
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let field = &mut self.fields[self.focus];
        match key.code {
            KeyCode::Esc => {
                if let Some(task) = self.pending.take() {
                    task.abort();
                    self.status = "Cancelled locally".into();
                }
                return true;
            }
            KeyCode::F(5) => self.send(),
            KeyCode::Char('s') if ctrl => self.send(),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(5),
            KeyCode::Tab | KeyCode::Down => self.select((self.focus + 1) % LABELS.len()),
            KeyCode::BackTab | KeyCode::Up => {
                self.select((self.focus + LABELS.len() - 1) % LABELS.len())
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ')
                if self.focus == MODE =>
            {
                let i = MODES.iter().position(|m| *m == field).unwrap_or(0);
                let next = (i + if key.code == KeyCode::Left { 2 } else { 1 }) % 3;
                *field = MODES[next].into();
                self.fields[METHOD] = if next == 0 {
                    "GET".into()
                } else {
                    "POST".into()
                };
                self.select(MODE);
            }
            _ if self.focus == MODE => {}
            KeyCode::Char('u') if ctrl => {
                field.clear();
                self.cursor = 0;
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = field.len(),
            KeyCode::Left | KeyCode::Backspace if self.cursor > 0 => {
                let prev = field[..self.cursor].char_indices().next_back().unwrap().0;
                if key.code == KeyCode::Backspace {
                    field.drain(prev..self.cursor);
                }
                self.cursor = prev;
            }
            KeyCode::Right if self.cursor < field.len() => {
                self.cursor += field[self.cursor..].chars().next().unwrap().len_utf8()
            }
            KeyCode::Delete if self.cursor < field.len() => {
                field.remove(self.cursor);
            }
            KeyCode::Enter if matches!(self.focus, HEADERS | BODY) => self.insert("\n"),
            KeyCode::Enter => self.select((self.focus + 1) % LABELS.len()),
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            _ => {}
        }
        false
    }

    pub fn render(&self, frame: &mut Frame<'_>) {
        let [title, form, reply, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(10),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .areas(frame.area());
        frame.render_widget(
            Paragraph::new(" API client   /   REST & SOAP").style(Style::default().fg(Color::Cyan)),
            title,
        );
        let mut lines = Vec::new();
        for (i, label) in LABELS.iter().enumerate() {
            let active = i == self.focus;
            let mut text = self.fields[i].clone();
            if active && i != MODE {
                text.insert(self.cursor, '▏')
            }
            if i == HEADERS {
                text = text
                    .lines()
                    .map(|line| {
                        if let Some((key, _)) = line.split_once(':') {
                            let name = key.replace('▏', "");
                            if super::event_handler::is_sensitive_header(name.trim()) {
                                return format!("{name}: ****");
                            }
                        }
                        line.to_owned()
                    })
                    .collect::<Vec<_>>()
                    .join(" ↵ ");
            }
            if i == MODE {
                text = format!("‹ {text} ›   ←/→ switch")
            }
            text = text.replace('\n', " ↵ ");
            let width = form.width.saturating_sub(18) as usize;
            if let Some((at, _)) = text.char_indices().find(|(_, c)| *c == '▏') {
                let start = text[..at]
                    .chars()
                    .count()
                    .saturating_sub(width.saturating_sub(2));
                text = text.chars().skip(start).collect();
            }
            let style = if active {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default()
            };
            lines.push(Line::styled(format!(" {label:<12} {text}"), style));
        }
        frame.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" Request ")),
            form,
        );
        let color = if self.success {
            Color::Green
        } else {
            Color::Red
        };
        frame.render_widget(
            Paragraph::new(self.result.as_str())
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0))
                .block(Block::default().borders(Borders::ALL).title(Line::styled(
                    format!(" {} ", self.status),
                    Style::default().fg(color),
                ))),
            reply,
        );
        frame.render_widget(Paragraph::new(" F5 send   Tab/↑↓ field   Ctrl+U clear   Esc close/cancel\n Enter newline in Headers/Body   PgUp/PgDn response"),keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    #[test]
    fn edit_soap_and_keep_secret_out_of_frame() {
        let mut c = Composer::new(SendArgs {
            timeout_ms: 10000,
            ..Default::default()
        });
        let press = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        c.handle(Event::Paste("https://example.org/hello".into()));
        c.handle(press(KeyCode::Up));
        c.handle(press(KeyCode::Right));
        c.handle(press(KeyCode::Right));
        c.select(HEADERS);
        c.handle(Event::Paste(
            "Authorization: secret\r\nX-Test: hello".into(),
        ));
        c.select(BODY);
        c.handle(Event::Paste("<Envelope>你好</Envelope>".into()));
        c.handle(press(KeyCode::Home));
        c.handle(press(KeyCode::Right));
        c.handle(press(KeyCode::Left));
        let args = c.request().unwrap();
        assert_eq!(args.method.as_deref(), Some("POST"));
        assert_eq!(args.soap.as_deref(), Some("1.2"));
        assert_eq!(args.headers.len(), 2);
        assert_eq!(args.body.as_deref(), Some("<Envelope>你好</Envelope>"));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| c.render(f)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("****") && !text.contains("secret"));
    }
}
