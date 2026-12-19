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

/// Nome dello script che tiene sotto un tetto le cartelle di build di cargo, in `<dir>/bin`.
pub const BUILD_CLEAN_SCRIPT: &str = "superzed-build-clean";

/// La pulizia delle cartelle di build: la lancia `superzed-lock` a fine chat.
const BUILD_CLEAN_PL: &str = include_str!("superzed-build-clean.pl");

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
    let build_clean = bin.join(BUILD_CLEAN_SCRIPT);
    write_if_changed(&build_clean, BUILD_CLEAN_PL)?;
    write_if_changed(&dir.join(WAIT_CONTEXT_FILE), &wait_context_script())?;
    // sempre, anche se il contenuto non e' cambiato: claude li esegue per nome dal PATH
    use std::os::unix::fs::PermissionsExt as _;
    for script in [&wait, &lock, &build_clean] {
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
  metadata)
    # come il cargo vero, la variabile d'ambiente vince sulla configurazione del progetto
    if [ -n "${CARGO_BUILD_BUILD_DIR-}" ]; then
      jq -c --arg b "$CARGO_BUILD_BUILD_DIR" '.build_directory=$b' "$dir/fake-metadata.json"
    else
      cat "$dir/fake-metadata.json"
    fi ;;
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
        // un --config tra apici non si puo' leggere: e' la forma che cargo chiede per un percorso
        for cmd in ["cargo build --config 'build.target-dir=\"/tmp/x\"'", "cargo build --config=\"build.build-dir='/tmp/x'\""] {
            let out = pre(&repo, cmd);
            assert!(denied(&out) && out.contains("senza apici"), "{cmd}: {out}");
        }
        for cmd in [
            "cargo build",
            "cargo build --target x86_64-unknown-linux-gnu",
            "CARGO_TARGET_DIR= cargo build",
            "git commit -m 'drop CARGO_TARGET_DIR=/tmp/x'",
            "echo \"cargo build --target-dir /tmp/x\"",
            "rsync --target-dir /tmp/x a b",
            "cargo build --config net.offline=true",
            "git commit -m \"cargo build --config 'build.target-dir=x'\"",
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

        // a fine chat spariscono le temporanee della chat, non quelle delle altre (anche senza
        // cargo: le toglie la pulizia staccata, prima di chiedere qualcosa a cargo)
        lock_in(&app, &script, &["build", "temp", "mine"], &env("chat-aaaa1111"));
        lock_in(&app, &script, &["build", "temp", "theirs"], &env("chat-bbbb2222"));
        let (mine, theirs) = (build.join("superzed-temp/chat-aaa-1"), build.join("superzed-temp/chat-bbb-1"));
        assert!(mine.exists() && theirs.exists());
        let end = serde_json::json!({"session_id": "chat-aaaa1111", "cwd": app});
        lock_run(&script, &["hook-session-end"], &[("SUPERZED_LOCK_CARGO", "/nonexistent/cargo")], &end.to_string());
        wait_until("la temporanea della chat finita", || !mine.exists());
        wait_until("la pulizia staccata finisce", || !data.join("build-clean.lock").exists());
        assert!(theirs.exists());

        let out = lock_in(&app, &script, &["build", "temp", "x"], &[("SUPERZED_LOCK_CARGO", cargo.to_str().unwrap())]);
        assert_eq!(out.status.code(), Some(2), "senza id della chat: {}", text(&out));
        let out = lock_in(&data, &script, &["build", "temp", "x"], &env("chat-aaaa1111"));
        assert_eq!(out.status.code(), Some(1), "fuori da un workspace: {}", text(&out));
        let spaced = data.join("spaced_app");
        workspace(&spaced, &data.join("build dir/x"), &data.join("target"), &["spaced-app"]);
        let out = lock_in(&spaced, &script, &["build", "temp", "x"], &env("chat-aaaa1111"));
        assert!(out.status.code() == Some(1) && text(&out).contains("spazi"), "{}", text(&out));
    }

    const HOUR: Duration = Duration::from_secs(3600);
    const DAY: Duration = Duration::from_secs(24 * 3600);
    const CARGO_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";

    fn set_age(path: &Path, age: Duration) {
        let file = std::fs::File::open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - age).unwrap();
    }

    /// Un'unita' come la lascia cargo: la cartella in `.fingerprint` e i suoi file in `deps`.
    fn unit(profile: &Path, package: &str, hash: &str, kind: &str, age: Duration, kb: usize) {
        let fingerprint = profile.join(".fingerprint").join(format!("{package}-{hash}"));
        let deps = profile.join("deps");
        std::fs::create_dir_all(&fingerprint).unwrap();
        std::fs::create_dir_all(&deps).unwrap();
        let krate = package.replace('-', "_");
        let rlib = deps.join(format!("lib{krate}-{hash}.rlib"));
        std::fs::write(&rlib, vec![1u8; kb * 1024]).unwrap();
        set_age(&rlib, age);
        for small in [fingerprint.join(kind), fingerprint.join("invoked.timestamp"), deps.join(format!("{krate}-{hash}.d"))] {
            std::fs::write(&small, "x").unwrap();
            set_age(&small, age);
        }
    }

    fn has_unit(profile: &Path, name: &str) -> bool {
        profile.join(".fingerprint").join(name).exists()
    }

    fn incremental(profile: &Path, name: &str, age: Duration, kb: usize) {
        let session = profile.join("incremental").join(name).join("s-abc");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("dep-graph.bin"), vec![1u8; kb * 1024]).unwrap();
        for path in [session.join("dep-graph.bin"), session.clone(), profile.join("incremental").join(name)] {
            set_age(&path, age);
        }
    }

    fn build_dir(path: &Path) {
        std::fs::create_dir_all(path.join("debug")).unwrap();
        std::fs::write(path.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();
        std::fs::write(path.join("debug/.cargo-build-lock"), "").unwrap();
    }

    fn register(data: &Path, workspace: &Path, build: &Path, target: &Path) {
        let mut registry = std::fs::File::options().create(true).append(true).open(data.join("build-dirs")).unwrap();
        writeln!(registry, "{}\t{}\t{}", workspace.display(), build.display(), target.display()).unwrap();
    }

    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn disk_kb(path: &Path) -> u64 {
        let out = Command::new("du").arg("-sk").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().parse().unwrap()
    }

    /// Gli script installati, il cargo finto e il workspace `acme_app` registrato con la sua
    /// cartella di build (diversa da quella dei binari finali).
    struct CleanFixture {
        _dir: tempfile::TempDir,
        data: PathBuf,
        cargo: PathBuf,
        target: PathBuf,
        app: PathBuf,
        build: PathBuf,
        profile: PathBuf,
    }

    impl CleanFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            write_hook_files(dir.path()).unwrap();
            let data = dir.path().canonicalize().unwrap();
            let cargo = fake_cargo(&data);
            let (app, build, target) = (data.join("acme_app"), data.join("build/ab/cd"), data.join("target"));
            workspace(&app, &build, &target, &["acme-app"]);
            build_dir(&build);
            register(&data, &app, &build, &target);
            let profile = build.join("debug");
            Self { _dir: dir, data, cargo, target, app, build, profile }
        }

        /// Un altro workspace registrato, con la sua cartella di build pronta.
        fn add(&self, name: &str, build: &str) -> (PathBuf, PathBuf) {
            let (root, build) = (self.data.join(name), self.data.join(build));
            let package = name.replace('_', "-");
            workspace(&root, &build, &self.target, &[package.as_str()]);
            build_dir(&build);
            register(&self.data, &root, &build, &self.target);
            (root, build)
        }

        #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
        fn clean(&self, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
            let mut cmd = Command::new("perl");
            cmd.arg(self.data.join("bin").join(BUILD_CLEAN_SCRIPT)).args(args).arg(&self.data);
            cmd.env_clear().env("PATH", LOCK_TEST_PATH).env("HOME", &self.data).env("SUPERZED_LOCK_CARGO", &self.cargo);
            for (key, value) in env {
                cmd.env(key, value);
            }
            let out = cmd.stdin(Stdio::null()).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            out
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.data.join("build-clean.log")).unwrap_or_default()
        }

        fn registry(&self) -> String {
            std::fs::read_to_string(self.data.join("build-dirs")).unwrap_or_default()
        }
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn build_clean_cuts_superseded_variants_first() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "serde", "aaaaaaaaaaaaaaaa", "lib-serde", 12 * DAY, 200);
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 400);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", 5 * DAY, 400);
        unit(p, "acme-app", "3333333333333333", "lib-acme_app", DAY, 600);
        unit(p, "acme-app", "4444444444444444", "test-lib-acme_app", 4 * DAY, 200);
        incremental(p, "acme_app-x1", 3 * DAY, 400);
        incremental(p, "acme_app-x2", Duration::ZERO, 100);
        std::fs::write(f.data.join("build-seen"), "x\ty\n").unwrap();

        let out = f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);

        assert!(!has_unit(p, "acme-app-1111111111111111") && !has_unit(p, "acme-app-2222222222222222"));
        assert!(!p.join("deps/libacme_app-1111111111111111.rlib").exists() && !p.join("deps/acme_app-2222222222222222.d").exists());
        assert!(!p.join("incremental/acme_app-x1").exists());
        assert!(has_unit(p, "serde-aaaaaaaaaaaaaaaa"), "la dipendenza esterna, la piu' vecchia di tutte, resta");
        assert!(p.join("deps/libserde-aaaaaaaaaaaaaaaa.rlib").exists());
        assert!(has_unit(p, "acme-app-3333333333333333"), "la variante piu' recente resta");
        assert!(has_unit(p, "acme-app-4444444444444444"), "un altro tipo di unita' non e' una variante superata");
        assert!(p.join("incremental/acme_app-x2").exists());
        assert!(disk_kb(&f.build) <= 1400, "sotto il 70% del tetto: {}", disk_kb(&f.build));
        let line = f.log();
        assert!(line.contains("\ttaglio\t") && line.contains(f.build.to_str().unwrap()) && line.contains(f.app.to_str().unwrap()), "{line}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), line, "a mano stampa cio' che scrive nel log");
        assert!(!f.data.join("build-clean.lock").exists());
        assert_eq!(std::fs::read_to_string(f.data.join("build-seen")).unwrap(), "");
    }

    #[test]
    fn build_clean_falls_back_to_oldest_when_variants_are_not_enough() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "serde", "aaaaaaaaaaaaaaaa", "lib-serde", 12 * DAY, 600);
        unit(p, "tokio", "bbbbbbbbbbbbbbbb", "lib-tokio", 8 * DAY, 600);
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", DAY, 600);
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "1500")]);
        assert!(!has_unit(p, "serde-aaaaaaaaaaaaaaaa") && !has_unit(p, "tokio-bbbbbbbbbbbbbbbb"));
        assert!(has_unit(p, "acme-app-1111111111111111"));
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason="test sincrono su un processo reale: non gira sull'executor di gpui")]
    fn build_clean_skips_a_folder_while_cargo_holds_its_lock() {
        use std::io::BufRead as _;
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 1700);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 300);
        let holder_script = r#"use Fcntl qw(:flock); open(my $f, "+<", $ARGV[0]) or die; flock($f, LOCK_EX) or die; $| = 1; print "ready\n"; sleep 60"#;
        let mut holder = Command::new("perl")
            .args(["-e", holder_script])
            .arg(p.join(".cargo-build-lock"))
            .env_clear()
            .env("PATH", LOCK_TEST_PATH)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(holder.stdout.take().unwrap()).read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");

        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);
        assert!(has_unit(p, "acme-app-1111111111111111"), "con una build in corso non si cancella");
        assert!(f.log().contains("saltata: cargo sta compilando"), "{}", f.log());

        holder.kill().unwrap();
        holder.wait().unwrap();
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);
        assert!(!has_unit(p, "acme-app-1111111111111111") && has_unit(p, "acme-app-2222222222222222"));
    }

    #[test]
    fn build_clean_removes_orphan_idle_and_expired_temp() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", DAY, 100);
        let (orphan_root, orphan) = f.add("gone_app", "build/or/ph");
        unit(&orphan.join("debug"), "gone-app", "5555555555555555", "lib-gone_app", DAY, 100);
        std::fs::remove_dir_all(&orphan_root).unwrap();
        let (_, idle) = f.add("idle_app", "build/id/le");
        unit(&idle.join("debug"), "idle-app", "6666666666666666", "lib-idle_app", 15 * DAY, 100);
        let (_, recent) = f.add("recent_app", "build/re/ct");
        unit(&recent.join("debug"), "recent-app", "7777777777777777", "lib-recent_app", 13 * DAY, 100);
        let temp = |name: &str, age: Duration| {
            let dir = f.build.join("superzed-temp").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("info"), "chat-aaaa1111\n1\nreview\n").unwrap();
            set_age(&dir.join("info"), age);
            dir
        };
        let (expired, live) = (temp("chat-aaa-1", 25 * HOUR), temp("chat-aaa-2", 23 * HOUR));

        f.clean(&[], &[]);

        assert!(!orphan.exists() && !f.registry().contains("gone_app"), "orfana: via con la sua riga");
        assert!(!idle.exists(), "nessuna build da 15 giorni");
        assert!(has_unit(&recent.join("debug"), "recent-app-7777777777777777"), "a 13 giorni resta");
        assert!(!expired.exists() && live.exists());
        assert!(has_unit(p, "acme-app-1111111111111111"));
        let log = f.log();
        assert!(log.contains("\torfana\t") && log.contains("\tferma\t") && log.contains("\ttemporanea\t"), "{log}");

        // il workspace ora compila altrove: la cartella vecchia e' un'orfana, la riga segue. Ma
        // finche' ci lavora una temporanea viva resta tutto com'era, e il giro dopo ci riprova
        let moved = f.data.join("build/ne/ww");
        workspace(&f.app, &moved, &f.target, &["acme-app"]);
        f.clean(&[], &[]);
        assert!(has_unit(p, "acme-app-1111111111111111") && live.exists());
        assert!(f.registry().contains(&format!("{}\t{}\t", f.app.display(), f.build.display())), "{}", f.registry());
        std::fs::remove_dir_all(&live).unwrap();
        f.clean(&[], &[]);
        assert!(!f.build.exists());
        assert!(f.registry().contains(&format!("{}\t{}\t", f.app.display(), moved.display())), "{}", f.registry());
        assert!(!f.registry().contains(&format!("\t{}\t", f.build.display())));
    }

    #[test]
    fn build_clean_follows_the_project_lock_conf() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let repo = f.data.join("repo");
        std::fs::create_dir_all(repo.join(".superzed")).unwrap();
        git(&repo, &["init", "-q"]);
        let (krate, build) = (repo.join("crate_x"), f.data.join("build/cf/gg"));
        workspace(&krate, &build, &f.target, &["crate-x"]);
        std::fs::write(f.data.join("build-dirs"), "").unwrap();
        register(&f.data, &krate, &build, &f.target);
        let fill = |age: Duration| {
            build_dir(&build);
            unit(&build.join("debug"), "crate-x", "1111111111111111", "lib-crate_x", age, 1700);
            unit(&build.join("debug"), "crate-x", "2222222222222222", "lib-crate_x", age, 300);
        };
        let conf = |text: &str| std::fs::write(repo.join(".superzed/lock.conf"), text).unwrap();
        let old_unit = || has_unit(&build.join("debug"), "crate-x-1111111111111111");

        fill(20 * DAY);
        conf("build no\n");
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);
        assert!(old_unit(), "`build no`: oltre il tetto e ferma, resta com'e'");
        conf("off\n");
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);
        assert!(old_unit(), "`off`: fuori dalla pulizia");
        conf("build 1 30\n");
        f.clean(&[], &[]);
        assert!(old_unit(), "tetto di 1 GB e 30 giorni: 2 MB fermi da 20 giorni restano");
        fill(31 * DAY);
        f.clean(&[], &[]);
        assert!(!build.exists(), "ferma da 31 giorni con `build 1 30`");

        // `build no` vale anche per la cartella vecchia di un workspace che ora compila altrove
        fill(DAY);
        conf("build no\n");
        workspace(&krate, &f.data.join("build/cf/new"), &f.target, &["crate-x"]);
        f.clean(&[], &[]);
        assert!(old_unit());
    }

    #[test]
    fn build_clean_never_touches_what_is_not_a_managed_cargo_folder() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        std::fs::write(f.data.join("build-dirs"), "").unwrap();
        let old = 20 * DAY;
        let fill = |build: &Path, package: &str| {
            unit(&build.join("debug"), package, "1111111111111111", "lib-x", old, 1700);
            unit(&build.join("debug"), package, "2222222222222222", "lib-x", old, 300);
        };
        let intact = |build: &Path, package: &str| has_unit(&build.join("debug"), &format!("{package}-1111111111111111"));

        // la cartella unica, coi binari finali
        let (single_root, single) = (f.data.join("single_app"), f.data.join("single"));
        workspace(&single_root, &single, &single, &["single-app"]);
        build_dir(&single);
        fill(&single, "single-app");
        register(&f.data, &single_root, &single, &single);
        let expired = single.join("superzed-temp/chat-aaa-1");
        std::fs::create_dir_all(&expired).unwrap();
        std::fs::write(expired.join("info"), "chat-aaaa1111\n1\nx\n").unwrap();
        set_age(&expired.join("info"), 25 * HOUR);
        // due workspace sulla stessa cartella
        let (_, shared) = f.add("first_app", "build/sh/ar");
        fill(&shared, "first-app");
        let second = f.data.join("second_app");
        workspace(&second, &shared, &f.target, &["second-app"]);
        register(&f.data, &second, &shared, &f.target);
        // senza CACHEDIR.TAG, e col tag di un altro programma
        let (_, untagged) = f.add("untagged_app", "build/no/tag");
        fill(&untagged, "untagged-app");
        std::fs::remove_file(untagged.join("CACHEDIR.TAG")).unwrap();
        let (_, foreign) = f.add("foreign_app", "build/fo/tag");
        fill(&foreign, "foreign-app");
        std::fs::write(foreign.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n# made by acme-tool\n").unwrap();
        // una cartella di cargo con dentro qualcosa che cargo non ci mette
        let (_, extra) = f.add("extra_app", "build/ex/tra");
        fill(&extra, "extra-app");
        std::fs::write(extra.join("notes.bak"), "keep").unwrap();
        // registro rovinato: righe orfane che puntano a un repo, a un progetto, alla radice
        let home = f.data.join("checkout");
        std::fs::create_dir_all(home.join(".git")).unwrap();
        std::fs::write(home.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();
        std::fs::write(home.join("file"), "keep").unwrap();
        register(&f.data, &f.data.join("gone1"), &home, &f.target);
        let project = f.data.join("project");
        std::fs::create_dir_all(project.join("debug")).unwrap();
        std::fs::write(project.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();
        std::fs::write(project.join("Cargo.toml"), "x").unwrap();
        register(&f.data, &f.data.join("gone2"), &project, &f.target);
        register(&f.data, &f.data.join("gone3"), Path::new("/"), &f.target);
        register(&f.data, &f.data.join("gone4"), Path::new("relative/path"), &f.target);
        let mut registry = std::fs::File::options().append(true).open(f.data.join("build-dirs")).unwrap();
        writeln!(registry, "only\ttwo").unwrap();

        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "1000")]);

        assert!(intact(&single, "single-app") && !expired.exists(), "cartella unica: solo la temporanea scaduta");
        assert!(intact(&shared, "first-app"), "condivisa da due workspace");
        assert!(intact(&untagged, "untagged-app") && intact(&foreign, "foreign-app"));
        assert!(intact(&extra, "extra-app") && extra.join("notes.bak").exists(), "contiene altro: non e' roba solo di cargo");
        assert!(home.join("file").exists() && project.join("Cargo.toml").exists());
        let log = f.log();
        assert!(log.contains(&format!("saltata: non è una cartella di build di cargo: non ha il CACHEDIR.TAG di cargo\t{}", untagged.display())), "{log}");
        assert!(log.contains("contiene altro (notes.bak)"), "{log}");
        assert!(f.registry().contains("only\ttwo\n") && f.registry().contains("relative/path"), "le righe che non capisce restano");
    }

    /// Un'unita' come la lascia cargo da 1.100: `<profilo>/build/<pacchetto>/<hash>/`.
    fn unit_1_100(profile: &Path, package: &str, hash: &str, kind: &str, age: Duration, kb: usize) {
        let dir = profile.join("build").join(package).join(hash);
        let (fingerprint, out) = (dir.join("fingerprint"), dir.join("out"));
        std::fs::create_dir_all(&fingerprint).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let rlib = out.join(format!("lib{}-{hash}.rlib", package.replace('-', "_")));
        std::fs::write(&rlib, vec![1u8; kb * 1024]).unwrap();
        set_age(&rlib, age);
        for small in [fingerprint.join(kind), fingerprint.join(format!("{kind}.json")), fingerprint.join("invoked.timestamp")] {
            std::fs::write(&small, "x").unwrap();
            set_age(&small, age);
        }
        for path in [&fingerprint, &out, &dir] {
            set_age(path, age);
        }
    }

    // superzed fissa cargo 1.100, che ha cambiato il layout: una pulizia che non lo conosce vede
    // una cartella senza date, cioe' «ferma da sempre», e la toglie a ogni fine chat.
    #[test]
    fn build_clean_reads_the_layout_of_cargo_1_100() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        let exists = |unit: &str| p.join("build").join(unit).exists();
        unit_1_100(p, "serde", "aaaaaaaaaaaaaaaa", "lib-serde", 12 * DAY, 200);
        unit_1_100(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 700);
        unit_1_100(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 300);
        unit_1_100(p, "acme-app", "4444444444444444", "test-lib-acme_app", 4 * DAY, 200);

        f.clean(&[], &[]);
        assert!(exists("acme-app/1111111111111111") && exists("serde/aaaaaaaaaaaaaaaa"), "sotto il tetto e recente: intatta");
        assert_eq!(f.log(), "");

        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "1300")]);
        assert!(!exists("acme-app/1111111111111111"), "la variante superata cade per prima");
        assert!(exists("acme-app/2222222222222222") && exists("acme-app/4444444444444444") && exists("serde/aaaaaaaaaaaaaaaa"));

        let (_, idle) = f.add("idle_app", "build/id/le");
        unit_1_100(&idle.join("debug"), "idle-app", "6666666666666666", "lib-idle_app", 15 * DAY, 100);
        f.clean(&[], &[]);
        assert!(!idle.exists() && f.build.exists(), "ferma da 15 giorni: via; quella di ieri resta");
    }

    #[test]
    fn build_clean_leaves_an_unknown_layout_alone() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let big = f.profile.join("units/acme-app-v9/big");
        std::fs::create_dir_all(big.parent().unwrap()).unwrap();
        std::fs::write(&big, vec![1u8; 1700 * 1024]).unwrap();
        set_age(&big, 20 * DAY);
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "1000")]);
        assert!(big.exists(), "oltre il tetto e senza date: non si tocca");
        assert!(f.log().contains("saltata: nessuna unità di cargo riconosciuta"), "{}", f.log());
        let list = String::from_utf8_lossy(&f.clean(&["--elenco"], &[]).stdout).into_owned();
        assert!(list.contains("layout di cargo non riconosciuto"), "{list}");
    }

    // SessionEnd ha poco tempo: l'hook lascia i lock e segna le temporanee, la cancellazione
    // (migliaia di file) la fa la pulizia staccata.
    #[test]
    fn session_end_releases_locks_first_and_leaves_temps_to_the_cleaner() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        git(&f.app, &["init", "-q"]);
        let lock_script = f.data.join("bin").join(LOCK_SCRIPT);
        let cargo = f.cargo.to_str().unwrap();
        let run = |chat: &'static str, args: &[&str]| {
            let out = lock_in(&f.app, &lock_script, args, &[("SUPERZED_LOCK_CARGO", cargo), ("CLAUDE_CODE_SESSION_ID", chat)]);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        run("chat-aaaa1111", &["build", "temp", "review"]);
        run("chat-bbbb2222", &["build", "temp", "other"]);
        run("chat-aaaa1111", &["prendi", "edit:src", "prova"]);
        assert!(run("chat-aaaa1111", &["elenco"]).contains("chat-aaa"));
        let (mine, theirs) = (f.build.join("superzed-temp/chat-aaa-1"), f.build.join("superzed-temp/chat-bbb-1"));
        std::fs::write(mine.join("payload"), "x").unwrap();

        // un'altra pulizia sta girando: quella di questa fine chat non parte
        let mutex = f.data.join("build-clean.lock");
        std::fs::create_dir(&mutex).unwrap();
        let end = serde_json::json!({"session_id": "chat-aaaa1111", "cwd": f.app});
        lock_run(&lock_script, &["hook-session-end"], &[("SUPERZED_LOCK_CARGO", cargo)], &end.to_string());
        assert!(!run("chat-bbbb2222", &["elenco"]).contains("chat-aaa"), "i lock della chat sono lasciati");
        assert!(mine.join("payload").exists(), "l'hook non cancella");
        assert!(run("chat-bbbb2222", &["build", "elenco"]).contains(mine.to_str().unwrap()), "segnata scaduta, ancora in vista");
        std::fs::remove_dir(&mutex).unwrap();

        // la pulizia staccata dall'hook puo' essere partita solo ora: chiunque delle due la tolga
        f.clean(&[], &[]);
        wait_until("la pulizia toglie quella della chat finita", || !mine.exists());
        wait_until("la pulizia finisce", || !mutex.exists());
        assert!(theirs.exists());

        // una temporanea rimasta senza `info` (cancellazione interrotta) non sparisce dalla vista
        std::fs::remove_file(theirs.join("info")).unwrap();
        f.clean(&[], &[]);
        assert!(theirs.exists() && run("chat-bbbb2222", &["build", "elenco"]).contains(theirs.to_str().unwrap()));
        set_age(&theirs, 25 * HOUR);
        f.clean(&[], &[]);
        assert!(!theirs.exists(), "e scade dalla data della cartella");
    }

    // La pulizia eredita l'ambiente della chat che finisce: una variabile di cargo impostata li'
    // non deve far sembrare che ogni workspace compili altrove (la sua cartella sarebbe un'orfana).
    #[test]
    fn build_dir_variables_of_the_chat_do_not_move_a_workspace() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", DAY, 100);
        let elsewhere = f.data.join("elsewhere");
        let chat_env = [("CARGO_BUILD_BUILD_DIR", elsewhere.to_str().unwrap()), ("CARGO_TARGET_DIR", elsewhere.to_str().unwrap())];
        let row = format!("{}\t{}\t", f.app.display(), f.build.display());

        f.clean(&[], &chat_env);
        assert!(has_unit(p, "acme-app-1111111111111111") && f.registry().contains(&row), "{}", f.registry());

        std::fs::write(f.data.join("build-dirs"), "").unwrap();
        let lock_script = f.data.join("bin").join(LOCK_SCRIPT);
        let mut env = vec![("SUPERZED_LOCK_CARGO", f.cargo.to_str().unwrap())];
        env.extend(chat_env);
        lock_run(&lock_script, &["hook-bash-post"], &env, &bash_input(&f.app, "chat-a", "cargo build").to_string());
        assert!(f.registry().contains(&row), "il registro prende la cartella del progetto: {}", f.registry());
    }

    #[test]
    fn build_clean_weighs_only_what_cargo_built_for_the_project() {
        if lock_tools_missing() {
            return;
        }
        // una temporanea piu' grande del tetto non fa tagliare le unita' del progetto
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 2 * DAY, 300);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 300);
        let temp = f.build.join("superzed-temp/chat-ccc-1");
        std::fs::create_dir_all(temp.join("debug")).unwrap();
        std::fs::write(temp.join("info"), "chat-cccc3333\n1\nbig\n").unwrap();
        std::fs::write(temp.join("debug/big"), vec![1u8; 3000 * 1024]).unwrap();
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "1000")]);
        assert!(has_unit(p, "acme-app-1111111111111111") && has_unit(p, "acme-app-2222222222222222"));
        assert!(temp.join("debug/big").exists());

        // i file che cargo stesso mette in cima non rendono la cartella «altro»
        let g = CleanFixture::new();
        let p = &g.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 1700);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 300);
        std::fs::write(g.build.join(".future-incompat-report.json"), "{}").unwrap();
        std::fs::create_dir_all(g.build.join("package/tmp-crate")).unwrap();
        g.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000")]);
        assert!(!has_unit(p, "acme-app-1111111111111111") && has_unit(p, "acme-app-2222222222222222"), "{}", g.log());
    }

    // Il percorso della cartella di build viene dalla configurazione di un repo: un collegamento
    // messo li' dentro non deve portare la pulizia a cancellare altrove.
    #[test]
    fn build_clean_never_follows_symlinks() {
        use std::os::unix::fs::symlink;
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "9999999999999999", "lib-acme_app", Duration::ZERO, 10);
        let victim = f.data.join("victim");
        let old_temp = |dir: &Path| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("data"), "keep").unwrap();
            std::fs::write(dir.join("info"), "chat-aaaa1111\n1\nx\n").unwrap();
            set_age(&dir.join("info"), 25 * HOUR);
        };
        old_temp(&victim.join("old"));
        old_temp(&victim.join("linked"));
        let cap = [("SUPERZED_BUILD_CAP_KB", "1000")];
        let temps = f.build.join("superzed-temp");

        // `superzed-temp` e' un collegamento: le «temporanee scadute» sono cartelle di qualcun altro
        symlink(&victim, &temps).unwrap();
        f.clean(&[], &cap);
        assert!(victim.join("old/data").exists() && victim.join("linked/data").exists());
        // una temporanea e' un collegamento a una cartella di qualcun altro
        std::fs::remove_file(&temps).unwrap();
        std::fs::create_dir(&temps).unwrap();
        symlink(victim.join("linked"), temps.join("chat-aaa-1")).unwrap();
        f.clean(&[], &cap);
        assert!(victim.join("linked/data").exists() && victim.join("linked/info").exists());

        // lo stesso a fine chat, quando l'hook segna scadute le temporanee della chat: non deve
        // toccare l'`info` di qualcun altro (senza lo script della pulizia, per guardare solo l'hook)
        let h = CleanFixture::new();
        std::fs::remove_file(h.data.join("bin").join(BUILD_CLEAN_SCRIPT)).unwrap();
        let (victim_h, temps_h) = (h.data.join("victim"), h.build.join("superzed-temp"));
        old_temp(&victim_h.join("old"));
        old_temp(&victim_h.join("linked"));
        let untouched = |info: PathBuf| std::fs::metadata(info).unwrap().modified().unwrap().elapsed().unwrap() < 26 * HOUR;
        let end_chat = || {
            let end = serde_json::json!({"session_id": "chat-aaaa1111", "cwd": h.app});
            let lock_script = h.data.join("bin").join(LOCK_SCRIPT);
            lock_run(&lock_script, &["hook-session-end"], &[("SUPERZED_LOCK_CARGO", "/nonexistent/cargo")], &end.to_string());
        };
        symlink(&victim_h, &temps_h).unwrap();
        end_chat();
        assert!(untouched(victim_h.join("old/info")) && untouched(victim_h.join("linked/info")));
        std::fs::remove_file(&temps_h).unwrap();
        std::fs::create_dir(&temps_h).unwrap();
        symlink(victim_h.join("linked"), temps_h.join("chat-aaa-1")).unwrap();
        end_chat();
        assert!(untouched(victim_h.join("linked/info")));
        // il controllo sa vedere il segno: una temporanea vera della chat viene segnata
        let real = temps_h.join("chat-aaa-2");
        old_temp(&real);
        end_chat();
        assert!(!untouched(real.join("info")));

        // `deps` e `incremental` sono collegamenti: il taglio toglie solo cio' che sta nella cartella
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 100);
        std::fs::create_dir_all(victim.join("deps")).unwrap();
        for entry in std::fs::read_dir(p.join("deps")).unwrap() {
            let entry = entry.unwrap();
            std::fs::rename(entry.path(), victim.join("deps").join(entry.file_name())).unwrap();
        }
        std::fs::remove_dir(p.join("deps")).unwrap();
        symlink(victim.join("deps"), p.join("deps")).unwrap();
        incremental(&victim, "acme_app-x1", 9 * DAY, 100);
        symlink(victim.join("incremental"), p.join("incremental")).unwrap();
        let out_dir = p.join("build/acme-app-1111111111111111");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(out_dir.join("out.bin"), vec![1u8; 1700 * 1024]).unwrap();
        f.clean(&[], &cap);
        assert!(!out_dir.exists() && !has_unit(p, "acme-app-1111111111111111"), "il taglio c'e' stato");
        assert!(victim.join("deps/libacme_app-1111111111111111.rlib").exists());
        assert!(victim.join("incremental/acme_app-x1/s-abc/dep-graph.bin").exists());

        // la cartella di build stessa e' un collegamento: non e' gestita
        let g = CleanFixture::new();
        unit(&g.profile, "acme-app", "1111111111111111", "lib-acme_app", 20 * DAY, 1700);
        let link = g.data.join("build/li/nk");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&g.build, &link).unwrap();
        workspace(&g.app, &link, &g.target, &["acme-app"]);
        std::fs::write(g.data.join("build-dirs"), "").unwrap();
        register(&g.data, &g.app, &link, &g.target);
        g.clean(&[], &cap);
        assert!(has_unit(&g.profile, "acme-app-1111111111111111"));
    }

    #[test]
    fn build_clean_runs_one_at_a_time_and_survives_missing_pieces() {
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 1700);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 300);
        let cap = [("SUPERZED_BUILD_CAP_KB", "2000")];
        let mutex = f.data.join("build-clean.lock");

        // un'altra pulizia in corso: questa esce senza fare niente e non le toglie il mutex
        std::fs::create_dir(&mutex).unwrap();
        f.clean(&[], &cap);
        assert!(has_unit(p, "acme-app-1111111111111111") && mutex.exists());
        std::fs::remove_dir(&mutex).unwrap();

        // senza cargo: niente cancellato, registro com'era
        let before = f.registry();
        f.clean(&[], &[("SUPERZED_BUILD_CAP_KB", "2000"), ("SUPERZED_LOCK_CARGO", "/nonexistent/cargo")]);
        assert!(has_unit(p, "acme-app-1111111111111111") && !mutex.exists());
        assert_eq!(f.registry(), before);

        // disco smontato: la cartella manca ma il workspace c'e', la riga resta
        let unmounted = f.data.join("unmounted_app");
        workspace(&unmounted, &f.data.join("missing/aa/bb"), &f.target, &["unmounted-app"]);
        register(&f.data, &unmounted, &f.data.join("missing/aa/bb"), &f.target);
        register(&f.data, &f.data.join("gone_app"), &f.data.join("missing/cc/dd"), &f.target);
        std::fs::write(f.data.join("build-seen"), "x\ty\n").unwrap();

        // un mutex lasciato da una pulizia uccisa scade dopo un'ora; --stacca ritorna subito
        std::fs::create_dir(&mutex).unwrap();
        set_age(&mutex, Duration::from_secs(61 * 60));
        let start = Instant::now();
        f.clean(&["--stacca"], &cap);
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        wait_until("la pulizia staccata taglia e finisce", || !has_unit(p, "acme-app-1111111111111111") && !mutex.exists());
        assert!(has_unit(p, "acme-app-2222222222222222"));
        wait_until("a fine corsa svuota build-seen", || std::fs::read_to_string(f.data.join("build-seen")).is_ok_and(|seen| seen.is_empty()));
        assert!(f.registry().contains("unmounted_app") && !f.registry().contains("gone_app"), "{}", f.registry());
    }

    #[test]
    fn write_hook_files_installs_the_build_cleaner() {
        use std::os::unix::fs::PermissionsExt as _;
        if lock_tools_missing() {
            return;
        }
        let f = CleanFixture::new();
        let p = &f.profile;
        let lock_script = f.data.join("bin").join(LOCK_SCRIPT);
        let cleaner = f.data.join("bin").join(BUILD_CLEAN_SCRIPT);
        assert_eq!(std::fs::metadata(&cleaner).unwrap().permissions().mode() & 0o111, 0o111, "eseguibile");
        let cargo = f.cargo.to_str().unwrap();
        let build_cmd = |sub: &str, cap: &str| {
            let out = lock_in(&f.app, &lock_script, &["build", sub], &[("SUPERZED_LOCK_CARGO", cargo), ("SUPERZED_BUILD_CAP_KB", cap)]);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };

        let single = f.data.join("single");
        workspace(&f.data.join("single_app"), &single, &single, &["single-app"]);
        build_dir(&single);
        register(&f.data, &f.data.join("single_app"), &single, &single);
        let temp = f.build.join("superzed-temp/chat-bbb-1");
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("info"), "chat-bbbb2222\n1\nreview build\n").unwrap();
        unit(p, "acme-app", "1111111111111111", "lib-acme_app", 6 * DAY, 1700);
        unit(p, "acme-app", "2222222222222222", "lib-acme_app", DAY, 400);

        let list = build_cmd("elenco", "2000");
        let lines: Vec<_> = list.lines().collect();
        assert_eq!(lines[0], f.app.to_str().unwrap(), "{list}");
        assert!(lines[1].contains(f.build.to_str().unwrap()) && lines[1].contains(" MB") && lines[1].ends_with("  gestita"), "{list}");
        assert!(lines[1].contains("ultima build 1 giorni fa"), "{list}");
        assert!(lines[2].contains("superzed-temp/chat-bbb-1") && lines[2].contains("chat chat-bbb") && lines[2].ends_with("review build"), "{list}");
        assert!(list.contains("non gestita (cartella unica, coi binari finali)"), "{list}");

        let cleaned = build_cmd("pulisci", "2000");
        assert!(cleaned.contains("\ttaglio\t") && !has_unit(p, "acme-app-1111111111111111"), "{cleaned}");
        assert!(has_unit(p, "acme-app-2222222222222222"));

        // a fine chat la pulizia parte staccata dall'hook
        unit(p, "acme-app", "3333333333333333", "lib-acme_app", Duration::ZERO, 100);
        let end = serde_json::json!({"session_id": "chat-a", "cwd": f.app});
        let start = Instant::now();
        let out = lock_run(&lock_script, &["hook-session-end"], &[("SUPERZED_LOCK_CARGO", cargo), ("SUPERZED_BUILD_CAP_KB", "400")], &end.to_string());
        assert!(out.status.success() && start.elapsed() < Duration::from_secs(2));
        wait_until("la pulizia di fine chat", || !has_unit(p, "acme-app-2222222222222222"));
        assert!(has_unit(p, "acme-app-3333333333333333"));

        std::fs::write(f.data.join("build-dirs"), "").unwrap();
        assert_eq!(build_cmd("elenco", "2000"), "Nessuna cartella di build registrata.\n");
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
