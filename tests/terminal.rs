mod support;
use serde_json::json;
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use support::Sandbox;
use wait_timeout::ChildExt;

struct Pty {
    master: File,
    slave: File,
    before: libc::termios,
    captured: Vec<u8>,
}
impl Pty {
    fn new() -> Self {
        let mut master = 0;
        let mut slave = 0;
        let mut size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: all out-pointers point to initialized storage. Returned descriptors
        // are transferred exactly once to File, which closes them on drop.
        unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::addr_of_mut!(size)
                ),
                0
            );
            assert_ne!(libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC), -1);
            assert_ne!(libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC), -1);
            let master = File::from_raw_fd(master);
            let slave = File::from_raw_fd(slave);
            assert_ne!(
                libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK),
                -1
            );
            let mut before = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(slave.as_raw_fd(), &mut before), 0);
            Self {
                master,
                slave,
                before,
                captured: Vec::new(),
            }
        }
    }
    fn spawn(&self, command: &mut Command) -> Running {
        self.spawn_with_shell(command, Path::new("sh"))
    }
    #[allow(clippy::useless_conversion)] // ioctl request types differ on macOS and Linux.
    fn spawn_with_shell(&self, command: &mut Command, shell: &Path) -> Running {
        // Keep the controlling session alive until the parent checks restored termios;
        // macOS revokes a session's slave PTY when its session leader exits.
        let pid_file = tempfile::NamedTempFile::new().unwrap();
        let mut wrapper = Command::new(shell);
        // POSIX shells may redirect an asynchronous command's fd 0 to /dev/null
        // before evaluating its redirections. Save the PTY in a separate fd in
        // the parent shell, then restore that fd explicitly in the child.
        wrapper.args(["-c", "exec 3<&0; \"$@\" <&3 3<&- & pid=$!; exec 3<&-; printf '%s' \"$pid\" > \"$AD_CHILD_PID_FILE\"; wait \"$pid\"; status=$?; printf '\\nAD_TEST_EXIT:%s\\n' \"$status\"; read -r acknowledgement; exit \"$status\"", "sh"]).arg(command.get_program()).args(command.get_args());
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                wrapper.env(key, value);
            } else {
                wrapper.env_remove(key);
            }
        }
        wrapper
            .env("AD_CHILD_PID_FILE", pid_file.path())
            .stdin(self.slave.try_clone().unwrap())
            .stdout(self.slave.try_clone().unwrap())
            .stderr(self.slave.try_clone().unwrap());
        // SAFETY: only async-signal-safe operations run between fork and exec;
        // fd 0 has already been assigned the PTY slave by Command.
        unsafe {
            wrapper.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY.into(), 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Running {
            child: wrapper.spawn().unwrap(),
            master: self.master.try_clone().unwrap(),
            pid_file,
        }
    }
    fn drain(&mut self) {
        let mut buffer = [0; 65536];
        loop {
            match self.master.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => self.captured.extend_from_slice(&buffer[..count]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) => panic!("PTY read: {e}"),
            }
        }
    }
    fn until(&mut self, value: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.drain();
            if String::from_utf8_lossy(&self.captured).contains(value) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Missing {value:?}: {}",
                String::from_utf8_lossy(&self.captured)
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }
    fn settle(&mut self) {
        // fzf ignores input during synchronous transform/reload actions. Wait
        // for its terminal output to go quiet rather than racing the next key.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut quiet_since = Instant::now();
        while quiet_since.elapsed() < Duration::from_millis(200) {
            let count = self.captured.len();
            self.drain();
            if self.captured.len() != count {
                quiet_since = Instant::now();
            }
            assert!(Instant::now() < deadline, "Terminal did not settle");
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn assert_restored(&mut self) {
        self.drain();
        // SAFETY: the slave descriptor is still open and after is valid writable storage.
        let after = unsafe {
            let mut after: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(self.slave.as_raw_fd(), &mut after), 0);
            after
        };
        assert_eq!(after.c_iflag, self.before.c_iflag);
        assert_eq!(after.c_oflag, self.before.c_oflag);
        assert_eq!(after.c_cflag, self.before.c_cflag);
        assert_eq!(
            after.c_lflag & !libc::PENDIN,
            self.before.c_lflag & !libc::PENDIN
        );
        assert_eq!(after.c_cc, self.before.c_cc);
    }
    fn finish(&mut self, process: &mut Running) {
        self.until("AD_TEST_EXIT:");
        self.assert_restored();
        self.send(b"done\n");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.drain();
            if let Some(status) = process.child.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "Terminal process failed: {status}: {}",
                    String::from_utf8_lossy(&self.captured)
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Terminal process did not exit: {}",
                String::from_utf8_lossy(&self.captured)
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn pty_background_child_keeps_all_standard_streams_on_the_terminal() {
    for shell in ["sh", "dash"]
        .into_iter()
        .filter_map(agentodon::process::which)
    {
        let mut pty = Pty::new();
        let mut command = Command::new(&shell);
        command.args([
            "-c",
            "test -t 0 && test -t 1 && test -t 2 && printf 'TTY_READY\\n'",
        ]);
        let mut process = pty.spawn_with_shell(&mut command, &shell);
        pty.until("TTY_READY");
        pty.finish(&mut process);
    }
}
struct Running {
    child: Child,
    master: File,
    pid_file: tempfile::NamedTempFile,
}
impl Running {
    fn target(&self) -> i32 {
        std::fs::read_to_string(self.pid_file.path())
            .unwrap()
            .parse()
            .unwrap()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            // SAFETY: spawn created this test-owned session/process group. Kill
            // the whole group on failure so fzf cannot outlive the test runner.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
            let mut bytes = [0; 65536];
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
                let _ = self.master.read(&mut bytes);
                thread::sleep(Duration::from_millis(10));
            }
            let _ = self.child.wait_timeout(Duration::from_millis(100));
        }
    }
}

#[test]
fn sidebar_real_pty_handles_navigation_help_mouse_and_restores_terminal() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut pty = Pty::new();
    let mut process =
        pty.spawn(
            sandbox
                .command("ui")
                .args(["--session", "s", "--client", &sandbox.client]),
        );
    pty.until("Task");
    pty.until("\x1b[?2026l");
    pty.send(b"q\x0e\x10?");
    pty.until("cmd+shift+b: toggle sidebar");
    pty.send(b"\x1b");
    thread::sleep(Duration::from_millis(100));
    assert!(process.child.try_wait().unwrap().is_none());
    pty.send(b"\x1b[<0;4;1M\x1b[<0;4;1m");
    thread::sleep(Duration::from_millis(100));
    pty.send(b"\x03");
    pty.finish(&mut process);
    let captured = String::from_utf8_lossy(&pty.captured);
    assert!(captured.contains("\x1b[?1000l") && captured.contains("\x1b[?1049l"));
    assert!(sandbox.calls().contains("session.focus_block"));
}
#[test]
fn shared_sidebar_never_guesses_which_device_sent_terminal_input() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let other = format!("{}-other", sandbox.client);
    let clients = sandbox.directory.path().join("clients");
    std::fs::write(
        &clients,
        json!({"clients":[
            {"client_id":sandbox.client,"info":{"kind":"app"}},
            {"client_id":other,"info":{"kind":"app"}}
        ]})
        .to_string(),
    )
    .unwrap();
    let mut pty = Pty::new();
    let mut process =
        pty.spawn(
            sandbox
                .command("ui")
                .args(["--session", "s", "--client", &sandbox.client]),
        );
    pty.until("Task");
    pty.send(b"\x1b[<0;4;1M\x1b[<0;4;1m");
    pty.until("Shared sidebar:");
    assert!(!sandbox.calls().contains("session.focus_block"));
    assert!(!sandbox.calls().contains("session.select"));
    // Once only one app remains, navigation targets it, not the app that
    // originally launched this long-lived sidebar terminal.
    std::fs::write(
        clients,
        json!({"clients":[{"client_id":other,"info":{"kind":"app"}}]}).to_string(),
    )
    .unwrap();
    pty.send(b"\x0e");
    thread::sleep(Duration::from_millis(100));
    pty.send(b"\x03");
    pty.finish(&mut process);
    assert!(sandbox.calls().contains(&format!(
        "-C {other} do session.select session_id=s window_id=w"
    )));
}

#[test]
fn sidebar_sigterm_restores_terminal() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut pty = Pty::new();
    let mut process =
        pty.spawn(
            sandbox
                .command("ui")
                .args(["--session", "s", "--client", &sandbox.client]),
        );
    pty.until("Task");
    // SAFETY: this is the PID of the test-owned UI child, not a user process.
    unsafe {
        libc::kill(process.target(), libc::SIGTERM);
    }
    pty.finish(&mut process);
}
#[cfg(target_os = "macos")]
#[test]
fn graphics_sidebar_replaces_text_and_redraws_on_pixel_only_resize() {
    use base64::{Engine, engine::general_purpose::STANDARD};

    let sandbox = Sandbox::new();
    // Keep this resize test deterministic; the animation has separate tests.
    let events = sandbox.directory.path().join("events");
    let fixture = std::fs::read_to_string(&events).unwrap();
    std::fs::write(events, fixture.replace("\"working\"", "\"idle\"")).unwrap();
    let _service = sandbox.start();
    let mut pty = Pty::new();
    let resize = |pty: &Pty, ws_xpixel, ws_ypixel| {
        let size = libc::winsize {
            ws_col: 80,
            ws_row: 24,
            ws_xpixel,
            ws_ypixel,
        };
        // SAFETY: this is a test-owned PTY and size is a valid winsize.
        unsafe {
            assert_eq!(
                libc::ioctl(pty.slave.as_raw_fd(), libc::TIOCSWINSZ, &size),
                0
            );
        }
    };
    let assert_png = |pty: &mut Pty, width: u32, cell_height: u32| {
        pty.until("\x1b_Ga=T");
        pty.until("\x1b[?2026l");
        let text = String::from_utf8_lossy(&pty.captured);
        let (_, upload) = text.split_once("\x1b_Ga=T,").unwrap();
        let (args, payload) = upload.split_once(';').unwrap();
        let rows: u32 = args
            .split(',')
            .find_map(|s| s.strip_prefix("r="))
            .unwrap()
            .parse()
            .unwrap();
        let header = STANDARD.decode(&payload[..32]).unwrap();
        assert_eq!(&header[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&header[16..20], &width.to_be_bytes());
        assert_eq!(&header[20..24], &(rows * cell_height).to_be_bytes());
        assert!(
            !text.contains("Task"),
            "Card text must not be drawn under the image"
        );
        let selected = agentodon::ui::color(&agentodon::ui::palette()["selected"], true);
        assert!(
            !text.contains(&selected),
            "Terminal selection background must not be drawn under the image"
        );
    };
    let mut process = pty.spawn(sandbox.command("ui").args([
        "--session",
        "s",
        "--client",
        &sandbox.client,
        "--graphics",
    ]));
    pty.until("Task");
    pty.settle();
    let text = String::from_utf8_lossy(&pty.captured);
    assert!(!text.contains("\x1b_Ga=T"));
    pty.captured.clear();
    resize(&pty, 1440, 1320);
    assert_png(&mut pty, 1440, 55);
    pty.settle();
    pty.captured.clear();
    resize(&pty, 1280, 1008); // 80 × 24 is unchanged.
    assert_png(&mut pty, 1280, 42);
    pty.until("Text 100%");
    let mut peer = Pty::new();
    resize(&peer, 1280, 1008);
    let mut peer_process = peer.spawn(sandbox.command("ui").args([
        "--session",
        "s",
        "--client",
        &sandbox.client,
        "--graphics",
    ]));
    assert_png(&mut peer, 1280, 42);
    let calls = sandbox.calls();
    // The buttons are in the last row and separate from the card hit targets.
    pty.send(b"\x1b[<0;6;24M\x1b[<0;6;24m");
    pty.until("Text 110%");
    peer.until("Text 110%");
    pty.captured.clear();
    peer.captured.clear();
    peer.send(b"-");
    peer.until("Text 100%");
    pty.until("Text 100%");
    assert_eq!(sandbox.calls(), calls);
    peer.send(b"\x03");
    peer.finish(&mut peer_process);
    pty.settle();
    pty.captured.clear();
    pty.send(b"?");
    pty.until("Click: focus agent");
    pty.settle();
    let help = String::from_utf8_lossy(&pty.captured);
    assert!(help.contains("\x1b_Ga=d,d=I,i=1,q=2"));
    assert!(!help.contains("\x1b_Ga=T"));
    pty.captured.clear();
    pty.send(b"\x1b");
    assert_png(&mut pty, 1280, 42);
    pty.send(b"\x1b[<0;4;1M\x1b[<0;4;1m");
    pty.settle();
    pty.send(b"\x03");
    pty.finish(&mut process);
    assert!(sandbox.calls().contains("session.focus_block"));
}
#[test]
fn text_sidebar_pulses_without_rex_requests_and_pauses_for_help() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut pty = Pty::new();
    let mut process =
        pty.spawn(
            sandbox
                .command("ui")
                .args(["--session", "s", "--client", &sandbox.client]),
        );
    pty.until("•··");
    let calls = sandbox.calls();
    pty.until("·•·");
    pty.until("··•");
    assert_eq!(sandbox.calls(), calls);
    pty.send(b"?");
    pty.until("Click: focus agent");
    pty.settle();
    pty.captured.clear();
    thread::sleep(Duration::from_millis(550));
    pty.drain();
    assert!(pty.captured.is_empty(), "Help should not animate");
    pty.send(b"\x03");
    pty.finish(&mut process);
}
#[test]
fn fzf_real_pty_supports_filter_editing_view_switching_and_cancellation() {
    let Ok(fzf) = agentodon::picker::discover_fzf() else {
        eprintln!("Skipping fzf PTY test: fzf 0.74+ is not installed");
        return;
    };
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut view = sandbox.view();
    view["windows"][0]["layers"].as_array_mut().unwrap().push(serde_json::json!({"kind":"floating","layer_id":"popup","blocks":[{"block_id":"picker","label":"Agents"}]}));
    sandbox.set_view(&view);
    let mut pty = Pty::new();
    let mut process = pty.spawn(
        sandbox
            .command("picker-ui")
            .args(["--session", "s", "--client", &sandbox.client, "--fzf"])
            .arg(fzf)
            .env("REX_BLOCK", "picker")
            .env("FZF_DEFAULT_OPTS", "--invalid-option-that-must-be-ignored"),
    );
    pty.until("Task");
    pty.settle();
    pty.send(b"q?jk");
    thread::sleep(Duration::from_millis(100));
    assert!(process.child.try_wait().unwrap().is_none());
    // Readline clear/yank, navigation while filtering, and both view directions.
    pty.send(b"\x01\x0b\x19\x15\x0e\x10");
    pty.settle();
    pty.send(b"\t");
    pty.until("244m All ");
    pty.settle();
    pty.captured.clear();
    pty.send(b"\x1b[Z");
    pty.until("244m Working ");
    pty.settle();
    pty.send(b"\x1b");
    pty.finish(&mut process);
}
#[test]
fn sidebar_exits_when_its_terminal_closes() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut pty = Pty::new();
    let mut process =
        pty.spawn(
            sandbox
                .command("ui")
                .args(["--session", "s", "--client", &sandbox.client]),
        );
    pty.until("Task");
    pty.settle();
    let target = process.target();
    // When Rex closes a pane its session leader (login) exits, which revokes the terminal.
    // Reads then fail immediately, and crossterm retries them forever.
    process.child.kill().unwrap();
    // Keep reading: the pulsing sidebar can fill the PTY, and the session leader's exit
    // then blocks until its pending output drains.
    let deadline = Instant::now() + Duration::from_secs(5);
    while process.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "Terminal session did not close");
        pty.drain();
        thread::sleep(Duration::from_millis(10));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    // SAFETY: kill with signal 0 only probes the test-owned UI child.
    while unsafe { libc::kill(target, 0) } == 0 {
        if Instant::now() >= deadline {
            // SAFETY: target is the test-owned UI child; don't leave it spinning.
            unsafe { libc::kill(target, libc::SIGKILL) };
            panic!("Sidebar outlived its closed terminal");
        }
        thread::sleep(Duration::from_millis(20));
    }
}
