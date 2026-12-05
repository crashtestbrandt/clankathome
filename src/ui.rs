//! Terminal presentation: colour, the mascot, bars, and the spinner.
//!
//! Colour is on for terminals, off for pipes, and follows `NO_COLOR` and
//! `CLICOLOR_FORCE`. Only the 16 base colours are used, so the user's theme
//! decides what they look like.

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use clankathome::types::WorkKind;

fn color_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return false;
        }
        if std::env::var_os("CLICOLOR_FORCE").is_some_and(|v| v != "0") {
            return true;
        }
        std::io::stdout().is_terminal()
    })
}

fn paint(code: &str, s: &str) -> String {
    if color_on() && !s.is_empty() { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
}

pub fn bold(s: &str) -> String {
    paint("1", s)
}
pub fn dim(s: &str) -> String {
    paint("2", s)
}
pub fn red(s: &str) -> String {
    paint("31", s)
}
pub fn green(s: &str) -> String {
    paint("32", s)
}
pub fn yellow(s: &str) -> String {
    paint("33", s)
}
pub fn blue(s: &str) -> String {
    paint("34", s)
}
pub fn magenta(s: &str) -> String {
    paint("35", s)
}
pub fn cyan(s: &str) -> String {
    paint("36", s)
}

/// Pad to `width` columns. Do this before colouring: escape codes would
/// otherwise count as text.
pub fn pad(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width { s.to_string() } else { format!("{s}{}", " ".repeat(width - len)) }
}

/// Shorten to `width` columns with an ellipsis.
pub fn fit(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        s.to_string()
    } else {
        s.chars().take(width.saturating_sub(1)).chain(['…']).collect()
    }
}

/// Clank, the mascot. Its face says how things are going.
#[derive(Clone, Copy)]
pub enum Face {
    Idle,
    Happy,
    Busy,
    Asleep,
    Puzzled,
    Broken,
}

pub fn face(f: Face) -> String {
    match f {
        Face::Idle => cyan("[o_o]"),
        Face::Happy => green("[^_^]"),
        Face::Busy => magenta("[>_<]"),
        Face::Asleep => blue("[-_-]"),
        Face::Puzzled => yellow("[o_O]"),
        Face::Broken => red("[x_x]"),
    }
}

/// The line that opens every command.
pub fn header(f: Face, parts: &[&str]) {
    let rest: String = parts.iter().map(|p| format!(" {} {p}", dim("·"))).collect();
    println!("\n  {} {}{rest}\n", face(f), bold("clank@home"));
}

pub fn ok(msg: &str) -> String {
    format!("{} {msg}", green("✓"))
}
pub fn fail(msg: &str) -> String {
    format!("{} {msg}", red("✗"))
}
pub fn warn(msg: &str) -> String {
    format!("{} {msg}", yellow("!"))
}

/// A `key  value` row with a dimmed key.
pub fn kv(key: &str, value: &str) {
    println!("  {} {value}", dim(&pad(key, 9)));
}

pub fn section(title: &str) {
    println!("\n  {}", bold(title));
}

/// A titled horizontal rule.
pub fn rule(title: &str) {
    let fill = 58usize.saturating_sub(title.chars().count() + 4);
    println!("  {} {} {}", dim("──"), bold(title), dim(&"─".repeat(fill)));
}

/// The kind of work in its colour, without padding.
pub fn kind_tag(k: WorkKind) -> String {
    kind(k).replace(' ', "")
}

/// The kind of work in its colour, padded to a column.
pub fn kind(k: WorkKind) -> String {
    let label = pad(k.as_str(), 6);
    match k {
        WorkKind::Fix => magenta(&label),
        WorkKind::Triage => cyan(&label),
        WorkKind::Review => blue(&label),
    }
}

/// `●●○` for small budgets; falls back to numbers when there are too many.
pub fn dots(used: u32, max: u32) -> String {
    if max == 0 || max > 14 {
        return String::new();
    }
    let used = used.min(max);
    let filled = "●".repeat(used as usize);
    let empty = "○".repeat((max - used) as usize);
    let filled = if used >= max { yellow(&filled) } else { green(&filled) };
    format!("{filled}{} ", dim(&empty))
}

/// A usage bar. For long windows `elapsed` draws the pace line: staying left
/// of it by at least `reserve` is what makes usage "leftover".
pub fn usage_bar(used: f64, elapsed: Option<f64>, reserve: f64) -> String {
    const WIDTH: usize = 24;
    let cell = |f: f64| ((f.clamp(0.0, 1.0) * WIDTH as f64).round() as usize).min(WIDTH);
    let filled = cell(used);
    let marker = elapsed.map(|e| cell(e).min(WIDTH - 1));
    let tone = |s: &str| match elapsed {
        Some(e) if used + reserve <= e => green(s),
        Some(e) if used <= e => yellow(s),
        Some(_) => red(s),
        None if used <= 0.5 => green(s),
        None => yellow(s),
    };
    let mut out = String::new();
    for i in 0..WIDTH {
        if marker == Some(i) {
            out.push_str(&bold("│"));
        } else if i < filled {
            out.push_str(&tone("█"));
        } else {
            out.push_str(&dim("░"));
        }
    }
    out
}

pub fn duration(secs: u64) -> String {
    match secs {
        0 => "under 1s".to_string(),
        1..60 => format!("{secs}s"),
        60..3600 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// A spinner with a label that can change as work moves through its phases.
/// On a terminal it animates in place on stderr; elsewhere each new phase is
/// printed once, so logs still tell the story.
pub struct Spinner {
    label: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    indent: &'static str,
    /// Print each phase as a line, because there is no terminal to animate on.
    echo: bool,
}

impl Spinner {
    /// For quick lookups: animate on a terminal, stay silent elsewhere.
    pub fn quiet(indent: &'static str, label: &str) -> Spinner {
        Self::begin(indent, label, false)
    }

    pub fn start(indent: &'static str, label: &str) -> Spinner {
        Self::begin(indent, label, true)
    }

    fn begin(indent: &'static str, label: &str, echo: bool) -> Spinner {
        let label = Arc::new(Mutex::new(label.to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let live = std::io::stderr().is_terminal();
        let thread = live.then(|| {
            let (label, stop) = (label.clone(), stop.clone());
            std::thread::spawn(move || {
                let started = Instant::now();
                let mut frame = 0;
                while !stop.load(Ordering::Relaxed) {
                    let secs = started.elapsed().as_secs();
                    let text = label.lock().map(|l| l.clone()).unwrap_or_default();
                    let line = format!(
                        "\r\x1b[2K{indent}{} {text} {}",
                        magenta(FRAMES[frame % FRAMES.len()]),
                        dim(&format!("{:02}:{:02}", secs / 60, secs % 60))
                    );
                    let mut err = std::io::stderr();
                    let _ = err.write_all(line.as_bytes());
                    let _ = err.flush();
                    frame += 1;
                    std::thread::sleep(Duration::from_millis(90));
                }
                let mut err = std::io::stderr();
                let _ = err.write_all(b"\r\x1b[2K");
                let _ = err.flush();
            })
        });
        let s = Spinner { label, stop, thread, indent, echo: echo && !live };
        if s.echo {
            s.print(&s.label.lock().map(|l| l.clone()).unwrap_or_default());
        }
        s
    }

    fn print(&self, label: &str) {
        println!("{}{} {label}", self.indent, dim("·"));
    }

    pub fn set(&self, label: &str) {
        if let Ok(mut l) = self.label.lock() {
            if *l == label {
                return;
            }
            *l = label.to_string();
        }
        if self.echo {
            self.print(label);
        }
    }

    pub fn finish(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.halt();
    }
}
