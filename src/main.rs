use agentodon::{
    control, launcher, picker,
    service::{self, Service, require_session},
    setup,
    transport::Rex,
    ui,
};
use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use serde_json::{Value, json};
use std::{io::Write, path::PathBuf};

#[derive(Clone, Debug, ValueEnum)]
enum Command {
    Setup,
    Unsetup,
    Start,
    Stop,
    Shutdown,
    Ui,
    Serve,
    Toggle,
    QueueToggle,
    Picker,
    QueuePicker,
    PickerUi,
    PickerAction,
    PickerFinish,
    Show,
    Hide,
    WatchVisibility,
    Next,
    Previous,
    ResolveNext,
    ResolvePrevious,
    Inspect,
    Snapshot,
    Focus,
    #[value(hide = true)]
    PointerState,
}
#[derive(Parser)]
#[command(version, about = "A live agent sidebar and switcher for Rex")]
struct Args {
    #[arg(value_enum)]
    command: Command,
    #[arg(long)]
    config_dir: Option<PathBuf>,
    #[arg(long)]
    no_reload: bool,
    #[arg(long, env = "REX_SESSION")]
    session: Option<String>,
    #[arg(long, env = "REX_CLIENT")]
    client: Option<String>,
    #[arg(long)]
    block: Option<String>,
    #[arg(long)]
    replace: Option<String>,
    #[arg(long)]
    width: Option<f64>,
    #[arg(long)]
    no_attach: bool,
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long, value_parser = ["next","previous","refresh","periodic"])]
    picker_action: Option<String>,
    #[arg(long)]
    layer: Option<String>,
    #[arg(long)]
    fzf: Option<PathBuf>,
}
fn pointer_state() -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        unsafe extern "C" {
            fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
        }
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: time points to a valid timespec; Quartz is called with documented
        // combined-session and left-button constants. Both calls are read-only.
        unsafe {
            anyhow::ensure!(
                libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) == 0,
                "Cannot read monotonic clock"
            );
            Ok(
                json!({"down":CGEventSourceButtonState(0,0),"time":time.tv_sec as f64+time.tv_nsec as f64/1_000_000_000.0}),
            )
        }
    }
    #[cfg(not(target_os = "macos"))]
    bail!("Agentodon currently supports Rex on macOS")
}
fn run(args: Args) -> Result<Value> {
    match args.command {
        Command::Setup | Command::Unsetup => {
            return setup::configure(
                args.config_dir.as_deref(),
                matches!(args.command, Command::Unsetup),
                !args.no_reload,
            );
        }
        Command::PointerState => return pointer_state(),
        Command::PickerAction => {
            let cache = picker::Cache {
                directory: args
                    .directory
                    .context("picker-action requires --directory")?,
            };
            let action = args
                .picker_action
                .context("picker-action requires --picker-action")?;
            let result = cache.action(
                &action,
                std::env::var("FZF_IDLE_TIME_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            )?;
            if !result.is_empty() {
                writeln!(std::io::stdout().lock(), "{result}")?;
            }
            return Ok(Value::Null);
        }
        _ => {}
    }
    let rex = Rex::discover()?;
    if matches!(args.command, Command::Snapshot) {
        return service::snapshot(rex, args.session.as_deref());
    }
    let client = rex.client(args.client.as_deref())?;
    let session = args.session.as_deref();
    match args.command {
        Command::Ui => {
            ui::run(&rex, require_session(session)?, &client)?;
            Ok(Value::Null)
        }
        Command::Serve => {
            Service::new(rex, require_session(session)?, &client, !args.no_attach)?.run()?;
            Ok(Value::Null)
        }
        Command::WatchVisibility => {
            service::watch_visibility(&client, session, false)?;
            Ok(Value::Null)
        }
        Command::Start => launcher::start(
            &rex,
            require_session(session)?,
            &client,
            args.replace.as_deref(),
            args.width,
        ),
        Command::Stop => launcher::stop(&rex, &client, session),
        Command::Shutdown => launcher::shutdown(&rex, &client),
        Command::Toggle => launcher::toggle(&rex, &client, session),
        Command::QueueToggle => launcher::queue("toggle", &client, session, None),
        Command::Picker => picker::open_picker(&rex, session, &client, args.block.as_deref()),
        Command::QueuePicker => {
            picker::fzf_executable()?;
            launcher::queue("picker", &client, session, args.block.as_deref())
        }
        Command::PickerUi => {
            picker::run_picker(
                &rex,
                require_session(session)?,
                &client,
                args.fzf.as_deref(),
            )?;
            Ok(Value::Null)
        }
        Command::PickerFinish => picker::finish_picker(
            &rex,
            require_session(session)?,
            &client,
            args.layer
                .as_deref()
                .context("picker-finish requires --layer")?,
            args.block.as_deref(),
        ),
        Command::Show
        | Command::Hide
        | Command::Next
        | Command::Previous
        | Command::ResolveNext
        | Command::ResolvePrevious
        | Command::Inspect
        | Command::Focus => {
            let command = match args.command {
                Command::Show => "show",
                Command::Hide => "hide",
                Command::Next => "next",
                Command::Previous => "previous",
                Command::ResolveNext => "resolve-next",
                Command::ResolvePrevious => "resolve-previous",
                Command::Inspect => "inspect",
                Command::Focus => "focus",
                _ => unreachable!(),
            };
            control::request(
                &client,
                json!({"command":command,"session":session,"block":args.block}),
            )
        }
        _ => bail!("Unsupported command"),
    }
}
fn main() {
    let result = run(Args::parse()).and_then(|result| {
        if !result.is_null() {
            writeln!(
                std::io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&result)?
            )?;
        }
        Ok(())
    });
    if let Err(error) = result {
        eprintln!("agentodon: {error:#}");
        std::process::exit(1);
    }
}
