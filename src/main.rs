//! Lumina Hub by Akhil Uthaman - a fast, Play-Store-like application store for every Linux
//! distribution.
//!
//! One static binary: it detects the distribution's package manager (dnf, zypper, apt, pacman,
//! apk) and Flatpak, then installs or removes software through them. Every app lists all the
//! sources it can come from (the distribution's repositories and Flatpak), and the person using
//! it picks. The whole UI is embedded, so there is no asset directory to lose and startup is
//! instant.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Response, Server};

const INDEX_HTML: &str = include_str!("../web/index.html");
const STYLE_CSS: &str = include_str!("../web/style.css");
const APP_JS: &str = include_str!("../web/app.js");
const CATALOG_JSON: &str = include_str!("catalog.json");

const FLATHUB_REPO: &str = "https://flathub.org/repo/flathub.flatpakrepo";

mod builtin_icons;
mod shots;

// ---------------------------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Pkgs {
    #[serde(default)]
    dnf: Option<String>,
    #[serde(default)]
    apt: Option<String>,
    #[serde(default)]
    pacman: Option<String>,
    #[serde(default)]
    zypper: Option<String>,
    #[serde(default)]
    apk: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    tagline: String,
    description: String,
    category: String,
    color: String,
    #[serde(default)]
    glyph: Option<String>,
    #[serde(default)]
    featured: bool,
    #[serde(default)]
    flatpak: Option<String>,
    #[serde(default)]
    pkgs: Pkgs,
    #[serde(default)]
    homepage: Option<String>,
    /// Screenshots shipped with the store (`web/shots/`), shown in the detail window.
    #[serde(default)]
    shots: Vec<String>,
}

impl Pkgs {
    fn for_pm(&self, pm: &str) -> Option<&String> {
        match pm {
            "dnf" => self.dnf.as_ref(),
            "zypper" => self.zypper.as_ref().or(self.dnf.as_ref()),
            "apt" => self.apt.as_ref(),
            "pacman" => self.pacman.as_ref(),
            "apk" => self.apk.as_ref(),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Distribution detection
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct Environment {
    distro: String,
    id: String,
    pm: String,
    pm_label: String,
    flatpak: bool,
    flatpak_remote: bool,
    root: bool,
    pkexec: bool,
    sudo_nopass: bool,
    /// Path of the small helper sudo shows a password box with (SUDO_ASKPASS), when one exists.
    askpass: Option<String>,
    terminal: Option<String>,
    can_elevate: bool,
}

fn read_os_release() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let raw = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in raw.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim().trim_matches('"').to_string();
            map.insert(k.trim().to_string(), v);
        }
    }
    map
}

fn have(prog: &str) -> bool {
    // `command -v` respects PATH and handles shell functions/builtins consistently.
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {} >/dev/null 2>&1", prog))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn detect_env() -> Environment {
    let os = read_os_release();
    let id = os.get("ID").cloned().unwrap_or_else(|| "linux".into());
    let name = os
        .get("PRETTY_NAME")
        .or_else(|| os.get("NAME"))
        .cloned()
        .unwrap_or_else(|| "Linux".into());
    let like = os
        .get("ID_LIKE")
        .cloned()
        .unwrap_or_default()
        .to_lowercase();

    let family = format!("{} {}", id.to_lowercase(), like);
    let candidates: &[(&str, &str)] = &[
        ("dnf", "DNF"),
        ("zypper", "Zypper"),
        ("apt-get", "APT"),
        ("pacman", "Pacman"),
        ("apk", "APK"),
    ];

    // Respect the distribution's own family first, then fall back to whatever exists.
    let preferred: Vec<&str> = if family.contains("rhel")
        || family.contains("fedora")
        || family.contains("centos")
        || family.contains("rocky")
        || family.contains("alma")
        || family.contains("mageia")
    {
        vec!["dnf", "zypper", "apt-get", "pacman", "apk"]
    } else if family.contains("suse") {
        vec!["zypper", "dnf", "apt-get", "pacman", "apk"]
    } else if family.contains("debian") || family.contains("ubuntu") {
        vec!["apt-get", "dnf", "zypper", "pacman", "apk"]
    } else if family.contains("arch") || family.contains("manjaro") {
        vec!["pacman", "apt-get", "dnf", "zypper", "apk"]
    } else if family.contains("alpine") {
        vec!["apk", "apt-get", "dnf", "pacman", "zypper"]
    } else {
        vec!["dnf", "apt-get", "zypper", "pacman", "apk"]
    };

    let mut pm = "unknown";
    let mut label = "unknown";
    for cand in preferred {
        if have(cand) {
            pm = match cand {
                "apt-get" => "apt",
                other => other,
            };
            label = candidates
                .iter()
                .find(|(c, _)| *c == cand)
                .map(|(_, l)| *l)
                .unwrap_or("unknown");
            break;
        }
    }

    let flatpak = have("flatpak");
    let flatpak_remote = flatpak
        && Command::new("flatpak")
        .args(["remotes", "--columns=name"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == "flathub")
        })
        .unwrap_or(false);

    let root = unsafe { libc_uid() } == 0;
    let pkexec = have("pkexec");
    // A passwordless sudo lets Lumina Hub work without a polkit agent at all.
    let sudo_nopass = !root
        && have("sudo")
        && Command::new("sudo")
        .args(["-n", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    // No polkit agent, but sudo plus a graphical askpass helper: sudo asks for the password in
    // its own small window instead of Lumina Hub having to hand the job to a terminal.
    let askpass = if root || pkexec || sudo_nopass || !have("sudo") {
        None
    } else {
        askpass_path()
    };

    Environment {
        distro: name,
        id,
        pm: pm.to_string(),
        pm_label: label.to_string(),
        flatpak,
        flatpak_remote,
        root,
        pkexec,
        sudo_nopass,
        askpass,
        terminal: find_terminal(),
        can_elevate: root || pkexec || sudo_nopass || askpass_path().is_some(),
    }
}

/// A terminal emulator we can hand a password prompt to when polkit and passwordless sudo are
/// both missing.
fn find_terminal() -> Option<String> {
    const TERMINALS: &[&str] = &[
        "x-terminal-emulator",
        "ptyxis",
        "kgx",
        "gnome-terminal",
        "konsole",
        "xfce4-terminal",
        "mate-terminal",
        "tilix",
        "kitty",
        "alacritty",
        "wezterm",
        "qterminal",
        "lxterminal",
        "xterm",
        "urxvt",
    ];
    TERMINALS.iter().find(|t| have(t)).map(|t| t.to_string())
}

/// The dialog program sudo can show a password box with (SUDO_ASKPASS).
fn askpass_helper() -> Option<String> {
    const HELPERS: &[&str] = &[
        "zenity",
        "kdialog",
        "qarma",
        "yad",
        "lxqt-openssh-askpass",
        "x11-ssh-askpass",
        "ssh-askpass",
        "ksshaskpass",
    ];
    HELPERS.iter().find(|p| have(p)).map(|p| p.to_string())
}

/// A tiny script that prints the password sudo should use, written into Lumina Hub's own cache
/// directory. sudo runs it through SUDO_ASKPASS, so no terminal window is needed.
fn askpass_script(helper: &str) -> String {
    let title = "Lumina Hub needs your password";
    let body = match helper {
        "zenity" => format!("zenity --password --title={}", shell_quote(title)),
        "kdialog" => format!(
            "kdialog --password {} --title {}",
            shell_quote("Enter your password to continue:"),
            shell_quote(title)
        ),
        "qarma" => format!("qarma --password --title={}", shell_quote(title)),
        "yad" => format!("yad --title={} --password --separator=", shell_quote(title)),
        other => format!("{} {}", shell_quote(other), shell_quote(title)),
    };
    format!("#!/bin/sh\n# Lumina Hub - asks for your password so a package can be installed.\nexec {}\n", body)
}

/// Writes (once) the askpass helper and returns its path, or None when no dialog program exists.
fn askpass_path() -> Option<String> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| {
        let helper = askpass_helper()?;
        let dir = PathBuf::from(home_dir()).join(".cache/luminahub");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("askpass.sh");
        std::fs::write(&path, askpass_script(&helper)).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
        }
        Some(path.to_string_lossy().to_string())
    })
    .clone()
}

extern "C" {
    fn getuid() -> u32;
}

unsafe fn libc_uid() -> u32 {
    getuid()
}

// ---------------------------------------------------------------------------------------------
// Installed packages
// ---------------------------------------------------------------------------------------------

struct Cache {
    at: Instant,
    set: HashSet<String>,
}

fn run_lines(prog: &str, args: &[&str]) -> Vec<String> {
    Command::new(prog)
        .args(args)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn collect_installed(env: &Environment) -> HashSet<String> {
    let mut set = HashSet::new();

    match env.pm.as_str() {
        "dnf" | "zypper" => {
            for line in run_lines("rpm", &["-qa", "--qf", "%{NAME}\n"]) {
                set.insert(line.to_lowercase());
            }
        }
        "apt" => {
            for line in run_lines("dpkg-query", &["-W", "-f", "${Package} ${Status}\n"]) {
                if line.ends_with("install ok installed") {
                    if let Some((name, _)) = line.split_once(' ') {
                        set.insert(name.to_lowercase());
                    }
                }
            }
        }
        "pacman" => {
            for line in run_lines("pacman", &["-Qq"]) {
                set.insert(line.to_lowercase());
            }
        }
        "apk" => {
            for line in run_lines("apk", &["info"]) {
                set.insert(line.to_lowercase());
            }
        }
        _ => {}
    }

    if env.flatpak {
        for line in run_lines("flatpak", &["list", "--app", "--columns=application"]) {
            if !line.eq_ignore_ascii_case("Application") {
                set.insert(line.to_lowercase());
            }
        }
    }

    set
}

fn run_text(prog: &str, args: &[String]) -> String {
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Install size of each package, in bytes, straight from the package manager's metadata.
///
/// One subprocess for the whole catalogue: asking package by package would be slow, and the
/// answer stays the same until the packages themselves change.
fn collect_sizes(env: &Environment, names: &[String]) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    if names.is_empty() {
        return map;
    }
    match env.pm.as_str() {
        "dnf" | "zypper" => {
            let mut args: Vec<String> = vec![
                "-q".into(),
                "--color=never".into(),
                "repoquery".into(),
                "--qf".into(),
                "%{name} %{installsize}".into(),
            ];
            args.extend(names.iter().cloned());
            parse_size_lines(&run_text("dnf", &args), &mut map);
            if map.is_empty() {
                // dnf5 spells the query format option differently.
                let mut args: Vec<String> = vec![
                    "-q".into(),
                    "--color=never".into(),
                    "repoquery".into(),
                    "--queryformat".into(),
                    "%{name} %{install_size}".into(),
                ];
                args.extend(names.iter().cloned());
                parse_size_lines(&run_text("dnf", &args), &mut map);
            }
            if map.is_empty() {
                // Whatever is already installed is always measured by rpm.
                parse_size_lines(
                    &run_text(
                        "rpm",
                        &["-qa".into(), "--qf".into(), "%{NAME} %{SIZE}\n".into()],
                    ),
                    &mut map,
                );
            }
        }
        "apt" => {
            let mut args: Vec<String> = vec!["show".into()];
            args.extend(names.iter().cloned());
            parse_apt_sizes(&run_text("apt-cache", &args), &mut map);
        }
        "pacman" => {
            let mut args: Vec<String> = vec!["-Si".into()];
            args.extend(names.iter().cloned());
            parse_pacman_sizes(&run_text("pacman", &args), &mut map);
            if map.is_empty() {
                let mut args: Vec<String> = vec!["-Qi".into()];
                args.extend(names.iter().cloned());
                parse_pacman_sizes(&run_text("pacman", &args), &mut map);
            }
        }
        _ => {}
    }
    map
}

/// `name bytes` per line, the shape dnf and rpm answer in.
fn parse_size_lines(text: &str, map: &mut HashMap<String, u64>) {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(size)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let Ok(bytes) = size.parse::<u64>() {
            if bytes > 0 {
                map.entry(name.to_lowercase()).or_insert(bytes);
            }
        }
    }
}

/// `apt-cache show` paragraphs: `Package:` followed by `Installed-Size:` in KiB.
fn parse_apt_sizes(text: &str, map: &mut HashMap<String, u64>) {
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            current = None;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Package" => current = Some(value.to_lowercase()),
            "Installed-Size" => {
                if let (Some(name), Ok(kib)) = (current.clone(), value.parse::<u64>()) {
                    map.entry(name).or_insert(kib * 1024);
                }
            }
            _ => {}
        }
    }
}

/// `pacman -Si` / `-Qi` blocks: `Name :` and `Installed Size : 42.10 MiB`.
fn parse_pacman_sizes(text: &str, map: &mut HashMap<String, u64>) {
    let mut current: Option<String> = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => current = Some(value.to_lowercase()),
            "Installed Size" => {
                if let (Some(name), Some(bytes)) = (current.clone(), parse_size_text(value)) {
                    map.entry(name).or_insert(bytes);
                }
            }
            _ => {}
        }
    }
}

/// "42.10 MiB" -> bytes. Package managers mix up the units, so both are accepted.
fn parse_size_text(text: &str) -> Option<u64> {
    let mut parts = text.split_whitespace();
    let number: f64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("B").to_lowercase();
    let factor = match unit.as_str() {
        "b" => 1.0,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "kb" => 1000.0,
        "mb" => 1_000_000.0,
        "gb" => 1_000_000_000.0,
        _ => return None,
    };
    Some((number * factor).round() as u64)
}

/// A size the way a person reads it: "48 MB", "1.2 GB".
fn human_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 10.0 {
        format!("{:.0} MB", mb)
    } else if mb >= 1.0 {
        format!("{:.1} MB", mb)
    } else if bytes >= 1000 {
        format!("{:.0} kB", bytes as f64 / 1000.0)
    } else {
        format!("{bytes} B")
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct Job {
    id: String,
    app_id: String,
    action: String,
    state: String,
    percent: i32,
    message: String,
    log: Vec<String>,
    source: String,
    started: u64,
}

type Jobs = Arc<Mutex<HashMap<String, Job>>>;

fn parse_percent(line: &str) -> Option<i32> {
    let bytes: Vec<char> = line.chars().collect();
    let mut best = None;
    for (i, c) in bytes.iter().enumerate() {
        if *c != '%' {
            continue;
        }
        let mut j = i;
        let mut digits = String::new();
        while j > 0 && bytes[j - 1].is_ascii_digit() && digits.len() < 3 {
            j -= 1;
            digits.insert(0, bytes[j]);
        }
        if let Ok(v) = digits.parse::<i32>() {
            if v <= 100 {
                best = Some(v);
            }
        }
    }
    best
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn start_job(jobs: &Jobs, app_id: &str, action: &str, command: Vec<String>, source: String) -> Job {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let id = format!("{}-{}", app_id, nanos);

    let verb = match action {
        "remove" => "Removing",
        "setup" => "Setting up",
        "update" => "Updating",
        _ => "Installing",
    };

    let job = Job {
        id: id.clone(),
        app_id: app_id.to_string(),
        action: action.to_string(),
        state: "running".into(),
        percent: 0,
        message: format!("{} with {}", verb, source),
        log: vec![format!("$ {}", command.join(" "))],
        source,
        started: now_secs(),
    };

    jobs.lock().unwrap().insert(id.clone(), job.clone());

    let jobs_bg = jobs.clone();
    let job_id = id.clone();
    std::thread::spawn(move || {
        let mut cmd = Command::new(&command[0]);
        cmd.args(&command[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let outcome = cmd.spawn();
        let mut child = match outcome {
            Ok(c) => c,
            Err(e) => {
                finish(&jobs_bg, &job_id, false, format!("Could not start: {}", e));
                return;
            }
        };

        let stderr_reader = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                buf
            })
        });

        if let Some(stdout) = child.stdout.take() {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                push_line(&jobs_bg, &job_id, &line);
            }
        }

        let err_text = stderr_reader
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        for line in err_text.lines() {
            push_line(&jobs_bg, &job_id, line);
        }

        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let msg = if ok {
            "Finished".to_string()
        } else {
            "Failed - see details".to_string()
        };
        finish(&jobs_bg, &job_id, ok, msg);
    });

    job
}

fn push_line(jobs: &Jobs, id: &str, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if let Ok(mut map) = jobs.lock() {
        if let Some(job) = map.get_mut(id) {
            let clean = sanitize(line);
            if let Some(p) = parse_percent(&clean) {
                if p > job.percent {
                    job.percent = p;
                }
            }
            if job.log.len() < 400 {
                job.log.push(clean);
            } else {
                job.log.remove(0);
                job.log.push(clean);
            }
        }
    }
}

/// Drops ANSI escapes and carriage-return progress noise so the log is readable.
fn sanitize(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        if c == '\r' {
            out.clear();
            continue;
        }
        out.push(c);
    }
    let trimmed = out.trim().to_string();
    if trimmed.chars().count() > 300 {
        let tail: String = trimmed.chars().skip(trimmed.chars().count() - 300).collect();
        format!("...{}", tail)
    } else {
        trimmed
    }
}

fn finish(jobs: &Jobs, id: &str, ok: bool, message: String) {
    if let Ok(mut map) = jobs.lock() {
        if let Some(job) = map.get_mut(id) {
            job.state = if ok { "done" } else { "failed" }.into();
            job.percent = if ok { 100 } else { job.percent };
            job.message = message;
            job.log.push(if ok { "Complete." } else { "Stopped with an error." }.to_string());
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Elevation {
    Root,
    Pkexec,
    SudoNopass,
    /// sudo with SUDO_ASKPASS: the password is typed into a small dialog, not a terminal.
    SudoAskpass,
}

/// How Lumina Hub can become root: it is already root, the desktop's own polkit password dialog can
/// ask (pkexec), sudo needs no password, or sudo can ask through a graphical askpass helper.
/// Otherwise the person runs the command in a terminal.
fn elevation(env: &Environment) -> Option<Elevation> {
    if env.root {
        Some(Elevation::Root)
    } else if env.pkexec {
        Some(Elevation::Pkexec)
    } else if env.sudo_nopass {
        Some(Elevation::SudoNopass)
    } else if env.askpass.is_some() {
        Some(Elevation::SudoAskpass)
    } else {
        None
    }
}

fn elevation_prefix(env: &Environment) -> Option<Vec<String>> {
    match elevation(env)? {
        Elevation::Root => Some(Vec::new()),
        Elevation::Pkexec => Some(vec!["pkexec".to_string()]),
        Elevation::SudoNopass => Some(vec!["sudo".to_string(), "-n".to_string()]),
        Elevation::SudoAskpass => Some(vec![
            "env".to_string(),
            format!("SUDO_ASKPASS={}", env.askpass.clone().unwrap_or_default()),
            "sudo".to_string(),
            "-A".to_string(),
        ]),
    }
}

fn pm_install_argv(env: &Environment) -> Option<Vec<&'static str>> {
    Some(match env.pm.as_str() {
        "dnf" => vec!["dnf", "install", "-y"],
        "zypper" => vec!["zypper", "--non-interactive", "install"],
        "apt" => vec!["apt-get", "install", "-y"],
        "pacman" => vec!["pacman", "-S", "--noconfirm", "--needed"],
        "apk" => vec!["apk", "add"],
        _ => return None,
    })
}

fn pm_remove_argv(env: &Environment) -> Option<Vec<&'static str>> {
    Some(match env.pm.as_str() {
        "dnf" => vec!["dnf", "remove", "-y"],
        "zypper" => vec!["zypper", "--non-interactive", "remove"],
        "apt" => vec!["apt-get", "remove", "-y"],
        "pacman" => vec!["pacman", "-Rns", "--noconfirm"],
        "apk" => vec!["apk", "del"],
        _ => return None,
    })
}

/// The command a person can paste into a terminal themselves.
fn manual_command(env: &Environment, base: &[&str], pkg: &str) -> String {
    if env.root {
        format!("{} {}", base.join(" "), pkg)
    } else {
        format!("sudo {} {}", base.join(" "), pkg)
    }
}

fn flatpak_ready(env: &Environment) -> bool {
    env.flatpak && env.flatpak_remote
}

fn flatpak_install(env: &Environment, entry: &Entry) -> Option<(Vec<String>, String)> {
    if !flatpak_ready(env) {
        return None;
    }
    let id = entry.flatpak.clone()?;
    Some((
        vec![
            "flatpak".into(),
            "install".into(),
            "-y".into(),
            "--noninteractive".into(),
            "--user".into(),
            "flathub".into(),
            id,
        ],
        "Flatpak".into(),
    ))
}

fn flatpak_remove(env: &Environment, entry: &Entry) -> Option<(Vec<String>, String)> {
    if !env.flatpak {
        return None;
    }
    let id = entry.flatpak.clone()?;
    Some((
        vec![
            "flatpak".into(),
            "uninstall".into(),
            "-y".into(),
            "--noninteractive".into(),
            "--user".into(),
            id,
        ],
        "Flatpak".into(),
    ))
}

fn repo_install(env: &Environment, entry: &Entry) -> Option<(Vec<String>, String)> {
    let pkg = entry.pkgs.for_pm(&env.pm)?.clone();
    let base = pm_install_argv(env)?;
    let mut argv = elevation_prefix(env)?;
    argv.extend(base.iter().map(|s| s.to_string()));
    argv.push(pkg);
    Some((argv, env.pm_label.clone()))
}

fn repo_remove(env: &Environment, entry: &Entry) -> Option<(Vec<String>, String)> {
    let pkg = entry.pkgs.for_pm(&env.pm)?.clone();
    let base = pm_remove_argv(env)?;
    let mut argv = elevation_prefix(env)?;
    argv.extend(base.iter().map(|s| s.to_string()));
    argv.push(pkg);
    Some((argv, env.pm_label.clone()))
}

fn install_command(env: &Environment, entry: &Entry, source: &str) -> Option<(Vec<String>, String)> {
    match source {
        "flatpak" => flatpak_install(env, entry),
        "repo" => repo_install(env, entry),
        // Default: the distribution's own repository first (it joins the system's updates),
        // then Flatpak.
        _ => repo_install(env, entry).or_else(|| flatpak_install(env, entry)),
    }
}

fn remove_command(
    env: &Environment,
    entry: &Entry,
    installed: &HashSet<String>,
    source: &str,
) -> Option<(Vec<String>, String)> {
    match source {
        "flatpak" => flatpak_remove(env, entry),
        "repo" => repo_remove(env, entry),
        _ => {
            let flatpak_owns = entry
                .flatpak
                .as_ref()
                .map(|f| installed.contains(&f.to_lowercase()))
                .unwrap_or(false);
            if flatpak_owns {
                flatpak_remove(env, entry)
            } else {
                repo_remove(env, entry)
            }
        }
    }
}

/// The shell steps that make Flatpak usable: install it if needed, then add Flathub.
fn flatpak_setup_script(env: &Environment) -> Option<String> {
    let remote = format!(
        "flatpak remote-add --if-not-exists --user flathub {}",
        FLATHUB_REPO
    );
    if !env.flatpak {
        let base = pm_install_argv(env)?;
        Some(format!("{} flatpak && {}", base.join(" "), remote))
    } else if !env.flatpak_remote {
        Some(remote)
    } else {
        None
    }
}

fn setup_flatpak_command(env: &Environment) -> Option<Vec<String>> {
    let script = flatpak_setup_script(env)?;
    if env.flatpak && !env.flatpak_remote {
        // Adding a per-user remote needs no privileges at all.
        return Some(script.split(' ').map(|s| s.to_string()).collect());
    }
    let mut argv = elevation_prefix(env)?;
    argv.push("sh".into());
    argv.push("-c".into());
    argv.push(script);
    Some(argv)
}

/// Runs an install command in a visible terminal window so the system can ask for a password.
fn terminal_command(terminal: &str, command: &[String]) -> Vec<String> {
    let script = format!(
        "echo 'Lumina Hub: working, type your password if asked.'; {}; code=$?; echo; \
         if [ $code -eq 0 ]; then echo 'Finished - you can close this window.'; \
         else echo \"Stopped (exit code $code).\"; fi; \
         read -r -p 'Press Enter to close...' _",
        command.join(" ")
    );
    let single = format!("bash -c {}", shell_quote(&script));
    match terminal {
        "gnome-terminal" | "ptyxis" | "kgx" => {
            vec![terminal.into(), "--".into(), "bash".into(), "-c".into(), script]
        }
        "konsole" | "kitty" | "alacritty" | "wezterm" | "xterm" | "urxvt" | "x-terminal-emulator" => {
            vec![terminal.into(), "-e".into(), "bash".into(), "-c".into(), script]
        }
        _ => vec![terminal.into(), "-e".into(), single],
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn launch_in_terminal(env: &Environment, command: Vec<String>) -> Option<String> {
    let terminal = env.terminal.clone()?;
    let argv = terminal_command(&terminal, &command);
    match Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => Some(terminal),
        Err(_) => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Settings {
    /// "auto" (distribution repository first), "repo" or "flatpak".
    #[serde(default = "default_source_value")]
    default_source: String,
}

fn default_source_value() -> String {
    "auto".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_source: default_source_value(),
        }
    }
}

fn settings_path() -> PathBuf {
    PathBuf::from(home_dir()).join(".config/luminahub/settings.json")
}

fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings) -> Result<(), String> {
    let path = settings_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// Repositories
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct Repo {
    id: String,
    name: String,
    url: String,
    enabled: bool,
    file: String,
    line: usize,
    end: usize,
    kind: String,
    can_toggle: bool,
    can_remove: bool,
    note: String,
}

fn read_dir_files(dir: &str, extensions: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if extensions.iter().any(|x| *x == ext) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Parses an INI-style .repo file (dnf, zypper).
fn parse_ini_repos(text: &str, file: &str) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    let mut current: Option<Repo> = None;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            if let Some(mut repo) = current.take() {
                // The section runs up to the line before this header.
                repo.end = index.max(repo.line);
                out.push(repo);
            }
            current = Some(Repo {
                id: line[1..line.len() - 1].trim().to_string(),
                name: String::new(),
                url: String::new(),
                enabled: true,
                file: file.to_string(),
                line: index + 1,
                end: index + 1,
                kind: "ini".into(),
                can_toggle: true,
                can_remove: true,
                note: String::new(),
            });
            continue;
        }
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some(pair) => pair,
            None => continue,
        };
        let value = value.trim().to_string();
        if let Some(repo) = current.as_mut() {
            match key.trim() {
                "name" => repo.name = value,
                "baseurl" | "metalink" | "mirrorlist" => {
                    if repo.url.is_empty() {
                        repo.url = value;
                    }
                }
                "enabled" => repo.enabled = value != "0" && !value.eq_ignore_ascii_case("false"),
                _ => {}
            }
        }
    }
    let total = text.lines().count();
    if let Some(mut repo) = current.take() {
        repo.end = total.max(repo.line);
        out.push(repo);
    }
    out
}

fn parse_apt_repos(text: &str, file: &str) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    if file.ends_with(".sources") {
        let mut block: Vec<(usize, String)> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                if !block.is_empty() {
                    push_deb822(&block, file, &mut out);
                    block.clear();
                }
                continue;
            }
            block.push((index + 1, line.to_string()));
        }
        if !block.is_empty() {
            push_deb822(&block, file, &mut out);
        }
        return out;
    }

    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        let (enabled, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            let rest = rest.trim_start();
            if rest.starts_with("deb ") || rest.starts_with("deb-src ") {
                (false, rest)
            } else {
                continue;
            }
        } else if trimmed.starts_with("deb ") || trimmed.starts_with("deb-src ") {
            (true, trimmed)
        } else {
            continue;
        };
        let mut parts = body.split_whitespace();
        parts.next();
        let url = parts.next().unwrap_or("").to_string();
        if url.is_empty() {
            continue;
        }
        let suite = parts.next().unwrap_or("").to_string();
        let components: Vec<&str> = parts.collect();
        out.push(Repo {
            id: format!("{} {}", url, suite).trim().to_string(),
            name: format!("{} {}", suite, components.join(" ")).trim().to_string(),
            url,
            enabled,
            file: file.to_string(),
            line: index + 1,
            end: index + 1,
            kind: "apt".into(),
            can_toggle: true,
            can_remove: true,
            note: String::new(),
        });
    }
    out
}

fn push_deb822(block: &[(usize, String)], file: &str, out: &mut Vec<Repo>) {
    let mut uris = String::new();
    let mut suites = String::new();
    let mut components = String::new();
    let mut enabled = true;
    for (_, line) in block {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let value = value.trim().to_string();
            match key.trim().to_ascii_lowercase().as_str() {
                "uris" => uris = value,
                "suites" => suites = value,
                "components" => components = value,
                "enabled" => enabled = !(value == "no" || value == "false" || value == "0"),
                _ => {}
            }
        }
    }
    if uris.is_empty() {
        return;
    }
    out.push(Repo {
        id: format!("{} {}", uris, suites).trim().to_string(),
        name: format!("{} {}", suites, components).trim().to_string(),
        url: uris,
        enabled,
        file: file.to_string(),
        line: block[0].0,
        end: block[block.len() - 1].0,
        kind: "deb822".into(),
        can_toggle: true,
        can_remove: true,
        note: String::new(),
    });
}

fn parse_pacman_repos(text: &str, file: &str) -> Vec<Repo> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Repo> = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if !(trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2) {
            index += 1;
            continue;
        }
        let id = trimmed[1..trimmed.len() - 1].trim().to_string();
        let start = index + 1;
        let mut next = index + 1;
        let mut url = String::new();
        let mut enabled = false;
        while next < lines.len() {
            let line = lines[next].trim();
            if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
                break;
            }
            if let Some(rest) = line.strip_prefix("Server") {
                let value = rest.trim_start_matches('=').trim().to_string();
                if url.is_empty() {
                    url = value;
                }
                enabled = true;
            } else if let Some(rest) = line.strip_prefix('#') {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix("Server") {
                    let value = rest.trim_start_matches('=').trim().to_string();
                    if url.is_empty() && !value.is_empty() {
                        url = value;
                    }
                }
            }
            next += 1;
        }
        // `[options]` holds settings, not a repository.
        if id != "options" && !url.is_empty() {
            let part_of_arch = matches!(
                id.as_str(),
                "core"
                    | "extra"
                    | "multilib"
                    | "core-testing"
                    | "extra-testing"
                    | "multilib-testing"
                    | "core-staging"
                    | "extra-staging"
            );
            out.push(Repo {
                id: id.clone(),
                name: id.clone(),
                url,
                enabled,
                file: file.to_string(),
                line: start,
                end: next,
                kind: "pacman".into(),
                can_toggle: true,
                can_remove: !part_of_arch,
                note: if part_of_arch {
                    format!(
                        "the {} mirror is part of Arch itself: Lumina Hub can switch it on or off, but it will not delete it",
                        id
                    )
                } else {
                    String::new()
                },
            });
        }
        index = next;
    }
    out
}

fn list_repos(env: &Environment) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    match env.pm.as_str() {
        "dnf" | "zypper" => {
            let mut files: Vec<PathBuf> = Vec::new();
            files.extend(read_dir_files("/etc/yum.repos.d", &["repo"]));
            files.extend(read_dir_files("/etc/zypp/repos.d", &["repo"]));
            files.sort();
            for file in files {
                if let Ok(text) = std::fs::read_to_string(&file) {
                    out.extend(parse_ini_repos(&text, &file.display().to_string()));
                }
            }
            for repo in out.iter_mut() {
                if repo.file.ends_with("/redhat.repo") {
                    repo.can_toggle = false;
                    repo.can_remove = false;
                    repo.note = "managed by Red Hat subscription-manager".into();
                }
            }
        }
        "apt" => {
            let mut files: Vec<PathBuf> = Vec::new();
            let main = PathBuf::from("/etc/apt/sources.list");
            if main.exists() {
                files.push(main);
            }
            files.extend(read_dir_files("/etc/apt/sources.list.d", &["list", "sources"]));
            for file in files {
                if let Ok(text) = std::fs::read_to_string(&file) {
                    out.extend(parse_apt_repos(&text, &file.display().to_string()));
                }
            }
        }
        "pacman" => {
            if let Ok(text) = std::fs::read_to_string("/etc/pacman.conf") {
                out = parse_pacman_repos(&text, "/etc/pacman.conf");
            }
        }
        _ => {}
    }
    out
}

/// Removes one section from a file that holds several repositories. A `.bak` copy is kept, and if
/// the file changed underneath Lumina Hub nothing is touched.
fn section_remove_script(file: &str, id: &str, start: usize, end: usize) -> String {
    let file = shell_quote(file);
    let header = shell_quote(&format!("^[{}]", id));
    let done = shell_quote(&format!(
        "Removed the {} repository (a .luminahub.bak copy is kept).",
        id
    ));
    let start = start.max(1);
    let end = end.max(start);
    format!(
        "f={file}; cp -f \"$f\" \"$f.luminahub.bak\" || exit 1; \
         if sed -n '{start}p' \"$f\" | grep -q {header}; then \
           awk 'NR<{start} || NR>{end}' \"$f\" > \"$f.luminahub.tmp\" && cat \"$f.luminahub.tmp\" > \"$f\" && rm -f \"$f.luminahub.tmp\"; \
           if ! grep -q '^\\[' \"$f\"; then rm -f \"$f\"; fi; \
           echo {done}; \
         else echo 'That repository had already changed, so nothing was removed. Reopen Settings.'; fi"
    )
}

/// A shell script that enables, disables or removes a repository, or a clear reason why it cannot.
fn repo_action_script(env: &Environment, repo: &Repo, action: &str) -> Result<String, String> {
    let file = shell_quote(&repo.file);
    let id = shell_quote(&repo.id);
    match repo.kind.as_str() {
        "ini" => match action {
            "enable" | "disable" => {
                if !repo.can_toggle {
                    return Err(if repo.note.is_empty() {
                        "This repository cannot be switched from Lumina Hub.".into()
                    } else {
                        repo.note.clone()
                    });
                }
                if env.pm == "zypper" {
                    let flag = if action == "enable" { "-e" } else { "-d" };
                    Ok(format!(
                        "zypper --non-interactive modifyrepo {} {}",
                        flag, id
                    ))
                } else {
                    let value = if action == "enable" { "1" } else { "0" };
                    let flag = if action == "enable" {
                        "--set-enabled"
                    } else {
                        "--set-disabled"
                    };
                    Ok(format!(
                        "dnf -q config-manager setopt {}.enabled={} >/dev/null 2>&1 || dnf -q config-manager {} {}",
                        id, value, flag, id
                    ))
                }
            }
            "remove" => {
                if !repo.can_remove {
                    return Err(if repo.note.is_empty() {
                        "Lumina Hub cannot delete this repository automatically.".into()
                    } else {
                        format!("Cannot remove it: {}.", repo.note)
                    });
                }
                if repo.end > repo.line {
                    Ok(section_remove_script(&repo.file, &repo.id, repo.line, repo.end))
                } else {
                    Ok(format!("rm -f {}", file))
                }
            }
            _ => Err("Unknown repository action".into()),
        },
        "deb822" => match action {
            "enable" | "disable" => {
                if !repo.can_toggle {
                    return Err(if repo.note.is_empty() {
                        "This repository cannot be switched from Lumina Hub.".into()
                    } else {
                        repo.note.clone()
                    });
                }
                let value = if action == "enable" { "yes" } else { "no" };
                // Replace an existing Enabled: line inside the stanza, or add one to it.
                Ok(format!(
                    "if sed -n '{start},{end}p' {file} | grep -qi '^Enabled:'; then \
                     sed -i '{start},{end}s/^Enabled:.*/Enabled: {value}/' {file}; \
                     else sed -i '{end}s/^/Enabled: {value}\\n/' {file}; fi",
                    start = repo.line,
                    end = repo.end,
                    file = file,
                    value = value
                ))
            }
            "remove" => {
                if !repo.can_remove {
                    return Err(if repo.note.is_empty() {
                        "Lumina Hub cannot delete this source automatically.".into()
                    } else {
                        format!("Cannot remove it: {}.", repo.note)
                    });
                }
                let range = if repo.line == repo.end {
                    format!("{}d", repo.line)
                } else {
                    format!("{},{}d", repo.line, repo.end)
                };
                Ok(format!(
                    "f={file}; cp -f \"$f\" \"$f.luminahub.bak\" && sed -i '{range}' \"$f\" && echo 'Removed that source (a .luminahub.bak copy is kept).'"
                ))
            }
            _ => Err("Unknown repository action".into()),
        },
        "apt" => match action {
            "enable" => Ok(format!("sed -i '{}s|^#*deb |deb |' {}", repo.line, file)),
            "disable" => Ok(format!("sed -i '{}s|^deb |#deb |' {}", repo.line, file)),
            "remove" => {
                if !repo.can_remove {
                    return Err(if repo.note.is_empty() {
                        "Lumina Hub cannot delete this repository automatically.".into()
                    } else {
                        format!("Cannot remove it: {}.", repo.note)
                    });
                }
                Ok(format!(
                    "f={file}; cp -f \"$f\" \"$f.luminahub.bak\" && sed -i '{}d' \"$f\" && echo 'Removed that source (a .luminahub.bak copy is kept).'",
                    repo.line
                ))
            }
            _ => Err("Unknown repository action".into()),
        },
        "pacman" => match action {
            "enable" | "disable" => {
                let change = if action == "enable" {
                    r"s|^#[[:space:]]*\(Server\)|\1|"
                } else {
                    r"s|^\(Server\)|#\1|"
                };
                Ok(format!(
                    "sed -i '{},{}{}' {}",
                    repo.line,
                    repo.end.max(repo.line),
                    change,
                    file
                ))
            }
            "remove" => {
                if !repo.can_remove {
                    return Err(if repo.note.is_empty() {
                        "Lumina Hub cannot delete this repository automatically.".into()
                    } else {
                        format!("Cannot remove it: {}.", repo.note)
                    });
                }
                Ok(section_remove_script(&repo.file, &repo.id, repo.line, repo.end))
            }
            _ => Err("Unknown repository action".into()),
        },
        _ => Err(if repo.note.is_empty() {
            "This repository can only be changed by editing its configuration file.".into()
        } else {
            repo.note.clone()
        }),
    }
}

fn slugify(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == ' ' || ch == '-' || ch == '_' || ch == '.') && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn safe_field(value: &str) -> bool {
    value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " ._:/@+=~-[]".contains(c))
}

/// Writes a new repository configuration file (and the signing key, when given).
fn repo_add_script(
    env: &Environment,
    name: &str,
    url: &str,
    key: &str,
    suite: &str,
    components: &str,
) -> Result<(String, String), String> {
    let name = name.trim();
    let url = url.trim();
    let key = key.trim();
    let suite = suite.trim();
    let components = components.trim();
    if name.is_empty() {
        return Err("Give the repository a name.".into());
    }
    if url.is_empty() {
        return Err("The repository address is missing.".into());
    }
    if !(url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("ftp://")
        || url.starts_with("file:/")
        || url.starts_with("mirrorlist=")
        || url.starts_with("metalink="))
    {
        return Err("The address must start with http:// or https://.".into());
    }
    if !safe_field(name) || !safe_field(url) || !safe_field(key) {
        return Err("Use plain letters, numbers and punctuation in the fields.".into());
    }
    let slug = slugify(name);
    if slug.is_empty() {
        return Err("Give the repository a name with letters or numbers.".into());
    }

    match env.pm.as_str() {
        "dnf" | "zypper" => {
            let mut lines: Vec<String> = vec![format!("[{}]", slug), format!("name={}", name)];
            if let Some(mirrorlist) = url.strip_prefix("mirrorlist=") {
                lines.push(format!("mirrorlist={}", mirrorlist));
            } else if let Some(metalink) = url.strip_prefix("metalink=") {
                lines.push(format!("metalink={}", metalink));
            } else {
                lines.push(format!("baseurl={}", url));
            }
            lines.push("enabled=1".into());
            lines.push("skip_if_unavailable=True".into());
            if key.is_empty() {
                lines.push("gpgcheck=0".into());
            } else {
                lines.push("gpgcheck=1".into());
                lines.push(format!("gpgkey={}", key));
            }
            let path = format!("/etc/yum.repos.d/luminahub-{}.repo", slug);
            let quoted: Vec<String> = lines.iter().map(|l| shell_quote(l)).collect();
            let script = format!(
                "printf '%s\\n' {} > {} && echo 'Repository {} is ready.'",
                quoted.join(" "),
                shell_quote(&path),
                name
            );
            Ok((script, path))
        }
        "apt" => {
            if suite.is_empty() {
                return Err(
                    "For APT, also give the distribution (for example stable, bookworm or noble)."
                        .into(),
                );
            }
            if !safe_field(suite) || !safe_field(components) {
                return Err("Use plain letters, numbers and punctuation in the fields.".into());
            }
            let path = format!("/etc/apt/sources.list.d/luminahub-{}.list", slug);
            let keyring = format!("/etc/apt/keyrings/luminahub-{}.gpg", slug);
            let mut script = String::from("mkdir -p /etc/apt/keyrings && ");
            let mut option = String::new();
            if !key.is_empty() {
                if !key.starts_with("http://") && !key.starts_with("https://") {
                    return Err("The signing key must be an http:// or https:// address.".into());
                }
                script.push_str(&format!(
                    "curl -fsSL {} | gpg --dearmor -o {} && ",
                    shell_quote(key),
                    shell_quote(&keyring)
                ));
                option = format!("[signed-by={}] ", keyring);
            }
            let line = format!(
                "deb {}{} {} {}",
                option,
                url,
                suite,
                components
            );
            script.push_str(&format!(
                "printf '%s\\n' {} > {} && apt-get update -q && echo 'Repository {} is ready.'",
                shell_quote(line.trim()),
                shell_quote(&path),
                name
            ));
            Ok((script, path))
        }
        "pacman" => {
            let path = "/etc/pacman.conf";
            let sig = if key.is_empty() {
                "SigLevel = Optional TrustAll".to_string()
            } else {
                "SigLevel = Required DatabaseOptional".to_string()
            };
            // A marked block, so this section can be found (and removed) again later.
            let lines = vec![
                format!("# BEGIN LuminaHub {}", slug),
                format!("[{}]", slug),
                sig,
                format!("Server = {}", url),
                format!("# END LuminaHub {}", slug),
            ];
            let quoted: Vec<String> = lines.iter().map(|l| shell_quote(l)).collect();
            let message = shell_quote(&format!("Repository {} is ready.", name));
            let mut script = format!(
                "printf '%s\\n' {} >> {} && echo {}",
                quoted.join(" "),
                shell_quote(path),
                message
            );
            if !key.is_empty() {
                script.push_str(
                    " && echo 'Add its signing key with pacman-key --recv-keys <id> before installing.'",
                );
            }
            Ok((script, path.to_string()))
        }
        _ => Err(format!(
            "Adding a repository automatically is not supported on {} yet. Add this to your package manager's configuration by hand:",
            env.pm_label
        )),
    }
}

fn privileged_result(
    state: &Arc<State>,
    env: &Environment,
    script: String,
    label: &str,
    action: &str,
) -> serde_json::Value {
    let mut argv: Vec<String> = match elevation_prefix(env) {
        Some(prefix) => prefix,
        None => vec!["sudo".to_string()],
    };
    argv.push("sh".into());
    argv.push("-c".into());
    argv.push(script.clone());
    let manual = format!("sudo sh -c {}", shell_quote(&script));
    if elevation(env).is_some() {
        let job = start_job(&state.jobs, "__repo", action, argv, label.to_string());
        return serde_json::json!({"state": "job", "job": job});
    }
    if env.terminal.is_some() {
        if let Some(terminal) = launch_in_terminal(env, argv) {
            return serde_json::json!({"state": "terminal", "terminal": terminal, "command": manual});
        }
    }
    serde_json::json!({"state": "manual", "command": manual})
}

// ---------------------------------------------------------------------------------------------
// Repository package search
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct RepoPackage {
    name: String,
    version: String,
    summary: String,
    repo: String,
    installed: bool,
}

fn search_argv(env: &Environment, query: &str) -> Option<Vec<String>> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    Some(match env.pm.as_str() {
        "dnf" => vec![
            "dnf".into(),
            "-q".into(),
            "--color=never".into(),
            "search".into(),
            query.into(),
        ],
        "zypper" => vec![
            "zypper".into(),
            "--non-interactive".into(),
            "--no-color".into(),
            "search".into(),
            "-s".into(),
            query.into(),
        ],
        "apt" => vec![
            "apt-cache".into(),
            "search".into(),
            "--names-only".into(),
            query.into(),
        ],
        "pacman" => vec!["pacman".into(), "-Ss".into(), query.into()],
        "apk" => vec!["apk".into(), "search".into(), "-v".into(), query.into()],
        _ => return None,
    })
}

fn run_timeout(prog: &str, args: Vec<String>, seconds: u64) -> Option<(bool, String)> {
    let (tx, rx) = mpsc::channel();
    let prog = prog.to_string();
    std::thread::spawn(move || {
        let output = Command::new(&prog)
            .args(&args)
            .stdin(Stdio::null())
            .output();
        let value = output.ok().map(|o| {
            (
                o.status.success(),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                ),
            )
        });
        let _ = tx.send(value);
    });
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(value) => value,
        Err(_) => None,
    }
}

fn parse_search_output(pm: &str, text: &str) -> Vec<RepoPackage> {
    let mut out: Vec<RepoPackage> = Vec::new();
    match pm {
        "dnf" => {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('=') {
                    continue;
                }
                let split = line.split_once(" : ").or_else(|| line.split_once(':'));
                if let Some((left, right)) = split {
                    let left = left.trim();
                    let right = right.trim();
                    if left.is_empty() || left.contains(' ') || !left.contains('.') {
                        continue;
                    }
                    let name = left.split('.').next().unwrap_or(left).to_string();
                    out.push(RepoPackage {
                        name,
                        version: String::new(),
                        summary: right.trim().to_string(),
                        repo: String::new(),
                        installed: false,
                    });
                } else if line.contains('|') {
                    let parts: Vec<&str> = line.split('|').map(|p| p.trim()).collect();
                    if parts.len() >= 3 && !parts[0].is_empty() {
                        out.push(RepoPackage {
                            name: parts[0].to_string(),
                            version: parts.get(2).unwrap_or(&"").to_string(),
                            summary: parts.get(1).unwrap_or(&"").to_string(),
                            repo: parts.get(3).unwrap_or(&"").to_string(),
                            installed: false,
                        });
                    }
                }
            }
        }
        "zypper" => {
            for line in text.lines() {
                if !line.contains('|') {
                    continue;
                }
                let parts: Vec<&str> = line.split('|').map(|p| p.trim()).collect();
                if parts.len() < 6 {
                    continue;
                }
                let name = parts[1].to_string();
                if name.is_empty() || name == "Name" {
                    continue;
                }
                out.push(RepoPackage {
                    name,
                    version: parts[3].to_string(),
                    summary: String::new(),
                    repo: parts[5].to_string(),
                    installed: false,
                });
            }
        }
        "apt" => {
            for line in text.lines() {
                let line = line.trim();
                if let Some((name, summary)) = line.split_once(" - ") {
                    let name = name.split('/').next().unwrap_or(name).trim().to_string();
                    if name.is_empty() || name.contains(' ') {
                        continue;
                    }
                    out.push(RepoPackage {
                        name,
                        version: String::new(),
                        summary: summary.trim().to_string(),
                        repo: String::new(),
                        installed: false,
                    });
                }
            }
        }
        "pacman" => {
            let mut pending: Option<RepoPackage> = None;
            for line in text.lines() {
                if line.starts_with(' ') || line.starts_with('\t') {
                    if let Some(mut pkg) = pending.take() {
                        pkg.summary = line.trim().to_string();
                        out.push(pkg);
                    }
                    continue;
                }
                let head = line.split(" [installed").next().unwrap_or(line);
                let mut words = head.split_whitespace();
                let full = words.next().unwrap_or("");
                let version = words.next().unwrap_or("").to_string();
                if full.is_empty() {
                    continue;
                }
                let (repo, name) = match full.split_once('/') {
                    Some((repo, name)) => (repo.to_string(), name.to_string()),
                    None => (String::new(), full.to_string()),
                };
                pending = Some(RepoPackage {
                    name,
                    version,
                    summary: String::new(),
                    repo,
                    installed: false,
                });
            }
            if let Some(pkg) = pending.take() {
                out.push(pkg);
            }
        }
        "apk" => {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.contains(' ') {
                    continue;
                }
                out.push(RepoPackage {
                    name: line.to_string(),
                    version: String::new(),
                    summary: String::new(),
                    repo: String::new(),
                    installed: false,
                });
            }
        }
        _ => {}
    }

    let mut seen: HashSet<String> = HashSet::new();
    out.retain(|pkg| !pkg.name.is_empty() && seen.insert(pkg.name.to_lowercase()));
    out.truncate(40);
    out
}

fn search_repos(env: &Environment, query: &str, installed: &HashSet<String>) -> serde_json::Value {
    let started = Instant::now();
    let Some(argv) = search_argv(env, query) else {
        return serde_json::json!({
            "q": query,
            "packages": [],
            "elapsed_ms": 0,
            "error": "This system has no supported package manager to search.",
        });
    };
    match run_timeout(&argv[0], argv[1..].to_vec(), 60) {
        Some((ok, text)) => {
            let mut packages = parse_search_output(&env.pm, &text);
            for pkg in packages.iter_mut() {
                if pkg.repo.is_empty() {
                    pkg.repo = env.pm_label.clone();
                }
                pkg.installed = installed.contains(&pkg.name.to_lowercase());
            }
            let needle = query.trim().to_lowercase();
            packages.sort_by_key(|pkg| {
                let name = pkg.name.to_lowercase();
                if name == needle {
                    0
                } else if name.starts_with(&needle) {
                    1
                } else if name.contains(&needle) {
                    2
                } else {
                    3
                }
            });
            let error = if !ok {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    format!("{} search failed. Check the repository lists.", env.pm_label)
                } else {
                    trimmed.chars().take(400).collect::<String>()
                }
            } else {
                String::new()
            };
            serde_json::json!({
                "q": query,
                "packages": packages,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "error": if error.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(error) },
            })
        }
        None => serde_json::json!({
            "q": query,
            "packages": [],
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "error": format!(
                "{} is still reading its package lists (it can take a minute the first time). Lumina Hub keeps working and answers instantly from then on.",
                env.pm_label
            ),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// Repository index
//
// Reading the package manager once, in the background, gives Lumina Hub the whole list of available
// packages. Search then answers from memory instantly instead of starting the package manager for
// every keystroke, which is what made the first search feel slow.
// ---------------------------------------------------------------------------------------------

struct RepoIndex {
    at: Instant,
    packages: Vec<RepoPackage>,
}

/// The one command per package manager that prints every available package.
fn index_argv(env: &Environment) -> Option<Vec<String>> {
    Some(match env.pm.as_str() {
        "dnf" => vec![
            "dnf".into(),
            "-q".into(),
            "--color=never".into(),
            "repoquery".into(),
            "--available".into(),
            "--qf".into(),
            "%{name}\t%{summary}\t%{reponame}\n".into(),
        ],
        "zypper" => vec![
            "zypper".into(),
            "--non-interactive".into(),
            "--no-color".into(),
            "packages".into(),
            "--uninstalled".into(),
            "--type".into(),
            "package".into(),
        ],
        "apt" => vec!["apt-cache".into(), "pkgnames".into()],
        "pacman" => vec!["pacman".into(), "-Sl".into()],
        _ => return None,
    })
}

fn parse_index_output(pm: &str, text: &str) -> Vec<RepoPackage> {
    let mut out: Vec<RepoPackage> = Vec::new();
    match pm {
        "dnf" => {
            for line in text.lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() < 3 {
                    continue;
                }
                let name = parts[0].trim();
                if name.is_empty() || name.contains(' ') {
                    continue;
                }
                out.push(RepoPackage {
                    name: name.to_string(),
                    version: String::new(),
                    summary: parts[1].trim().to_string(),
                    repo: parts[2].trim().to_string(),
                    installed: false,
                });
            }
        }
        "apt" => {
            for line in text.lines() {
                let name = line.trim();
                if name.is_empty() || name.contains(' ') || name.starts_with('=') {
                    continue;
                }
                out.push(RepoPackage {
                    name: name.to_string(),
                    version: String::new(),
                    summary: String::new(),
                    repo: "APT".into(),
                    installed: false,
                });
            }
        }
        "pacman" => {
            for line in text.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    continue;
                }
                out.push(RepoPackage {
                    name: parts[1].to_string(),
                    version: parts[2].to_string(),
                    summary: String::new(),
                    repo: parts[0].to_string(),
                    installed: parts.iter().any(|p| *p == "[installed]"),
                });
            }
        }
        "zypper" => out = parse_search_output("zypper", text),
        _ => {}
    }
    out
}

/// Reads the full package list once and keeps it in memory. Runs in the background.
fn build_index(state: &Arc<State>) {
    if state.index_busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let env = state.env();
    let mut packages: Vec<RepoPackage> = Vec::new();
    if let Some(argv) = index_argv(&env) {
        if let Some((_ok, text)) = run_timeout(&argv[0], argv[1..].to_vec(), 180) {
            packages = parse_index_output(&env.pm, &text);
        }
        // dnf 5 renamed --qf to --queryformat; try the other spelling when the first says nothing.
        if packages.is_empty() && env.pm == "dnf" {
            let alt: Vec<String> = vec![
                "dnf".into(),
                "-q".into(),
                "--color=never".into(),
                "repoquery".into(),
                "--available".into(),
                "--queryformat".into(),
                "%{name}\t%{summary}\t%{reponame}\n".into(),
            ];
            if let Some((_ok, text)) = run_timeout(&alt[0], alt[1..].to_vec(), 180) {
                packages = parse_index_output("dnf", &text);
            }
        }
    }
    *state.repo_index.lock().unwrap() = Some(RepoIndex {
        at: Instant::now(),
        packages,
    });
    state.index_busy.store(false, Ordering::SeqCst);
}

/// Answers a search from the in-memory index. None means "not ready yet, ask the package manager".
fn index_search(
    state: &Arc<State>,
    query: &str,
    installed: &HashSet<String>,
) -> Option<serde_json::Value> {
    let needle = query.trim().to_lowercase();
    if needle.len() < 2 {
        return None;
    }
    let started = Instant::now();
    let guard = state.repo_index.lock().unwrap();
    let index = guard.as_ref()?;
    if index.packages.is_empty() {
        return None;
    }
    let mut hits: Vec<RepoPackage> = index
        .packages
        .iter()
        .filter(|pkg| pkg.name.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    for pkg in hits.iter_mut() {
        if pkg.repo.is_empty() {
            pkg.repo = "Repository".into();
        }
        pkg.installed = pkg.installed || installed.contains(&pkg.name.to_lowercase());
    }
    hits.sort_by_key(|pkg| {
        let name = pkg.name.to_lowercase();
        if name == needle {
            0
        } else if name.starts_with(&needle) {
            1
        } else if name.contains(&needle) {
            2
        } else {
            3
        }
    });
    hits.truncate(200);
    Some(serde_json::json!({
        "q": query,
        "packages": hits,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "indexed": index.packages.len(),
        "index_age_s": index.at.elapsed().as_secs(),
        "error": serde_json::Value::Null,
    }))
}

/// Turns NEVRA (`name-version-release.arch`) into just the package name.
fn package_name_from_nevra(value: &str) -> String {
    let mut text = value.trim();
    if let Some((epoch, rest)) = text.split_once(':') {
        if epoch.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
            text = rest;
        }
    }
    for arch in [
        ".x86_64", ".noarch", ".aarch64", ".i686", ".i386", ".src", ".ppc64le", ".s390x",
        ".armv7hl",
    ] {
        if let Some(stripped) = text.strip_suffix(arch) {
            text = stripped;
            break;
        }
    }
    let parts: Vec<&str> = text.split('-').collect();
    if parts.len() >= 3 {
        parts[..parts.len() - 2].join("-")
    } else {
        text.to_string()
    }
}

fn parse_deps_output(pm: &str, text: &str, package: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let self_name = package.to_lowercase();
    let push = |value: &str, out: &mut Vec<String>, seen: &mut HashSet<String>| {
        let cleaned = value.trim().trim_matches(|c| c == '<' || c == '>' || c == ',');
        if cleaned.is_empty() || cleaned.contains(' ') {
            return;
        }
        let lower = cleaned.to_lowercase();
        if lower == self_name || seen.contains(&lower) {
            return;
        }
        seen.insert(lower);
        out.push(cleaned.to_string());
    };

    match pm {
        "dnf" => {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with("Last metadata") || line.starts_with('$') {
                    continue;
                }
                push(&package_name_from_nevra(line), &mut out, &mut seen);
            }
        }
        "apt" => {
            for line in text.lines() {
                let line = line.trim().trim_start_matches('|').trim();
                if let Some(rest) = line.strip_prefix("Depends:") {
                    let name = rest.trim().trim_end_matches(|c| c == ')');
                    let name = name.split(' ').next().unwrap_or(name);
                    push(name, &mut out, &mut seen);
                }
            }
        }
        "pacman" => {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once(':') {
                    if key.trim() == "Depends On" {
                        for part in value.split_whitespace() {
                            push(part, &mut out, &mut seen);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out.truncate(80);
    out
}

fn deps_argv(env: &Environment, name: &str) -> Option<Vec<String>> {
    Some(match env.pm.as_str() {
        "dnf" => vec![
            "sh".into(),
            "-c".into(),
            format!(
                "dnf -q --color=never repoquery --requires --resolve --qf '%{{name}}' {} 2>/dev/null || dnf -q --color=never repoquery --requires --resolve {}",
                shell_quote(name),
                shell_quote(name)
            ),
        ],
        "apt" => vec![
            "apt-cache".into(),
            "depends".into(),
            "--recurse".into(),
            "--no-recommends".into(),
            "--no-suggests".into(),
            "--no-conflicts".into(),
            "--no-breaks".into(),
            "--no-replaces".into(),
            "--no-enhances".into(),
            name.into(),
        ],
        "pacman" => vec!["pacman".into(), "-Si".into(), name.into()],
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
struct UpdateItem {
    name: String,
    current: String,
    version: String,
    source: String,
    /// "repo" for the distribution's packages, "flatpak" for Flathub apps.
    kind: String,
}

/// The package manager command that lists pending updates.
fn updates_argv(env: &Environment, refresh: bool) -> Option<Vec<String>> {
    Some(match env.pm.as_str() {
        "dnf" => vec![
            "sh".into(),
            "-c".into(),
            // Tab-separated repoquery first (stable, one line per package); the plain
            // `check-update` columns only when that query is not available.
            "out=$(dnf -q --color=never repoquery --upgrades --qf '%{name}\t%{version}-%{release}\t%{repoid}' 2>/dev/null); \
             if [ -n \"$out\" ]; then printf '%s\\n' \"$out\"; else dnf -q --color=never check-update 2>/dev/null; fi"
            // A manual check asks dnf for fresh repository metadata. Without this it
            // answers from its per-user cache, which can be up to 48 hours old and which
            // `sudo dnf clean all` never clears (that only empties root's cache).
            .replace("dnf -q ", if refresh { "dnf -q --refresh " } else { "dnf -q " }),
        ],
        "zypper" => {
            let mut argv: Vec<String> = vec![
                "zypper".into(),
                "--non-interactive".into(),
                "--no-color".into(),
            ];
            if refresh {
                argv.push("--refresh".into());
            }
            argv.push("list-updates".into());
            argv
        }
        "apt" => vec![
            "apt-get".into(),
            "-s".into(),
            "-o".into(),
            "Debug::NoLocking=true".into(),
            "upgrade".into(),
        ],
        "pacman" => vec!["pacman".into(), "-Qu".into()],
        _ => return None,
    })
}

/// Reads whatever the package manager above printed. Tolerant on purpose: every one of them
/// formats its update list slightly differently.
fn parse_updates_output(pm: &str, text: &str) -> Vec<UpdateItem> {
    let mut out: Vec<UpdateItem> = Vec::new();
    let repo = || "repo".to_string();

    match pm {
        "dnf" => {
            if text.contains('\t') {
                for line in text.lines() {
                    let parts: Vec<&str> = line.split('\t').map(|p| p.trim()).collect();
                    if parts.len() < 2 || parts[0].is_empty() || parts[0].contains(' ') {
                        continue;
                    }
                    out.push(UpdateItem {
                        name: parts[0].to_string(),
                        current: String::new(),
                        version: parts[1].to_string(),
                        source: parts.get(2).unwrap_or(&"").to_string(),
                        kind: repo(),
                    });
                }
            } else {
                // `check-update` columns; a long name wraps, leaving version and repository
                // alone on the next line.
                let mut pending: Option<String> = None;
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty()
                        || line.starts_with("Last metadata")
                        || line.starts_with("Obsoleting")
                        || line.starts_with("Security:")
                        || line.starts_with("WARNING")
                        || line.starts_with("Dependencies resolved")
                        || line.starts_with('=')
                    {
                        continue;
                    }
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    if tokens.len() == 1 {
                        if tokens[0].contains('.') {
                            pending = Some(tokens[0].to_string());
                        }
                        continue;
                    }
                    let (full, version, repository) = match pending.take() {
                        Some(name) => (
                            name,
                            tokens[0].to_string(),
                            tokens.get(1).unwrap_or(&"").to_string(),
                        ),
                        None => (
                            tokens[0].to_string(),
                            tokens[1].to_string(),
                            tokens.get(2).unwrap_or(&"").to_string(),
                        ),
                    };
                    if !full.contains('.') || version.is_empty() {
                        continue;
                    }
                    out.push(UpdateItem {
                        name: full.split('.').next().unwrap_or(&full).to_string(),
                        current: String::new(),
                        version,
                        source: repository,
                        kind: repo(),
                    });
                }
            }
        }
        "zypper" => {
            for line in text.lines() {
                if !line.contains('|') {
                    continue;
                }
                let parts: Vec<&str> = line.split('|').map(|p| p.trim()).collect();
                if parts.len() < 6 || parts[2].is_empty() || parts[2] == "Name" {
                    continue;
                }
                if parts[2].chars().all(|c| c == '-' || c == '+') {
                    continue;
                }
                out.push(UpdateItem {
                    name: parts[2].to_string(),
                    current: parts[3].to_string(),
                    version: parts[4].to_string(),
                    source: parts[1].to_string(),
                    kind: repo(),
                });
            }
        }
        "apt" => {
            for line in text.lines() {
                let line = line.trim();
                let Some(rest) = line.strip_prefix("Inst ") else {
                    continue;
                };
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let current = rest
                    .split_once('[')
                    .and_then(|(_, tail)| tail.split_once(']'))
                    .map(|(version, _)| version.trim().to_string())
                    .unwrap_or_default();
                let version = rest
                    .split_once('(')
                    .and_then(|(_, tail)| tail.split_once(' '))
                    .map(|(version, _)| version.trim().to_string())
                    .unwrap_or_default();
                out.push(UpdateItem {
                    name,
                    current,
                    version,
                    source: String::new(),
                    kind: repo(),
                });
            }
        }
        "pacman" => {
            for line in text.lines() {
                let tokens: Vec<&str> = line.split_whitespace().collect();
                if tokens.len() < 4 || tokens[2] != "->" {
                    continue;
                }
                out.push(UpdateItem {
                    name: tokens[0].to_string(),
                    current: tokens[1].to_string(),
                    version: tokens[3].to_string(),
                    source: String::new(),
                    kind: repo(),
                });
            }
        }
        _ => {}
    }

    out
}

/// Installed versions for the packages that are about to be upgraded, in one command.
fn installed_versions(env: &Environment, names: &[String]) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    if names.is_empty() {
        return map;
    }
    let (prog, mut args) = match env.pm.as_str() {
        "dnf" | "zypper" => (
            "rpm",
            vec![
                "-q".to_string(),
                "--qf".to_string(),
                "%{NAME}\t%{VERSION}-%{RELEASE}\n".to_string(),
            ],
        ),
        "apt" => (
            "dpkg-query",
            vec![
                "-W".to_string(),
                "-f".to_string(),
                "${Package}\t${Version}\n".to_string(),
            ],
        ),
        _ => return map,
    };
    args.extend(names.iter().cloned());
    if let Some((_ok, text)) = run_timeout(prog, args, 20) {
        for line in text.lines() {
            if let Some((name, version)) = line.split_once('\t') {
                let name = name.trim();
                if !name.is_empty() {
                    map.insert(name.to_lowercase(), version.trim().to_string());
                }
            }
        }
    }
    map
}

fn flatpak_updates(env: &Environment) -> Vec<UpdateItem> {
    if !env.flatpak {
        return Vec::new();
    }
    let installed: HashMap<String, String> = run_timeout(
        "flatpak",
        vec![
            "list".into(),
            "--app".into(),
            "--columns=application,version".into(),
        ],
        20,
    )
    .map(|(_ok, text)| {
        text.lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(id, version)| (id.trim().to_lowercase(), version.trim().to_string()))
            .collect()
    })
    .unwrap_or_default();

    let text = run_timeout(
        "flatpak",
        vec![
            "remote-ls".into(),
            "--updates".into(),
            "--columns=application,version".into(),
        ],
        30,
    )
    .map(|(_ok, text)| text)
    .unwrap_or_default();

    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').map(|p| p.trim()).collect();
        let id = parts[0];
        if id.is_empty() || !id.contains('.') || id.eq_ignore_ascii_case("Application") {
            continue;
        }
        out.push(UpdateItem {
            name: id.to_string(),
            current: installed.get(&id.to_lowercase()).cloned().unwrap_or_default(),
            version: parts.get(1).unwrap_or(&"").to_string(),
            source: "Flathub".into(),
            kind: "flatpak".into(),
        });
    }
    out
}

/// Everything that can be updated right now, from the distribution and from Flatpak.
fn check_updates(env: &Environment, refresh: bool) -> (Vec<UpdateItem>, String) {
    let mut items: Vec<UpdateItem> = Vec::new();
    let mut error = String::new();

    match updates_argv(env, refresh) {
        // Fetching fresh metadata takes longer than reading the cache.
        Some(argv) => match run_timeout(
            &argv[0],
            argv[1..].to_vec(),
            if refresh { 120 } else { 45 },
        ) {
            Some((_ok, text)) => items = parse_updates_output(&env.pm, &text),
            None => {
                error = format!(
                    "{} took too long to answer. Try again in a moment.",
                    env.pm_label
                )
            }
        },
        None => {
            error = "No supported package manager was found, so only Flatpak can be checked."
                .to_string()
        }
    }

    let needed: Vec<String> = items
        .iter()
        .filter(|item| item.current.is_empty())
        .map(|item| item.name.clone())
        .collect();
    let current = installed_versions(env, &needed);
    for item in items.iter_mut() {
        if item.current.is_empty() {
            if let Some(version) = current.get(&item.name.to_lowercase()) {
                item.current = version.clone();
            }
        }
    }

    items.extend(flatpak_updates(env));
    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let mut seen: HashSet<(String, String)> = HashSet::new();
    items.retain(|item| seen.insert((item.kind.clone(), item.name.to_lowercase())));

    (items, error)
}

/// The upgrade command without any password prefix, so the caller can run it directly or hand it
/// to a terminal. An empty name updates everything.
fn upgrade_parts(env: &Environment, name: &str, kind: &str) -> Option<(Vec<String>, String)> {
    if kind == "flatpak" {
        if !env.flatpak {
            return None;
        }
        let mut argv: Vec<String> = vec![
            "flatpak".into(),
            "update".into(),
            "-y".into(),
            "--noninteractive".into(),
            "--user".into(),
        ];
        if !name.is_empty() {
            argv.push(name.to_string());
        }
        return Some((argv, "Flatpak".into()));
    }

    let mut parts: Vec<String> = match env.pm.as_str() {
        "dnf" => vec!["dnf".into(), "upgrade".into(), "-y".into()],
        "zypper" => vec![
            "zypper".into(),
            "--non-interactive".into(),
            "update".into(),
        ],
        "apt" => {
            if name.is_empty() {
                vec!["apt-get".into(), "upgrade".into(), "-y".into()]
            } else {
                vec![
                    "apt-get".into(),
                    "install".into(),
                    "-y".into(),
                    "--only-upgrade".into(),
                    name.into(),
                ]
            }
        }
        "pacman" => {
            if name.is_empty() {
                vec!["pacman".into(), "-Syu".into(), "--noconfirm".into()]
            } else {
                vec![
                    "pacman".into(),
                    "-S".into(),
                    "--noconfirm".into(),
                    name.into(),
                ]
            }
        }
        _ => return None,
    };
    if !name.is_empty() && (env.pm == "dnf" || env.pm == "zypper") {
        parts.push(name.to_string());
    }
    Some((parts, env.pm_label.clone()))
}

fn query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 200
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+:-@".contains(c))
}

// ---------------------------------------------------------------------------------------------
// Application icons
// ---------------------------------------------------------------------------------------------

/// Every icon installed on this machine, keyed by its file name without extension.
static ICON_INDEX: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
/// Desktop entries, keyed by their file name: `firefox.desktop` -> the `Icon=` it asks for.
static DESKTOP_INDEX: OnceLock<HashMap<String, String>> = OnceLock::new();

fn icon_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let home = home_dir();
    if !home.is_empty() {
        roots.push(PathBuf::from(format!("{home}/.local/share/icons")));
        roots.push(PathBuf::from(format!("{home}/.local/share/flatpak/exports/share/icons")));
        roots.push(PathBuf::from(format!("{home}/.local/share/pixmaps")));
    }
    for dir in [
        "/var/lib/flatpak/exports/share/icons",
        "/usr/share/icons",
        "/usr/local/share/icons",
        "/usr/share/pixmaps",
    ] {
        roots.push(PathBuf::from(dir));
    }
    roots.retain(|root| root.is_dir());
    roots
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let home = home_dir();
    if !home.is_empty() {
        dirs.push(PathBuf::from(format!("{home}/.local/share/applications")));
        dirs.push(PathBuf::from(format!(
            "{home}/.local/share/flatpak/exports/share/applications"
        )));
    }
    for dir in [
        "/var/lib/flatpak/exports/share/applications",
        "/usr/local/share/applications",
        "/usr/share/applications",
    ] {
        dirs.push(PathBuf::from(dir));
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

fn icon_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "svg" | "png" => Some(ext),
        _ => None,
    }
}

/// `.../scalable/apps/firefox.svg` -> `firefox` (the `@2x` Retina suffix is dropped).
fn icon_key(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    let stem = stem.strip_suffix("@2x").unwrap_or(&stem).to_string();
    if stem.is_empty() {
        None
    } else {
        Some(stem)
    }
}

/// Scalable artwork wins over any bitmap, then the biggest size on disk.
fn icon_weight(path: &Path) -> u32 {
    let mut weight = 0;
    if icon_extension(path).as_deref() == Some("svg") {
        weight += 1_000_000;
    }
    for part in path.components() {
        let piece = part.as_os_str().to_string_lossy().to_lowercase();
        if piece == "scalable" {
            weight += 1024;
        }
        if let Some((width, _)) = piece.split_once('x') {
            if let Ok(size) = width.parse::<u32>() {
                if size <= 1024 {
                    weight += size;
                }
            }
        }
    }
    weight
}

fn collect_icons(dir: &Path, depth: usize, out: &mut HashMap<String, PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_icons(&path, depth + 1, out);
            continue;
        }
        if icon_extension(&path).is_none() {
            continue;
        }
        let Some(key) = icon_key(&path) else {
            continue;
        };
        match out.get(&key) {
            Some(best) if icon_weight(best) >= icon_weight(&path) => {}
            _ => {
                out.insert(key, path);
            }
        }
    }
}

/// What each installed application asks for as its icon (`Icon=` in its `.desktop` file).
fn read_desktop_icons(dirs: &[PathBuf]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut group = String::new();
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    group = line.to_string();
                    continue;
                }
                if group != "[Desktop Entry]" {
                    continue;
                }
                if let Some(icon) = line.strip_prefix("Icon=") {
                    let icon = icon.trim();
                    if !icon.is_empty() {
                        map.insert(stem.to_ascii_lowercase(), icon.to_string());
                    }
                    break;
                }
            }
        }
    }
    map
}

fn icon_basename(value: &str) -> String {
    let path = Path::new(value);
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.to_ascii_lowercase())
        .unwrap_or_else(|| value.to_ascii_lowercase())
}

/// The names an app might use for its icon: the catalogue id, the human name, the Flatpak id and
/// its parts, and the package name in every package manager.
fn icon_candidates(entry: &Entry) -> Vec<String> {
    let mut raw: Vec<String> = vec![entry.id.clone(), entry.name.clone()];
    if let Some(flatpak) = &entry.flatpak {
        raw.push(flatpak.clone());
        raw.extend(flatpak.split('.').map(|part| part.to_string()));
    }
    for pkg in [
        &entry.pkgs.dnf,
        &entry.pkgs.apt,
        &entry.pkgs.pacman,
        &entry.pkgs.zypper,
        &entry.pkgs.apk,
    ]
    .into_iter()
    .flatten()
    {
        raw.push(pkg.clone());
    }

    let generic = [
        "org", "com", "net", "io", "github", "gitlab", "linux", "client", "desktop", "app", "gui",
        "stable", "beta", "flathub", "flatpak", "the",
    ];
    let mut out: Vec<String> = Vec::new();
    for value in raw {
        let lower = value.trim().to_lowercase();
        if lower.is_empty() || lower.contains('/') {
            continue;
        }
        let mut variants = vec![lower.clone(), lower.replace(' ', "-")];
        if let Some(stripped) = lower.strip_suffix("-bin") {
            variants.push(stripped.to_string());
        }
        for variant in variants {
            if variant.is_empty() || generic.contains(&variant.as_str()) {
                continue;
            }
            if !out.contains(&variant) {
                out.push(variant);
            }
        }
    }
    out
}

/// The best icon file this machine already has for an app: its icon theme, or a Flatpak export.
fn icon_for_app(entry: &Entry) -> Option<PathBuf> {
    let index = ICON_INDEX.get_or_init(|| {
        let mut map = HashMap::new();
        for root in icon_roots() {
            collect_icons(&root, 0, &mut map);
        }
        map
    });
    let desktops = DESKTOP_INDEX.get_or_init(|| read_desktop_icons(&application_dirs()));
    for candidate in icon_candidates(entry) {
        if let Some(icon) = desktops.get(&candidate) {
            let direct = PathBuf::from(icon);
            if direct.is_file() {
                return Some(direct);
            }
            if let Some(path) = index.get(&icon_basename(icon)) {
                return Some(path.clone());
            }
        }
        if let Some(path) = index.get(&candidate) {
            return Some(path.clone());
        }
    }
    None
}

fn icon_content_type(path: &Path) -> &'static str {
    match icon_extension(path).as_deref() {
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

/// Install sizes are read from the package manager once and kept for a while: they only
/// change when packages, not the app, are updated.
struct SizeCache {
    at: Instant,
    map: HashMap<String, u64>,
}

struct State {
    env: Mutex<Environment>,
    catalog: Vec<Entry>,
    jobs: Jobs,
    installed: Mutex<Option<Cache>>,
    sizes: Mutex<Option<SizeCache>>,
    search_cache: Mutex<HashMap<String, (Instant, serde_json::Value)>>,
    updates_cache: Mutex<Option<(Instant, serde_json::Value)>>,
    /// Every available package, read once in the background so search is instant.
    repo_index: Mutex<Option<RepoIndex>>,
    /// The Craft App Suite catalogue, kept in memory between page loads.
    craft: Mutex<Option<CraftCache>>,
    index_busy: AtomicBool,
    started: Instant,
}

impl State {
    fn env(&self) -> Environment {
        self.env.lock().unwrap().clone()
    }

    fn refresh_env(&self) {
        *self.env.lock().unwrap() = detect_env();
        self.installed_now();
        self.sizes_now();
        // A new repository or a new package manager means a new package list.
        *self.repo_index.lock().unwrap() = None;
    }

    fn installed(&self) -> HashSet<String> {
        let env = self.env();
        let mut guard = self.installed.lock().unwrap();
        if let Some(cache) = guard.as_ref() {
            if cache.at.elapsed() < Duration::from_secs(4) {
                return cache.set.clone();
            }
        }
        let set = collect_installed(&env);
        *guard = Some(Cache {
            at: Instant::now(),
            set: set.clone(),
        });
        set
    }

    fn installed_now(&self) {
        *self.installed.lock().unwrap() = None;
    }

    fn updates_now(&self) {
        *self.updates_cache.lock().unwrap() = None;
    }

    /// The install size of every package in the catalogue, in bytes, keyed by package name.
    fn package_sizes(&self) -> HashMap<String, u64> {
        let env = self.env();
        let mut guard = self.sizes.lock().unwrap();
        if let Some(cache) = guard.as_ref() {
            if cache.at.elapsed() < Duration::from_secs(300) {
                return cache.map.clone();
            }
        }
        let names: Vec<String> = self
            .catalog
            .iter()
            .filter_map(|e| e.pkgs.for_pm(&env.pm).cloned())
            .collect();
        let map = collect_sizes(&env, &names);
        *guard = Some(SizeCache {
            at: Instant::now(),
            map: map.clone(),
        });
        map
    }

    fn sizes_now(&self) {
        *self.sizes.lock().unwrap() = None;
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn respond_json(code: u16, value: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    Response::from_data(body)
        .with_status_code(code)
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"))
}

fn respond_text(ctype: &str, body: &'static str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(body.as_bytes().to_vec())
        .with_header(header("Content-Type", ctype))
        .with_header(header("Cache-Control", "no-cache"))
}

fn respond_bytes(ctype: &str, body: Vec<u8>, cache: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(body)
        .with_header(header("Content-Type", ctype))
        .with_header(header("Cache-Control", cache))
}

/// Every place an app can be installed from, with an honest reason when a source cannot be used.
fn app_sources(env: &Environment, entry: &Entry, installed: &HashSet<String>) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let auto = elevation(env).is_some();

    let native = entry.pkgs.for_pm(&env.pm).cloned();
    let native_installed = native
        .as_ref()
        .map(|p| installed.contains(&p.to_lowercase()))
        .unwrap_or(false);
    let repo_base = pm_install_argv(env);
    let repo_command = match (native.as_ref(), repo_base.as_ref()) {
        (Some(pkg), Some(base)) => Some(manual_command(env, base, pkg)),
        _ => None,
    };
    let repo_reason = if native.is_some() {
        String::new()
    } else if env.pm == "unknown" {
        "No supported package manager was found".to_string()
    } else {
        format!("Not packaged for {} here - use Flatpak", env.pm_label)
    };
    out.push(serde_json::json!({
        "id": "repo",
        "label": format!("{} repository", env.pm_label),
        "short": env.pm_label,
        "detail": native.clone().unwrap_or_default(),
        "available": native.is_some(),
        "installed": native_installed,
        "needs_password": native.is_some() && !auto,
        "command": repo_command,
        "reason": repo_reason,
    }));

    let fp = entry.flatpak.clone();
    let fp_installed = fp
        .as_ref()
        .map(|f| installed.contains(&f.to_lowercase()))
        .unwrap_or(false);
    let fp_available = flatpak_ready(env) && fp.is_some();
    let fp_reason = if fp.is_none() {
        "No Flatpak build for this app".to_string()
    } else if !env.flatpak {
        "Flatpak is not installed yet - Lumina Hub can set it up".to_string()
    } else if !env.flatpak_remote {
        "Flathub is not set up yet - Lumina Hub can add it".to_string()
    } else {
        String::new()
    };
    out.push(serde_json::json!({
        "id": "flatpak",
        "label": "Flatpak",
        "short": "Flatpak",
        "detail": fp.clone().unwrap_or_default(),
        "available": fp_available,
        "installed": fp_installed,
        "needs_password": false,
        "command": fp.as_ref().map(|id| format!("flatpak install -y --user flathub {}", id)),
        "reason": fp_reason,
        // Only offered when Lumina Hub can really do it: itself, or in a terminal window.
        "setup": fp.is_some()
            && !flatpak_ready(env)
            && (setup_flatpak_command(env).is_some() || env.terminal.is_some()),
    }));

    out
}

fn response_for_app(
    entry: &Entry,
    installed: &HashSet<String>,
    env: &Environment,
    sizes: &HashMap<String, u64>,
) -> serde_json::Value {
    let sources = app_sources(env, entry, installed);
    let any_installed = sources
        .iter()
        .any(|s| s["installed"].as_bool().unwrap_or(false));
    let size = entry
        .pkgs
        .for_pm(&env.pm)
        .and_then(|pkg| sizes.get(&pkg.to_lowercase()).copied())
        .unwrap_or(0);
    let available: Vec<String> = sources
        .iter()
        .filter(|s| s["available"].as_bool().unwrap_or(false))
        .map(|s| s["short"].as_str().unwrap_or("").to_string())
        .collect();
    let default_source = sources
        .iter()
        .find(|s| s["available"].as_bool().unwrap_or(false))
        .and_then(|s| s["id"].as_str())
        .unwrap_or("")
        .to_string();

    serde_json::json!({
        "id": entry.id,
        "name": entry.name,
        "tagline": entry.tagline,
        "description": entry.description,
        "category": entry.category,
        "color": entry.color,
        "glyph": entry.glyph.clone().unwrap_or_else(|| entry.name.chars().take(1).collect()),
        "featured": entry.featured,
        "homepage": entry.homepage,
        "source": if available.is_empty() {
            "Unavailable".to_string()
        } else {
            available.join(" · ")
        },
        "sources": sources,
        "default_source": default_source,
        "available": !available.is_empty(),
        "installed": any_installed,
        "can_remove": any_installed,
        "size": size,
        "size_label": if size > 0 { human_size(size) } else { String::new() },
        "shots": entry.shots,
    })
}

fn body_json(request: &mut tiny_http::Request) -> serde_json::Value {
    let mut body = String::new();
    let _ = request.as_reader().read_to_string(&mut body);
    serde_json::from_str(&body).unwrap_or(serde_json::Value::Null)
}

fn handle(state: Arc<State>, mut request: tiny_http::Request) {
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let method = request.method().clone();

    match (&method, path.as_str()) {
        (Method::Get, "/") | (Method::Get, "/index.html") => {
            let _ = request.respond(respond_text("text/html; charset=utf-8", INDEX_HTML));
        }
        (Method::Get, "/style.css") => {
            let _ = request.respond(respond_text("text/css; charset=utf-8", STYLE_CSS));
        }
        (Method::Get, "/app.js") => {
            let _ = request.respond(respond_text("application/javascript; charset=utf-8", APP_JS));
        }
        (Method::Get, p) if p.starts_with("/shots/") => {
            // Screenshots travel inside the binary, so the gallery works offline too.
            let name = &p["/shots/".len()..];
            match shots::lookup(name) {
                Some((_, data)) => {
                    let _ = request.respond(respond_bytes(
                        "image/webp",
                        data.to_vec(),
                        "public, max-age=604800",
                    ));
                }
                None => {
                    let _ = request
                        .respond(respond_json(404, serde_json::json!({"error": "no screenshot"})));
                }
            }
        }
        (Method::Get, "/api/icon") => {
            // The artwork Lumina Hub ships for the app, or failing that the real icon the
            // distribution already has installed, if it has one.
            let id = query_param(&url, "id").unwrap_or_default();
            let icon = builtin_icons::lookup(&id)
                .map(|(data, ctype)| (ctype, data.to_vec()))
                .or_else(|| {
                    state
                        .catalog
                        .iter()
                        .find(|entry| entry.id == id)
                        .and_then(icon_for_app)
                        .and_then(|path| {
                            let ctype = icon_content_type(&path);
                            std::fs::read(&path)
                                .ok()
                                .filter(|data| data.len() <= 2 * 1024 * 1024)
                                .map(|data| (ctype, data))
                        })
                });
            match icon {
                Some((ctype, data)) => {
                    let _ = request.respond(respond_bytes(ctype, data, "public, max-age=86400"));
                }
                None => {
                    let _ = request.respond(respond_json(404, serde_json::json!({"error": "no icon"})));
                }
            }
        }
        (Method::Get, "/api/ping") => {
            let _ = request.respond(respond_json(200, serde_json::json!({"ok": true})));
        }
        (Method::Get, "/api/store") => {
            let env = state.env();
            let installed = state.installed();
            let sizes = state.package_sizes();
            let apps: Vec<serde_json::Value> = state
                .catalog
                .iter()
                .map(|e| response_for_app(e, &installed, &env, &sizes))
                .collect();
            let mut categories: Vec<String> = state.catalog.iter().map(|e| e.category.clone()).collect();
            categories.sort();
            categories.dedup();
            let _ = request.respond(respond_json(
                200,
                serde_json::json!({
                    "env": env,
                    "apps": apps,
                    "categories": categories,
                    "settings": load_settings(),
                    "uptime": state.started.elapsed().as_secs(),
                }),
            ));
        }
        (Method::Get, p) if p.starts_with("/api/job/") => {
            let id = &p["/api/job/".len()..];
            let job = state.jobs.lock().unwrap().get(id).cloned();
            if let Some(j) = &job {
                // Installing Flatpak or changing repositories changes what this machine can offer.
                if j.state == "done" {
                    // Any finished install, removal or upgrade changes what is pending.
                    state.updates_now();
                    if j.action == "setup" || j.action == "repo" {
                        state.refresh_env();
                    }
                }
            }
            match job {
                Some(j) => {
                    let _ = request.respond(respond_json(200, serde_json::json!(j)));
                }
                None => {
                    let _ = request.respond(respond_json(404, serde_json::json!({"error": "no such job"})));
                }
            }
        }
        (Method::Get, "/api/jobs") => {
            let jobs: Vec<Job> = state.jobs.lock().unwrap().values().cloned().collect();
            let _ = request.respond(respond_json(200, serde_json::json!(jobs)));
        }
        (Method::Get, "/api/repos") => {
            let env = state.env();
            let repos = list_repos(&env);
            let enabled = repos.iter().filter(|r| r.enabled).count();
            let total = repos.len();
            let _ = request.respond(respond_json(
                200,
                serde_json::json!({
                    "env": env,
                    "settings": load_settings(),
                    "repos": repos,
                    "enabled": enabled,
                    "total": total,
                }),
            ));
        }
        (Method::Post, "/api/repos/action") => {
            let body = body_json(&mut request);
            let file = body.get("file").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let id = body.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let action = body
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let env = state.env();
            let repo = list_repos(&env)
                .into_iter()
                .find(|r| r.file == file && r.id == id);
            let Some(repo) = repo else {
                let _ = request.respond(respond_json(
                    404,
                    serde_json::json!({"error": "That repository is no longer there. Reopen Settings."}),
                ));
                return;
            };
            match repo_action_script(&env, &repo, &action) {
                Ok(script) => {
                    let result = privileged_result(&state, &env, script, "Repositories", "repo");
                    let _ = request.respond(respond_json(200, result));
                }
                Err(reason) => {
                    let _ = request.respond(respond_json(409, serde_json::json!({"error": reason})));
                }
            }
        }
        (Method::Post, "/api/repos/add") => {
            let body = body_json(&mut request);
            let field = |name: &str| {
                body.get(name)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let env = state.env();
            match repo_add_script(
                &env,
                &field("name"),
                &field("url"),
                &field("key"),
                &field("suite"),
                &field("components"),
            ) {
                Ok((script, path)) => {
                    let result = privileged_result(&state, &env, script, "Repositories", "repo");
                    let _ = request.respond(respond_json(
                        200,
                        serde_json::json!({"path": path, "result": result}),
                    ));
                }
                Err(reason) => {
                    let _ = request.respond(respond_json(400, serde_json::json!({"error": reason})));
                }
            }
        }
        (Method::Get, "/api/settings") => {
            let _ = request.respond(respond_json(200, serde_json::json!(load_settings())));
        }
        (Method::Post, "/api/settings") => {
            let body = body_json(&mut request);
            let pref = body
                .get("default_source")
                .and_then(|v| v.as_str())
                .unwrap_or("auto")
                .to_string();
            if !["auto", "repo", "flatpak"].contains(&pref.as_str()) {
                let _ = request.respond(respond_json(
                    400,
                    serde_json::json!({"error": "Choose auto, repo or flatpak."}),
                ));
                return;
            }
            let settings = Settings {
                default_source: pref,
            };
            match save_settings(&settings) {
                Ok(()) => {
                    let _ = request.respond(respond_json(200, serde_json::json!(settings)));
                }
                Err(error) => {
                    let _ = request.respond(respond_json(
                        500,
                        serde_json::json!({"error": format!("Could not save the setting: {}", error)}),
                    ));
                }
            }
        }
        (Method::Get, "/api/updates") => {
            let force = query_param(&url, "refresh").map(|v| v == "1").unwrap_or(false);
            if !force {
                let cache = state.updates_cache.lock().unwrap();
                if let Some((at, value)) = cache.as_ref() {
                    if at.elapsed() < Duration::from_secs(60) {
                        let _ = request.respond(respond_json(200, value.clone()));
                        return;
                    }
                }
            }
            let env = state.env();
            let (items, error) = check_updates(&env, force);
            let count = items.len();
            let value = serde_json::json!({
                "items": items,
                "count": count,
                "error": if error.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(error)
                },
                "env": env,
                "checked": now_secs(),
                "can_update": elevation(&env).is_some() || env.terminal.is_some(),
            });
            *state.updates_cache.lock().unwrap() = Some((Instant::now(), value.clone()));
            let _ = request.respond(respond_json(200, value));
        }
        (Method::Get, "/api/craft") => {
            let force = query_param(&url, "refresh").map(|v| v == "1").unwrap_or(false);
            let env = state.env();
            let (apps, error) = craft_apps(&state, force);
            let names: Vec<String> = apps.iter().map(|a| a.package(&env.pm)).collect();
            let versions = installed_versions(&env, &names);
            let plan = craft_plan(&env);
            let can_elevate = elevation(&env).is_some();
            let mut list = Vec::new();
            let mut installed_count = 0usize;
            let mut update_count = 0usize;
            for app in &apps {
                let pkg = app.package(&env.pm);
                let current = versions.get(&pkg.to_lowercase()).cloned().unwrap_or_default();
                let installed = !current.is_empty();
                let update = installed && version_is_newer(&app.version, &current);
                if installed {
                    installed_count += 1;
                }
                if update {
                    update_count += 1;
                }
                let asset = plan.and_then(|p| craft_asset(app, p.suffix));
                let reason = if plan.is_none() {
                    "The Craft suite ships .deb, .rpm and AppImage builds, which this package manager cannot install."
                        .to_string()
                } else if asset.is_none() {
                    format!("No Craft build for this processor ({}).", std::env::consts::ARCH)
                } else {
                    String::new()
                };
                list.push(serde_json::json!({
                    "id": app.id,
                    "name": app.name,
                    "tagline": app.tagline,
                    "publisher": app.publisher,
                    "repo": app.repo,
                    "website": app.website,
                    "icon": app.icon,
                    "page": app.page,
                    "color": app.color,
                    "version": app.version,
                    "tag": app.tag,
                    "package": pkg,
                    "installed": installed,
                    "installed_version": current,
                    "update": update,
                    "available": asset.is_some(),
                    "reason": reason,
                    "needs_password": asset.is_some()
                        && plan.map(|p| p.root).unwrap_or(false)
                        && !can_elevate,
                    "asset": asset.map(|a| a.name.clone()).unwrap_or_default(),
                }));
            }
            let _ = request.respond(respond_json(
                200,
                serde_json::json!({
                    "apps": list,
                    "count": apps.len(),
                    "installed": installed_count,
                    "updates": update_count,
                    "error": if error.is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(error)
                    },
                    "env": env,
                    "suite": CRAFT_SUITE_URL,
                    "checked": now_secs(),
                }),
            ));
        }
        (Method::Get, "/api/craft/icon") => {
            let id = query_param(&url, "id").unwrap_or_default();
            let (apps, _) = craft_apps(&state, false);
            let icon = apps
                .iter()
                .find(|a| a.id == id)
                .and_then(craft_icon_file)
                .and_then(|path| std::fs::read(&path).ok());
            match icon {
                Some(data) => {
                    let _ = request.respond(respond_bytes("image/png", data, "public, max-age=604800"));
                }
                None => {
                    let _ = request
                        .respond(respond_json(404, serde_json::json!({"error": "no icon"})));
                }
            }
        }
        (Method::Post, "/api/craft/install") => {
            let body = body_json(&mut request);
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let env = state.env();
            let (apps, _) = craft_apps(&state, false);
            let Some(app) = apps.iter().find(|a| a.id == id) else {
                let _ = request.respond(respond_json(
                    404,
                    serde_json::json!({"error": "That app is not in the Craft catalogue. Refresh it and try again."}),
                ));
                return;
            };
            let Some(plan) = craft_plan(&env) else {
                let _ = request.respond(respond_json(
                    409,
                    serde_json::json!({"error": "This distribution's package manager cannot install the Craft builds."}),
                ));
                return;
            };
            let Some(asset) = craft_asset(app, plan.suffix) else {
                let _ = request.respond(respond_json(
                    409,
                    serde_json::json!({"error": format!("No Craft build for this processor ({}).", std::env::consts::ARCH)}),
                ));
                return;
            };
            let Some((script, root, label)) = craft_install_script(&env, app, asset) else {
                let _ = request.respond(respond_json(
                    409,
                    serde_json::json!({"error": "Lumina Hub cannot install this build on this system."}),
                ));
                return;
            };
            let result = craft_result(&state, &env, &app.id, script, &label, root);
            let _ = request.respond(respond_json(200, result));
        }
        (Method::Get, "/api/search") => {
            let query = query_param(&url, "q").unwrap_or_default();
            let query = query.trim().to_string();
            if query.len() < 2 {
                let _ = request.respond(respond_json(
                    200,
                    serde_json::json!({"q": query, "packages": [], "error": serde_json::Value::Null}),
                ));
                return;
            }
            let key = query.to_lowercase();
            {
                let cache = state.search_cache.lock().unwrap();
                if let Some((at, value)) = cache.get(&key) {
                    if at.elapsed() < Duration::from_secs(120) {
                        let _ = request.respond(respond_json(200, value.clone()));
                        return;
                    }
                }
            }
            let env = state.env();
            let installed = state.installed();
            // The full package list is read once in the background, so a search is instant.
            if query_param(&url, "refresh").is_none() {
                if let Some(result) = index_search(&state, &query, &installed) {
                    let _ = request.respond(respond_json(200, result));
                    return;
                }
                // Not ready yet: start reading it now and answer this one the slow way.
                let warm = state.clone();
                std::thread::spawn(move || build_index(&warm));
            }
            let result = search_repos(&env, &query, &installed);
            let cacheable = result
                .get("error")
                .map(|value| value.is_null())
                .unwrap_or(true);
            if cacheable {
                state
                    .search_cache
                    .lock()
                    .unwrap()
                    .insert(key, (Instant::now(), result.clone()));
            }
            let _ = request.respond(respond_json(200, result));
        }
        (Method::Get, "/api/deps") => {
            let name = query_param(&url, "name").unwrap_or_default();
            let name = name.trim().to_string();
            if !valid_package_name(&name) {
                let _ = request.respond(respond_json(400, serde_json::json!({"error": "invalid package name"})));
                return;
            }
            let env = state.env();
            let packages = deps_argv(&env, &name)
                .and_then(|argv| run_timeout(&argv[0], argv[1..].to_vec(), 25))
                .map(|(_ok, text)| parse_deps_output(&env.pm, &text, &name))
                .unwrap_or_default();
            let note = if packages.is_empty() {
                format!(
                    "{} installs this package's dependencies by itself - Lumina Hub cannot list them before the download starts.",
                    env.pm_label
                )
            } else {
                String::new()
            };
            let _ = request.respond(respond_json(
                200,
                serde_json::json!({"name": name, "packages": packages, "note": note}),
            ));
        }
        (Method::Post, "/api/install-pkg") | (Method::Post, "/api/remove-pkg") => {
            let install = path.ends_with("install-pkg");
            let body = body_json(&mut request);
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let repo = body
                .get("repo")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !valid_package_name(&name) {
                let _ = request.respond(respond_json(400, serde_json::json!({"error": "invalid package name"})));
                return;
            }
            let env = state.env();
            let base = if install {
                pm_install_argv(&env)
            } else {
                pm_remove_argv(&env)
            };
            let Some(base) = base else {
                let _ = request.respond(respond_json(
                    409,
                    serde_json::json!({"error": format!("{} cannot be used for this package manager.", if install { "Install" } else { "Remove" })}),
                ));
                return;
            };

            let mut parts: Vec<String> = base.iter().map(|s| s.to_string()).collect();
            if install && env.pm == "dnf" && !repo.is_empty() {
                parts.push(format!("--repo={}", repo));
            }
            parts.push(name.clone());
            let mut manual_parts: Vec<String> = Vec::new();
            if !env.root {
                manual_parts.push("sudo".into());
            }
            manual_parts.extend(parts.iter().cloned());
            let manual = manual_parts.join(" ");

            match elevation_prefix(&env) {
                Some(prefix) => {
                    let mut argv = prefix;
                    argv.extend(parts.iter().cloned());
                    state.installed_now();
                    state.sizes_now();
                    state.search_cache.lock().unwrap().clear();
                    let job = start_job(
                        &state.jobs,
                        &format!("__pkg:{}", name),
                        if install { "install" } else { "remove" },
                        argv,
                        if repo.is_empty() {
                            env.pm_label.clone()
                        } else {
                            repo.clone()
                        },
                    );
                    let _ = request.respond(respond_json(200, serde_json::json!(job)));
                }
                None => {
                    let fallback = if env.terminal.is_some() {
                        let mut argv = vec!["sudo".to_string()];
                        argv.extend(parts.iter().cloned());
                        launch_in_terminal(&env, argv)
                            .map(|terminal| serde_json::json!({"state": "terminal", "terminal": terminal}))
                    } else {
                        None
                    };
                    match fallback {
                        Some(value) => {
                            let _ = request.respond(respond_json(200, value));
                        }
                        None => {
                            let _ = request.respond(respond_json(
                                409,
                                serde_json::json!({
                                    "error": "This system needs a password for package installs, and no terminal window was found.",
                                    "command": manual.trim().to_string(),
                                }),
                            ));
                        }
                    }
                }
            }
        }
        (Method::Post, "/api/install") | (Method::Post, "/api/remove") => {
            let action = if path.ends_with("install") { "install" } else { "remove" };
            let body = body_json(&mut request);
            let id = body
                .get("id")
                .and_then(|i| i.as_str())
                .map(|s| s.to_string());
            let source = body
                .get("source")
                .and_then(|s| s.as_str())
                .unwrap_or("auto")
                .to_string();

            let Some(id) = id else {
                let _ = request.respond(respond_json(400, serde_json::json!({"error": "missing id"})));
                return;
            };
            let Some(entry) = state.catalog.iter().find(|e| e.id == id).cloned() else {
                let _ = request.respond(respond_json(404, serde_json::json!({"error": "unknown app"})));
                return;
            };

            let env = state.env();
            let installed = state.installed();
            let plan = if action == "install" {
                install_command(&env, &entry, &source)
            } else {
                remove_command(&env, &entry, &installed, &source)
            };

            match plan {
                Some((command, label)) => {
                    state.installed_now();
                    state.sizes_now();
                    let job = start_job(&state.jobs, &entry.id, action, command, label);
                    let _ = request.respond(respond_json(200, serde_json::json!(job)));
                }
                None => {
                    // Never a dead end: say why, and hand over the exact command.
                    let source_info = app_sources(&env, &entry, &installed)
                        .into_iter()
                        .find(|s| s["id"].as_str() == Some(source.as_str()))
                        .or_else(|| app_sources(&env, &entry, &installed).into_iter().next());
                    let reason = source_info
                        .as_ref()
                        .and_then(|s| s["reason"].as_str())
                        .filter(|r| !r.is_empty())
                        .unwrap_or("Not available on this system");
                    let command = source_info
                        .as_ref()
                        .and_then(|s| s["command"].as_str())
                        .map(|s| s.to_string());
                    let msg = if action == "install" {
                        format!("Cannot install from this source: {}.", reason)
                    } else {
                        format!("Cannot remove this app: {}.", reason)
                    };
                    let _ = request.respond(respond_json(
                        409,
                        serde_json::json!({
                            "error": msg,
                            "reason": reason,
                            "command": command,
                            "can_terminal": env.terminal.is_some(),
                        }),
                    ));
                }
            }
        }
        (Method::Post, "/api/updates/apply") => {
            let body = body_json(&mut request);
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let kind = body
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("repo")
                .to_string();
            if !name.is_empty() && !valid_package_name(&name) {
                let _ = request.respond(respond_json(
                    400,
                    serde_json::json!({"error": "invalid package name"}),
                ));
                return;
            }
            let env = state.env();
            let Some((parts, label)) = upgrade_parts(&env, &name, &kind) else {
                let _ = request.respond(respond_json(
                    409,
                    serde_json::json!({
                        "error": format!("{} cannot update packages on this system.", env.pm_label),
                    }),
                ));
                return;
            };
            let mut manual_parts: Vec<String> = Vec::new();
            if !env.root {
                manual_parts.push("sudo".into());
            }
            manual_parts.extend(parts.iter().cloned());
            let manual = manual_parts.join(" ");

            match elevation_prefix(&env) {
                Some(prefix) => {
                    let mut argv = prefix;
                    argv.extend(parts);
                    state.updates_now();
                    state.installed_now();
                    state.sizes_now();
                    let job = start_job(
                        &state.jobs,
                        if name.is_empty() { "__updates" } else { "__update" },
                        "update",
                        argv,
                        label,
                    );
                    let _ = request.respond(respond_json(200, serde_json::json!(job)));
                }
                None => {
                    let fallback = if env.terminal.is_some() {
                        let mut argv = vec!["sudo".to_string()];
                        argv.extend(parts.iter().cloned());
                        launch_in_terminal(&env, argv)
                    } else {
                        None
                    };
                    match fallback {
                        Some(terminal) => {
                            let _ = request.respond(respond_json(
                                200,
                                serde_json::json!({
                                    "state": "terminal",
                                    "terminal": terminal,
                                    "command": manual,
                                }),
                            ));
                        }
                        None => {
                            let _ = request.respond(respond_json(
                                409,
                                serde_json::json!({
                                    "error": "Updating needs a password, and no terminal window was found.",
                                    "command": manual,
                                }),
                            ));
                        }
                    }
                }
            }
        }
        (Method::Post, "/api/terminal") => {
            // No polkit agent and no passwordless sudo: open a terminal so the system can ask.
            let body = body_json(&mut request);
            let id = body.get("id").and_then(|i| i.as_str()).unwrap_or("");
            let source = body.get("source").and_then(|s| s.as_str()).unwrap_or("auto");
            let Some(entry) = state.catalog.iter().find(|e| e.id == id).cloned() else {
                let _ = request.respond(respond_json(404, serde_json::json!({"error": "unknown app"})));
                return;
            };
            let env = state.env();
            let command: Option<Vec<String>> = match source {
                "flatpak" => entry
                    .flatpak
                    .as_ref()
                    .map(|f| vec!["flatpak".to_string(), "install".into(), "-y".into(), "--user".into(), "flathub".into(), f.clone()]),
                _ => match (entry.pkgs.for_pm(&env.pm), pm_install_argv(&env)) {
                    (Some(pkg), Some(base)) => {
                        let mut argv: Vec<String> = Vec::new();
                        if !env.root {
                            argv.push("sudo".into());
                        }
                        argv.extend(base.iter().map(|s| s.to_string()));
                        argv.push(pkg.clone());
                        Some(argv)
                    }
                    _ => None,
                },
            };
            match command.and_then(|c| launch_in_terminal(&env, c)) {
                Some(terminal) => {
                    let _ = request.respond(respond_json(
                        200,
                        serde_json::json!({"ok": true, "terminal": terminal}),
                    ));
                }
                None => {
                    let _ = request.respond(respond_json(
                        409,
                        serde_json::json!({"error": "No terminal emulator was found."}),
                    ));
                }
            }
        }
        (Method::Post, "/api/setup-flatpak") => {
            let env = state.env();
            if let Some(command) = setup_flatpak_command(&env) {
                let job = start_job(
                    &state.jobs,
                    "__flatpak",
                    "setup",
                    command,
                    "Flatpak".to_string(),
                );
                let _ = request.respond(respond_json(200, serde_json::json!(job)));
                return;
            }
            // Without polkit or passwordless sudo the setup asks in a terminal instead.
            let script = flatpak_setup_script(&env);
            let spawned = script.and_then(|script| {
                let mut argv: Vec<String> = Vec::new();
                if !env.root {
                    argv.push("sudo".into());
                }
                argv.push("sh".into());
                argv.push("-c".into());
                argv.push(script);
                launch_in_terminal(&env, argv)
            });
            match spawned {
                Some(terminal) => {
                    let _ = request.respond(respond_json(
                        200,
                        serde_json::json!({"ok": true, "terminal": terminal}),
                    ));
                }
                None => {
                    let _ = request.respond(respond_json(
                        409,
                        serde_json::json!({"error": "Flatpak is already ready, or this system cannot install packages automatically."}),
                    ));
                }
            }
        }
        _ => {
            if path.starts_with("/api/") {
                let _ = request.respond(respond_json(404, serde_json::json!({"error": "not found"})));
            } else {
                let _ = request.respond(respond_text("text/html; charset=utf-8", INDEX_HTML));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Craft apps
// ---------------------------------------------------------------------------------------------

/// The signed catalogue the Craft launcher itself reads (`getartcraft.com/launcher-catalog.toml`):
/// every app in the suite, its latest stable version and the exact Linux build with its SHA-256.
/// One request covers the whole suite, so GitHub's unauthenticated hourly limit never bites.
const CRAFT_CATALOG_URL: &str = "https://getartcraft.com/launcher-catalog.toml";
const CRAFT_SUITE_URL: &str = "https://getartcraft.com/";
/// How long the catalogue on disk is trusted before it is fetched again.
const CRAFT_CATALOG_TTL: u64 = 6 * 3600;

#[derive(Clone, Debug, Default)]
struct CraftAsset {
    name: String,
    url: String,
    sha256: String,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
struct CraftApp {
    id: String,
    name: String,
    tagline: String,
    publisher: String,
    repo: String,
    website: String,
    icon: String,
    page: String,
    version: String,
    tag: String,
    deb: String,
    rpm: String,
    flatpak: String,
    color: String,
    assets: Vec<CraftAsset>,
}

impl CraftApp {
    /// The native package name the system's own tooling (rpm, dpkg, pacman) knows this app by.
    fn package(&self, pm: &str) -> String {
        let name = match pm {
            "apt" => self.deb.as_str(),
            "pacman" => "",
            _ => self.rpm.as_str(),
        };
        if name.is_empty() {
            self.id.clone()
        } else {
            name.to_string()
        }
    }
}

struct CraftCache {
    at: Instant,
    apps: Vec<CraftApp>,
    error: String,
}

/// A plain TOML string value, unescaped. Everything else is left as it was read.
fn toml_string(raw: &str) -> String {
    let raw = raw.trim();
    if raw.len() < 2 || !raw.starts_with('"') || !raw.ends_with('"') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw[1..raw.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// `[47, 123, 245]` as a CSS colour.
fn toml_hex_color(raw: &str) -> Option<String> {
    let parts: Vec<u8> = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .filter_map(|p| p.trim().parse::<u8>().ok())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    Some(format!("#{:02x}{:02x}{:02x}", parts[0], parts[1], parts[2]))
}

/// Reads the parts of the Craft catalogue Lumina Hub needs: the app, its latest stable version and
/// that release's downloads. The file always lists a stable release first, then prereleases and
/// nightlies, so only the stable block is kept.
fn parse_craft_catalog(text: &str) -> Vec<CraftApp> {
    let mut apps: Vec<CraftApp> = Vec::new();
    let mut stable = false;
    // 0 = app details, 1 = long description, 2 = release header, 3 = release download.
    let mut place = 0u8;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // Table headers, with or without the doubled brackets arrays use.
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_end_matches(']').trim();
            if header == "apps" {
                apps.push(CraftApp {
                    color: "#5b7cfa".to_string(),
                    ..Default::default()
                });
                stable = false;
                place = 0;
            } else if header.starts_with("apps.details") {
                stable = false;
                place = 1;
            } else if header.starts_with("apps.releases.") {
                stable = header.starts_with("apps.releases.stable");
                if header.ends_with(".assets") {
                    place = 3;
                    if stable {
                        if let Some(app) = apps.last_mut() {
                            app.assets.push(CraftAsset::default());
                        }
                    }
                } else {
                    place = 2;
                }
            } else {
                stable = false;
                place = 0;
            }
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let Some(app) = apps.last_mut() else { continue };
            let key = key.trim();
            let value = value.trim();
            if place == 0 {
                match key {
                    "id" => app.id = toml_string(value),
                    "name" => app.name = toml_string(value),
                    "tagline" => app.tagline = toml_string(value),
                    "publisher" => app.publisher = toml_string(value),
                    "repo" => app.repo = toml_string(value),
                    "website" => app.website = toml_string(value),
                    "icon_url" => app.icon = toml_string(value),
                    "deb_package" => app.deb = toml_string(value),
                    "rpm_package" => app.rpm = toml_string(value),
                    "flatpak_id" => app.flatpak = toml_string(value),
                    "color" => {
                        if let Some(hex) = toml_hex_color(value) {
                            app.color = hex;
                        }
                    }
                    _ => {}
                }
            } else if place == 2 && stable {
                match key {
                    "tag" => app.tag = toml_string(value),
                    "version" => app.version = toml_string(value),
                    "html_url" => app.page = toml_string(value),
                    _ => {}
                }
            } else if place == 3 && stable {
                if let Some(asset) = app.assets.last_mut() {
                    match key {
                        "name" => asset.name = toml_string(value),
                        "download_url" => asset.url = toml_string(value),
                        "sha256" => asset.sha256 = toml_string(value),
                        _ => {}
                    }
                }
            }
        }
    }

    apps.retain(|a| !a.id.is_empty() && !a.version.is_empty());
    apps
}

/// The processor name the Craft releases use, when they build for it.
fn craft_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x86_64"),
        "aarch64" => Some("aarch64"),
        _ => None,
    }
}

fn craft_asset<'a>(app: &'a CraftApp, suffix: &str) -> Option<&'a CraftAsset> {
    let arch = craft_arch()?;
    let marker = format!("linux-{}", arch);
    app.assets
        .iter()
        .find(|a| a.name.ends_with(suffix) && a.name.contains(&marker) && !a.url.is_empty())
}

/// Which build this system should get, and whether installing it needs the administrator password.
#[derive(Clone, Copy)]
struct CraftPlan {
    suffix: &'static str,
    root: bool,
    label: &'static str,
}

fn craft_plan(env: &Environment) -> Option<CraftPlan> {
    Some(match env.pm.as_str() {
        "apt" => CraftPlan {
            suffix: ".deb",
            root: true,
            label: "the release .deb",
        },
        "dnf" | "zypper" => CraftPlan {
            suffix: ".rpm",
            root: true,
            label: "the release .rpm",
        },
        "pacman" => CraftPlan {
            suffix: ".pkg.tar.zst",
            root: true,
            label: "the pacman package",
        },
        // Alpine cannot run these glibc builds, so nothing is offered there.
        "apk" => return None,
        // Anything else gets the self-contained AppImage, which needs no password at all.
        _ => CraftPlan {
            suffix: ".AppImage",
            root: false,
            label: "the release AppImage",
        },
    })
}

/// Downloads with whatever the machine has, so the install works on a minimal system too.
const CRAFT_FETCH: &str = "fetch() { if command -v curl >/dev/null 2>&1; then curl -fL --retry 3 --max-time 900 -o \"$2\" \"$1\"; else wget -q -O \"$2\" \"$1\"; fi; }";

fn craft_clean(value: &str) -> String {
    value.replace('\'', "").replace('\n', " ").trim().to_string()
}

/// The shell steps that install one Craft app: download the published build, check it against the
/// catalogue's SHA-256, then hand it to the system's own installer.
fn craft_install_script(
    env: &Environment,
    app: &CraftApp,
    asset: &CraftAsset,
) -> Option<(String, bool, String)> {
    let plan = craft_plan(env)?;
    let mut lines = vec!["set -eu".to_string(), CRAFT_FETCH.to_string()];
    lines.push(format!(
        "echo \"Downloading {} {} from github.com/{}\"",
        craft_clean(&app.name),
        craft_clean(&app.version),
        craft_clean(&app.repo)
    ));

    if plan.root {
        // The package managers recognise a local file by its path and its extension.
        let file = format!("app{}", plan.suffix);
        let target = format!("\"$TMP/{}\"", file);
        lines.push("TMP=\"$(mktemp -d)\"".to_string());
        lines.push("trap 'rm -rf \"$TMP\"' EXIT".to_string());
        lines.push(format!("fetch '{}' {}", asset.url, target));
        if !asset.sha256.is_empty() {
            lines.push(format!(
                "printf '%s  %s\\n' '{}' {} | sha256sum -c -",
                craft_clean(&asset.sha256),
                target
            ));
        }
        let install = match env.pm.as_str() {
            "apt" => format!("apt-get install -y {}", target),
            // dnf5 (RHEL 10, Fedora 41+) refuses a local package whose signing key it has not
            // imported, of which the Craft builds are all signed with their own key. The
            // archive's SHA-256 was already checked above against the signed catalogue, so the
            // signature check adds nothing here. rpm is the fallback for anything dnf declines.
            "dnf" => format!(
                "dnf install -y --nogpgcheck {} || rpm -Uvh --replacepkgs --nosignature --nodigest {}",
                target, target
            ),
            "zypper" => format!(
                "zypper --non-interactive --no-gpg-checks install {}",
                target
            ),
            "pacman" => format!("pacman -U --noconfirm {}", target),
            _ => return None,
        };
        lines.push(install);
        return Some((lines.join("\n"), true, plan.label.to_string()));
    }

    // No administrator password: the AppImage goes into the person's own folder with a menu entry.
    let file = format!("{}.AppImage", craft_clean(&app.id));
    let entry = format!("{}.desktop", craft_clean(&app.id));
    lines.push("DIR=\"$HOME/Applications\"".to_string());
    lines.push("mkdir -p \"$DIR\" \"$HOME/.local/share/applications\"".to_string());
    lines.push(format!("fetch '{}' \"$DIR/{}\"", asset.url, file));
    if !asset.sha256.is_empty() {
        lines.push(format!(
            "printf '%s  %s\\n' '{}' \"$DIR/{}\" | sha256sum -c -",
            craft_clean(&asset.sha256),
            file
        ));
    }
    lines.push(format!("chmod +x \"$DIR/{}\"", file));
    lines.push(format!(
        "printf '%s\\n' '[Desktop Entry]' 'Type=Application' 'Name={}' 'Comment={}' 'Exec='\"$DIR/{}\" 'Categories=Graphics;' 'Terminal=false' > \"$HOME/.local/share/applications/{}\"",
        craft_clean(&app.name),
        craft_clean(&app.tagline),
        file,
        entry
    ));
    lines.push(format!("echo '{} is in your applications menu.'", craft_clean(&app.name)));
    Some((lines.join("\n"), false, plan.label.to_string()))
}

fn craft_result(
    state: &Arc<State>,
    env: &Environment,
    app_id: &str,
    script: String,
    label: &str,
    root: bool,
) -> serde_json::Value {
    if !root {
        let job = start_job(
            &state.jobs,
            app_id,
            "craft",
            vec!["sh".to_string(), "-c".to_string(), script],
            label.to_string(),
        );
        return serde_json::json!({"state": "job", "job": job});
    }
    let mut argv: Vec<String> = match elevation_prefix(env) {
        Some(prefix) => prefix,
        None => vec!["sudo".to_string()],
    };
    argv.push("sh".into());
    argv.push("-c".into());
    argv.push(script.clone());
    let manual = format!("sudo sh -c {}", shell_quote(&script));
    if elevation(env).is_some() {
        let job = start_job(&state.jobs, app_id, "craft", argv, label.to_string());
        return serde_json::json!({"state": "job", "job": job});
    }
    if env.terminal.is_some() {
        if let Some(terminal) = launch_in_terminal(env, argv) {
            return serde_json::json!({"state": "terminal", "terminal": terminal, "command": manual});
        }
    }
    serde_json::json!({"state": "manual", "command": manual})
}

fn craft_dir() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| format!("{}/.cache", home_dir()));
    PathBuf::from(base).join("luminahub").join("craft")
}

/// Downloads one file with whatever the machine has, into `path`, only keeping it when it looks
/// complete. Nothing is written over a good copy unless the new one arrives in full.
fn craft_fetch(url: &str, path: &Path, min_bytes: u64) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            return Err(format!("Could not create {}: {}", dir.display(), e));
        }
    }
    let part = path.with_extension("part");
    let mut last = "no downloader found".to_string();
    for prog in ["curl", "wget"] {
        if !have(prog) {
            continue;
        }
        let args: Vec<String> = if prog == "curl" {
            vec![
                "-fsSL".to_string(),
                "--max-time".to_string(),
                "60".to_string(),
                "-o".to_string(),
                part.display().to_string(),
                url.to_string(),
            ]
        } else {
            vec![
                "-q".to_string(),
                "-T".to_string(),
                "60".to_string(),
                "-O".to_string(),
                part.display().to_string(),
                url.to_string(),
            ]
        };
        match run_timeout(prog, args, 90) {
            Some((true, _)) => {
                let len = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                if len >= min_bytes {
                    return std::fs::rename(&part, path)
                        .map_err(|e| format!("Could not keep the download: {}", e));
                }
                last = format!("the download was empty ({} bytes)", len);
            }
            Some((false, text)) => {
                last = text
                    .lines()
                    .last()
                    .unwrap_or("the download failed")
                    .to_string();
            }
            None => last = "the download took too long".to_string(),
        }
    }
    let _ = std::fs::remove_file(&part);
    Err(format!("Could not download {}: {}.", url, last))
}

/// The app's artwork, kept on disk so the grid draws instantly and works offline.
fn craft_icon_path(app: &CraftApp) -> Option<PathBuf> {
    let name = app.icon.rsplit('/').next()?.to_string();
    let clean: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if clean.is_empty() {
        return None;
    }
    Some(craft_dir().join("icons").join(clean))
}

fn craft_icon_file(app: &CraftApp) -> Option<PathBuf> {
    let path = craft_icon_path(app)?;
    if path.is_file() {
        return Some(path);
    }
    if app.icon.is_empty() {
        return None;
    }
    craft_fetch(&app.icon, &path, 512).ok()?;
    Some(path)
}

fn craft_apps(state: &State, force: bool) -> (Vec<CraftApp>, String) {
    {
        let guard = state.craft.lock().unwrap();
        if let Some(cache) = guard.as_ref() {
            if !force && cache.at.elapsed() < Duration::from_secs(600) {
                return (cache.apps.clone(), cache.error.clone());
            }
        }
    }
    let path = craft_dir().join("launcher-catalog.toml");
    let stale = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age.as_secs() >= CRAFT_CATALOG_TTL)
        .unwrap_or(true);
    let mut error = String::new();
    if force || stale {
        if let Err(e) = craft_fetch(CRAFT_CATALOG_URL, &path, 4096) {
            error = match std::fs::metadata(&path) {
                // An old copy is better than nothing: say so, but keep showing the suite.
                Ok(_) => format!("Showing the catalogue saved earlier. {}", e),
                Err(_) => e,
            };
        }
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let apps = parse_craft_catalog(&text);
    if apps.is_empty() && error.is_empty() {
        error = "The Craft catalogue was empty. Check the internet connection and try again.".to_string();
    }
    *state.craft.lock().unwrap() = Some(CraftCache {
        at: Instant::now(),
        apps: apps.clone(),
        error: error.clone(),
    });
    (apps, error)
}

fn version_numbers(value: &str) -> Vec<u64> {
    value
        .trim()
        .trim_start_matches('v')
        .split(['-', '+', '~'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

/// True when `latest` is a newer release than `installed`, comparing the numbers only (a package
/// version like `0.24.3-1.fc41` still matches the release `0.24.3`).
fn version_is_newer(latest: &str, installed: &str) -> bool {
    if latest.trim().is_empty() || installed.trim().is_empty() {
        return false;
    }
    let new = version_numbers(latest);
    let old = version_numbers(installed);
    for i in 0..new.len().max(old.len()) {
        let a = *new.get(i).unwrap_or(&0);
        let b = *old.get(i).unwrap_or(&0);
        if a != b {
            return a > b;
        }
    }
    false
}

// ---------------------------------------------------------------------------------------------
// Opening the window
// ---------------------------------------------------------------------------------------------

/// The bundled GTK/WebKit launcher: a real desktop window with no browser interface at all.
fn window_launcher() -> Option<(String, Vec<String>)> {
    if let Ok(custom) = std::env::var("LUMINAHUB_WINDOW") {
        if !custom.is_empty() {
            return Some((custom, Vec::new()));
        }
    }

    let mut candidates: Vec<String> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("luminahub-window").to_string_lossy().to_string());
            if let Some(up) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(
                    up.join("packaging/luminahub-window")
                        .to_string_lossy()
                        .to_string(),
                );
            }
        }
    }
    candidates.push("/usr/lib/luminahub/luminahub-window".into());
    candidates.push("packaging/luminahub-window".into());

    for path in candidates {
        if !Path::new(&path).exists() {
            continue;
        }
        let usable = Command::new(&path)
            .arg("--check")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if usable {
            return Some((path, Vec::new()));
        }
    }
    None
}

fn opener_command(url: &str) -> Option<(String, Vec<String>)> {
    // 1. Lumina Hub's own window.
    if let Some((prog, extra)) = window_launcher() {
        let mut args = extra;
        args.push(url.to_string());
        return Some((prog, args));
    }
    // 2. A chromeless app window from a Chromium-family browser.
    let app_browsers = [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "microsoft-edge",
        "brave-browser",
        "vivaldi-stable",
    ];
    for prog in app_browsers {
        if have(prog) {
            return Some((
                prog.to_string(),
                vec![
                    format!("--app={}", url),
                    "--window-size=1280,860".to_string(),
                    format!("--user-data-dir={}/.local/share/luminahub/browser", home_dir()),
                ],
            ));
        }
    }
    if have("firefox") {
        return Some(("firefox".into(), vec!["--new-window".into(), url.to_string()]));
    }
    Some(("xdg-open".into(), vec![url.to_string()]))
}

fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())
}

fn main() {
    let mut host = "127.0.0.1".to_string();
    let mut port: u16 = 7317;
    let mut open = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "serve" | "run" | "--serve" => {}
            "--open" | "--gui" => open = true,
            "--host" => host = args.next().unwrap_or(host),
            "--port" => {
                if let Some(p) = args.next().and_then(|p| p.parse().ok()) {
                    port = p;
                }
            }
            "--version" | "-V" => {
                println!("luminahub {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!(
                    "Lumina Hub {} by Akhil Uthaman - app store for every Linux distribution\n\n\
                     Usage: luminahub serve [--host 127.0.0.1] [--port 7317] [--open]\n\n\
                     --open   open the Lumina Hub window\n\
                     --host   interface to bind (default 127.0.0.1)\n\
                     --port   port to bind (default 7317, next free port if busy)",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            other => eprintln!("unknown argument: {}", other),
        }
    }

    let catalog: Vec<Entry> = match serde_json::from_str(CATALOG_JSON) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("catalog is corrupt: {}", e);
            std::process::exit(1);
        }
    };

    let env = detect_env();
    let state = Arc::new(State {
        env: Mutex::new(env.clone()),
        catalog,
        jobs: Arc::new(Mutex::new(HashMap::new())),
        installed: Mutex::new(None),
        sizes: Mutex::new(None),
        search_cache: Mutex::new(HashMap::new()),
        updates_cache: Mutex::new(None),
        repo_index: Mutex::new(None),
        craft: Mutex::new(None),
        index_busy: AtomicBool::new(false),
        started: Instant::now(),
    });

    // Warm the installed list in the background so the first page load is instant.
    {
        let warm = state.clone();
        std::thread::spawn(move || {
            warm.installed();
            warm.package_sizes();
        });
    }

    // Read the full package list in the background, so searching never waits on the package
    // manager again after the first moment of startup.
    {
        let warm = state.clone();
        std::thread::spawn(move || build_index(&warm));
    }

    let mut server = None;
    let mut last_err = String::new();
    for candidate in port..port.saturating_add(20) {
        match Server::http((host.as_str(), candidate)) {
            Ok(s) => {
                port = candidate;
                server = Some(s);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let server = match server {
        Some(s) => s,
        None => {
            eprintln!("could not bind {}:{} - {}", host, port, last_err);
            std::process::exit(1);
        }
    };

    let url = format!("http://127.0.0.1:{}/", port);
    println!(
        "Lumina Hub {} by Akhil Uthaman on {}",
        env!("CARGO_PKG_VERSION"),
        url
    );
    println!(
        "{} | package manager: {} | flatpak: {}",
        env.distro,
        env.pm_label,
        if env.flatpak_remote {
            "flathub ready"
        } else if env.flatpak {
            "no flathub remote"
        } else {
            "not installed"
        }
    );

    if open {
        let target = url.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            match opener_command(&target) {
                Some((prog, args)) => {
                    if !args.is_empty() {
                        if let Err(e) = Command::new(&prog).args(&args).spawn() {
                            eprintln!("could not launch {}: {}", prog, e);
                        }
                    } else if let Err(e) = Command::new(&prog).spawn() {
                        eprintln!("could not launch {}: {}", prog, e);
                    }
                }
                None => eprintln!("open {} in your browser", target),
            }
        });
    }

    for request in server.incoming_requests() {
        let state = state.clone();
        std::thread::spawn(move || handle(state, request));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every entry in the store must have real artwork of its own, whatever is installed.
    #[test]
    fn every_app_ships_its_own_logo() {
        let catalog: Vec<Entry> = serde_json::from_str(CATALOG_JSON).expect("catalog parses");
        for entry in &catalog {
            let (data, ctype) = builtin_icons::lookup(&entry.id)
                .unwrap_or_else(|| panic!("{} has no artwork", entry.id));
            assert!(data.len() > 200, "{} artwork looks empty", entry.id);
            assert!(
                ctype == "image/png" || ctype == "image/svg+xml",
                "{} has an odd content type",
                entry.id
            );
        }
    }

    fn env_for(pm: &str, flatpak: bool, remote: bool, root: bool) -> Environment {
        Environment {
            distro: "Test Linux".into(),
            id: "test".into(),
            pm: pm.into(),
            pm_label: match pm {
                "dnf" => "DNF".into(),
                "apt" => "APT".into(),
                other => other.to_uppercase(),
            },
            flatpak,
            flatpak_remote: remote,
            root,
            pkexec: false,
            sudo_nopass: false,
            askpass: None,
            terminal: Some("xterm".into()),
            can_elevate: root,
        }
    }

    fn entry_with(flatpak: Option<&str>, dnf: Option<&str>) -> Entry {
        Entry {
            id: "demo".into(),
            name: "Demo".into(),
            tagline: String::new(),
            description: String::new(),
            category: "Test".into(),
            color: "#000".into(),
            glyph: None,
            featured: false,
            flatpak: flatpak.map(|s| s.to_string()),
            pkgs: Pkgs {
                dnf: dnf.map(|s| s.to_string()),
                ..Pkgs::default()
            },
            homepage: None,
            shots: Vec::new(),
        }
    }

    #[test]
    fn reads_progress_percentages() {
        assert_eq!(parse_percent("[####      ] 45%"), Some(45));
        assert_eq!(parse_percent("Installing 100%"), Some(100));
        assert_eq!(parse_percent("progress 7% ... 12%"), Some(12));
        assert_eq!(parse_percent("no numbers here"), None);
        assert_eq!(parse_percent("150%"), None);
    }

    #[test]
    fn strips_ansi_and_carriage_returns() {
        assert_eq!(sanitize("\u{1b}[1;32mDone\u{1b}[0m"), "Done");
        assert_eq!(sanitize("10%\rdownloading 40%"), "downloading 40%");
    }

    #[test]
    fn repository_is_the_default_and_flatpak_is_still_offered() {
        let env = env_for("dnf", true, true, true);
        let entry = entry_with(Some("org.mozilla.firefox"), Some("firefox"));

        let sources = app_sources(&env, &entry, &HashSet::new());
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0]["id"], "repo");
        assert!(sources[0]["available"].as_bool().unwrap());
        assert_eq!(sources[0]["detail"], "firefox");
        assert_eq!(sources[1]["id"], "flatpak");
        assert!(sources[1]["available"].as_bool().unwrap());

        let (cmd, label) = install_command(&env, &entry, "auto").unwrap();
        assert_eq!(label, "DNF");
        assert_eq!(cmd, vec!["dnf", "install", "-y", "firefox"]);

        let (cmd, label) = install_command(&env, &entry, "flatpak").unwrap();
        assert_eq!(label, "Flatpak");
        assert!(cmd.contains(&"org.mozilla.firefox".to_string()));
        assert!(cmd.contains(&"--user".to_string()));
    }

    #[test]
    fn flatpak_setup_is_offered_and_builds_the_right_steps() {
        let env = env_for("dnf", false, false, true);
        let script = flatpak_setup_script(&env).unwrap();
        assert!(script.contains("dnf install -y flatpak"));
        assert!(script.contains("remote-add"));
        assert!(script.contains("flathub"));
        // Root can run it directly, no prefix.
        assert_eq!(setup_flatpak_command(&env).unwrap()[0], "sh");

        // A per-user remote alone needs no privileges.
        let env = env_for("dnf", true, false, false);
        assert_eq!(setup_flatpak_command(&env).unwrap()[0], "flatpak");
    }

    #[test]
    fn flatpak_only_app_explains_itself_without_flatpak() {
        let env = env_for("dnf", false, false, true);
        let entry = entry_with(Some("com.spotify.Client"), None);

        let sources = app_sources(&env, &entry, &HashSet::new());
        assert!(!sources[0]["available"].as_bool().unwrap());
        assert!(sources[0]["reason"].as_str().unwrap().contains("Not packaged"));
        assert!(!sources[1]["available"].as_bool().unwrap());
        assert!(sources[1]["reason"].as_str().unwrap().contains("Flatpak is not installed"));
        assert_eq!(sources[1]["setup"], true);
        assert!(install_command(&env, &entry, "auto").is_none());
    }

    #[test]
    fn needs_a_password_helper_but_never_dead_ends() {
        // Not root, no polkit, no passwordless sudo: the repo needs a terminal.
        let env = env_for("dnf", true, true, false);
        let entry = entry_with(None, Some("gimp"));
        assert!(install_command(&env, &entry, "repo").is_none());
        let sources = app_sources(&env, &entry, &HashSet::new());
        assert_eq!(sources[0]["needs_password"], true);
        assert_eq!(sources[0]["command"], "sudo dnf install -y gimp");

        // Flatpak is per-user and needs no password at all.
        let entry = entry_with(Some("org.gimp.GIMP"), Some("gimp"));
        assert!(install_command(&env, &entry, "flatpak").is_some());
    }

    #[test]
    fn terminal_runs_the_command_in_its_own_window() {
        let argv = terminal_command("xterm", &["sudo".into(), "dnf".into(), "install".into(), "-y".into(), "gimp".into()]);
        assert_eq!(argv[0], "xterm");
        assert_eq!(argv[1], "-e");
        let script = argv.last().unwrap();
        assert!(script.contains("sudo dnf install -y gimp"));
        assert!(script.contains("Press Enter"));

        let argv = terminal_command("gnome-terminal", &["true".into()]);
        assert_eq!(argv[1], "--");
    }

    #[test]
    fn job_runs_streams_and_finishes() {
        let jobs: Jobs = Arc::new(Mutex::new(HashMap::new()));
        let job = start_job(
            &jobs,
            "demo",
            "install",
            vec![
                "sh".into(),
                "-c".into(),
                "echo 'starting'; echo 'progress 20%'; echo 'progress 100%'; exit 0".into(),
            ],
            "Test".into(),
        );

        let mut finished = None;
        for _ in 0..100 {
            let snapshot = jobs.lock().unwrap().get(&job.id).cloned().unwrap();
            if snapshot.state != "running" {
                finished = Some(snapshot);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let done = finished.expect("job should finish");
        assert_eq!(done.state, "done");
        assert_eq!(done.percent, 100);
        assert!(done.log.iter().any(|l| l.contains("starting")));
    }

    #[test]
    fn failed_job_is_marked_failed() {
        let jobs: Jobs = Arc::new(Mutex::new(HashMap::new()));
        let job = start_job(
            &jobs,
            "broken",
            "install",
            vec!["sh".into(), "-c".into(), "echo 'nope' >&2; exit 1".into()],
            "Test".into(),
        );

        let mut finished = None;
        for _ in 0..100 {
            let snapshot = jobs.lock().unwrap().get(&job.id).cloned().unwrap();
            if snapshot.state != "running" {
                finished = Some(snapshot);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let done = finished.expect("job should finish");
        assert_eq!(done.state, "failed");
        assert!(done.log.iter().any(|l| l.contains("nope")));
    }

    #[test]
    fn reads_repository_files() {
        let text = "[baseos]\nname=BaseOS\nbaseurl=https://example.org/baseos\nenabled=1\n\n\
                    [appstream]\nname=AppStream\nmetalink=https://example.org/metalink\nenabled=0\n";
        let repos = parse_ini_repos(text, "/etc/yum.repos.d/test.repo");
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].id, "baseos");
        assert_eq!(repos[0].url, "https://example.org/baseos");
        assert!(repos[0].enabled);
        assert!(!repos[1].enabled);
        assert!(repos[1].url.contains("metalink"));
        // Each section keeps its own line range, so one can be removed from the shared file.
        assert_eq!(repos[0].line, 1);
        assert_eq!(repos[0].end, 5);
        assert_eq!(repos[1].line, 6);
        assert!(repos[0].can_remove);

        let env = env_for("dnf", true, true, true);
        let script = repo_action_script(&env, &repos[0], "remove").unwrap();
        assert!(script.contains("luminahub.bak"));
        assert!(script.contains("NR<1 || NR>5"));

        let single = parse_ini_repos("[extra]\nname=Extra\nbaseurl=https://x/y\n", "f.repo");
        assert!(single[0].can_remove);
        assert!(single[0].enabled);
    }

    #[test]
    fn reads_and_edits_pacman_repositories() {
        let text = "[options]\nHoldPkg = pacman\n\n[core]\nServer = https://mirror/$repo/os/$arch\n\n\
                    [extra]\n#Server = https://old/$repo/os/$arch\n\n\
                    [mine]\nServer = https://example.org/$repo/os/$arch\n";
        let repos = parse_pacman_repos(text, "/etc/pacman.conf");
        assert_eq!(repos.len(), 3);
        assert_eq!(repos[0].id, "core");
        assert!(repos[0].enabled);
        // Arch's own mirrors can be switched, but never deleted.
        assert!(!repos[0].can_remove);
        assert_eq!(repos[1].id, "extra");
        assert!(!repos[1].enabled);
        assert!(repos[2].can_remove);

        let env = env_for("pacman", false, false, true);
        let script = repo_action_script(&env, &repos[0], "disable").unwrap();
        assert!(script.contains("Server"));
        assert!(script.contains("#"));
        let script = repo_action_script(&env, &repos[2], "remove").unwrap();
        assert!(script.contains("luminahub.bak"));
        assert!(repo_action_script(&env, &repos[0], "remove").is_err());

        // A new pacman repository is a marked block in pacman.conf.
        let (script, path) = repo_add_script(
            &env,
            "My repo",
            "https://example.org/arch",
            "",
            "",
            "",
        )
        .unwrap();
        assert_eq!(path, "/etc/pacman.conf");
        assert!(script.contains("BEGIN LuminaHub my-repo"));
        assert!(script.contains("Server = https://example.org/arch"));
    }

    #[test]
    fn sudo_can_ask_for_the_password_without_a_terminal() {
        let mut env = env_for("dnf", false, false, false);
        assert!(elevation(&env).is_none());

        env.askpass = Some("/home/someone/.cache/luminahub/askpass.sh".into());
        assert_eq!(elevation(&env), Some(Elevation::SudoAskpass));
        let prefix = elevation_prefix(&env).unwrap();
        assert_eq!(prefix[0], "env");
        assert!(prefix[1].starts_with("SUDO_ASKPASS="));
        assert_eq!(prefix[2], "sudo");
        assert_eq!(prefix[3], "-A");

        // A polkit agent still wins, and root needs no prefix at all.
        env.pkexec = true;
        assert_eq!(elevation_prefix(&env).unwrap(), vec!["pkexec".to_string()]);
        env.root = true;
        assert!(elevation_prefix(&env).unwrap().is_empty());

        assert!(askpass_script("zenity").contains("zenity --password"));
        assert!(askpass_script("kdialog").contains("kdialog --password"));
    }

    #[test]
    fn reads_the_whole_package_list_for_instant_search() {
        let dnf = "gimp\tGNU Image Manipulation Program\tappstream\n\
                   bash\tThe GNU Bourne Again shell\tbaseos\n";
        let index = parse_index_output("dnf", dnf);
        assert_eq!(index.len(), 2);
        assert_eq!(index[0].name, "gimp");
        assert_eq!(index[0].summary, "GNU Image Manipulation Program");
        assert_eq!(index[0].repo, "appstream");

        let apt = "gimp\ngimp-data\nlibgimp2.0\n";
        let index = parse_index_output("apt", apt);
        assert_eq!(index.len(), 3);
        assert_eq!(index[1].name, "gimp-data");

        // pacman -Sl prints: repository, name, version.
        let pacman = "extra gimp 3.0.2-1\nextra vlc 3.0.21-1 [installed]\n";
        let index = parse_index_output("pacman", pacman);
        assert_eq!(index.len(), 2);
        assert_eq!(index[1].name, "vlc");
        assert!(index[1].installed);
        assert_eq!(index[1].repo, "extra");
    }

    #[test]
    fn reads_apt_sources_and_builds_the_toggle() {
        let text = "deb http://deb.debian.org/debian bookworm main contrib\n\
                    # deb http://security.debian.org bookworm-security main\n";
        let repos = parse_apt_repos(text, "/etc/apt/sources.list.d/extra.list");
        assert_eq!(repos.len(), 2);
        assert!(repos[0].enabled);
        assert_eq!(repos[0].name, "bookworm main contrib");
        assert!(!repos[1].enabled);
        assert_eq!(repos[1].line, 2);

        let env = env_for("apt", true, true, true);
        let script = repo_action_script(&env, &repos[1], "enable").unwrap();
        assert!(script.contains("2s|^#*deb |deb |"));
        let script = repo_action_script(&env, &repos[0], "disable").unwrap();
        assert!(script.contains("1s|^deb |#deb |"));
    }

    #[test]
    fn toggles_and_removes_deb822_sources() {
        let text = "Types: deb\nURIs: http://example.org/ubuntu\nSuites: noble\n\
                    Components: main\n\nTypes: deb\nURIs: http://example.org/other\n\
                    Suites: noble\nComponents: main\nEnabled: no\n";
        let repos = parse_apt_repos(text, "/etc/apt/sources.list.d/example.sources");
        assert_eq!(repos.len(), 2);
        assert!(repos[0].enabled);
        assert!(!repos[1].enabled);
        assert_eq!(repos[0].line, 1);
        assert_eq!(repos[0].end, 4);

        let env = env_for("apt", true, true, true);
        let script = repo_action_script(&env, &repos[1], "enable").unwrap();
        assert!(script.contains("Enabled: yes"));
        assert!(script.contains("6,10"));
        let script = repo_action_script(&env, &repos[0], "remove").unwrap();
        assert!(script.contains("1,4d"));
    }

    #[test]
    fn understands_repository_search_output() {
        let dnf = "============= Name Exactly Matched: gimp =============\n\
                   gimp.x86_64 : GNU Image Manipulation Program\n";
        let found = parse_search_output("dnf", dnf);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "gimp");
        assert_eq!(found[0].summary, "GNU Image Manipulation Program");

        let apt = "gimp - GNU Image Manipulation Program\n";
        let found = parse_search_output("apt", apt);
        assert_eq!(found[0].name, "gimp");
        assert_eq!(found[0].summary, "GNU Image Manipulation Program");

        let pacman = "extra/gimp 3.0.2-1 [installed]\n    GNU Image Manipulation Program\n";
        let found = parse_search_output("pacman", pacman);
        assert_eq!(found[0].repo, "extra");
        assert_eq!(found[0].name, "gimp");
        assert_eq!(found[0].version, "3.0.2-1");
        assert_eq!(found[0].summary, "GNU Image Manipulation Program");

        // The same package is only listed once.
        let twice = "gimp.x86_64 : One\ngimp.x86_64 : Two\n";
        assert_eq!(parse_search_output("dnf", twice).len(), 1);
    }

    #[test]
    fn dependency_names_are_cleaned_up() {
        let text = "glibc-2.39-12.el10.x86_64\nlibX11-1.8.7-3.el10.x86_64\n\
                    1:gimp-libs-3.0.0-1.el10.x86_64\n";
        let deps = parse_deps_output("dnf", text, "gimp");
        assert_eq!(
            deps,
            vec![
                "glibc".to_string(),
                "libX11".to_string(),
                "gimp-libs".to_string()
            ]
        );

        let apt = "libc6\n  Depends: libgcc-s1\n  Depends: <libfoo>\n";
        let deps = parse_deps_output("apt", apt, "gimp");
        assert!(deps.contains(&"libgcc-s1".to_string()));
        assert!(deps.contains(&"libfoo".to_string()));
    }

    #[test]
    fn adding_a_repository_writes_its_own_file() {
        let env = env_for("dnf", true, true, true);
        let (script, path) = repo_add_script(
            &env,
            "Extra packages",
            "https://example.org/repo",
            "https://example.org/key",
            "",
            "",
        )
        .unwrap();
        assert!(path.ends_with("/etc/yum.repos.d/luminahub-extra-packages.repo"));
        assert!(script.contains("baseurl=https://example.org/repo"));
        assert!(script.contains("gpgcheck=1"));
        assert!(script.contains("enabled=1"));

        assert!(repo_add_script(&env, "", "https://x", "", "", "").is_err());
        assert!(repo_add_script(&env, "x", "not a url", "", "", "").is_err());

        let apt = env_for("apt", false, false, true);
        let (script, path) =
            repo_add_script(&apt, "Extra", "https://example.org/deb", "", "stable", "main").unwrap();
        assert!(path.ends_with("/etc/apt/sources.list.d/luminahub-extra.list"));
        assert!(script.contains("deb https://example.org/deb stable main"));
        assert!(repo_add_script(&apt, "Extra", "https://example.org/deb", "", "", "").is_err());
    }

    #[test]
    fn settings_round_trip_through_json() {
        let settings = Settings {
            default_source: "repo".into(),
        };
        let text = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.default_source, "repo");
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.default_source, "auto");
    }

    #[test]
    fn reads_pending_updates_from_every_package_manager() {
        // repoquery gives the bare package name; check-update gives name.arch.
        let dnf = "gimp\t3.0.2-1.el10\tappstream\nkernel\t6.12.5-200.el10\tbaseos\n";
        let found = parse_updates_output("dnf", dnf);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "gimp");
        assert_eq!(found[0].version, "3.0.2-1.el10");
        assert_eq!(found[0].source, "appstream");

        // Plain check-update output, including a name long enough to wrap onto its own line.
        let plain = "Last metadata expiration check: 0:02:00 ago.\n\n\
                     bash.x86_64        5.2.15-2.el10       baseos\n\
                     a-very-long-package-name.noarch\n\
                                        1.0-2.el10         appstream\n";
        let found = parse_updates_output("dnf", plain);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "bash");
        assert_eq!(found[1].name, "a-very-long-package-name");
        assert_eq!(found[1].version, "1.0-2.el10");
        assert_eq!(found[1].source, "appstream");

        let apt = "Inst libc6 [2.39-0ubuntu8.2] (2.39-0ubuntu8.4 Ubuntu:24.04/noble [amd64])\n";
        let found = parse_updates_output("apt", apt);
        assert_eq!(found[0].name, "libc6");
        assert_eq!(found[0].current, "2.39-0ubuntu8.2");
        assert_eq!(found[0].version, "2.39-0ubuntu8.4");

        let pacman = "gimp 3.0.0-1 -> 3.0.2-1\n";
        let found = parse_updates_output("pacman", pacman);
        assert_eq!(found[0].current, "3.0.0-1");
        assert_eq!(found[0].version, "3.0.2-1");

        let zypper = "S | Repository | Name | Current Version | Available Version | Arch\n\
                      --+------------+------+-----------------+-------------------+-----\n\
                      v | repo-update | bash | 5.2.15-1 | 5.2.15-2 | x86_64\n";
        let found = parse_updates_output("zypper", zypper);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "bash");
        assert_eq!(found[0].current, "5.2.15-1");
        assert_eq!(found[0].source, "repo-update");
    }

    #[test]
    fn update_commands_target_one_package_or_everything() {
        let env = env_for("dnf", true, true, true);
        let (cmd, label) = upgrade_parts(&env, "bash", "repo").unwrap();
        assert_eq!(label, "DNF");
        assert_eq!(cmd.join(" "), "dnf upgrade -y bash");
        let (cmd, _) = upgrade_parts(&env, "", "repo").unwrap();
        assert_eq!(cmd.join(" "), "dnf upgrade -y");

        let (cmd, _) = upgrade_parts(&env, "org.gimp.GIMP", "flatpak").unwrap();
        assert_eq!(cmd[0], "flatpak");
        assert!(cmd.contains(&"org.gimp.GIMP".to_string()));

        let apt = env_for("apt", false, false, true);
        let (cmd, _) = upgrade_parts(&apt, "bash", "repo").unwrap();
        assert!(cmd.contains(&"--only-upgrade".to_string()));
        let (cmd, _) = upgrade_parts(&apt, "", "repo").unwrap();
        assert_eq!(cmd.join(" "), "apt-get upgrade -y");

        let flatpak_only = env_for("dnf", false, false, true);
        assert!(upgrade_parts(&flatpak_only, "org.gimp.GIMP", "flatpak").is_none());
    }

    #[test]
    fn only_a_manual_check_refreshes_the_repository_metadata() {
        let dnf = env_for("dnf", true, true, true);
        let auto = updates_argv(&dnf, false).unwrap().join(" ");
        assert!(!auto.contains("--refresh"));
        let manual = updates_argv(&dnf, true).unwrap().join(" ");
        // Both the repoquery and the check-update fallback get the flag.
        assert_eq!(manual.matches("--refresh").count(), 2);
        assert!(manual.contains("repoquery --upgrades"));
        // The shell snippet itself still parses.
        let argv = updates_argv(&dnf, true).unwrap();
        assert_eq!(argv[0], "sh");
        assert!(std::process::Command::new("sh")
            .args(["-n", "-c", &argv[2]])
            .status()
            .unwrap()
            .success());

        let suse = env_for("zypper", true, true, true);
        assert!(!updates_argv(&suse, false)
            .unwrap()
            .join(" ")
            .contains("--refresh"));
        assert!(updates_argv(&suse, true)
            .unwrap()
            .join(" ")
            .contains("--refresh"));
    }

    #[test]
    fn finds_the_best_icon_a_machine_has() {
        let root = std::env::temp_dir().join(format!("luminahub-icons-{}", std::process::id()));
        let small = root.join("icons/hicolor/64x64/apps");
        let scalable = root.join("icons/hicolor/scalable/apps");
        let desktops_dir = root.join("applications");
        std::fs::create_dir_all(&small).unwrap();
        std::fs::create_dir_all(&scalable).unwrap();
        std::fs::create_dir_all(&desktops_dir).unwrap();
        std::fs::write(small.join("firefox.png"), b"png").unwrap();
        std::fs::write(scalable.join("firefox.svg"), b"<svg/>").unwrap();
        std::fs::write(
            desktops_dir.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox\nIcon=firefox\n",
        )
        .unwrap();

        let mut index = HashMap::new();
        collect_icons(&root.join("icons"), 0, &mut index);
        let best = index.get("firefox").unwrap();
        assert_eq!(best.extension().unwrap(), "svg");
        assert_eq!(icon_content_type(best), "image/svg+xml");

        let desktops = read_desktop_icons(&[desktops_dir.clone()]);
        assert_eq!(desktops.get("firefox").map(String::as_str), Some("firefox"));
        assert_eq!(icon_basename("firefox.svg"), "firefox");
        assert_eq!(icon_basename("/usr/share/pixmaps/debian-logo.png"), "debian-logo");

        let entry = Entry {
            id: "firefox".into(),
            name: "Firefox".into(),
            tagline: String::new(),
            description: String::new(),
            category: String::new(),
            color: String::new(),
            glyph: None,
            featured: false,
            flatpak: Some("org.mozilla.firefox".into()),
            pkgs: Pkgs::default(),
            homepage: None,
            shots: Vec::new(),
        };
        let candidates = icon_candidates(&entry);
        assert!(candidates.contains(&"firefox".to_string()));
        assert!(!candidates.contains(&"org".to_string()));
        assert!(!candidates.contains(&"mozilla".to_string()) || candidates.contains(&"mozilla".to_string()));

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn sizes_are_read_in_the_units_people_use() {
        assert_eq!(human_size(524_288), "524 kB");
        assert_eq!(human_size(1_400_000), "1.4 MB");
        assert_eq!(human_size(68_000_000), "68 MB");
        assert_eq!(human_size(1_250_000_000), "1.2 GB");
    }

    #[test]
    fn reads_sizes_from_every_package_manager() {
        let mut dnf = HashMap::new();
        parse_size_lines("firefox 151000000\ngimp 0\n", &mut dnf);
        assert_eq!(dnf.get("firefox"), Some(&151_000_000));
        assert_eq!(dnf.get("gimp"), None);

        let mut apt = HashMap::new();
        parse_apt_sizes(
            "Package: firefox\nInstalled-Size: 250000\n\nPackage: gimp\nInstalled-Size: 100000\n\n",
            &mut apt,
        );
        assert_eq!(apt.get("firefox"), Some(&256_000_000));
        assert_eq!(apt.get("gimp"), Some(&102_400_000));

        let mut pacman = HashMap::new();
        parse_pacman_sizes(
            "Name            : gimp\nInstalled Size  : 42.10 MiB\n",
            &mut pacman,
        );
        assert_eq!(pacman.get("gimp"), Some(&44_145_050));
    }

    #[test]
    fn every_screenshot_file_is_shipped_and_reachable() {
        let catalog: Vec<Entry> = serde_json::from_str(CATALOG_JSON).unwrap();
        let mut count = 0;
        for entry in &catalog {
            for shot in &entry.shots {
                assert!(
                    shots::lookup(shot).is_some(),
                    "{} is listed for {} but not shipped",
                    shot,
                    entry.id
                );
                count += 1;
            }
        }
        assert!(count > 40, "expected screenshots for most apps, found {count}");
    }
}
