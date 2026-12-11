use anyhow::{bail, Context, Result};
use std::env;
use std::io::Read;
use std::process::{Command, Stdio};

use musshic::config::{self, ServerConfig};
use musshic::player;
use musshic::{playlist, ui};
use musshic::spectrum::Spectrum;
use musshic::theme::Theme;
use musshic::transport::{PathKind, Transport};

fn main() {
    if let Err(err) = run() {
        eprintln!("musshic: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let argv: Vec<String> = env::args().skip(1).collect();
    if argv.is_empty() {
        usage();
        return Ok(());
    }

    let mut host = None;
    let mut remote = false;
    let mut no_mpris = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--host" | "-H" => {
                index += 1;
                let value = argv.get(index).context("--host requires a value")?;
                host = Some(value.clone());
            }
            "--remote" => remote = true,
            "--no-mpris" => no_mpris = true,
            "--help" | "-h" => {
                usage();
                return Ok(());
            }
            "--version" | "-V" => {
                println!("musshic {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--" => {
                positionals.extend_from_slice(&argv[index + 1..]);
                break;
            }
            other if other.starts_with('-') => {
                bail!("unknown option: {other}\nrun 'musshic help' for usage");
            }
            other => positionals.push(other.to_string()),
        }
        index += 1;
    }

    match positionals.first().map(String::as_str) {
        // No command: flags imply play, otherwise show the help list.
        None => {
            if remote || host.is_some() {
                ui::run(host, remote, !no_mpris)
            } else {
                usage();
                Ok(())
            }
        }
        Some("help") => {
            usage();
            Ok(())
        }
        Some("play") => {
            if positionals.len() > 2 {
                bail!("usage: musshic play [HOST] [--host NAME] [--remote]");
            }
            let host = merge_host(host, positionals.get(1).cloned())?;
            ui::run(host, remote, !no_mpris)
        }
        Some("init") => {
            no_extra("init", &positionals)?;
            no_remote(remote, "init")?;
            no_mpris_only(no_mpris, "init")?;
            cmd_init(host)
        }
        Some("hosts") => {
            no_extra("hosts", &positionals)?;
            no_remote(remote, "hosts")?;
            no_mpris_only(no_mpris, "hosts")?;
            cmd_hosts()
        }
        Some("playlist") => {
            no_remote(remote, "playlist")?;
            no_mpris_only(no_mpris, "playlist")?;
            cmd_playlist(host, &positionals[1..])
        }
        Some("library") | Some("resources") => {
            no_remote(remote, "library")?;
            no_mpris_only(no_mpris, "library")?;
            cmd_library(host, &positionals[1..])
        }
        Some("config") => {
            no_remote(remote, "config")?;
            no_mpris_only(no_mpris, "config")?;
            cmd_config(host, &positionals[1..])
        }
        Some("selftest") => {
            no_remote(remote, "selftest")?;
            no_mpris_only(no_mpris, "selftest")?;
            cmd_selftest(host, &positionals[1..])
        }
        Some(name) => {
            // Bare host shorthand, e.g. `musshic docker --remote`.
            if positionals.len() > 1 {
                bail!(
                    "unexpected argument: {:?}\nrun 'musshic help' for usage",
                    positionals[1]
                );
            }
            let host = merge_host(host, Some(name.to_string()))?;
            ui::run(host, remote, !no_mpris)
        }
    }
}

fn merge_host(flag: Option<String>, positional: Option<String>) -> Result<Option<String>> {
    match (flag, positional) {
        (Some(flag), Some(positional)) if flag != positional => bail!(
            "conflicting hosts: positional {positional:?} vs --host {flag:?}"
        ),
        (Some(flag), _) => Ok(Some(flag)),
        (None, positional) => Ok(positional),
    }
}

fn no_extra(command: &str, positionals: &[String]) -> Result<()> {
    if positionals.len() > 1 {
        bail!(
            "{} does not take extra arguments (use --host NAME)",
            command
        );
    }
    Ok(())
}

fn no_mpris_only(no_mpris: bool, command: &str) -> Result<()> {
    if no_mpris {
        bail!("--no-mpris is only valid when opening the player ({command})");
    }
    Ok(())
}

fn no_remote(remote: bool, command: &str) -> Result<()> {
    if remote {
        bail!("--remote is only valid when opening the player");
    }
    let _ = command;
    Ok(())
}

fn connect(host_arg: Option<String>) -> Result<Transport> {
    let local = config::load_local()?;
    let host = config::resolve_host(&local, host_arg.as_deref());
    Transport::connect(&host)
}

fn cmd_init(host_arg: Option<String>) -> Result<()> {
    let transport = connect(host_arg)?;
    let existing = transport.read_config()?;
    let created = existing.is_none();
    let cfg = match existing {
        Some(text) => ServerConfig::from_toml(&text)?,
        None => {
            let cfg = ui::default_config();
            transport.write_config(&cfg.to_toml()?)?;
            cfg
        }
    };

    println!("host       {}", transport.label);
    println!(
        "transport  {}",
        if transport.is_remote() { "ssh" } else { "local" }
    );
    println!("home       {}", transport.home_str());
    println!("config     {}", transport.config_path());
    println!("playlists  {}", transport.playlists_dir());
    if cfg.library.resources.is_empty() {
        println!("library    (no resources)");
    } else {
        let names: Vec<String> = cfg
            .library
            .resources
            .iter()
            .map(|resource| format!("{}={}", resource.name, resource.path))
            .collect();
        println!("library    {}", names.join(", "));
    }
    println!("theme      {}", cfg.ui.theme);
    if created {
        println!("\ncreated ~/.musshic with mode 0700 and an empty library");
        println!("add a named resource with: musshic library add Music /path/to/music");
        println!("or press R in the player and use n");
    }
    Ok(())
}

fn cmd_hosts() -> Result<()> {
    let local = config::load_local()?;
    println!("default: {}", local.default_host);
    for host in &local.hosts {
        let marker = if host.name == local.default_host {
            "*"
        } else {
            " "
        };
        let target = host
            .target
            .clone()
            .unwrap_or_else(|| "(local)".to_string());
        println!("{marker} {:<14} {}", host.name, target);
    }
    println!("\nlocal config: {}", config::local_config_path()?.display());
    Ok(())
}

fn cmd_playlist(host_arg: Option<String>, args: &[String]) -> Result<()> {
    let transport = connect(host_arg)?;
    match args.first().map(String::as_str).unwrap_or("list") {
        "list" => {
            let names = transport.list_playlists()?;
            if names.is_empty() {
                eprintln!("no playlists on {}", transport.label);
            }
            for name in names {
                println!("{name}");
            }
            Ok(())
        }
        "show" => {
            let name = args
                .get(1)
                .context("usage: musshic playlist show <name>")?;
            print!("{}", transport.read_playlist(name)?);
            Ok(())
        }
        "add" => {
            let name = args
                .get(1)
                .context("usage: musshic playlist add <name> <path>...")?;
            let paths = &args[2..];
            if paths.is_empty() {
                bail!("usage: musshic playlist add <name> <path>...");
            }
            let mut existing = match transport.read_playlist(name) {
                Ok(text) => playlist::parse(&text),
                Err(_) => Vec::new(),
            };
            for path in paths {
                existing.push(absolute(path)?);
            }
            transport.write_playlist(name, &playlist::render(&existing))?;
            println!("{name}: {} tracks", existing.len());
            Ok(())
        }
        "rm" | "delete" => {
            let name = args
                .get(1)
                .context("usage: musshic playlist rm <name>")?;
            transport.delete_playlist(name)?;
            println!("deleted {name}");
            Ok(())
        }
        other => bail!("unknown playlist command: {other}"),
    }
}

fn cmd_library(host_arg: Option<String>, args: &[String]) -> Result<()> {
    let transport = connect(host_arg)?;
    let mut cfg = match transport.read_config()? {
        Some(text) => ServerConfig::from_toml(&text)?,
        None => ui::default_config(),
    };

    match args.first().map(String::as_str).unwrap_or("list") {
        "list" => {
            if cfg.library.resources.is_empty() {
                println!("no resources on {}", transport.label);
                println!("add one with: musshic library add <name> <path>");
            }
            for resource in &cfg.library.resources {
                let marker = if cfg
                    .library
                    .default
                    .as_ref()
                    .map(|name| name.eq_ignore_ascii_case(&resource.name))
                    .unwrap_or(false)
                {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {:<18} {}", resource.name, resource.path);
            }
            Ok(())
        }
        "add" => {
            let name = args
                .get(1)
                .context("usage: musshic library add <name> <path>")?
                .trim()
                .to_string();
            let raw = args
                .get(2)
                .context("usage: musshic library add <name> <path>")?;
            if name.is_empty() {
                bail!("resource name cannot be empty");
            }
            if cfg
                .library
                .resources
                .iter()
                .any(|resource| resource.name.eq_ignore_ascii_case(&name))
            {
                bail!("a resource named {name:?} already exists");
            }
            let path = config::normalize_path(&transport.expand(raw));
            match transport.path_kind(&path)? {
                PathKind::Dir => {}
                PathKind::File => bail!("not a directory: {path}"),
                PathKind::Missing => bail!(
                    "not found on {}: {path} (is the mount visible to non-interactive SSH?)",
                    transport.label
                ),
            }
            cfg.library.resources.push(config::ResourceConfig {
                name: name.clone(),
                path: path.clone(),
            });
            cfg.library.default = Some(name.clone());
            cfg.library.repair_default();
            transport.write_config(&cfg.to_toml()?)?;
            println!("added {name} · {path} (now the default resource)");
            Ok(())
        }
        "remove" | "rm" => {
            let name = args
                .get(1)
                .context("usage: musshic library remove <name>")?;
            let position = cfg
                .library
                .resources
                .iter()
                .position(|resource| resource.name.eq_ignore_ascii_case(name))
                .with_context(|| format!("resource not found: {name}"))?;
            let removed = cfg.library.resources.remove(position);
            cfg.library.repair_default();
            transport.write_config(&cfg.to_toml()?)?;
            println!("removed {} · {}", removed.name, removed.path);
            Ok(())
        }
        "default" => {
            let name = args
                .get(1)
                .context("usage: musshic library default <name>")?;
            let position = cfg
                .library
                .resources
                .iter()
                .position(|resource| resource.name.eq_ignore_ascii_case(name))
                .with_context(|| format!("resource not found: {name}"))?;
            cfg.library.default = Some(cfg.library.resources[position].name.clone());
            transport.write_config(&cfg.to_toml()?)?;
            println!("{} is now the default resource", cfg.library.resources[position].name);
            Ok(())
        }
        other => bail!("unknown library command: {other}"),
    }
}

fn cmd_config(host_arg: Option<String>, args: &[String]) -> Result<()> {
    let transport = connect(host_arg)?;
    match args.first().map(String::as_str).unwrap_or("show") {
        "show" => {
            print!("{}", transport.read_config()?.unwrap_or_default());
            Ok(())
        }
        "path" => {
            println!("{}", transport.config_path());
            Ok(())
        }
        "set" => {
            let key = args
                .get(1)
                .context("usage: musshic config set <key> <value>")?;
            let value = args
                .get(2)
                .context("usage: musshic config set <key> <value>")?;
            let mut cfg = match transport.read_config()? {
                Some(text) => ServerConfig::from_toml(&text)?,
                None => ui::default_config(),
            };
            match key.as_str() {
                "theme" => cfg.ui.theme = value.clone(),
                "visualizer" => cfg.ui.visualizer = value.clone(),
                "spectrum_peaks" | "spectrum-peaks" => {
                    cfg.ui.spectrum_peaks = value.clone()
                }
                "volume" => {
                    cfg.playback.volume = value
                        .parse::<f32>()
                        .context("volume must be a number between 0.0 and 1.5")?
                        .clamp(0.0, 1.5)
                }
                other => bail!(
                    "unknown config key: {other} (theme, visualizer, spectrum_peaks, volume); use `library` for resources"
                ),
            }
            transport.write_config(&cfg.to_toml()?)?;
            println!("updated {key}");
            Ok(())
        }
        other => bail!("unknown config command: {other}"),
    }
}

fn cmd_selftest(host_arg: Option<String>, args: &[String]) -> Result<()> {
    println!("musshic {} selftest", env!("CARGO_PKG_VERSION"));
    let ffmpeg = tool_version("ffmpeg");
    let ffprobe = tool_version("ffprobe");
    let missing_media = ffmpeg == "MISSING" || ffprobe == "MISSING";
    println!("ffmpeg     {ffmpeg}");
    println!("ffprobe    {ffprobe}");
    println!("ssh        {}", tool_version("ssh"));

    let theme = Theme::load("omarchy");
    println!("theme      {} (background {:?})", theme.name, theme.bg);

    let local = config::load_local()?;
    let host = config::resolve_host(&local, host_arg.as_deref());
    let transport = Transport::connect(&host)?;
    println!(
        "host       {} ({}) at {}",
        transport.label,
        if transport.is_remote() { "ssh" } else { "local" },
        transport.home_str()
    );

    match player::Player::new(0.0) {
        Ok(player) => {
            player.set_volume(0.0);
            println!("audio      default output device opened");
            drop(player);
        }
        Err(err) => println!("audio      unavailable: {err:#}"),
    }

    if let Some(path) = args.first() {
        let duration = transport.probe_duration(path).ok();
        println!(
            "probe      {} => {}",
            path,
            duration
                .map(|seconds| format!("{seconds:.2}s"))
                .unwrap_or_else(|| "unavailable".into())
        );

        let mut command = transport.play_command(path, 0.0);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().context("starting ffmpeg")?;
        let mut stdout = child.stdout.take().context("ffmpeg stdout unavailable")?;
        let mut bytes = vec![0u8; 48_000 * 4 * 2];
        let mut total = 0;
        while total < bytes.len() {
            match stdout.read(&mut bytes[total..]) {
                Ok(0) => break,
                Ok(read) => total += read,
                Err(err) => {
                    let _ = child.kill();
                    return Err(err.into());
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();

        let usable = total - (total % 4);
        let samples: Vec<f32> = bytes[..usable]
            .chunks_exact(4)
            .map(|frame| {
                let left = i16::from_le_bytes([frame[0], frame[1]]) as f32 / 32768.0;
                let right = i16::from_le_bytes([frame[2], frame[3]]) as f32 / 32768.0;
                (left + right) * 0.5
            })
            .collect();
        println!(
            "decoded    {} frames ({:.2}s of PCM)",
            samples.len(),
            samples.len() as f64 / 48_000.0
        );
        let mut spectrum = Spectrum::new(48);
        spectrum.update(&samples);
        let levels: Vec<String> = spectrum
            .bars()
            .iter()
            .map(|level| format!("{level:.2}"))
            .collect();
        println!("spectrum   {}", levels.join(" "));
    }

    if missing_media && !transport.is_remote() {
        println!();
        if cfg!(target_os = "macos") {
            println!("local playback needs ffmpeg and ffprobe: brew install ffmpeg");
        } else {
            println!("local playback needs ffmpeg and ffprobe on PATH (install them with your package manager)");
        }
        std::process::exit(1);
    }
    Ok(())
}

fn absolute(path: &str) -> Result<String> {
    if path.starts_with('/') || path.starts_with('~') {
        return Ok(path.to_string());
    }
    Ok(env::current_dir()?.join(path).to_string_lossy().to_string())
}

fn tool_version(tool: &str) -> String {
    let flag = if tool == "ssh" { "-V" } else { "-version" };
    let output = match Command::new(tool)
        .arg(flag)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) => output,
        Err(_) => return "MISSING".into(),
    };
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    text.lines()
        .next()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| "MISSING".into())
}

fn usage() {
    println!(
        "musshic {} — SSH-native TUI music player\n",
        env!("CARGO_PKG_VERSION")
    );
    println!("Usage");
    println!("  musshic <command> [options]");
    println!("  musshic play [HOST] [--host NAME] [--remote]\n");
    println!("Commands");
    println!("  play                  open the player");
    println!("  init                  create ~/.musshic on the connected host");
    println!("  hosts                 list local host profiles");
    println!("  library list          list resources");
    println!("  library add NAME PATH add a named, sandboxed music folder");
    println!("  library remove NAME   remove a resource");
    println!("  library default NAME  set the startup resource");
    println!("  playlist list|show|add|rm");
    println!("  config show|path|set");
    println!("  selftest [FILE]       check ffmpeg, audio, theme, decoding");
    println!("  help                  show this help\n");
    println!("Options");
    println!("  --host NAME, -H NAME  host profile or raw SSH target");
    println!("  --remote              play on the server's speakers");
    println!("  --no-mpris            disable desktop media-key integration");
    println!("  -h, --help            show help");
    println!("  -V, --version         show version\n");
    println!("Examples");
    println!("  musshic                       show this help");
    println!("  musshic docker                play from the \"docker\" host");
    println!("  musshic docker --remote       play on docker's speakers");
    println!("  musshic --host docker         same, flag form");
    println!("  musshic --host docker init");
    println!("  musshic library add Music /mnt/slowstore3tb/Torrents/Music");
    println!("\nRemote state");
    println!("  ~/.musshic/config.toml    shared prefs plus named resources");
    println!("  ~/.musshic/playlists/     M3U playlists");
    println!("  ~/.musshic/agent.sh       auto-installed helper");

    if let Ok(local) = config::load_local() {
        println!("\nHosts");
        for host in &local.hosts {
            let marker = if host.name == local.default_host {
                "*"
            } else {
                " "
            };
            let target = host
                .target
                .clone()
                .unwrap_or_else(|| "(local)".to_string());
            println!("  {marker} {:<16} {}", host.name, target);
        }
    }
}
