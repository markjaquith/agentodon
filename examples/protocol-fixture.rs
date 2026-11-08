//! Explicit live-test fixture: emits real Rex OSC 7501 reports, not an agent.
use std::{io::Write, thread, time::Duration};
fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("Pass a state file"))?;
    println!("REX AGENTS PROTOCOL TEST FIXTURE (not an actual agent)");
    let mut previous = String::new();
    loop {
        let state = std::fs::read_to_string(&path)?.trim().to_owned();
        anyhow::ensure!(
            ["idle", "working", "blocked", "done", "error", "unknown"].contains(&state.as_str()),
            "Invalid fixture state"
        );
        if state != previous {
            print!(
                "\x1b]2;Rex protocol fixture - {state}\x07\x1b]7501;state={state}:app=opencode\x07"
            );
            std::io::stdout().flush()?;
            previous = state;
        }
        thread::sleep(Duration::from_millis(50));
    }
}
