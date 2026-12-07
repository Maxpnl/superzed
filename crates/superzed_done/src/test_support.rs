//! Dati finti per i test (anche di altri crate, feature `test-support`): mai `gh` o `claude` veri.
use std::path::Path;
use std::sync::Arc;
use crate::runner::{RunError, RunOutput, Runner};
use futures::future::BoxFuture;
use std::sync::Mutex;

/// Id di sessione di claude (forma reale).
pub const SID: &str = "11111111-1111-4111-8111-111111111111";

/// Report valido: una cosa fatta, un blocker, una mancanza, un problema, due issue toccate.
pub const REPORT_JSON: &str = r#"{"session_id": "11111111-1111-4111-8111-111111111111",
 "done": ["Import utenti da CSV"],
 "blockers": [{"title": "Policy di annullamento", "waiting_on": "design"}],
 "missing": ["Test dell'export PDF su Safari"],
 "problems": ["Quale formato per la nota di credito?"],
 "issues_touched": [{"number": 12, "action": "close", "note": "Import completato"}, {"number": 8, "action": "comment", "note": "Serve l'accesso allo staging"}]}"#;

/// Scrive `<root>/.git/config` con l'origin di acme_app.
pub fn write_git_origin(root: &Path) {
    let dir = root.join(".git");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config"), "[remote \"origin\"]\n\turl = git@github.com:acme/acme_app.git\n").unwrap();
}

/// Stdout di `gh issue create` (e di `gh issue edit`).
pub const CREATED_URL: &str = "https://github.com/acme/acme_app/issues/42";

/// Risposta di `gh issue list --search …` con un marker di `session` per ogni (voce, numero).
pub fn marker_hits(session: &str, hits: &[(usize, u64)]) -> String {
    let issues: Vec<serde_json::Value> = hits
        .iter()
        .map(|(item, number)| {
            serde_json::json!({
                "number": number,
                "url": format!("https://github.com/acme/acme_app/issues/{number}"),
                "body": format!("testo\n\n<!-- superzed:session={session}:item={item} -->"),
            })
        })
        .collect();
    serde_json::Value::Array(issues).to_string()
}

/// `gh` finto per la scrittura su acme/acme_app: nessuna issue gia' creata.
pub fn write_runner() -> Arc<FakeRunner> {
    let r = FakeRunner::new();
    r.on("gh auth status", ok(AUTH_OK));
    r.on("gh label create", ok(""));
    r.on("gh issue list --repo acme/acme_app --state all --search=", ok("[]"));
    r.on("gh issue create", ok(&format!("{CREATED_URL}\n")));
    r.on("gh issue edit", ok(&format!("{CREATED_URL}\n")));
    r.on("gh issue comment", ok("https://github.com/acme/acme_app/issues/12#issuecomment-1\n"));
    r.on("gh issue close", ok(""));
    r
}

/// Stdout di `claude -p --output-format json` con il report in un blocco ```json.
pub fn claude_output(report_json: &str) -> String {
    serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "num_turns": 1,
        "result": format!("Ecco il report:\n```json\n{report_json}\n```"),
        "session_id": "headless-1"
    })
    .to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunCall {
    pub program: String,
    pub args: Vec<String>,
    pub stdin: Option<String>,
}

impl RunCall {
    /// `programma arg1 arg2 …`, per cercarci dentro.
    pub fn line(&self) -> String {
        std::iter::once(self.program.clone()).chain(self.args.iter().cloned()).collect::<Vec<_>>().join(" ")
    }
}

/// Risposte per sottostringa della riga di comando: vince l'ago piu' lungo che compare.
/// Un comando senza risposta fallisce con "comando non previsto".
#[derive(Default)]
pub struct FakeRunner {
    rules: Mutex<Vec<(String, Result<RunOutput, RunError>)>>,
    calls: Mutex<Vec<RunCall>>,
}

impl FakeRunner {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn on(&self, needle: &str, result: Result<RunOutput, RunError>) {
        let mut rules = self.rules.lock().unwrap();
        rules.retain(|(n, _)| n != needle);
        rules.push((needle.to_string(), result));
    }

    pub fn calls(&self) -> Vec<RunCall> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, needle: &str) -> usize {
        self.calls().iter().filter(|c| c.line().contains(needle)).count()
    }
}

impl Runner for FakeRunner {
    fn run(&self, program: &str, args: &[String], stdin: Option<String>) -> BoxFuture<'static, Result<RunOutput, RunError>> {
        let call = RunCall { program: program.to_string(), args: args.to_vec(), stdin };
        let line = call.line();
        self.calls.lock().unwrap().push(call);
        let result = self
            .rules
            .lock()
            .unwrap()
            .iter()
            .filter(|(needle, _)| line.contains(needle.as_str()))
            .max_by_key(|(needle, _)| needle.len())
            .map(|(_, r)| r.clone())
            .unwrap_or_else(|| Err(RunError::Failed(format!("comando non previsto: {line}"))));
        Box::pin(async move { result })
    }
}

pub fn ok(stdout: &str) -> Result<RunOutput, RunError> {
    Ok(RunOutput { success: true, code: Some(0), stdout: stdout.to_string(), stderr: String::new() })
}

pub fn fail(code: i32, stderr: &str) -> Result<RunOutput, RunError> {
    Ok(RunOutput { success: false, code: Some(code), stdout: String::new(), stderr: stderr.to_string() })
}

/// `gh auth status` (gh 2.72: su stdout).
pub const AUTH_OK: &str = "github.com\n  ✓ Logged in to github.com account Maxpnl (keyring)\n  - Active account: true\n  - Token scopes: 'gist', 'project', 'read:org', 'repo', 'workflow'\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_needle_wins_and_calls_are_recorded() {
        let r = FakeRunner::new();
        r.on("issue", ok("corto"));
        r.on("issue list", ok("lungo"));
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            futures::executor::block_on(r.run("gh", &args, Some("in".into())))
        };
        assert_eq!(run(&["issue", "list", "--repo", "o/r"]).unwrap().stdout, "lungo");
        assert_eq!(run(&["issue", "view", "3"]).unwrap().stdout, "corto");
        assert!(matches!(run(&["auth", "status"]), Err(RunError::Failed(e)) if e.contains("gh auth status")));
        assert_eq!(r.count("issue"), 2);
        assert_eq!(r.calls()[0].stdin.as_deref(), Some("in"));
    }
}
