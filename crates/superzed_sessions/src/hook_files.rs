//! Script e settings degli hook di claude, scritti nella data dir di superzed e
//! passati a claude con `--settings` (nessun file dell'utente viene toccato).
use crate::launch::shell_quote;
use anyhow::Context as _;
use std::path::{Path, PathBuf};

pub const HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "PermissionRequest",
    "PermissionDenied",
    "Stop",
    "StopFailure",
    "SessionEnd",
    "SubagentStart",
    "SubagentStop",
];

const HOOK_SH: &str = r#"#!/bin/sh
# superzed: inoltra il JSON di Claude Code al socket di superzed ($1 = canale)
if [ -z "${SUPERZED_NODE-}" ] || [ ! -S "${SUPERZED_HOOK_SOCK-}" ]; then
  cat >/dev/null 2>&1
  exit 0
fi
{ printf 'superzed1 %s %s %s\n' "$1" "$SUPERZED_NODE" "$SUPERZED_HOOK_TOKEN"; cat; } \
  | /usr/bin/nc -U -w 2 "$SUPERZED_HOOK_SOCK" >/dev/null 2>&1
exit 0
"#;

const STATUSLINE_SH: &str = r#"#!/bin/sh
# superzed: status line di claude -> socket di superzed, poi quella dell'utente
input=$(cat)
printf '%s' "$input" | sh "$(dirname "$0")/hook.sh" status
if [ -n "${SUPERZED_USER_STATUSLINE-}" ]; then
  printf '%s' "$input" | sh -c "$SUPERZED_USER_STATUSLINE"
fi
exit 0
"#;

/// Il `json_str` degli script che costruiscono JSON dagli argomenti (wait).
macro_rules! json_str_sh {
    () => {
        r#"# tutto a byte: in un locale UTF-8 sed rifiuta i byte non validi e non stampa niente
LC_ALL=C
export LC_ALL
# stdin -> stringa JSON: prima UTF-8 valido (via byte non validi e un carattere spezzato da
# head -c), poi via i caratteri di controllo (anche CR; restano tab e a capo), escape di \ " tab
json_str() {
  /usr/bin/iconv -f UTF-8 -t UTF-8 -c 2>/dev/null \
    | /usr/bin/tr -d '\000-\010\013-\037' \
    | /usr/bin/sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e "s/$(printf '\t')/\\\\t/g" \
    | /usr/bin/awk 'BEGIN { printf "\"" } { if (NR > 1) printf "%s", "\\n"; printf "%s", $0 } END { printf "\"" }'
}
"#
    };
}

/// Nome dello script delle attese, in `<dir>/bin`.
pub const WAIT_SCRIPT: &str = "superzed-wait";

const WAIT_SH: &str = concat!(
    r#"#!/bin/sh
# superzed-wait: chiede a superzed di registrare un'attesa e stampa la issue aperta
usage() {
  echo "usage: superzed-wait --on me|<who> --title T [--detail D]" >&2
}
if [ -z "${SUPERZED_NODE-}" ] || [ -z "${SUPERZED_HOOK_TOKEN-}" ] || [ ! -S "${SUPERZED_HOOK_SOCK-}" ]; then
  echo "superzed-wait: superzed not reachable (SUPERZED_NODE, the token or the socket is missing)" >&2
  exit 1
fi
"#,
    json_str_sh!(),
    r#"on="" title="" detail=""
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --on|--title|--detail)
      if [ $# -lt 2 ]; then echo "superzed-wait: missing value for $1" >&2; usage; exit 1; fi
      case "$1" in
        --on) on=$2 ;;
        --title) title=$2 ;;
        --detail) detail=$2 ;;
      esac
      shift 2 ;;
    *) echo "superzed-wait: unknown argument: $1" >&2; usage; exit 1 ;;
  esac
done
if [ -z "$on" ] || [ -z "$title" ]; then usage; exit 1; fi
body="{\"title\":$(printf '%s' "$title" | json_str),\"on\":$(printf '%s' "$on" | json_str)"
if [ -n "$detail" ]; then body="$body,\"detail\":$(printf '%s' "$detail" | json_str)"; fi
body="$body}"
# lo stato d'uscita di nc non conta: nc diversi escono 0 o no a timeout scaduto, conta la risposta
answer=$(printf 'superzed1 wait %s %s\n%s\n' "$SUPERZED_NODE" "$SUPERZED_HOOK_TOKEN" "$body" \
  | /usr/bin/nc -U -w "${SUPERZED_WAIT_TIMEOUT:-30}" "$SUPERZED_HOOK_SOCK" 2>/dev/null \
  | /usr/bin/head -n 1)
case "$answer" in
  "ok "*) echo "waiting registered: ${answer#ok }" ;;
  "error: "*) echo "superzed-wait: ${answer#error: }" >&2; exit 1 ;;
  "") echo "superzed-wait: no answer from superzed, the wait is NOT registered" >&2; exit 1 ;;
  *) echo "superzed-wait: unexpected answer from superzed: $answer" >&2; exit 1 ;;
esac
"#
);

/// Regola annunciata alle chat a SessionStart (lo stdout di un hook entra nel contesto).
pub const WAIT_RULE: &str = "Per segnalare un'attesa: `superzed-wait --on me --title \"…\" [--detail \"…\"]` (al posto di `me`, il nome di chi si aspetta). Usalo solo quando non puoi proseguire su un pezzo del lavoro perché serve una persona fuori da questa sessione: una credenziale o un accesso che manca, un via esplicito dell'owner a un merge o a un deploy, una risposta di un altro team. Non usarlo per attese su macchine, per domande di design o per cose rimandate. Quando l'attesa si scioglie, chiudi la issue con `gh issue close`.";

const WAIT_CONTEXT_FILE: &str = "wait-context.sh";

/// Nome dello script dei lock fra chat dello stesso repo, in `<dir>/bin`.
pub const LOCK_SCRIPT: &str = "superzed-lock";

/// Lock fra chat che lavorano nello stesso repo (lock per cartella, guardie git, coda dei lanci).
const LOCK_SH: &str = include_str!("superzed-lock.sh");

fn wait_context_script() -> String {
    format!(
        "#!/bin/sh\n# superzed: a SessionStart lo stdout dell'hook entra nel contesto della chat\ncat >/dev/null 2>&1\nif [ -n \"${{SUPERZED_NODE-}}\" ]; then\n  cat <<'SUPERZED_WAIT_RULE'\n{WAIT_RULE}\nSUPERZED_WAIT_RULE\nfi\nexit 0\n"
    )
}

pub fn hook_script() -> &'static str {
    HOOK_SH
}

pub fn statusline_script() -> &'static str {
    STATUSLINE_SH
}

pub fn settings_json(dir: &Path) -> serde_json::Value {
    let dir = dir.to_string_lossy();
    let hook = format!("sh {} hook", shell_quote(&format!("{dir}/hook.sh")));
    let mut hooks = serde_json::Map::new();
    let lock = |sub: &str, timeout: u32| {
        serde_json::json!({
            "type": "command",
            "command": format!("/bin/bash {} {sub}", shell_quote(&format!("{dir}/bin/{LOCK_SCRIPT}"))),
            "timeout": timeout,
        })
    };
    for event in HOOK_EVENTS {
        let mut commands = vec![serde_json::json!({ "type": "command", "command": hook })];
        if *event == "SessionStart" {
            let wait_context = format!("sh {}", shell_quote(&format!("{dir}/{WAIT_CONTEXT_FILE}")));
            commands.push(serde_json::json!({ "type": "command", "command": wait_context }));
            commands.push(lock("hook-session-start", 10));
        }
        if *event == "SessionEnd" {
            commands.push(lock("hook-session-end", 10));
        }
        let mut groups = vec![serde_json::json!({ "hooks": commands })];
        match *event {
            "PreToolUse" => {
                groups.push(serde_json::json!({ "matcher": "Edit|Write|MultiEdit|NotebookEdit", "hooks": [lock("hook-edit", 10)] }));
                // la coda dei lanci aspetta fino a 480 s: il timeout dell'hook deve restare sopra
                groups.push(serde_json::json!({ "matcher": "Bash", "hooks": [lock("hook-bash-pre", 540)] }));
            }
            // un comando fallito (test rossi, interrotto) arriva su PostToolUseFailure: anche lì
            // il lancio lascia il suo lock, o la coda resta ferma fino alla scadenza
            "PostToolUse" | "PostToolUseFailure" => {
                groups.push(serde_json::json!({ "matcher": "Bash", "hooks": [lock("hook-bash-post", 10)] }))
            }
            _ => {}
        }
        hooks.insert(event.to_string(), serde_json::Value::Array(groups));
    }
    // non inoltrato a superzed: questo hook sostituisce la creazione del worktree di claude
    hooks.insert(
        "WorktreeCreate".to_string(),
        serde_json::json!([{ "hooks": [lock("hook-worktree-create", 10)] }]),
    );
    serde_json::json!({
        "hooks": hooks,
        "statusLine": {
            "type": "command",
            "command": format!("sh {}", shell_quote(&format!("{dir}/statusline.sh"))),
        },
    })
}

fn write_if_changed(path: &Path, content: &str) -> anyhow::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    std::fs::write(path, content).with_context(|| format!("writing {}", path.display()))
}

/// Scrive i file degli hook in `dir` e gli script in `dir/bin`; ritorna il path di `settings.json`.
pub fn write_hook_files(dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    write_if_changed(&dir.join("hook.sh"), HOOK_SH)?;
    write_if_changed(&dir.join("statusline.sh"), STATUSLINE_SH)?;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    // lo script delle notifiche di una versione precedente non deve restare nel PATH delle chat
    match std::fs::remove_file(bin.join("superzed-notify")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => log::warn!("superzed: old superzed-notify not removed: {e}"),
        _ => {}
    }
    let wait = bin.join(WAIT_SCRIPT);
    write_if_changed(&wait, WAIT_SH)?;
    let lock = bin.join(LOCK_SCRIPT);
    write_if_changed(&lock, LOCK_SH)?;
    write_if_changed(&dir.join(WAIT_CONTEXT_FILE), &wait_context_script())?;
    // sempre, anche se il contenuto non e' cambiato: claude li esegue per nome dal PATH
    use std::os::unix::fs::PermissionsExt as _;
    for script in [&wait, &lock] {
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("permissions of {}", script.display()))?;
    }
    let settings = dir.join("settings.json");
    write_if_changed(&settings, &serde_json::to_string_pretty(&settings_json(dir))?)?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use std::io::Write as _;
    use superzed_ipc::{Channel, IpcServer};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn run(script: &Path, arg: Option<&str>, env: &[(&str, &str)], stdin: &str) -> std::process::Output {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(script);
        if let Some(a) = arg {
            cmd.arg(a);
        }
        cmd.env_clear().env("PATH", "/usr/bin:/bin");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn run_args(script: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> std::process::Output {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(script).args(args);
        cmd.env_clear().env("PATH", "/usr/bin:/bin");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // lo script puo' uscire prima di leggere tutto (errori, limite): pipe chiusa ammessa
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    }

    #[allow(clippy::disallowed_methods, reason="timeout di un test su socket reali: fuori dall'executor di gpui")]
    fn recv(rx: &smol::channel::Receiver<superzed_ipc::IpcMessage>) -> Option<superzed_ipc::IpcMessage> {
        smol::block_on(smol::future::or(async { rx.recv().await.ok() }, async {
            smol::Timer::after(Duration::from_secs(3)).await;
            None
        }))
    }

    #[test]
    fn settings_json_has_every_event_and_status_line() {
        let v = settings_json(Path::new("/data/claude"));
        for event in HOOK_EVENTS {
            let cmd = v["hooks"][event][0]["hooks"][0]["command"].as_str().unwrap();
            assert_eq!(cmd, "sh '/data/claude/hook.sh' hook", "{event}");
            assert_eq!(v["hooks"][event][0]["hooks"][0]["type"], "command");
        }
        assert_eq!(HOOK_EVENTS.len(), 13);
        assert_eq!(v["statusLine"]["type"], "command");
        assert_eq!(v["statusLine"]["command"], "sh '/data/claude/statusline.sh'");
    }

    #[test]
    fn settings_json_quotes_paths_with_spaces() {
        let v = settings_json(Path::new("/Users/u/Library/Application Support/it's"));
        assert_eq!(
            v["hooks"]["Stop"][0]["hooks"][0]["command"],
            "sh '/Users/u/Library/Application Support/it'\\''s/hook.sh' hook"
        );
    }

    #[test]
    fn write_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let settings = write_hook_files(dir.path()).unwrap();
        assert_eq!(settings, dir.path().join("settings.json"));
        let mtime = std::fs::metadata(dir.path().join("hook.sh")).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        write_hook_files(dir.path()).unwrap();
        assert_eq!(std::fs::metadata(dir.path().join("hook.sh")).unwrap().modified().unwrap(), mtime);
        let parsed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(parsed, settings_json(dir.path()));
    }

    #[test]
    fn hook_script_delivers_to_socket() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let sock = dir.path().join("s.sock");
        let (_server, rx) = IpcServer::start(sock.clone(), TOKEN.into()).unwrap();
        let out = run(
            &dir.path().join("hook.sh"),
            Some("hook"),
            &[("SUPERZED_NODE", "node-7"), ("SUPERZED_HOOK_SOCK", sock.to_str().unwrap()), ("SUPERZED_HOOK_TOKEN", TOKEN)],
            r#"{"hook_event_name":"Stop"}"#,
        );
        assert!(out.status.success());
        assert!(out.stdout.is_empty());
        let msg = recv(&rx).expect("messaggio");
        assert_eq!((msg.channel, msg.node_key.as_str()), (Channel::Hook, "node-7"));
        assert_eq!(msg.payload["hook_event_name"], "Stop");
    }

    #[test]
    fn hook_script_without_socket_exits_zero_fast() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let start = Instant::now();
        let out = run(&dir.path().join("hook.sh"), Some("hook"), &[], "{}");
        assert!(out.status.success() && out.stdout.is_empty());
        let out = run(
            &dir.path().join("hook.sh"),
            Some("hook"),
            &[("SUPERZED_NODE", "n"), ("SUPERZED_HOOK_SOCK", "/nonexistent/s.sock"), ("SUPERZED_HOOK_TOKEN", TOKEN)],
            "{}",
        );
        assert!(out.status.success() && out.stdout.is_empty());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    fn script_env(sock: &Path) -> [(&'static str, String); 3] {
        [("SUPERZED_NODE", "node-3".into()), ("SUPERZED_HOOK_SOCK", sock.to_str().unwrap().into()), ("SUPERZED_HOOK_TOKEN", TOKEN.into())]
    }

    #[test]
    fn statusline_forwards_and_runs_user_statusline() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let sock = dir.path().join("s.sock");
        let (_server, rx) = IpcServer::start(sock.clone(), TOKEN.into()).unwrap();
        let env = [("SUPERZED_NODE", "node-8"), ("SUPERZED_HOOK_SOCK", sock.to_str().unwrap()), ("SUPERZED_HOOK_TOKEN", TOKEN)];
        let input = r#"{"context_window":{"remaining_percentage":50}}"#;
        let out = run(&dir.path().join("statusline.sh"), None, &env, input);
        assert!(out.status.success());
        assert!(out.stdout.is_empty(), "senza status line utente non stampa nulla");
        let msg = recv(&rx).expect("status");
        assert_eq!(msg.channel, Channel::Status);
        assert_eq!(msg.payload["context_window"]["remaining_percentage"], 50);
        let mut env2 = env.to_vec();
        env2.push(("SUPERZED_USER_STATUSLINE", "cat"));
        let out = run(&dir.path().join("statusline.sh"), None, &env2, input);
        assert_eq!(String::from_utf8_lossy(&out.stdout), input, "la status line utente riceve lo stesso stdin");
        assert!(recv(&rx).is_some());
    }

    // Risponde (o no) al prossimo messaggio; ritorna il messaggio dopo la fine dello script, cosi'
    // senza risposta la connessione resta aperta finche' lo script non ha finito.
    fn answer_next_message(
        rx: smol::channel::Receiver<superzed_ipc::IpcMessage>,
        answer: Option<&'static str>,
    ) -> std::thread::JoinHandle<Option<superzed_ipc::IpcMessage>> {
        std::thread::spawn(move || {
            let msg = recv(&rx)?;
            if let (Some(answer), Some(reply)) = (answer, msg.reply.as_ref()) {
                reply.send(answer);
            }
            Some(msg)
        })
    }

    #[test]
    fn wait_script_sends_the_request_and_prints_the_issue() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let script = dir.path().join("bin").join(WAIT_SCRIPT);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o111, 0o111, "eseguibile");
        let sock = dir.path().join("s.sock");
        let (_server, rx) = IpcServer::start(sock.clone(), TOKEN.into()).unwrap();
        let responder = answer_next_message(rx, Some("ok #212 https://github.com/acme/acme_app/issues/212"));
        let env = script_env(&sock);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let out = run_args(
            &script,
            &["--on", "me", "--title", "Staging \"mailer\" API key", "--detail", "riga 1\nriga 2"],
            &env,
            "",
        );
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "waiting registered: #212 https://github.com/acme/acme_app/issues/212\n"
        );
        let msg = responder.join().unwrap().expect("attesa");
        assert_eq!((msg.channel, msg.node_key.as_str()), (Channel::Wait, "node-3"));
        assert_eq!(
            msg.payload,
            serde_json::json!({"title": "Staging \"mailer\" API key", "on": "me", "detail": "riga 1\nriga 2"})
        );
    }

    #[test]
    fn wait_script_fails_loudly() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let script = dir.path().join("bin").join(WAIT_SCRIPT);
        let out = run_args(&script, &["--on", "me", "--title", "x"], &[], "");
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("superzed not reachable"));

        let sock = dir.path().join("s.sock");
        let (_server, rx) = IpcServer::start(sock.clone(), TOKEN.into()).unwrap();
        let env = script_env(&sock);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let responder = answer_next_message(rx.clone(), Some("error: no GitHub remote: origin is not configured"));
        let out = run_args(&script, &["--on", "me", "--title", "x"], &env, "");
        responder.join().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "superzed-wait: no GitHub remote: origin is not configured\n"
        );

        // nc diversi escono 0 o no senza risposta: lo script deve fallire in entrambi i casi
        let responder = answer_next_message(rx, None);
        let mut slow_env = env.clone();
        slow_env.push(("SUPERZED_WAIT_TIMEOUT", "1"));
        let out = run_args(&script, &["--on", "me", "--title", "x"], &slow_env, "");
        responder.join().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "superzed-wait: no answer from superzed, the wait is NOT registered\n"
        );

        for args in [&["--on", "me"][..], &["--title", "x"][..], &[][..]] {
            let out = run_args(&script, args, &env, "");
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("usage: superzed-wait"), "{args:?}");
        }
    }

    #[test]
    fn session_start_announces_the_wait_rule() {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let settings = settings_json(dir.path());
        let start = settings["hooks"]["SessionStart"][0]["hooks"].as_array().unwrap();
        assert_eq!(start.len(), 3, "inoltro, regola delle attese, lock");
        assert!(start[1]["command"].as_str().unwrap().contains("wait-context.sh"));
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"].as_array().unwrap().len(), 1);
        let script = dir.path().join("wait-context.sh");
        let out = run_args(&script, &[], &[("SUPERZED_NODE", "node-3")], "{}");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{WAIT_RULE}\n"));
        let out = run_args(&script, &[], &[], "{}");
        assert!(out.status.success() && out.stdout.is_empty(), "fuori da un nodo non stampa niente");
        assert!(WAIT_RULE.contains("superzed-wait --on me --title") && WAIT_RULE.contains("gh issue close"));
    }

    #[test]
    fn settings_json_wires_the_session_locks() {
        let v = settings_json(Path::new("/data/claude"));
        let lock = |sub: &str| format!("/bin/bash '/data/claude/bin/superzed-lock' {sub}");
        let pre = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 3);
        assert_eq!(pre[1]["matcher"], "Edit|Write|MultiEdit|NotebookEdit");
        assert_eq!(pre[1]["hooks"][0]["command"], lock("hook-edit"));
        assert_eq!(pre[2]["matcher"], "Bash");
        assert_eq!(pre[2]["hooks"][0]["command"], lock("hook-bash-pre"));
        assert!(pre[2]["hooks"][0]["timeout"].as_u64().unwrap() > 480, "la coda dei lanci aspetta fino a 480 s");
        assert_eq!(v["hooks"]["PostToolUse"][1]["hooks"][0]["command"], lock("hook-bash-post"));
        assert_eq!(v["hooks"]["PostToolUseFailure"][1]["hooks"][0]["command"], lock("hook-bash-post"));
        assert_eq!(v["hooks"]["SessionStart"][0]["hooks"][2]["command"], lock("hook-session-start"));
        assert_eq!(v["hooks"]["SessionEnd"][0]["hooks"][1]["command"], lock("hook-session-end"));
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 1, "gli altri eventi restano solo inoltrati");
        assert_eq!(v["hooks"]["WorktreeCreate"][0]["hooks"][0]["command"], lock("hook-worktree-create"));
        assert_eq!(v["hooks"]["WorktreeCreate"].as_array().unwrap().len(), 1, "non inoltrato: non e' in HOOK_EVENTS");
    }

    #[allow(clippy::disallowed_methods, reason="test sincrono su processi reali: non gira sull'executor di gpui")]
    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn lock(script: &Path, sub: &str, stdin: &serde_json::Value) -> String {
        let mut child = Command::new("/bin/bash")
            .arg(script)
            .arg(sub)
            .env_clear()
            .env("PATH", LOCK_TEST_PATH)
            .env("HOME", script.parent().unwrap())
            .env("SUPERZED_LOCK_WAIT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{sub}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    const LOCK_TEST_PATH: &str = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";

    fn denied(out: &str) -> bool {
        out.contains("\"permissionDecision\":\"deny\"")
    }

    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn lock_run(script: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> std::process::Output {
        let mut cmd = Command::new("/bin/bash");
        cmd.arg(script).args(args);
        cmd.env_clear()
            .env("PATH", LOCK_TEST_PATH)
            .env("HOME", script.parent().unwrap())
            .env("SUPERZED_LOCK_WAIT", "0");
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // lo script puo' uscire senza leggere stdin: pipe chiusa ammessa
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    }

    #[allow(clippy::disallowed_methods, reason="controlla che jq ci sia: test sincrono")]
    fn lock_tools_missing() -> bool {
        let found = |tool: &str| {
            Command::new("/bin/sh")
                .args(["-c", &format!("command -v {tool}")])
                .env_clear()
                .env("PATH", LOCK_TEST_PATH)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !found("jq") || !found("perl") {
            eprintln!("jq o perl assenti: superzed-lock non ferma niente, test saltato");
            return true;
        }
        false
    }

    /// Gli hook installati e un repo con un commit, il branch `feat` e il worktree `.worktrees/w`.
    fn lock_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        write_hook_files(dir.path()).unwrap();
        let script = dir.path().join("bin").join(LOCK_SCRIPT);
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "a").unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "init"]);
        git(&repo, &["branch", "feat"]);
        git(&repo, &["worktree", "add", "-q", ".worktrees/w", "-b", "wt"]);
        let repo = repo.canonicalize().unwrap();
        (dir, script, repo)
    }

    fn bash_input(cwd: &Path, sid: &str, cmd: &str) -> serde_json::Value {
        serde_json::json!({"session_id": sid, "cwd": cwd, "tool_input": {"command": cmd}})
    }

    /// Un comando a mano (`superzed-lock build ...`) lanciato da `cwd`.
    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn lock_in(cwd: &Path, script: &Path, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
        let mut cmd = Command::new("/bin/bash");
        cmd.arg(script).args(args).current_dir(cwd);
        cmd.env_clear().env("PATH", LOCK_TEST_PATH).env("HOME", script.parent().unwrap());
        for (key, value) in env {
            cmd.env(key, value);
        }
        cmd.stdin(Stdio::null()).output().unwrap()
    }

    // Risponde come cargo a `locate-project` e `metadata`, leggendo `fake-metadata.json` accanto al
    // `Cargo.toml` trovato risalendo dalla cartella corrente; ogni chiamata lascia una riga nel log.
    const FAKE_CARGO: &str = r#"#!/bin/bash
[ -n "${FAKE_CARGO_LOG-}" ] && echo "$*" >> "$FAKE_CARGO_LOG"
dir="$PWD"
while [ "$dir" != "/" ] && [ ! -f "$dir/Cargo.toml" ]; do dir="$(dirname "$dir")"; done
[ -f "$dir/Cargo.toml" ] || { echo "error: could not find Cargo.toml" >&2; exit 101; }
case "$1" in
  locate-project) echo "$dir/Cargo.toml" ;;
  metadata) cat "$dir/fake-metadata.json" ;;
  *) exit 1 ;;
esac
"#;

    fn fake_cargo(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let cargo = dir.join("fake-cargo");
        std::fs::write(&cargo, FAKE_CARGO).unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        cargo
    }

    fn workspace(root: &Path, build: &Path, target: &Path, packages: &[&str]) {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let packages: Vec<_> = packages.iter().map(|name| serde_json::json!({"name": name})).collect();
        let metadata = serde_json::json!({
            "workspace_root": root, "build_directory": build, "target_directory": target, "packages": packages,
        });
        std::fs::write(root.join("fake-metadata.json"), metadata.to_string()).unwrap();
    }

    #[test]
    fn lock_script_keeps_chats_apart() {
        if lock_tools_missing() {
            return;
        }
        let (_dir, script, repo) = lock_repo();
        let r = repo.to_str().unwrap();
        let edit = |sid: &str, file: &str| {
            lock(&script, "hook-edit", &serde_json::json!({"session_id": sid, "cwd": r, "tool_input": {"file_path": format!("{r}/{file}")}}))
        };
        let bash = |sid: &str, cmd: &str| {
            serde_json::json!({"session_id": sid, "cwd": r, "tool_input": {"command": cmd}})
        };

        // lock sulla cartella: la seconda chat viene fermata col nome di chi lo tiene
        assert!(!denied(&edit("chat-a", "src/a.rs")));
        assert!(!denied(&edit("chat-a", "src/a.rs")), "il proprio lock non ferma");
        let out = edit("chat-b", "src/b.rs");
        assert!(denied(&out) && out.contains("edit:src") && out.contains("chat-a"), "{out}");
        assert!(!denied(&edit("chat-b", "docs/x.md")), "docs/ e i .md restano liberi");
        assert!(!denied(&edit("chat-b", ".worktrees/w/src/a.rs")), "un worktree non prende lock");

        // guardie git nel checkout principale
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git checkout -b x"))));
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git switch feat"))));
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git checkout main"))));
        let in_worktree = format!("cd {r}/.worktrees/w && git checkout -b y");
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-b", &in_worktree))));
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git stash"))));
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git add -A"))));
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "git add src/b.rs"))));
        let mention = "git add src/b.rs && git commit -m 'avoid git add -A, cargo test passes'";
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-b", mention))), "il testo tra apici non conta");

        // lanci pesanti uno alla volta; il lock si lascia a fine comando
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-a", "cargo test -p x"))));
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "cargo test"))));
        lock(&script, "hook-bash-post", &bash("chat-a", "git status"));
        assert!(denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "cargo test"))), "un altro comando non libera la coda");
        lock(&script, "hook-bash-post", &bash("chat-a", "cargo test -p x"));
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-b", "cargo test"))));

        // a fine chat i lock si lasciano
        lock(&script, "hook-session-end", &serde_json::json!({"session_id": "chat-a", "cwd": r}));
        assert!(!denied(&edit("chat-b", "src/b.rs")));

        // a inizio chat una riga solo se il checkout principale non è sul branch principale
        let start = serde_json::json!({"session_id": "chat-c", "cwd": r});
        assert_eq!(lock(&script, "hook-session-start", &start), "");
        git(&repo, &["checkout", "-q", "feat"]);
        assert!(lock(&script, "hook-session-start", &start).contains("«feat»"));
        git(&repo, &["checkout", "-q", "main"]);

        // .superzed/lock.conf con `off` spegne tutto
        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        std::fs::write(repo.join(".superzed/lock.conf"), "off\n").unwrap();
        assert!(!denied(&edit("chat-d", "src/a.rs")));
        assert!(!denied(&lock(&script, "hook-bash-pre", &bash("chat-d", "git switch feat"))));
    }

    #[test]
    fn lock_script_refuses_new_worktrees() {
        if lock_tools_missing() {
            return;
        }
        let (_dir, script, repo) = lock_repo();
        let pre = |sid: &str, cmd: &str| lock(&script, "hook-bash-pre", &bash_input(&repo, sid, cmd));
        for cmd in ["git worktree add ../x", "git -C . worktree add -b y ../y", "cd .worktrees/w && git worktree add ../z"] {
            let out = pre("chat-a", cmd);
            assert!(denied(&out) && out.contains("Niente worktree nuovi") && out.contains("su main"), "{cmd}: {out}");
        }
        for cmd in [
            "git worktree list",
            "git worktree remove .worktrees/w",
            "git worktree prune",
            "git commit -m 'never run git worktree add here'",
        ] {
            assert!(!denied(&pre("chat-a", cmd)), "{cmd}");
        }
        for cmd in ["git checkout -b x", "git switch feat", "git checkout --detach HEAD"] {
            let out = pre("chat-a", cmd);
            assert!(denied(&out) && !out.contains("worktree"), "{cmd}: {out}");
        }

        // un repo col suo dev-lock.sh tiene i suoi lock, ma il divieto vale anche li'
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(repo.join(".claude/settings.json"), r#"{"hooks":"scripts/dev-lock.sh"}"#).unwrap();
        assert!(denied(&pre("chat-a", "git worktree add ../x")));
        let edit = |sid: &str| {
            let input = serde_json::json!({"session_id": sid, "cwd": repo, "tool_input": {"file_path": repo.join("src/a.rs")}});
            lock(&script, "hook-edit", &input)
        };
        assert!(!denied(&edit("chat-a")) && !denied(&edit("chat-b")), "i lock li gestisce dev-lock.sh");
        assert!(!denied(&pre("chat-b", "git switch feat")), "anche le regole sul branch");

        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        std::fs::write(repo.join(".superzed/lock.conf"), "off\n").unwrap();
        assert!(!denied(&pre("chat-a", "git worktree add ../x")), "`off` spegne anche il divieto sul comando git");
    }

    #[test]
    fn lock_script_registers_build_dirs() {
        if lock_tools_missing() {
            return;
        }
        let (dir, script, repo) = lock_repo();
        let data = dir.path().canonicalize().unwrap();
        let cargo = fake_cargo(&data);
        let cargo_log = data.join("cargo.log");
        let app = data.join("acme_app");
        let (build, target) = (data.join("build/ab/cd"), data.join("target"));
        workspace(&app, &build, &target, &["acme-app"]);
        let env = [("SUPERZED_LOCK_CARGO", cargo.to_str().unwrap()), ("FAKE_CARGO_LOG", cargo_log.to_str().unwrap())];
        let hook = |sub: &str, cwd: &Path, cmd: &str, env: &[(&str, &str)]| {
            let out = lock_run(&script, &[sub], env, &bash_input(cwd, "chat-a", cmd).to_string());
            assert!(out.status.success() && out.stdout.is_empty(), "{sub}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let registry = || std::fs::read_to_string(data.join("build-dirs")).unwrap_or_default();
        let cargo_calls = || std::fs::read_to_string(&cargo_log).unwrap_or_default().lines().count();

        // lanciare cargo in una cartella esegue cio' che il repo configura: gli hook lo fanno solo
        // dopo che la chat ha lanciato cargo li', mai all'avvio o dopo un comando qualunque
        hook("hook-session-start", &app, "", &env);
        hook("hook-bash-post", &app, "ls && git commit -m 'cargo build'", &env);
        assert_eq!((registry().as_str(), cargo_calls()), ("", 0));

        hook("hook-bash-post", &app, "cargo test -p acme-app", &env);
        assert_eq!(registry(), format!("{}\t{}\t{}\n", app.display(), build.display(), target.display()));
        hook("hook-bash-post", &app.join("src"), "cd . && RUSTFLAGS=-g cargo build", &env);
        assert_eq!(registry().lines().count(), 1, "un workspace, una riga");
        let calls = cargo_calls();
        hook("hook-bash-post", &app.join("src"), "cargo build", &env);
        hook("hook-bash-post", &app, "cargo build", &env);
        assert_eq!(cargo_calls(), calls, "per una cartella gia' vista cargo non riparte");

        let plain = data.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        hook("hook-bash-post", &plain, "cargo install acme-tool", &env);
        let calls = cargo_calls();
        hook("hook-bash-post", &plain, "cargo install acme-tool", &env);
        assert_eq!((registry().lines().count(), cargo_calls()), (1, calls), "fuori da un workspace: niente riga, una sola domanda");

        let other = data.join("other_app");
        workspace(&other, &data.join("build/ef/gh"), &target, &["other-app"]);
        hook("hook-bash-post", &other, "cargo check", &[("SUPERZED_LOCK_CARGO", "/nonexistent/cargo")]);
        assert_eq!(registry().lines().count(), 1, "senza cargo non si registra e non si ferma niente");
        hook("hook-bash-post", &other, "cargo check", &env);
        assert_eq!(registry().lines().count(), 2, "tornato cargo, il workspace si registra");

        workspace(&repo.join("crate_x"), &data.join("build/ij/kl"), &target, &["crate-x"]);
        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        std::fs::write(repo.join(".superzed/lock.conf"), "off\n").unwrap();
        hook("hook-bash-post", &repo.join("crate_x"), "cargo build", &env);
        assert_eq!(registry().lines().count(), 2, "un repo con `off` resta fuori dal registro");
    }

    #[test]
    fn lock_script_guards_build_dirs() {
        if lock_tools_missing() {
            return;
        }
        let (dir, script, repo) = lock_repo();
        let pre = |cwd: &Path, cmd: &str| lock(&script, "hook-bash-pre", &bash_input(cwd, "chat-a", cmd));
        for cmd in [
            "CARGO_TARGET_DIR=/tmp/x cargo build",
            "export CARGO_TARGET_DIR=/tmp/x",
            "env CARGO_BUILD_BUILD_DIR=/tmp/x cargo test",
            "cargo build --target-dir /tmp/x",
            "cargo test --target-dir=/tmp/x",
            "cargo build --config build.target-dir=/tmp/x",
            "cargo build --config=build.build-dir=/tmp/x",
            "cd src && CARGO_BUILD_TARGET_DIR=../x cargo check",
        ] {
            let out = pre(&repo, cmd);
            assert!(denied(&out) && out.contains("Le build vanno nella cartella del progetto"), "{cmd}: {out}");
            assert!(out.contains("superzed-lock build temp"), "il messaggio dice come fare: {out}");
        }
        let out = pre(&repo, "CARGO_TARGET_DIR=\"/tmp/x y\" cargo build");
        assert!(denied(&out) && out.contains("senza apici"), "{out}");
        for cmd in [
            "cargo build",
            "cargo build --target x86_64-unknown-linux-gnu",
            "CARGO_TARGET_DIR= cargo build",
            "git commit -m 'drop CARGO_TARGET_DIR=/tmp/x'",
            "echo \"cargo build --target-dir /tmp/x\"",
            "rsync --target-dir /tmp/x a b",
        ] {
            assert!(!denied(&pre(&repo, cmd)), "{cmd}");
        }
        assert!(denied(&pre(dir.path(), "CARGO_TARGET_DIR=/tmp/x cargo build")), "vale anche fuori da un repo git");
        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        std::fs::write(repo.join(".superzed/lock.conf"), "off\n").unwrap();
        assert!(!denied(&pre(&repo, "CARGO_TARGET_DIR=/tmp/x cargo build")), "`off` spegne anche questa guardia");
    }

    #[test]
    fn lock_script_hands_out_temp_build_dirs() {
        if lock_tools_missing() {
            return;
        }
        let (dir, script, _repo) = lock_repo();
        let data = dir.path().canonicalize().unwrap();
        let cargo = fake_cargo(&data);
        let app = data.join("acme_app");
        let build = data.join("build/ab/cd");
        workspace(&app, &build, &data.join("target"), &["acme-app"]);
        let env = |chat: &'static str| [("SUPERZED_LOCK_CARGO", cargo.to_str().unwrap()), ("CLAUDE_CODE_SESSION_ID", chat)];
        let text = |out: &std::process::Output| format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let pre = |sid: &str, cmd: &str| lock(&script, "hook-bash-pre", &bash_input(&app, sid, cmd));

        let out = lock_in(&app, &script, &["build", "temp", "review"], &env("chat-aaaa1111"));
        assert!(out.status.success(), "{}", text(&out));
        let temp = build.join("superzed-temp/chat-aaa-1");
        let t = temp.display();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("Cartella: {t}\nPrefisso: CARGO_TARGET_DIR={t} CARGO_BUILD_BUILD_DIR={t}\nA fine lavoro: superzed-lock build lascia {t}\n")
        );
        let info = std::fs::read_to_string(temp.join("info")).unwrap();
        let info: Vec<_> = info.lines().collect();
        assert_eq!((info[0], info[2]), ("chat-aaaa1111", "review"));
        assert!(info[1].parse::<u64>().unwrap() > 1_700_000_000);
        let tag = std::fs::read_to_string(build.join("CACHEDIR.TAG")).unwrap();
        assert!(tag.starts_with("Signature: 8a477f597d28d172789f06886806bc55\n") && tag.contains("cargo"), "{tag}");
        let out = lock_in(&app, &script, &["build", "temp", "second try"], &env("chat-aaaa1111"));
        assert!(String::from_utf8_lossy(&out.stdout).contains("superzed-temp/chat-aaa-2\n"), "{}", text(&out));
        let second = build.join("superzed-temp/chat-aaa-2");

        // col prefisso stampato il comando passa, anche da un'altra chat, e la temporanea resta viva
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(temp.join("info")).unwrap().set_modified(hour_ago).unwrap();
        let with_prefix = format!("CARGO_TARGET_DIR={t} CARGO_BUILD_BUILD_DIR={t} cargo build");
        assert!(!denied(&pre("chat-bbbb2222", &with_prefix)));
        let touched = std::fs::metadata(temp.join("info")).unwrap().modified().unwrap();
        assert!(touched > hour_ago + Duration::from_secs(1800), "l'uso aggiorna info");
        assert!(denied(&pre("chat-aaaa1111", &format!("CARGO_TARGET_DIR={t}/deeper cargo build"))), "solo la temporanea, non cio' che contiene");

        let out = lock_in(&app, &script, &["build", "lascia", temp.to_str().unwrap()], &env("chat-bbbb2222"));
        assert!(out.status.code() == Some(1) && temp.exists(), "non e' sua: {}", text(&out));
        let out = lock_in(&app, &script, &["build", "lascia", temp.to_str().unwrap()], &env("chat-aaaa1111"));
        assert!(out.status.success() && !temp.exists(), "{}", text(&out));
        assert!(denied(&pre("chat-aaaa1111", &with_prefix)), "lasciata: il percorso non vale piu'");
        let out = lock_in(&app, &script, &["build", "lascia", second.to_str().unwrap(), "--forza"], &env("chat-bbbb2222"));
        assert!(out.status.success() && !second.exists(), "{}", text(&out));
        let out = lock_in(&app, &script, &["build", "lascia", app.to_str().unwrap()], &env("chat-aaaa1111"));
        assert!(out.status.code() == Some(1) && app.join("Cargo.toml").exists(), "non e' una temporanea: {}", text(&out));

        // a fine chat spariscono le temporanee della chat, non quelle delle altre
        lock_in(&app, &script, &["build", "temp", "mine"], &env("chat-aaaa1111"));
        lock_in(&app, &script, &["build", "temp", "theirs"], &env("chat-bbbb2222"));
        let (mine, theirs) = (build.join("superzed-temp/chat-aaa-1"), build.join("superzed-temp/chat-bbb-1"));
        assert!(mine.exists() && theirs.exists());
        let end = serde_json::json!({"session_id": "chat-aaaa1111", "cwd": app});
        lock_run(&script, &["hook-session-end"], &[("SUPERZED_LOCK_CARGO", "/nonexistent/cargo")], &end.to_string());
        assert!(!mine.exists() && theirs.exists());

        let out = lock_in(&app, &script, &["build", "temp", "x"], &[("SUPERZED_LOCK_CARGO", cargo.to_str().unwrap())]);
        assert_eq!(out.status.code(), Some(2), "senza id della chat: {}", text(&out));
        let out = lock_in(&data, &script, &["build", "temp", "x"], &env("chat-aaaa1111"));
        assert_eq!(out.status.code(), Some(1), "fuori da un workspace: {}", text(&out));
        let spaced = data.join("spaced_app");
        workspace(&spaced, &data.join("build dir/x"), &data.join("target"), &["spaced-app"]);
        let out = lock_in(&spaced, &script, &["build", "temp", "x"], &env("chat-aaaa1111"));
        assert!(out.status.code() == Some(1) && text(&out).contains("spazi"), "{}", text(&out));
    }

    #[test]
    fn worktree_create_hook_always_refuses() {
        let (dir, script, repo) = lock_repo();
        let empty_path = dir.path().join("empty-path");
        std::fs::create_dir_all(&empty_path).unwrap();
        let refuses = |cwd: &Path, path: &str| {
            let input = serde_json::json!({"session_id": "chat-a", "cwd": cwd, "hook_event_name": "WorktreeCreate", "name": "acme"});
            let out = lock_run(&script, &["hook-worktree-create"], &[("PATH", path)], &input.to_string());
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{stderr}");
            assert!(stderr.contains("Niente worktree nuovi"), "{stderr}");
            assert!(out.stdout.is_empty(), "nessun percorso su stdout: claude lo prenderebbe per il worktree");
        };
        refuses(&repo, LOCK_TEST_PATH);
        refuses(&repo, empty_path.to_str().unwrap());
        refuses(dir.path(), LOCK_TEST_PATH);
        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        std::fs::write(repo.join(".superzed/lock.conf"), "off\n").unwrap();
        refuses(&repo, LOCK_TEST_PATH);
    }
}
