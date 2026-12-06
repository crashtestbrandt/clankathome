mod daemon;
mod ui;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::{CommandFactory, Parser, Subcommand, ValueHint};
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use clap_complete::env::CompleteEnv;

use clankathome::agent;
use clankathome::budget::{
    self, Headroom, Ledger, LedgerEntry, check_budget, check_headroom, in_windows, paused, units_since,
};
use clankathome::config::{self, Config, HeadroomCfg, Mode};
use clankathome::forge::{Forge, Gh};
use clankathome::git::Workspace;
use clankathome::manifest::{self, MANIFEST_PATHS, Manifest};
use clankathome::outbox::{self, Entry, Outbox, State};
use clankathome::registry;
use clankathome::runner::{self, Ctx, Outcome};
use clankathome::types::{RepoId, Verdict, WorkKind};
use clankathome::work::{self, Filter};
use clankathome::{demo, protocol};

use ui::{Face, Spinner};

/// Donate leftover AI subscription headroom to open source projects that asked for it.
#[derive(Parser)]
#[command(name = "clank", version, about, styles = help_styles())]
struct Cli {
    /// Where config, ledger, workspaces and outbox live [default: ~/.clankathome]
    #[arg(long, global = true, value_name = "DIR", value_hint = ValueHint::DirPath)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a starter config
    Init {
        /// Overwrite an existing config
        #[arg(long)]
        force: bool,
    },
    /// Check that everything clank needs is in place
    Doctor,
    /// Show budget, subscription headroom and recent activity
    Status,
    /// List your projects and the work each has on offer
    Projects,
    /// Donate: find work, run your agent on it, and queue or post the result
    Run(RunArgs),
    /// Run in the background of your machine, with a local API for the web interface
    Daemon {
        /// Port for the local API [default: chosen by the system]
        #[arg(long, default_value_t = 0, hide_default_value = true)]
        port: u16,
        /// Post nothing, whatever the configured mode
        #[arg(long)]
        dry_run: bool,
    },
    /// Start everything: the daemon and the web interface, opened in your browser
    Up {
        /// Post nothing, whatever the configured mode
        #[arg(long)]
        dry_run: bool,
        /// Do not open a browser; print the link
        #[arg(long)]
        no_open: bool,
        /// Port for the web interface
        #[arg(long, default_value_t = 4747)]
        ui_port: u16,
    },
    /// Stop the daemon and the web interface, wherever they were started
    Down,
    /// Review and post finished work
    Outbox {
        #[command(subcommand)]
        cmd: Option<OutboxCmd>,
    },
    /// For maintainers: write or check a project manifest
    Manifest {
        #[command(subcommand)]
        cmd: ManifestCmd,
    },
    /// Watch a complete simulated donation, entirely on this machine
    Demo {
        /// Use your real agent (claude or codex) instead of the scripted stand-in.
        /// This spends a little of your subscription.
        #[arg(long, value_name = "KIND")]
        agent: Option<String>,
        /// Model for --agent
        #[arg(long)]
        model: Option<String>,
        /// Keep the demo directory afterwards and print its path
        #[arg(long)]
        keep: bool,
        /// Leave the results unposted in DIR, as a clank home to explore
        /// (used to make the README's recordings)
        #[arg(long, value_name = "DIR", hide = true)]
        into: Option<PathBuf>,
    },
    /// Stop donating for a while, e.g. `clank pause 2h` (a running daemon notices)
    Pause {
        /// How long: 90m, 2h, 3d. Leave out to pause until `clank resume`
        duration: Option<String>,
    },
    /// Start donating again after a pause
    Resume,
    /// Free disk space: old transcripts, finished outbox entries, idle checkouts
    Clean {
        /// Ignore the 30-day age limit
        #[arg(long)]
        all: bool,
    },
    /// Set up tab completion for your shell
    Completions {
        /// bash, zsh, fish, elvish or powershell [default: your $SHELL]
        shell: Option<String>,
    },
    /// Inside a Linux sandbox: carry traffic to clank's proxy, then run a command
    #[command(hide = true)]
    SandboxRelay {
        socket: PathBuf,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
}

#[derive(clap::Args)]
struct RunArgs {
    /// Work a single unit and exit, instead of running until stopped
    #[arg(long)]
    once: bool,
    /// Post nothing, whatever the configured mode
    #[arg(long)]
    dry_run: bool,
    /// Only consider this project
    #[arg(long, value_name = "OWNER/NAME", add = ArgValueCandidates::new(complete_repos))]
    repo: Option<RepoId>,
    /// Only consider this kind of work
    #[arg(long, value_enum)]
    kind: Option<WorkKind>,
    /// Only consider this issue or pull request
    #[arg(long, value_name = "N")]
    number: Option<u64>,
    /// Skip the window, budget and headroom checks
    #[arg(long)]
    force: bool,
    /// Explain why each candidate was passed over
    #[arg(long, short)]
    verbose: bool,
}

#[derive(Subcommand)]
enum OutboxCmd {
    /// List finished work
    List {
        /// Include submitted and discarded entries
        #[arg(long)]
        all: bool,
    },
    /// Show exactly what would be posted
    Show {
        #[arg(add = ArgValueCandidates::new(complete_entries))]
        id: String,
    },
    /// Post a pending entry
    Submit {
        #[arg(add = ArgValueCandidates::new(complete_pending))]
        id: String,
    },
    /// Drop a pending entry and release its claim
    Discard {
        #[arg(add = ArgValueCandidates::new(complete_pending))]
        id: String,
    },
}

#[derive(Subcommand)]
enum ManifestCmd {
    /// Print a commented starter manifest
    Init,
    /// Validate a manifest: a file, an `owner/name` on GitHub, or the current directory
    Check {
        #[arg(value_hint = ValueHint::FilePath)]
        target: Option<String>,
    },
    /// Run a project's setup and checks the way a donor's machine will
    ///
    /// Clones `owner/name`, fetches dependencies through the allowlist, then
    /// builds from clean and runs every check with the network off. Nothing
    /// is posted and no agent runs, so it spends no subscription.
    Try {
        /// The project, as owner/name
        repo: String,
        /// Use this manifest file instead of the one on the default branch
        #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
        manifest: Option<PathBuf>,
    },
}

fn main() {
    // Exit quietly when output is piped into something that stops reading
    // (`clank demo | head`), as other command-line tools do.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    if let Err(e) = real_main() {
        let text = format!("{e:#}");
        // A parenthesised suggestion at the end of a message reads better as a hint.
        match text.rsplit_once(" (").filter(|(_, tail)| tail.ends_with(')') && !tail.starts_with("os error")) {
            Some((what, tip)) => eprintln!("\n{}\n{}\n", ui::error(what), ui::hint(tip.trim_end_matches(')'))),
            None => eprintln!("\n{}\n", ui::error(&text)),
        }
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    // When a shell asks for completions (COMPLETE=<shell>), answer and exit
    // before anything is printed.
    CompleteEnv::with_factory(Cli::command).complete();
    let cli = Cli::parse();
    if let Some(Cmd::SandboxRelay { socket, argv }) = &cli.cmd {
        return sandbox_relay(socket, argv);
    }
    if let Ok(exe) = std::env::current_exe() {
        clankathome::deps::set_helper(&exe);
    }
    let home = config::clank_home(cli.home)?;
    let Some(command) = cli.cmd else {
        overview();
        return Ok(());
    };
    match command {
        Cmd::Init { force } => init(&home, force),
        Cmd::Doctor => doctor(&home),
        Cmd::Status => status(&home),
        Cmd::Projects => projects(&home),
        Cmd::Run(args) => run(&home, args),
        Cmd::Daemon { port, dry_run } => daemon_cmd(&home, port, dry_run),
        Cmd::Up { dry_run, no_open, ui_port } => up_cmd(&home, dry_run, no_open, ui_port),
        Cmd::Down => down_cmd(&home),
        Cmd::Outbox { cmd } => outbox_cmd(&home, cmd.unwrap_or(OutboxCmd::List { all: false })),
        Cmd::Manifest { cmd } => manifest_cmd(&home, cmd),
        Cmd::Demo { agent, model, keep, into } => demo_cmd(agent, model, keep, into),
        Cmd::Pause { duration } => pause_cmd(&home, duration),
        Cmd::Resume => resume_cmd(&home),
        Cmd::Clean { all } => clean(&home, all),
        Cmd::Completions { shell } => completions(shell),
        Cmd::SandboxRelay { .. } => unreachable!("handled before the home directory is resolved"),
    }
}

/// Colours for `--help`, matching the rest of the output.
fn help_styles() -> clap::builder::Styles {
    use clap::builder::styling::{AnsiColor, Color, RgbColor, Style};
    let rich = std::env::var("COLORTERM").is_ok_and(|v| v.contains("truecolor") || v.contains("24bit"));
    let pick = |(r, g, b): (u8, u8, u8), basic: AnsiColor| {
        Some(if rich { Color::Rgb(RgbColor(r, g, b)) } else { Color::Ansi(basic) })
    };
    let heading = Style::new().bold().fg_color(pick(ui::EMBER, AnsiColor::Yellow));
    clap::builder::Styles::styled()
        .header(heading)
        .usage(heading)
        .literal(Style::new().bold())
        .placeholder(Style::new().fg_color(pick(ui::ROSE, AnsiColor::Magenta)))
}

/// What bare `clank` prints: the commands, grouped by what you are doing.
fn overview() {
    ui::banner(env!("CARGO_PKG_VERSION"), "give away the AI headroom you weren't going to use");
    let groups: [(&str, &[(&str, &str)]); 5] = [
        (
            "Start here",
            &[
                ("demo", "Watch a simulated donation, entirely on this machine"),
                ("init", "Write a starter config"),
                ("doctor", "Check this machine is set up"),
            ],
        ),
        (
            "Donate",
            &[
                ("projects", "See your projects and the work each has on offer"),
                ("run", "Find work, run your agent on it, queue or post the result"),
                ("up", "Start the daemon and the web interface, and open it in your browser"),
                ("down", "Stop them"),
                ("status", "Budget, subscription headroom and recent activity"),
                ("pause", "Stop for a while; `resume` to continue"),
            ],
        ),
        (
            "Review before it posts",
            &[
                ("outbox", "List finished work waiting for you"),
                ("outbox show", "Read exactly what would be posted"),
                ("outbox submit", "Post it"),
            ],
        ),
        (
            "For maintainers",
            &[
                ("manifest init", "Print a starter manifest to opt a project in"),
                ("manifest check", "Validate a manifest, here or on GitHub"),
            ],
        ),
        (
            "Housekeeping",
            &[("clean", "Free disk space without touching pending work"), ("completions", "Set up tab completion")],
        ),
    ];
    for (title, commands) in groups {
        println!("{}", ui::bold(title));
        for (name, about) in commands {
            println!("  {}  {about}", ui::accent(&ui::pad(name, 14)));
        }
        println!();
    }
    println!("{}\n", ui::dim("`clank help <command>` explains one. Nothing is posted until you leave dry-run mode."));
}

fn config_path(home: &Path) -> PathBuf {
    home.join("config.toml")
}

/// A path as a person would type it.
fn tilde(path: &Path) -> String {
    let shown = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && shown.starts_with(&home) => {
            format!("~{}", &shown[home.len()..])
        }
        _ => shown,
    }
}

fn version_of(program: &str) -> Option<String> {
    let out = Command::new(program).arg("--version").output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or_default().trim().to_string())
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "dry-run",
        Mode::Queue => "queue",
        Mode::Auto => "auto",
    }
}

fn mode_meaning(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "nothing is posted",
        Mode::Queue => "results wait for you in the outbox",
        Mode::Auto => "results are posted unattended",
    }
}

fn mode_line(mode: Mode) -> String {
    let word = match mode {
        Mode::DryRun => ui::cyan(mode_word(mode)),
        Mode::Queue => ui::green(mode_word(mode)),
        Mode::Auto => ui::yellow(mode_word(mode)),
    };
    format!("{word} {} {}", ui::dim("·"), mode_meaning(mode))
}

/// The mode a run's header shows. With `--dry-run` that is the whole story.
/// Otherwise it is the mode of the one project named, or the default with a
/// note when some projects are set differently, so the header never claims a
/// mode the next unit will not use.
fn header_mode(cfg: &Config, dry_run: bool, only: Option<&RepoId>) -> String {
    if dry_run {
        return mode_line(Mode::DryRun);
    }
    if let Some(repo) = only {
        return mode_line(cfg.mode_for(repo, false));
    }
    let others: Vec<String> = cfg
        .project
        .iter()
        .filter_map(|(repo, o)| o.mode.filter(|m| *m != cfg.mode).map(|m| format!("{repo} is {}", mode_word(m))))
        .collect();
    if others.is_empty() {
        mode_line(cfg.mode)
    } else {
        format!("{} {}", mode_line(cfg.mode), ui::dim(&format!("· but {}", others.join(", "))))
    }
}

fn cmd(text: &str) -> String {
    ui::accent(text)
}

// --------------------------------------------------------------- completions

/// Outbox entries offered when completing an id, with a description each.
fn entries_for_completion(pending_only: bool) -> Vec<CompletionCandidate> {
    let Ok(home) = config::clank_home(None) else {
        return Vec::new();
    };
    Outbox::new(&home)
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.state == State::Pending || (!pending_only && e.state == State::DryRun))
        .map(|e| {
            let about = format!("{} {}#{} · {}", e.kind, e.repo, e.number, e.state.as_str());
            CompletionCandidate::new(e.id).help(Some(about.into()))
        })
        .collect()
}

fn complete_entries() -> Vec<CompletionCandidate> {
    entries_for_completion(false)
}

fn complete_pending() -> Vec<CompletionCandidate> {
    entries_for_completion(true)
}

/// The donor's own project picks, for `--repo`.
fn complete_repos() -> Vec<CompletionCandidate> {
    let Ok(home) = config::clank_home(None) else {
        return Vec::new();
    };
    let Ok(cfg) = Config::load(&config_path(&home)) else {
        return Vec::new();
    };
    cfg.projects.repos.iter().map(|r| CompletionCandidate::new(r.to_string())).collect()
}

const SHELLS: [&str; 5] = ["bash", "zsh", "fish", "elvish", "powershell"];

/// Piped, this prints the completion script. On a terminal it explains how
/// to install it instead of dumping shell code at a person.
fn completions(shell: Option<String>) -> Result<()> {
    use std::io::IsTerminal;
    let shell = match shell {
        Some(s) => s,
        None => std::env::var("SHELL")
            .ok()
            .and_then(|s| Path::new(&s).file_name().map(|n| n.to_string_lossy().into_owned()))
            .context("could not tell which shell you use; name one: clank completions zsh")?,
    };
    if !SHELLS.contains(&shell.as_str()) {
        bail!("no completions for `{shell}`; choose one of {}", SHELLS.join(", "));
    }

    if !std::io::stdout().is_terminal() {
        let exe = std::env::current_exe()?;
        let status = Command::new(exe).env("COMPLETE", &shell).status()?;
        if !status.success() {
            bail!("could not generate {shell} completions");
        }
        return Ok(());
    }

    let (file, line) = match shell.as_str() {
        "bash" => ("~/.bashrc", "source <(clank completions bash)"),
        "zsh" => ("~/.zshrc", "source <(clank completions zsh)"),
        "fish" => ("~/.config/fish/completions/clank.fish", "clank completions fish | source"),
        "elvish" => ("~/.elvish/rc.elv", "eval (clank completions elvish | slurp)"),
        _ => ("$PROFILE", "clank completions powershell | Out-String | Invoke-Expression"),
    };
    ui::header(Face::Happy, &["completions"]);
    println!("  Add this line to {}:\n", ui::bold(file));
    println!("    {}\n", cmd(line));
    println!("  Then open a new shell. Tab completes commands and flags, and also your");
    println!(
        "  outbox entries ({}) and your projects ({}).\n",
        cmd("clank outbox show <tab>"),
        cmd("clank run --repo <tab>")
    );
    Ok(())
}

// ---------------------------------------------------------------------- init

/// The configured agents' names, for a header.
fn team_names(cfg: &Config) -> String {
    cfg.team().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(" + ")
}

fn init(home: &Path, force: bool) -> Result<()> {
    let path = config_path(home);
    if path.exists() && !force {
        bail!("{} already exists (use --force to overwrite)", tilde(&path));
    }
    let kind = if version_of("claude").is_some() || version_of("codex").is_none() { "claude" } else { "codex" };
    std::fs::create_dir_all(home)?;
    std::fs::write(&path, config::starter(kind))?;

    ui::header(Face::Happy, &["welcome"]);
    println!("  {}", ui::ok(&format!("wrote {}", ui::bold(&tilde(&path)))));
    ui::kv("  agent", kind);
    ui::kv("  mode", &mode_line(Mode::DryRun));
    ui::section("next");
    println!("  1. add projects under {} in the config", ui::bold("[projects]"));
    println!("  2. {}       check the setup", cmd("clank doctor"));
    println!("  3. {}   try one unit, posting nothing", cmd("clank run --once"));
    println!("  {}", ui::dim("   or watch a simulated one first: clank demo"));
    println!();
    Ok(())
}

// ----------------------------------------------------------- usage rendering

/// One line per rate-limit window: a bar, the numbers, and when it resets.
fn usage_lines(h: &Headroom, cfg: &HeadroomCfg, now: DateTime<Utc>) -> Vec<String> {
    let width = h.windows.iter().map(|w| w.name.chars().count()).max().unwrap_or(0);
    h.windows
        .iter()
        .map(|w| {
            let left = w.resets_at - now;
            let total = w.length.num_seconds().max(1) as f64;
            let reset = left <= chrono::Duration::zero();
            let used = if reset { 0.0 } else { w.utilization };
            let elapsed = (w.length >= chrono::Duration::hours(24) && !reset)
                .then(|| (1.0 - left.num_seconds() as f64 / total).clamp(0.0, 1.0));
            let mut notes = vec![format!("{:.0}% used", used * 100.0)];
            if let Some(e) = elapsed {
                notes.push(format!("{:.0}% elapsed", e * 100.0));
            }
            notes.push(if reset {
                "just reset".to_string()
            } else if left.num_hours() >= 48 {
                format!("resets in {}d", left.num_days())
            } else {
                format!("resets in {}h{:02}m", left.num_hours(), left.num_minutes() % 60)
            });
            format!(
                "{} {}  {}",
                ui::pad(&w.name, width),
                ui::usage_bar(used, elapsed, cfg.reserve),
                ui::dim(&notes.join(" · "))
            )
        })
        .collect()
}

fn headroom_line(v: &Verdict) -> String {
    if v.ok {
        // The bars above already carry the numbers.
        ui::ok("leftover to give")
    } else {
        format!("{} {}", ui::warn("holding back"), ui::dim(&format!("· {}", v.reason)))
    }
}

fn has_sources(cfg: &Config) -> bool {
    !cfg.projects.repos.is_empty() || !cfg.projects.registries.is_empty() || cfg.discover.enabled
}

/// "in 3h", "in 2d", or "expired".
fn until(when: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let left = when - now;
    if left <= chrono::Duration::zero() {
        "expired".to_string()
    } else if left.num_hours() >= 48 {
        format!("in {}d", left.num_days())
    } else if left.num_hours() >= 1 {
        format!("in {}h", left.num_hours())
    } else {
        format!("in {}m", left.num_minutes().max(1))
    }
}

// -------------------------------------------------------------------- doctor

fn doctor(home: &Path) -> Result<()> {
    ui::header(Face::Idle, &["doctor"]);
    let mut problems = 0;
    let mut check = |ok: bool, what: &str, detail: &str| {
        let line = format!("{} {detail}", ui::pad(what, 9));
        println!("  {}", if ok { ui::ok(&line) } else { ui::fail(&line) });
        problems += usize::from(!ok);
    };

    let cfg = Config::load(&config_path(home));
    match &cfg {
        Ok(c) => {
            check(
                true,
                "home",
                &format!("{} {}", tilde(home), ui::dim("· config, ledger, outbox, checkouts, transcripts")),
            );
            check(true, "config", &tilde(&config_path(home)));
            check(true, "mode", &mode_line(c.mode));
        }
        Err(e) => check(false, "config", &format!("{e:#}")),
    }

    match version_of("git") {
        Some(v) => check(true, "git", &v),
        None => check(false, "git", "not found"),
    }
    let spin = Spinner::quiet("  ", "asking GitHub who you are");
    let viewer = Gh.viewer();
    spin.finish();
    match viewer {
        Ok(login) => check(true, "github", &format!("signed in as @{login} through gh")),
        Err(e) => check(false, "github", &format!("{e:#} (run `gh auth login`)")),
    }
    // Not a failure when missing: clank still works, with less of it checked.
    let probe_dir = home.join("probe").join("sandbox");
    let sandbox = std::fs::create_dir_all(probe_dir.join("tree"))
        .map_err(anyhow::Error::from)
        .and_then(|()| clankathome::sandbox::Sandbox::new(&probe_dir.join("tree"), &probe_dir.join("scratch"), &[]))
        .and_then(|s| s.probe().map(|()| s.describe()));
    match sandbox {
        Ok(what) => check(true, "sandbox", &what),
        Err(_) => {
            let why = if cfg!(target_os = "linux") { "install bubblewrap" } else { "none on this platform" };
            println!(
                "  {}",
                ui::warn(&format!(
                    "{} none clank can use ({why}): the agent fetches dependencies itself and fixes are not rebuilt",
                    ui::pad("sandbox", 9)
                ))
            );
        }
    }

    if let Ok(cfg) = &cfg {
        let team = cfg.team();
        for (name, agent_cfg) in &team {
            let custom = agent_cfg.kind == "command";
            let program = if custom { agent_cfg.command[0].clone() } else { agent_cfg.kind.clone() };
            let version = version_of(&program);
            // With several agents, each line says which one it is about.
            let label = |what: &str| if team.len() > 1 { name.clone() } else { what.to_string() };
            let model = agent_cfg.resolved_model().map(|m| format!(" · model {m}")).unwrap_or_default();
            match (&version, custom) {
                (_, true) => {
                    check(true, &label("agent"), &format!("custom command `{program}` (not sandboxed by clank)"))
                }
                (Some(v), _) => check(true, &label("agent"), &format!("{program} · {v}{model}")),
                (None, _) => check(false, &label("agent"), &format!("`{program}` is not on PATH")),
            }

            if (version.is_some() || custom) && cfg.headroom.enabled {
                let agent = agent::build_named(name, agent_cfg, &cfg.sandbox, home)?;
                let spin = Spinner::quiet("  ", &format!("reading {name}'s subscription usage"));
                let headroom = agent.headroom();
                spin.finish();
                match headroom {
                    Ok(Some(h)) => {
                        let now = Utc::now();
                        for line in usage_lines(&h, &cfg.headroom, now) {
                            check(true, "usage", &line);
                        }
                        let v = check_headroom(&h, &cfg.headroom, now);
                        println!("    {} {}", ui::pad("", 9), headroom_line(&v));
                    }
                    Ok(None) => check(!cfg.headroom.require, "usage", "not reported by this agent; unit caps apply"),
                    Err(e) => check(!cfg.headroom.require, "usage", &format!("{e:#}")),
                }
            }
        }

        let (picked, lists) = (cfg.projects.repos.len(), cfg.projects.registries.len());
        let mut sources = vec![ui::plural(picked, "pick", "picks"), ui::plural(lists, "registry", "registries")];
        if cfg.discover.enabled {
            sources.push(format!("discovery by topic ({})", cfg.discover.topics.join(", ")));
        }
        if has_sources(cfg) {
            check(true, "projects", &sources.join(", "));
        } else {
            check(false, "projects", "none yet: add some under [projects], or enable [discover]");
        }
    }

    println!();
    if problems > 0 {
        bail!("{} to sort out before donating", ui::plural(problems, "thing", "things"));
    }
    println!("  {} ready {} try {}\n", ui::face(Face::Happy), ui::dim("·"), cmd("clank run --once"));
    Ok(())
}

// -------------------------------------------------------------------- status

fn tally(entries: &[LedgerEntry], posted: usize) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let secs: u64 = entries.iter().map(|e| e.duration_s).sum();
    let projects: std::collections::HashSet<&RepoId> = entries.iter().map(|e| &e.repo).collect();
    Some(format!(
        "{} run for {} · {} posted · {} of agent time",
        ui::plural(entries.len(), "unit", "units"),
        ui::plural(projects.len(), "project", "projects"),
        ui::plural(posted, "result", "results"),
        ui::duration(secs)
    ))
}

fn status(home: &Path) -> Result<()> {
    let cfg = Config::load(&config_path(home))?;
    let now = Utc::now();
    let entries = Ledger::new(home).entries()?;
    let outbox = Outbox::new(home).list()?;
    let pending = outbox.iter().filter(|e| e.state == State::Pending).count();
    let posted = outbox.iter().filter(|e| e.state == State::Submitted).count();

    let budget = check_budget(&cfg.budget, &entries, now);
    let open = in_windows(&cfg.windows()?, now.with_timezone(&Local));
    // Each agent is a subscription of its own, so each has its own usage.
    let team = agent::build_team(&cfg, home)?;
    let usage: Vec<(String, Option<Result<Option<Headroom>>>)> = team
        .iter()
        .map(|agent| {
            let read = cfg.headroom.enabled.then(|| {
                let spin = Spinner::quiet("  ", &format!("reading {}'s subscription usage", agent.name()));
                let h = agent.headroom();
                spin.finish();
                h
            });
            (agent.name().to_string(), read)
        })
        .collect();
    let spare = |read: &Option<Result<Option<Headroom>>>| match read {
        Some(Ok(Some(h))) => check_headroom(h, &cfg.headroom, now).ok,
        _ => true,
    };
    let pause = paused(home, now);
    let giving = pause.is_none() && open && budget.ok && usage.iter().any(|(_, read)| spare(read));
    ui::header(if giving { Face::Happy } else { Face::Asleep }, &["status"]);

    match pause {
        Some(Some(t)) => ui::kv(
            "paused",
            &format!(
                "{} {}",
                ui::yellow(&format!("until {}", t.with_timezone(&Local).format("%a %H:%M"))),
                ui::dim("· clank resume")
            ),
        ),
        Some(None) => ui::kv("paused", &format!("{} {}", ui::yellow("until you resume"), ui::dim("· clank resume"))),
        None => {}
    }
    for (i, left) in runner::inflight_all(home).iter().enumerate() {
        let what = format!("{}#{} ({})", left.repo, left.number, left.kind);
        let who = if team.len() > 1 { format!("{} on ", left.slot) } else { String::new() };
        ui::kv(
            if i == 0 { "working" } else { "" },
            &format!(
                "{who}{what} {}",
                ui::dim(&format!("· started {}", left.started.with_timezone(&Local).format("%H:%M")))
            ),
        );
    }
    ui::kv("mode", &mode_line(cfg.mode));
    let windows = if cfg.budget.windows.is_empty() { "any time".to_string() } else { cfg.budget.windows.join(", ") };
    ui::kv("windows", &if open { windows } else { format!("{windows} {}", ui::yellow("(closed now)")) });

    let day = units_since(&entries, now - chrono::Duration::hours(24));
    let week = units_since(&entries, now - chrono::Duration::days(7));
    let (dmax, wmax) = (cfg.budget.max_units_per_day, cfg.budget.max_units_per_week);
    ui::kv(
        "budget",
        &format!("{}{day}/{dmax} today   {}{week}/{wmax} this week", ui::dots(day, dmax), ui::dots(week, wmax)),
    );

    for (name, read) in &usage {
        // With one agent the rows are "usage" and "headroom"; with several,
        // each agent's rows start with its name.
        let (first, second) = if usage.len() > 1 { (name.as_str(), "") } else { ("usage", "headroom") };
        match read {
            Some(Ok(Some(h))) => {
                for (i, line) in usage_lines(h, &cfg.headroom, now).iter().enumerate() {
                    ui::kv(if i == 0 { first } else { "" }, line);
                }
                ui::kv(second, &headroom_line(&check_headroom(h, &cfg.headroom, now)));
            }
            Some(Ok(None)) => ui::kv(first, &ui::dim("usage not reported by this agent; unit caps apply")),
            Some(Err(e)) => ui::kv(first, &ui::warn(&format!("usage unknown ({e:#})"))),
            None => ui::kv(first, &ui::dim("usage not checked (headroom.enabled = false)")),
        }
    }

    if pending > 0 {
        ui::kv(
            "outbox",
            &format!("{} waiting for you {} {}", ui::bold(&pending.to_string()), ui::dim("→"), cmd("clank outbox")),
        );
        let soonest = outbox.iter().filter(|e| e.state == State::Pending).filter_map(|e| e.claim_expires).min();
        if let Some(t) = soonest.filter(|t| *t - now < chrono::Duration::hours(6)) {
            let when = until(t, now);
            let note = if when == "expired" {
                "a claim has lapsed: other donors may take that work".to_string()
            } else {
                format!("a claim lapses {when}: post or discard it before then")
            };
            ui::kv("", &ui::warn(&note));
        }
    } else {
        ui::kv("outbox", &ui::dim("empty"));
    }
    if let Some(t) = tally(&entries, posted) {
        ui::kv("donated", &t);
    }

    if !entries.is_empty() {
        ui::section("recent");
        for e in entries.iter().rev().take(8) {
            let when = e.ts.with_timezone(&Local).format("%b %e %H:%M").to_string();
            let target = format!("{}#{}", e.repo, e.number);
            let outcome = match e.outcome.as_str() {
                "abandoned" | "error" => ui::yellow(&ui::pad(&e.outcome, 9)),
                other => ui::green(&ui::pad(other, 9)),
            };
            println!(
                "  {}  {} {}  {outcome} {}",
                ui::dim(&when),
                ui::kind(e.kind),
                ui::pad(&ui::fit(&target, 30), 30),
                ui::dim(&ui::duration(e.duration_s))
            );
        }
    }
    println!();
    Ok(())
}

// ------------------------------------------------------------------ projects

fn print_survey(s: &work::Survey) {
    if let Some(why) = &s.skipped {
        println!("  {}  {}", ui::bold(&s.repo.to_string()), ui::yellow(&format!("skipped · {why}")));
        return;
    }
    let m = s.manifest.as_ref().expect("unskipped survey has a manifest");
    let kinds: Vec<String> = m.enabled_kinds().into_iter().map(ui::kind_tag).collect();
    println!("  {}  {}", ui::bold(&s.repo.to_string()), kinds.join(&ui::dim(" · ")));
    if let Some(summary) = &m.project.summary {
        println!("  {}", ui::dim(summary));
    }
    let mut any = false;
    for (kind, _, items) in &s.kinds {
        for work::Candidate { item, verdict, .. } in items {
            any = true;
            let state = match verdict {
                Ok(()) => ui::green("● available"),
                Err(why) => ui::dim(&format!("○ {why}")),
            };
            println!(
                "    {} {} {}  {state}",
                ui::dim(&ui::pad(&format!("#{}", item.number), 6)),
                ui::kind(*kind),
                ui::pad(&ui::fit(&item.title, 44), 44)
            );
        }
    }
    if !any {
        println!("    {}", ui::dim("nothing labeled for donated work right now"));
    }
}

fn projects(home: &Path) -> Result<()> {
    let cfg = Config::load(&config_path(home))?;
    let forge = Gh;
    let donor = forge.viewer()?;
    let spin = Spinner::quiet("  ", "gathering your projects");
    let found = registry::resolve(&cfg, &forge, &Ledger::new(home).entries()?);
    spin.finish();
    ui::header(Face::Idle, &["projects"]);
    for w in &found.warnings {
        println!("  {}", ui::warn(w));
    }
    if found.repos.is_empty() {
        println!("  No projects yet. Add some under {} in {},", ui::bold("[projects]"), tilde(&config_path(home)));
        println!(
            "  or turn on {} to find ones tagged with the {} topic.\n",
            ui::bold("[discover]"),
            ui::bold(config::DEFAULT_TOPIC)
        );
        return Ok(());
    }
    for repo in &found.repos {
        let spin = Spinner::quiet("  ", &format!("looking at {repo}"));
        let survey = work::survey(&forge, repo, &donor, &cfg.first_kind(), &cfg.kinds_for(repo), Utc::now());
        spin.finish();
        match survey {
            Ok(s) => print_survey(&s),
            Err(e) => println!("  {}  {}", ui::bold(&repo.to_string()), ui::red(&format!("{e:#}"))),
        }
        if found.discovered.contains(repo) {
            println!("    {}", ui::dim("found by topic · results are held for your review"));
        }
        println!();
    }
    Ok(())
}

// ----------------------------------------------------------------------- run

const INDENT: &str = "         ";

fn change_summary(changes: &[String]) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let (mut added, mut deleted) = (0u32, 0u32);
    for c in changes {
        let mut parts = c.rsplitn(3, ' ');
        deleted += parts.next().and_then(|d| d.trim_start_matches('-').parse::<u32>().ok()).unwrap_or(0);
        added += parts.next().and_then(|a| a.trim_start_matches('+').parse::<u32>().ok()).unwrap_or(0);
    }
    Some(format!(
        "{} {} {}",
        ui::plural(changes.len(), "file", "files"),
        ui::green(&format!("+{added}")),
        ui::red(&format!("−{deleted}"))
    ))
}

fn result_line(e: &Entry) -> String {
    let mut parts = vec![ui::bold(&e.status)];
    parts.extend(change_summary(&e.changes));
    parts.push(ui::dim(&ui::duration(e.duration_s)));
    ui::ok(&parts.join(&ui::dim(" · ")))
}

fn print_submitted(e: &Entry, forge: &dyn Forge, home: &Path) {
    let what = match (e.kind, e.result_ref) {
        (WorkKind::Fix, Some(pr)) => format!("opened draft pull request {}", ui::bold(&format!("{}#{pr}", e.repo))),
        _ => format!("posted the {} on {}", e.kind, ui::bold(&format!("{}#{}", e.repo, e.number))),
    };
    println!("{INDENT}{}", ui::ok(&what));
    let link = match (e.kind, e.result_ref) {
        (WorkKind::Fix, Some(pr)) => forge.pull_url(&e.repo, pr),
        _ => forge.web_url(&e.repo, e.number),
    };
    if let Some(url) = link {
        println!("{INDENT}  {}", ui::dim(&url));
    }
    let posted = Outbox::new(home).list().map_or(0, |l| l.iter().filter(|x| x.state == State::Submitted).count());
    if posted > 0 {
        let nth = match posted {
            1 => "your first donated result".to_string(),
            n => format!("{n} results donated so far"),
        };
        println!("{INDENT}{} {}", ui::magenta("✦"), ui::dim(&format!("{nth}. Thank you.")));
    }
}

fn report(outcome: &Outcome, forge: &dyn Forge, home: &Path) {
    match outcome {
        Outcome::DryRun(e) => {
            println!("{INDENT}{}", result_line(e));
            println!("{INDENT}  {}", ui::dim("dry run: nothing was posted"));
            println!("{INDENT}  {} {}", ui::dim("read it"), cmd(&format!("clank outbox show {}", e.id)));
        }
        Outcome::Queued(e, note) => {
            println!("{INDENT}{}", result_line(e));
            if let Some(n) = note {
                println!("{INDENT}  {}", ui::warn(&format!("posting failed: {n}")));
            }
            println!("{INDENT}  {}", ui::dim("held for your review"));
            println!("{INDENT}  {} {}", ui::dim("read it"), cmd(&format!("clank outbox show {}", e.id)));
            println!("{INDENT}  {} {}", ui::dim("post it"), cmd(&format!("clank outbox submit {}", e.id)));
        }
        Outcome::Submitted(e) => {
            println!("{INDENT}{}", result_line(e));
            print_submitted(e, forge, home);
        }
        Outcome::Abandoned(reason) => {
            println!("{INDENT}{} let it go {}", ui::face(Face::Puzzled), ui::dim(&format!("· {reason}")));
        }
        Outcome::LostClaim => println!("{INDENT}{}", ui::dim("○ another donor claimed it first")),
    }
}

fn stamp() -> String {
    ui::dim(&Local::now().format("%H:%M").to_string())
}

fn announce(unit: &work::Unit) {
    println!(
        "  {}  {} {} {} {}",
        stamp(),
        ui::magenta("◆"),
        ui::bold(&format!("{}#{}", unit.repo, unit.item.number)),
        ui::kind_tag(unit.kind),
        ui::fit(&unit.item.title, 46)
    );
}

fn run(home: &Path, args: RunArgs) -> Result<()> {
    let cfg = Config::load(&config_path(home))?;
    let forge = Gh;
    let donor = forge.viewer().context("clank needs a signed-in `gh` to talk to GitHub")?;
    if args.repo.is_none() && !has_sources(&cfg) {
        bail!(
            "no projects configured: add some under [projects] in {}, or enable [discover]",
            tilde(&config_path(home))
        );
    }
    let team = agent::build_team(&cfg, home)?;

    let spinner: RefCell<Option<Spinner>> = RefCell::new(None);
    let progress = |label: &str| {
        if let Some(s) = spinner.borrow().as_ref() {
            s.set(label);
        }
    };
    // One context per agent. They take turns: this command works one unit at
    // a time. The daemon is what works a unit per agent at once.
    let ctxs: Vec<Ctx> = team
        .iter()
        .map(|agent| Ctx {
            cfg: &cfg,
            home,
            forge: &forge,
            agent: agent.as_ref(),
            donor: donor.clone(),
            progress: &progress,
        })
        .collect();
    let filter = Filter { kind: args.kind, number: args.number, held: Vec::new() };
    let nap = Duration::from_secs(cfg.budget.poll_minutes.max(1) * 60);
    let names: Vec<&str> = team.iter().map(|a| a.name()).collect();
    ui::header(
        Face::Busy,
        &[&format!("@{donor}"), &names.join(" + "), &header_mode(&cfg, args.dry_run, args.repo.as_ref())],
    );

    // A previous run may have died mid-unit. Let go of what it was holding.
    for left in runner::recover(&ctxs[0]) {
        let what = format!("{}#{} ({})", left.repo, left.number, left.kind);
        println!(
            "  {}  {}",
            stamp(),
            ui::warn(&format!("the last run was interrupted on {what}; its claim was released"))
        );
    }

    // Whose turn it is. The agent after the one that last worked goes first.
    let mut turn = 0;
    loop {
        let worked = match run_cycle(&ctxs, &mut turn, &args, &filter, &spinner) {
            Ok(worked) => worked,
            Err(e) => {
                spinner.borrow_mut().take();
                if args.once {
                    return Err(e);
                }
                println!("  {}  {}", stamp(), ui::fail(&format!("{e:#}")));
                false
            }
        };
        if args.once {
            println!();
            return Ok(());
        }
        // After a unit, look again soon; otherwise wait out the poll interval.
        std::thread::sleep(if worked { Duration::from_secs(30) } else { nap });
    }
}

/// One pass: gate, find, work. Each agent is tried in turn until one has
/// usage to spare and finds something. Returns whether a unit was worked.
fn run_cycle(
    ctxs: &[Ctx],
    turn: &mut usize,
    args: &RunArgs,
    filter: &Filter,
    spinner: &RefCell<Option<Spinner>>,
) -> Result<bool> {
    let with_spinner = |label: &str| *spinner.borrow_mut() = Some(Spinner::quiet(INDENT, label));
    let clear = || drop(spinner.borrow_mut().take());
    let (cfg, home, forge) = (ctxs[0].cfg, ctxs[0].home, ctxs[0].forge);
    let filter = &Filter { held: Outbox::new(home).held(), ..filter.clone() };
    let several = ctxs.len() > 1;
    let holding = |who: &str, why: &str| {
        let who = if several { format!("{who} ") } else { String::new() };
        println!("  {}  {} {who}holding back {}", stamp(), ui::face(Face::Asleep), ui::dim(&format!("· {why}")));
    };

    let shared = if args.force {
        Verdict::yes("checks skipped (--force)")
    } else {
        runner::shared_gate(cfg, home, 0, Utc::now())?
    };
    if !shared.ok {
        holding("", &shared.reason);
        return Ok(false);
    }

    let ledger = Ledger::new(home).entries()?;
    let pool = match &args.repo {
        Some(r) => registry::Resolved { repos: vec![r.clone()], ..Default::default() },
        None => {
            with_spinner("gathering your projects");
            let pool = registry::resolve(cfg, forge, &ledger);
            clear();
            pool.warnings.iter().for_each(|w| println!("{INDENT}{}", ui::warn(w)));
            pool
        }
    };

    let mut looked_in = 0;
    let mut passed = Vec::new();
    for offset in 0..ctxs.len() {
        let index = (*turn + offset) % ctxs.len();
        let ctx = &ctxs[index];
        let name = ctx.agent.name();
        let verdict = if args.force {
            shared.clone()
        } else {
            with_spinner(&format!("checking {name}'s headroom"));
            let v = runner::usage_gate(cfg, ctx.agent, &shared, Utc::now()).0;
            clear();
            v
        };
        if !verdict.ok {
            holding(name, &verdict.reason);
            continue;
        }
        let who = if several { format!(" with {name}") } else { String::new() };
        println!("  {}  {} {}", stamp(), ui::ok(&format!("donating{who}")), ui::dim(&format!("· {}", verdict.reason)));

        let repos = runner::open_projects(cfg, home, name, &ledger, pool.repos.clone(), Utc::now());
        if repos.is_empty() {
            continue;
        }
        looked_in = looked_in.max(repos.len());
        with_spinner(&format!("looking for work in {}", ui::plural(repos.len(), "project", "projects")));
        let found = work::find_unit(forge, &repos, &ctx.donor, ctx.agent.kind(), cfg, filter, |why| passed.push(why));
        clear();
        let Some(unit) = found? else { continue };

        announce(&unit);
        let discovered = pool.discovered.contains(&unit.repo);
        let mode = if args.dry_run { Mode::DryRun } else { cfg.mode_for(&unit.repo, discovered) };
        if discovered {
            println!("{INDENT}{}", ui::dim("found by topic, not on any list you chose"));
        }
        *spinner.borrow_mut() = Some(Spinner::start(INDENT, "getting started"));
        let outcome = runner::run_unit(ctx, &unit, mode);
        clear();
        *turn = (index + 1) % ctxs.len();
        report(&outcome?, forge, home);
        return Ok(true);
    }

    passed.dedup();
    if args.verbose {
        passed.iter().for_each(|why| println!("{INDENT}{}", ui::dim(&format!("○ {why}"))));
    }
    if looked_in == 0 {
        println!("  {}  {} no projects to look at right now", stamp(), ui::face(Face::Idle));
    } else {
        let hint = if args.verbose || passed.is_empty() { "" } else { " (-v says why)" };
        println!(
            "  {}  {} nothing to do across {}{}",
            stamp(),
            ui::face(Face::Idle),
            ui::plural(looked_in, "project", "projects"),
            ui::dim(hint)
        );
    }
    Ok(false)
}

// -------------------------------------------------------------------- daemon

fn daemon_cmd(home: &Path, port: u16, dry_run: bool) -> Result<()> {
    daemon::serve(home, daemon::Options { port, dry_run, companion: None }, |shared, cfg| {
        ui::header(
            Face::Busy,
            &["daemon", &format!("@{}", shared.donor()), &team_names(cfg), &header_mode(cfg, dry_run, None)],
        );
        ui::kv(
            "local api",
            &format!("http://127.0.0.1:{} {}", shared.port(), ui::dim("· loopback only, token required")),
        );
        ui::kv("found via", &tilde(&home.join("daemon.json")));
        ui::kv(
            "interface",
            &format!("{} {}", cmd("clank up"), ui::dim("· starts this and the web interface together")),
        );
        println!("\n  {}\n", ui::dim("Ctrl-C to stop."));
    })
}

/// `clank down`: stop what `clank up` or `clank daemon` started, from any
/// terminal.
fn down_cmd(home: &Path) -> Result<()> {
    // Read before stopping: the daemon does not tidy these away itself.
    let working = runner::inflight_all(home);
    let stopped = daemon::stop(home)?;
    ui::header(Face::Asleep, &["down"]);
    match stopped {
        None => println!("  Clank was not running here.\n"),
        Some(pid) => {
            println!(
                "  {}",
                ui::ok(&format!("stopped the daemon and the web interface {}", ui::dim(&format!("· process {pid}"))))
            );
            for unit in &working {
                println!(
                    "  {}",
                    ui::warn(&format!(
                        "{}#{} ({}) was in progress and is lost; its claim is released the next time clank starts",
                        unit.repo, unit.number, unit.kind
                    ))
                );
            }
            println!("  {}\n", ui::dim("Results already in the outbox are kept."));
        }
    }
    Ok(())
}

/// A web interface clank can start.
enum Hub {
    /// A built release, started by this launcher. It needs nothing installed.
    Packaged(PathBuf),
    /// The source in a checkout, run with `mix`. It needs Elixir.
    Source(PathBuf),
}

/// What kind of web interface is at `dir`, if any.
fn hub_at(dir: &Path) -> Option<Hub> {
    let launcher = dir.join("bin").join(if cfg!(windows) { "clank_hub.bat" } else { "clank_hub" });
    if launcher.is_file() {
        Some(Hub::Packaged(launcher))
    } else if dir.join("mix.exs").is_file() {
        Some(Hub::Source(dir.to_path_buf()))
    } else {
        None
    }
}

/// Find the web interface: where `CLANK_HUB_DIR` says, else the `hub`
/// directory beside this executable (how a download is laid out), else the
/// `hub/` directory of the checkout this binary was built from.
fn find_hub() -> Result<Hub> {
    if let Some(dir) = std::env::var_os("CLANK_HUB_DIR").map(PathBuf::from) {
        return hub_at(&dir).with_context(|| format!("CLANK_HUB_DIR is {}, which holds no web interface", tilde(&dir)));
    }
    // Resolve links first: a download is often linked into a bin directory.
    let beside = std::env::current_exe().and_then(|exe| exe.canonicalize()).ok().and_then(|exe| {
        let dir = exe.parent()?;
        hub_at(&dir.join("hub"))
    });
    if let Some(hub) = beside {
        return Ok(hub);
    }
    hub_at(&Path::new(env!("CARGO_MANIFEST_DIR")).join("hub")).context(
        "the web interface was not found beside this executable (downloads from the releases page include it; or set CLANK_HUB_DIR; `clank daemon` runs without it)",
    )
}

fn open_in_browser(url: &str) -> bool {
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(target_os = "windows") {
        ("cmd", &["/C", "start", ""])
    } else {
        ("xdg-open", &[])
    };
    Command::new(program)
        .args(args)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// One command for the whole local setup: the daemon in this process, the
/// web interface as a child, and a browser pointed at it.
fn up_cmd(home: &Path, dry_run: bool, no_open: bool, ui_port: u16) -> Result<()> {
    use std::process::Stdio;
    if !config_path(home).exists() {
        // First run: do not make someone read an error to find `clank init`.
        init(home, false)?;
    }
    let hub = find_hub()?;
    if let Hub::Source(dir) = &hub {
        // Checked from inside hub/, where a version manager's pin for Elixir applies.
        let has_mix = Command::new("mix").arg("--version").current_dir(dir).output().is_ok_and(|o| o.status.success());
        if !has_mix {
            bail!("the web interface needs Elixir (`mix` was not found); `clank daemon` runs without it");
        }
        if !dir.join("deps").is_dir() || !dir.join("_build").is_dir() {
            println!("  {}", ui::dim("first run: fetching and building the web interface (a minute or two)"));
            let done = Command::new("mix").arg("setup").current_dir(dir).stdout(Stdio::null()).status()?;
            if !done.success() {
                bail!("`mix setup` failed in {}", tilde(dir));
            }
        }
    }

    // Clank makes the interface's access token, so it knows the link without
    // reading anything back from the child.
    let token = daemon::random_token()?;
    let url = format!("http://127.0.0.1:{ui_port}/?token={token}");
    std::fs::create_dir_all(home.join("logs"))?;
    let log = std::fs::File::create(home.join("logs").join("hub.log"))?;
    let mut launch = match &hub {
        // A packaged interface carries its own runtime. It is told to serve,
        // to stay off the network as an Erlang node, and to keep its scratch
        // files in the clank home, since its own directory may be read-only.
        Hub::Packaged(launcher) => {
            let mut c = Command::new(launcher);
            c.arg("start")
                .env("PHX_SERVER", "true")
                .env("RELEASE_DISTRIBUTION", "none")
                .env("RELEASE_TMP", home.join("hub-tmp"))
                .current_dir(home);
            c
        }
        Hub::Source(dir) => {
            let mut c = Command::new("mix");
            c.arg("phx.server").current_dir(dir);
            c
        }
    };
    let mut child = launch
        .env("CLANK_HOME", home)
        .env("CLANK_HUB_PORT", ui_port.to_string())
        .env("CLANK_HUB_TOKEN", &token)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()
        .context("could not start the web interface")?;

    let link = url.clone();
    std::thread::spawn(move || {
        // Wait for the interface to listen, then show it.
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], ui_port));
        for _ in 0..600 {
            if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
                if no_open || !open_in_browser(&link) {
                    println!("  {} {}\n", ui::dim("open"), cmd(&link));
                } else {
                    println!("  {}\n", ui::ok("opened the web interface in your browser"));
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("  {}", ui::warn("the web interface did not start; see logs/hub.log in the clank home"));
    });

    let options = daemon::Options { port: 0, dry_run, companion: Some(child.id()) };
    let result = daemon::serve(home, options, |shared, cfg| {
        ui::header(
            Face::Busy,
            &["up", &format!("@{}", shared.donor()), &team_names(cfg), &header_mode(cfg, dry_run, None)],
        );
        ui::kv("daemon", &format!("running {}", ui::dim("· local API on loopback, token required")));
        ui::kv("interface", &format!("http://127.0.0.1:{ui_port} {}", ui::dim("· starting")));
        println!("\n  {}\n", ui::dim("Ctrl-C stops both."));
    });
    let _ = child.kill();
    result
}

// -------------------------------------------------------------------- outbox

fn state_badge(state: State) -> String {
    let label = ui::pad(state.as_str(), 9);
    match state {
        State::Pending => ui::yellow(&label),
        State::Submitted => ui::green(&label),
        State::DryRun => ui::cyan(&label),
        State::Discarded => ui::dim(&label),
    }
}

fn indent_block(text: &str) {
    for line in text.lines() {
        if line.trim().is_empty() {
            println!();
        } else {
            println!("  {line}");
        }
    }
}

fn print_patch(patch: &str) {
    for line in patch.trim_end().lines() {
        let painted = if line.starts_with("+++")
            || line.starts_with("---")
            || line.starts_with("diff ")
            || line.starts_with("index ")
        {
            ui::dim(line)
        } else if line.starts_with('+') {
            ui::green(line)
        } else if line.starts_with('-') {
            ui::red(line)
        } else if line.starts_with("@@") {
            ui::cyan(line)
        } else {
            line.to_string()
        };
        println!("  {painted}");
    }
}

fn print_entry(e: &Entry, forge: &dyn Forge, home: &Path) {
    println!("  {}  {}", ui::bold(&e.id), state_badge(e.state));
    println!("  {} {} {}", ui::bold(&format!("{}#{}", e.repo, e.number)), ui::kind_tag(e.kind), e.item_title);
    println!("  {}\n", ui::dim(&format!("{} reported {} after {}", e.agent, e.status, ui::duration(e.duration_s))));

    if e.kind == WorkKind::Fix {
        ui::rule(if e.draft { "draft pull request" } else { "pull request" });
        println!("  {}\n", ui::bold(&e.title));
    } else {
        ui::rule("comment");
    }
    indent_block(&e.body);

    if let Some(branch) = &e.branch {
        println!();
        ui::rule("change");
        let patch =
            Workspace::prepare(&home.join("work"), &e.repo, &forge.git_url(&e.repo)).and_then(|ws| ws.show(branch));
        match patch {
            Ok(p) => print_patch(&p),
            Err(_) => e.changes.iter().for_each(|c| println!("  {c}")),
        }
    }

    println!();
    match e.state {
        State::Pending => {
            println!("  {} {}", ui::dim("post it   "), cmd(&format!("clank outbox submit {}", e.id)));
            println!("  {} {}", ui::dim("drop it   "), cmd(&format!("clank outbox discard {}", e.id)));
        }
        State::DryRun => println!("  {}", ui::dim("made in dry-run mode: it can be read, not posted")),
        _ => {}
    }
    println!("  {} {}\n", ui::dim("transcript"), ui::dim(&tilde(&e.log)));
}

fn outbox_cmd(home: &Path, action: OutboxCmd) -> Result<()> {
    let ob = Outbox::new(home);
    match action {
        OutboxCmd::List { all } => {
            let entries: Vec<Entry> =
                ob.list()?.into_iter().filter(|e| all || matches!(e.state, State::Pending | State::DryRun)).collect();
            if entries.is_empty() {
                ui::header(Face::Asleep, &["outbox"]);
                println!("  Nothing waiting. Finished work lands here for you to read before it is posted.\n");
                return Ok(());
            }
            ui::header(Face::Idle, &["outbox"]);
            let now = Utc::now();
            for e in &entries {
                println!(
                    "  {} {} {}  {}",
                    state_badge(e.state),
                    ui::kind(e.kind),
                    ui::pad(&ui::fit(&format!("{}#{} {}", e.repo, e.number, e.item_title), 44), 44),
                    cmd(&e.id)
                );
                if let (State::Pending, Some(t)) = (e.state, e.claim_expires) {
                    let when = until(t, now);
                    let note =
                        if when == "expired" { "claim lapsed".to_string() } else { format!("claim lapses {when}") };
                    let urgent = t - now < chrono::Duration::hours(6);
                    println!("  {} {}", ui::pad("", 16), if urgent { ui::yellow(&note) } else { ui::dim(&note) });
                }
            }
            println!("\n  {} {}\n", ui::dim("read one with"), cmd("clank outbox show <id>"));
            Ok(())
        }
        OutboxCmd::Show { id } => {
            let e = ob.find(&id)?;
            ui::header(Face::Idle, &["outbox"]);
            print_entry(&e, &Gh, home);
            Ok(())
        }
        OutboxCmd::Submit { id } => {
            let mut e = ob.find(&id)?;
            ui::header(Face::Busy, &["outbox"]);
            let spin = Spinner::start(INDENT, "posting");
            let result = outbox::submit(&mut e, &Gh, home);
            spin.finish();
            result?;
            print_submitted(&e, &Gh, home);
            println!();
            Ok(())
        }
        OutboxCmd::Discard { id } => {
            let mut e = ob.find(&id)?;
            outbox::discard(&mut e, &Gh, home)?;
            ui::header(Face::Idle, &["outbox"]);
            println!("  {}\n", ui::ok(&format!("discarded {} and released its claim", e.id)));
            Ok(())
        }
    }
}

// ------------------------------------------------------------------ manifest

#[cfg(unix)]
fn sandbox_relay(socket: &Path, argv: &[String]) -> Result<()> {
    std::process::exit(clankathome::proxy::relay_and_run(socket, argv)?)
}

#[cfg(not(unix))]
fn sandbox_relay(_socket: &Path, _argv: &[String]) -> Result<()> {
    bail!("clank has no sandbox on this platform")
}

/// `clank manifest try`: prove that a project builds and checks under the
/// same conditions a unit of work gets, without an agent.
fn manifest_try(home: &Path, repo: &str, manifest_file: Option<PathBuf>) -> Result<()> {
    use clankathome::deps::{self, Dirs, Prepared};
    use clankathome::git::Workspace;

    let repo: RepoId = repo.parse().with_context(|| format!("`{repo}` is not an owner/name"))?;
    let sandbox_cfg = match Config::load(&home.join("config.toml")) {
        Ok(cfg) => cfg.sandbox,
        Err(_) => config::SandboxCfg::default(),
    };
    ui::header(Face::Busy, &["manifest", "try"]);

    let spin = Spinner::quiet("  ", &format!("cloning {repo}"));
    let info = Gh.repo(&repo)?;
    let ws = Workspace::prepare(&home.join("work"), &repo, &Gh.git_url(&repo))?;
    ws.checkout_fresh("clank/scratch", &format!("origin/{}", info.default_branch))?;
    spin.finish();
    let (source, text) = match &manifest_file {
        Some(path) => (path.display().to_string(), std::fs::read_to_string(path)?),
        None => {
            let path = MANIFEST_PATHS
                .iter()
                .find(|p| ws.tree.join(p).is_file())
                .with_context(|| format!("{repo} has no manifest (pass one with --manifest)"))?;
            (format!("{repo}:{path}"), std::fs::read_to_string(ws.tree.join(path))?)
        }
    };
    let m = Manifest::parse(&text).with_context(|| source.clone())?;
    println!("  {}", ui::ok(&format!("cloned {} {}", ui::bold(&repo.to_string()), ui::dim(&format!("· {source}")))));

    let dirs = Dirs::beside(&ws.tree);
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let log = home.join("logs").join(format!("try-{}-{stamp}.log", repo.name));
    let (permitted, dropped) = sandbox_cfg.permitted(&m.agent.network);

    ui::section("fetch · network limited to the allowlist");
    println!("  {}", ui::dim(&if permitted.is_empty() { "no hosts".to_string() } else { permitted.join(", ") }));
    if !dropped.is_empty() {
        println!(
            "  {}",
            ui::warn(&format!("not on your sandbox.allowed_domains, so not reachable: {}", dropped.join(", ")))
        );
    }
    let started = std::time::Instant::now();
    let spin = Spinner::quiet("  ", "running setup");
    let prepared = deps::fetch(&sandbox_cfg, &m, &dirs, &log);
    spin.finish();
    match prepared {
        Prepared::NoSandbox => bail!(
            "this machine has no sandbox clank can use, so there is nothing to try (macOS has one built in; on Linux install bubblewrap)"
        ),
        Prepared::Failed(why) => {
            println!("  {}", ui::fail(&why));
            bail!("setup does not succeed in the sandbox");
        }
        Prepared::Ready if m.agent.setup.is_empty() => println!("  {}", ui::dim("no setup commands")),
        Prepared::Ready => {
            let took = ui::dim(&ui::duration(started.elapsed().as_secs()));
            println!("  {}", ui::ok(&format!("{} {took}", ui::plural(m.agent.setup.len(), "command", "commands"))));
        }
    }

    ui::section("build from clean · no network");
    ws.clean_untracked()?;
    let sandbox = dirs.rebuild(&sandbox_cfg).context("the sandbox stopped working")?;
    let budget = std::time::Duration::from_secs(sandbox_cfg.verify_timeout_minutes.max(1) * 60);
    let mut failed = 0;
    for command in m.agent.setup.iter().chain(&m.agent.check) {
        let spin = Spinner::quiet("  ", command);
        let ran = sandbox.run(command, budget, &log)?;
        spin.finish();
        let took = ui::dim(&ui::duration(ran.duration.as_secs()));
        if ran.ok {
            println!("  {}", ui::ok(&format!("{command} {took}")));
        } else {
            failed += 1;
            let why = if ran.timed_out { "timed out" } else { "failed" };
            println!(
                "  {}",
                ui::fail(&format!(
                    "{command} {}",
                    ui::dim(&format!("{why} · {}", ui::duration(ran.duration.as_secs())))
                ))
            );
        }
    }
    if m.agent.check.is_empty() {
        println!("  {}", ui::dim("no check commands"));
    }
    println!();
    ui::kv("output", &tilde(&log));
    if failed > 0 {
        bail!("{} did not pass in the sandbox", ui::plural(failed, "command", "commands"));
    }
    println!("\n  {}\n", ui::ok("a donor's machine can build and check this project"));
    Ok(())
}

fn manifest_cmd(home: &Path, action: ManifestCmd) -> Result<()> {
    let target = match action {
        ManifestCmd::Try { repo, manifest } => return manifest_try(home, &repo, manifest),
        ManifestCmd::Init => {
            // Raw TOML, so it can be redirected straight into a file.
            print!("{}", manifest::STARTER);
            return Ok(());
        }
        ManifestCmd::Check { target } => target,
    };
    let (source, text) = match target {
        Some(t) if Path::new(&t).is_file() => (t.clone(), std::fs::read_to_string(&t)?),
        Some(t) => {
            let repo: RepoId = t.parse().with_context(|| format!("`{t}` is neither a file nor an owner/name"))?;
            let mut found = None;
            for path in MANIFEST_PATHS {
                if let Some(text) = Gh.file(&repo, path)? {
                    found = Some((format!("{repo}:{path}"), text));
                    break;
                }
            }
            found.with_context(|| format!("{repo} has no {} or {}", MANIFEST_PATHS[0], MANIFEST_PATHS[1]))?
        }
        None => {
            let path = MANIFEST_PATHS.iter().find(|p| Path::new(p).is_file()).with_context(|| {
                format!("no {} or {} here (try `clank manifest init`)", MANIFEST_PATHS[0], MANIFEST_PATHS[1])
            })?;
            (path.to_string(), std::fs::read_to_string(path)?)
        }
    };
    let m = Manifest::parse(&text).with_context(|| source.clone())?;

    ui::header(Face::Happy, &["manifest"]);
    println!(
        "  {}",
        ui::ok(&format!("{} is a valid manifest {}", ui::bold(&source), ui::dim(&format!("(schema {})", m.schema))))
    );
    if let Some(summary) = &m.project.summary {
        println!("    {}", ui::dim(summary));
    }
    ui::section("work on offer");
    if m.enabled_kinds().is_empty() {
        println!("  {}", ui::warn("no [work.*] tables: opted in, but nothing is offered"));
    }
    for kind in m.enabled_kinds() {
        let what = match kind {
            WorkKind::Fix => "labeled issue → draft pull request",
            WorkKind::Triage => "labeled bug report → reproduction report",
            WorkKind::Review => "labeled pull request → review comment",
        };
        let label = ui::pad(&format!("`{}`", m.label(kind).unwrap_or_default()), 16);
        println!("  {} {label} {}", ui::kind(kind), ui::dim(what));
    }
    ui::section("limits");
    let p = &m.policy;
    ui::kv("open PRs", &format!("{} at once, across all donors", p.max_open_prs));
    ui::kv("claims", &format!("held {}h, {} attempts per item", p.claim_ttl_hours, p.max_attempts));
    if let Some(fix) = &m.work.fix {
        ui::kv(
            "fix size",
            &format!("up to {} changed lines{}", fix.max_diff_lines, if fix.draft { ", opened as drafts" } else { "" }),
        );
    }
    ui::kv("agents", &if p.agents.is_empty() { "any".to_string() } else { p.agents.join(", ") });
    if !m.agent.setup.is_empty() {
        ui::kv("setup", &format!("{} {}", m.agent.setup.join(" && "), ui::dim("· before the work")));
    }
    if !m.agent.check.is_empty() {
        ui::kv("checks", &format!("{} {}", m.agent.check.join(" && "), ui::dim("· must pass after it")));
    }
    if !m.agent.network.is_empty() {
        ui::kv("network", &m.agent.network.join(", "));
    }
    ui::kv("protected", &m.path_rules()?.patterns.join(", "));
    println!();
    Ok(())
}

// ----------------------------------------------------------- pause and clean

fn pause_cmd(home: &Path, duration: Option<String>) -> Result<()> {
    let until_time = duration.map(|d| budget::parse_span(&d)).transpose()?.map(|span| Utc::now() + span);
    budget::pause(home, until_time)?;
    ui::header(Face::Asleep, &["paused"]);
    match until_time {
        Some(t) => {
            println!("  No new work until {}.", ui::bold(&t.with_timezone(&Local).format("%a %H:%M").to_string()))
        }
        None => println!("  No new work until you run {}.", cmd("clank resume")),
    }
    println!("  {}\n", ui::dim("A unit already in progress finishes; nothing new starts."));
    Ok(())
}

fn resume_cmd(home: &Path) -> Result<()> {
    let was_paused = budget::resume(home)?;
    ui::header(Face::Happy, &["resumed"]);
    println!("  {}\n", if was_paused { "Donating again." } else { "Clank was not paused." });
    Ok(())
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).into_iter().flatten().filter_map(|e| e.ok()).map(|e| dir_size(&e.path())).sum()
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

/// Remove what is safe to lose: transcripts and finished outbox entries past
/// 30 days, and checkouts of projects with nothing pending. Pending work, the
/// ledger and the config are never touched.
fn clean(home: &Path, all: bool) -> Result<()> {
    let cutoff = Utc::now() - chrono::Duration::days(if all { 0 } else { 30 });
    let entries = Outbox::new(home).list()?;
    let (mut logs, mut finished, mut checkouts, mut freed) = (0, 0, 0, 0u64);

    for e in entries.iter().filter(|e| e.state != State::Pending && e.created <= cutoff) {
        for path in [home.join("outbox").join(format!("{}.json", e.id)), e.log.clone(), e.log.with_extension("stderr")]
        {
            freed += dir_size(&path);
            let _ = std::fs::remove_file(path);
        }
        finished += 1;
    }
    let kept_logs: std::collections::HashSet<PathBuf> =
        entries.iter().filter(|e| e.state == State::Pending).map(|e| e.log.clone()).collect();
    for f in std::fs::read_dir(home.join("logs")).into_iter().flatten().filter_map(|e| e.ok()) {
        let path = f.path();
        let old = f.metadata().and_then(|m| m.modified()).is_ok_and(|m| DateTime::<Utc>::from(m) <= cutoff);
        if old && !kept_logs.contains(&path.with_extension("jsonl")) && path.exists() {
            freed += dir_size(&path);
            let _ = std::fs::remove_file(&path);
            logs += 1;
        }
    }
    // A pending fix lives on a branch in its checkout, so those stay.
    let busy: std::collections::HashSet<String> =
        entries.iter().filter(|e| e.state == State::Pending).map(|e| e.repo.slug()).collect();
    let working: Vec<String> = runner::inflight_all(home).iter().map(|l| l.repo.slug()).collect();
    for d in std::fs::read_dir(home.join("work")).into_iter().flatten().filter_map(|e| e.ok()) {
        let name = d.file_name().to_string_lossy().into_owned();
        if !busy.contains(&name) && !working.contains(&name) {
            freed += dir_size(&d.path());
            let _ = std::fs::remove_dir_all(d.path());
            checkouts += 1;
        }
    }

    ui::header(Face::Happy, &["clean"]);
    if logs + finished + checkouts == 0 {
        println!("  Nothing to clean. {}\n", ui::dim(&format!("{} holds {}", tilde(home), megabytes(dir_size(home)))));
        return Ok(());
    }
    println!(
        "  {}",
        ui::ok(&format!(
            "removed {}, {} and {}",
            ui::plural(checkouts, "idle checkout", "idle checkouts"),
            ui::plural(finished, "finished outbox entry", "finished outbox entries"),
            ui::plural(logs, "old transcript", "old transcripts")
        ))
    );
    println!(
        "  {}\n",
        ui::dim(&format!("freed {} · pending work, the ledger and your config were kept", megabytes(freed)))
    );
    Ok(())
}

// ---------------------------------------------------------------------- demo

fn demo_cmd(agent: Option<String>, model: Option<String>, keep: bool, into: Option<PathBuf>) -> Result<()> {
    let root = std::env::temp_dir().join(format!("clank-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let result = demo_run(&root, agent, model, into);
    if keep {
        println!("  {}\n", ui::dim(&format!("demo files kept in {}", root.display())));
    } else {
        let _ = std::fs::remove_dir_all(&root);
    }
    result
}

fn prompt_line(text: &str) {
    println!("\n  {} {}", ui::dim("$"), ui::bold(text));
}

fn demo_run(root: &Path, real_agent: Option<String>, model: Option<String>, into: Option<PathBuf>) -> Result<()> {
    ui::header(Face::Happy, &["demo"]);
    match &real_agent {
        None => {
            println!("  A simulated donation. The project, GitHub and the agent are local stand-ins;");
            println!("  the pipeline is the real one. Nothing leaves this machine.");
        }
        Some(kind) => {
            println!("  A simulated donation worked by your real `{kind}` agent in its sandbox.");
            println!("  The project and GitHub are local stand-ins; nothing is posted anywhere.");
        }
    }

    let donor = "you";
    let fx = demo::fixture(root, donor)?;
    let hold = into.is_some();
    let home = into.unwrap_or_else(|| root.join("home"));
    let mut cfg = Config::default();
    match &real_agent {
        Some(kind) => {
            cfg.agent.kind = kind.clone();
            cfg.agent.model = model;
            cfg.agent.timeout_minutes = 10;
            cfg = Config::validated(cfg)?;
        }
        None => {
            cfg.agent.kind = "command".into();
            cfg.agent.command = demo::agent_command();
        }
    }
    let agent = agent::build(&cfg.agent, &cfg.sandbox, &home)?;
    let agent_kind = agent.kind().to_string();
    let scripted = real_agent.is_none();

    let spinner: RefCell<Option<Spinner>> = RefCell::new(None);
    let progress = |label: &str| {
        // The stand-in agent finishes instantly; linger so each phase can be read.
        if scripted {
            std::thread::sleep(Duration::from_millis(350));
        }
        if let Some(s) = spinner.borrow().as_ref() {
            s.set(label);
        }
    };
    let ctx = Ctx {
        cfg: &cfg,
        home: &home,
        forge: &fx.forge,
        agent: agent.as_ref(),
        donor: donor.into(),
        progress: &progress,
    };

    prompt_line("clank projects");
    print_survey(&work::survey(&fx.forge, &fx.repo, donor, &agent_kind, &cfg.work.kinds, Utc::now())?);

    for _ in 0..3 {
        prompt_line("clank run --once");
        let repos = [fx.repo.clone()];
        let unit = work::find_unit(&fx.forge, &repos, donor, &agent_kind, &cfg, &Filter::default(), |_| {})?
            .context("the demo project ran out of work")?;
        announce(&unit);
        *spinner.borrow_mut() = Some(Spinner::start(INDENT, "getting started"));
        let outcome = runner::run_unit(&ctx, &unit, Mode::Queue);
        spinner.borrow_mut().take();
        let outcome = outcome?;
        report(&outcome, &fx.forge, &home);
        let Outcome::Queued(mut entry, _) = outcome else {
            // Abandoned work stays claimed-then-released; move on to the next kind.
            fx.forge.with(&fx.repo, |r| r.items.retain(|i| i.number != unit.item.number));
            continue;
        };

        if hold {
            continue;
        }
        prompt_line(&format!("clank outbox submit {}", entry.id));
        outbox::submit(&mut entry, &fx.forge, &home)?;
        print_submitted(&entry, &fx.forge, &home);
    }

    if hold {
        println!("\n  {}\n", ui::dim(&format!("results left unposted in {}", tilde(&home))));
        return Ok(());
    }
    println!("\n  {}\n", ui::bold("What the maintainers of demo/greeter see"));
    if let Some(pr) = fx.forge.with(&fx.repo, |r| r.created.first().cloned()) {
        ui::rule("draft pull request");
        println!("  {}\n", ui::bold(&pr.title));
        indent_block(&pr.body);
    }
    for n in [8, 9] {
        for c in fx.forge.comments(&fx.repo, n)? {
            let body = match protocol::Marker::parse(&c.body) {
                Some(_) => c.body.split_once('\n').map_or("", |(_, rest)| rest),
                None => c.body.as_str(),
            };
            println!();
            ui::rule(&format!("comment on #{n}"));
            indent_block(body);
        }
    }
    println!();
    if scripted {
        println!("  {} The agent here is a script, so this shows the plumbing, not the thinking.", ui::magenta("✦"));
        println!("    Note the @mention in the report on #8: clank defused it before posting,");
        println!("    so donated work can never ping people. To watch your own agent do it:");
        println!("    {}\n", cmd("clank demo --agent claude"));
    }
    Ok(())
}
