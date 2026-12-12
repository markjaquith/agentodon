#![allow(dead_code)]
use agentodon::{control, state};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;
static SEQUENCE: AtomicUsize = AtomicUsize::new(0);

/// Every executable and service is isolated. This shim never contacts a real Rex server.
pub struct Sandbox {
    pub directory: tempfile::TempDir,
    pub client: String,
    pub rex: PathBuf,
}
impl Sandbox {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let client = format!(
            "agentodon-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let rex = directory.path().join("rex");
        fs::write(
            &rex,
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$AD_LOG"
case "$1" in
--autostart=false) cat "$AD_AUTO_EVENTS" ;;
 client)
  if [ -f "$AD_CLIENTS" ]; then cat "$AD_CLIENTS"; else printf '{"clients":[{"client_id":"%s","info":{"kind":"app"}}]}\n' "$AD_CLIENT"; fi ;;
do)
 if [ "$2" = -s ]; then
  : > "$AD_LAYOUT_STARTED"
  trap 'kill "$sleeper" 2>/dev/null; rm -f "$AD_LAYOUT_STARTED"; exit 0' TERM
  while :; do sleep 1 & sleeper=$!; wait "$sleeper"; done
 else
  cat "$AD_EVENTS"; exec sleep 60
 fi ;;
-C)
 if [ "$4" = agentodon_autostart_config ]; then
  printf '%s\n' '{"enabled":true}'
 elif [ "$4" = agentodon_sidebar_config ]; then
  if [ -f "$AD_CATALOG" ]; then cat "$AD_CATALOG"; else printf '%s\n' '{"bars":[{"id":"agents","title":"Agents","kind":"agents","visible":false}]}'; fi
 else printf '%s\n' '{"bindings":[{"keys":["cmd+shift+b"],"action":"agents_toggle"}]}'
 fi ;;
api)
 method=''
 for part in "$@"; do
  case "$part" in session.*|block.close) method="$part" ;; esac
 done
  case "$method" in
  session.list_clients)
   if [ -f "$AD_CLIENTS" ]; then cat "$AD_CLIENTS"; else printf '{"clients":[{"client_id":"%s","info":{"kind":"app"}}]}\n' "$AD_CLIENT"; fi ;;
 session.view)
  if [ -f "$AD_LAYOUT_STARTED" ]; then cat "$AD_SIDEBAR_VIEW"; else cat "$AD_VIEW"; fi ;;
 session.new_layer) printf '%s\n' '{"layer_id":"popup","block_ids":["picker"],"revision":2}' ;;
 *) printf '{}\n' ;;
 esac ;;
block)
 case "$7" in
 size) printf '%s\n' '{"columns":80,"rows":30}' ;;
 process) printf '{"foreground":{"cwd":"%s"}}\n' "$AD_CWD" ;;
 esac ;;
config)
 if [ "$2" = check ] && [ "$AD_CONFIG_FAIL" = 1 ]; then printf 'invalid config\n' >&2; exit 1; fi ;;
*) printf '{}\n' ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
        let sandbox = Self {
            directory,
            client,
            rex,
        };
        let view = json!({"session_id":"s","label":"Project","revision":1,"active_window_id":"w","windows":[{"window_id":"w","label":"Task","focused_block_id":"shell","layers":[{"layer_id":"tiled","kind":"tiled","layout":{"split":{"split_id":"work-split","direction":"horizontal","ratio":0.5,"before":{"block_id":"agent","rect":[0,0,0.5,1]},"after":{"block_id":"shell","rect":[0.5,0,0.5,1]}}},"blocks":[{"block_id":"agent","label":"shell","creator_name":"com.superlogical.terminal"},{"block_id":"shell","label":"shell","creator_name":"com.superlogical.terminal"}]}]}]});
        sandbox.set_view(&view);
        let mut sidebar_view = view.clone();
        let layer = &mut sidebar_view["windows"][0]["layers"][0];
        let work = layer["layout"].clone();
        layer["layout"] = json!({"split":{"split_id":"sidebar-split","direction":"horizontal","ratio":0.2,"before":{"block_id":"sidebar"},"after":work}});
        layer["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"block_id":"sidebar","label":"Agents"}));
        fs::write(
            sandbox.directory.path().join("sidebar-view"),
            sidebar_view.to_string(),
        )
        .unwrap();
        let events = [
            json!({"type":"reset"}),
            json!({"type":"session","view":view}),
            json!({"type":"block","session_id":"s","block_id":"agent","info":{"process":{"foreground":{"name":"pi"},"last_exit":null},"status":{"records":[{"app":"pi","state":"working"}]}}}),
            json!({"type":"ready"}),
        ];
        fs::write(
            sandbox.directory.path().join("events"),
            events.iter().map(|v| format!("{v}\n")).collect::<String>(),
        )
        .unwrap();
        sandbox
    }
    pub fn configure_visible_agents(&self) {
        fs::write(
            self.directory.path().join("catalog"),
            json!({"bars":[{"id":"agents","title":"Agents","kind":"agents","visible":true}]})
                .to_string(),
        )
        .unwrap();
    }
    pub fn command(&self, action: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentodon"));
        command.arg(action);
        command
            .env("AGENTODON_REX", &self.rex)
            .env(
                "AGENTODON_STATE_DIR",
                self.directory.path().join("state/agentodon"),
            )
            .env("AD_CLIENT", &self.client)
            .env("AD_CLIENTS", self.directory.path().join("clients"))
            .env("AD_LOG", self.directory.path().join("calls"))
            .env("AD_EVENTS", self.directory.path().join("events"))
            .env("AD_AUTO_EVENTS", self.directory.path().join("auto-events"))
            .env("AD_VIEW", self.directory.path().join("view"))
            .env("AD_CWD", self.directory.path())
            .env("AD_CATALOG", self.directory.path().join("catalog"))
            .env(
                "AD_LAYOUT_STARTED",
                self.directory.path().join("layout-started"),
            )
            .env(
                "AD_SIDEBAR_VIEW",
                self.directory.path().join("sidebar-view"),
            )
            .env_remove("REX_SESSION")
            .env_remove("REX_CLIENT");
        command
    }
    pub fn set_view(&self, view: &Value) {
        fs::write(self.directory.path().join("view"), view.to_string()).unwrap();
    }
    pub fn view(&self) -> Value {
        serde_json::from_slice(&fs::read(self.directory.path().join("view")).unwrap()).unwrap()
    }
    pub fn calls(&self) -> String {
        fs::read_to_string(self.directory.path().join("calls")).unwrap_or_default()
    }
    pub fn start(&self) -> OwnedService {
        let error = fs::File::create(self.directory.path().join("service-errors")).unwrap();
        let child = self
            .command("serve")
            .args(["--session", "s", "--client", &self.client, "--no-attach"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(error)
            .spawn()
            .unwrap();
        let mut service = OwnedService {
            child,
            client: self.client.clone(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(
                service.child.try_wait().unwrap().is_none(),
                "Service exited: {}",
                fs::read_to_string(self.directory.path().join("service-errors")).unwrap()
            );
            if control::request(&self.client, json!({"command":"inspect"}))
                .is_ok_and(|v| v["connected"] == true)
            {
                break;
            }
            assert!(Instant::now() < deadline, "Service not ready");
            thread::sleep(Duration::from_millis(20));
        }
        service
    }
}
pub struct OwnedService {
    pub child: Child,
    client: String,
}
impl Drop for OwnedService {
    fn drop(&mut self) {
        let _ = control::request(&self.client, json!({"command":"quit"}));
        if self
            .child
            .wait_timeout(Duration::from_secs(3))
            .ok()
            .flatten()
            .is_none()
        {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if let Ok(path) = state::socket_path(&self.client) {
            let _ = fs::remove_file(path);
        }
    }
}
