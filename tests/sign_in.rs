//! The binary against a portal of the test's own on 127.0.0.1: which password is sent,
//! how often, and above all what is not sent a second time. The keychain is files in a
//! temporary home, and every value is invented.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use assert_cmd::assert::Assert;
use assert_cmd::Command;
use serde_json::{json, Value};

/// What FPL does with the password.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Session,
    Wrong,
    Locked,
    Busy,
}

struct Portal {
    url: String,
    answer: Arc<Mutex<Answer>>,
    /// Each user name and password that was sent.
    sent: Arc<Mutex<Vec<(String, String)>>>,
}

impl Portal {
    fn start(answer: Answer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let portal = Portal {
            url: format!("http://{}", listener.local_addr().unwrap()),
            answer: Arc::new(Mutex::new(answer)),
            sent: Arc::default(),
        };
        let (answer, sent) = (portal.answer.clone(), portal.sent.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (answer, sent) = (*answer.lock().unwrap(), sent.clone());
                std::thread::spawn(move || serve(stream, answer, &sent));
            }
        });
        portal
    }

    fn answers(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }

    fn sent(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    fn last(&self) -> Option<(String, String)> {
        self.sent.lock().unwrap().last().cloned()
    }
}

fn decode(b64: &str) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in b64.bytes().filter(|c| *c != b'=') {
        bits = bits << 6 | ABC.iter().position(|a| *a == c).unwrap() as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    String::from_utf8(out).unwrap()
}

fn serve(mut stream: TcpStream, answer: Answer, sent: &Mutex<Vec<(String, String)>>) {
    let mut raw = Vec::new();
    let mut buffer = [0; 4096];
    let head = loop {
        let n = stream.read(&mut buffer).unwrap_or(0);
        raw.extend_from_slice(&buffer[..n]);
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some((head, _)) = text.split_once("\r\n\r\n") {
            break head.to_string();
        }
        if n == 0 {
            return;
        }
    };
    let path = head.split(' ').nth(1).unwrap_or("").to_string();
    let header = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
    };
    let (mut status, mut extra, body) = ("200 OK", String::new(), json!({"ok": true}));
    let body = if path.contains("loginAndUseMigration") {
        let basic = header("authorization").unwrap();
        let (user, password) = decode(basic.trim_start_matches("Basic "))
            .split_once(':')
            .map(|(u, p)| (u.to_string(), p.to_string()))
            .unwrap();
        sent.lock().unwrap().push((user, password));
        match answer {
            Answer::Session => {
                extra = "jwttoken: live\r\n".into();
                json!({})
            }
            Answer::Wrong => {
                status = "401 Unauthorized";
                json!({"messageCode": "FAILEDPASSWORD"})
            }
            Answer::Locked => {
                status = "401 Unauthorized";
                json!({"messageCode": "ACCOUNTLOCKED"})
            }
            Answer::Busy => {
                status = "503 Service Unavailable";
                json!({})
            }
        }
    } else if header("jwttoken").as_deref() != Some("live") {
        status = "401 Unauthorized";
        json!({})
    } else {
        body
    };
    let body = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

struct Home {
    dir: tempfile::TempDir,
    portal: String,
}

impl Home {
    /// As the release before profiles left it: a username in the config and the password
    /// in the keychain item named by it.
    fn before_profiles(portal: &Portal) -> Self {
        let home = Home {
            dir: tempfile::tempdir().unwrap(),
            portal: portal.url.clone(),
        };
        home.write(
            "fpl-cli/config.json",
            &json!({"username": "me@example.com", "account": "1234567890"}).to_string(),
        );
        home.write("fpl/test-keys/me@example.com", "dummy-one");
        home
    }

    fn adopted(portal: &Portal) -> Self {
        let home = Self::before_profiles(portal);
        home.fpl(&["profiles", "adopt", "home"]).success();
        home
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, value: &str) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value).unwrap();
    }

    fn item(&self, username: &str) -> Option<String> {
        std::fs::read_to_string(self.path("fpl/test-keys").join(username)).ok()
    }

    fn config(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.path("fpl-cli/config.json")).unwrap())
            .unwrap()
    }

    fn fpl(&self, args: &[&str]) -> Assert {
        self.fpl_with(args, "", &[])
    }

    fn fpl_with(&self, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Assert {
        Command::cargo_bin("fpl")
            .unwrap()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path())
            .env("FPL_TEST_KEYS", "1")
            .env("FPL_TEST_PORTAL", &self.portal)
            .env_remove("FPL_USERNAME")
            .env_remove("FPL_PASSWORD")
            .env_remove("FPL_ACCOUNT")
            .envs(env.iter().copied())
            .args(args)
            .write_stdin(stdin)
            .assert()
    }

    /// A read as profile `home`: the exit code and the error's reason.
    fn read(&self) -> (i32, String) {
        let out = self.fpl(&["--profile", "home", "--json", "api", "GET", "/data"]);
        let out = out.get_output();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        let reason = v["error"]["reason"].as_str().unwrap_or("").to_string();
        (out.status.code().unwrap(), reason)
    }
}

fn text(assert: &Assert) -> String {
    let out = assert.get_output();
    String::from_utf8_lossy(&[out.stdout.clone(), out.stderr.clone()].concat()).to_string()
}

#[test]
fn a_command_without_a_profile_names_them_and_sends_nothing() {
    let portal = Portal::start(Answer::Session);
    let home = Home::before_profiles(&portal);
    let said = text(&home.fpl(&["summary"]).code(2));
    assert!(said.contains("profiles adopt"), "{said}");
    home.fpl(&["profiles", "adopt", "home"]).success();
    for args in [
        &["summary"][..],
        &["accounts", "list"],
        &["bills", "list"],
        &["api", "GET", "/data"],
        &["auth", "login"],
        &["auth", "status"],
        &["auth", "logout"],
        &["auth", "retry", "--force"],
        &["init"],
        &["config", "set", "account", "1"],
    ] {
        let said = text(&home.fpl(args).code(2));
        assert!(
            said.contains("--profile") && said.contains("home"),
            "{args:?}: {said}"
        );
    }
    assert_eq!(portal.sent(), 0);
    for args in [
        &["profiles", "list"][..],
        &["info"],
        &["config", "show"],
        &["outages", "--help"],
    ] {
        home.fpl(args).success();
    }
}

/// Adopting moves nothing, and the release before profiles finds its item and its config.
#[test]
fn the_adopted_password_stays_where_the_release_before_finds_it() {
    let portal = Portal::start(Answer::Session);
    let home = Home::adopted(&portal);
    assert_eq!(home.config()["username"], "me@example.com");
    assert_eq!(home.read().0, 0);
    assert_eq!(
        portal.last(),
        Some(("me@example.com".into(), "dummy-one".into()))
    );
    assert_eq!(home.item("me@example.com").as_deref(), Some("dummy-one"));
    let shown = home
        .fpl(&["--profile", "home", "--json", "config", "show"])
        .success();
    let v: Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert_eq!(
        v,
        json!({"profile": "home", "username": "me@example.com", "account": "1234567890"})
    );
    let shown = home.fpl(&["--json", "config", "show"]).success();
    let v: Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert!(v["profiles"]["home"].is_object(), "{v}");
    // `info` is a static document, also over a config that does not read.
    std::fs::write(home.path("fpl-cli/config.json"), "{not json").unwrap();
    home.fpl(&["info"]).success();
    std::fs::write(home.path("fpl-cli/config.json"), v.to_string()).unwrap();
    let said = text(
        &home
            .fpl(&[
                "--profile",
                "home",
                "config",
                "set",
                "username",
                "you@example.com",
            ])
            .code(2),
    );
    assert!(said.contains("profiles add"), "{said}");
}

/// Each answer to the password, the reason a later command stops with, and how often the
/// password goes out in three commands.
#[test]
fn a_password_that_did_not_sign_in_is_not_sent_again() {
    for (answer, reason, code, sent) in [
        (Answer::Wrong, "password_refused", 3, 1),
        (Answer::Locked, "account_locked", 3, 1),
        // Not judged: the next command tries again.
        (Answer::Busy, "", 5, 3),
    ] {
        let portal = Portal::start(answer);
        let home = Home::adopted(&portal);
        for _ in 0..3 {
            assert_eq!(home.read(), (code, reason.to_string()));
        }
        assert_eq!(portal.sent(), sent, "{reason}");
        let out = home.fpl(&["--profile", "home", "--json", "auth", "status"]);
        let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        match answer {
            Answer::Busy => assert!(v["password_block"].is_null(), "{v}"),
            _ => assert_eq!(v["password_block"]["reason"], reason),
        }
    }
}

/// A refused password waits for a person: another password, or one more try.
#[test]
fn a_refused_password_needs_a_new_one_or_a_retry() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::adopted(&portal);
    assert_eq!(home.read().1, "password_refused");
    let said = text(
        &home
            .fpl(&["--profile", "home", "auth", "login", "--non-interactive"])
            .code(3),
    );
    assert!(
        said.contains("auth login --overwrite --profile home"),
        "{said}"
    );
    home.fpl(&["--profile", "home", "auth", "retry"]).code(6);
    assert_eq!(portal.sent(), 1);

    portal.answers(Answer::Session);
    let retry = ["--profile", "home", "--json", "auth", "retry", "--force"];
    let v: Value = serde_json::from_slice(&home.fpl(&retry).success().get_output().stdout).unwrap();
    assert_eq!(
        v,
        json!({"schema": "auth-retry/v1", "sent": true, "signed_in": true})
    );
    let v: Value = serde_json::from_slice(&home.fpl(&retry).success().get_output().stdout).unwrap();
    assert_eq!(v["sent"], false);
    assert_eq!(portal.sent(), 2);
}

/// A new password is stored with the try it gets: refused, it is on record and not sent
/// again; taken, it is the one that is stored.
#[test]
fn a_new_password_is_stored_with_its_try() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::adopted(&portal);
    let login = [
        "--profile",
        "home",
        "auth",
        "login",
        "--overwrite",
        "--password-stdin",
    ];
    home.fpl_with(&login, "dummy-two\n", &[]).code(3);
    assert_eq!(
        portal.last(),
        Some(("me@example.com".into(), "dummy-two".into()))
    );
    assert_eq!(home.read().1, "password_refused");
    assert_eq!(portal.sent(), 1);
    portal.answers(Answer::Session);
    home.fpl_with(&login, "dummy-three\n", &[]).success();
    assert_eq!(home.item("me@example.com").as_deref(), Some("dummy-three"));
    assert_eq!(home.read().0, 0);
}

/// Two logins, each with its own username, password and record.
#[test]
fn profiles_keep_their_passwords_apart() {
    let portal = Portal::start(Answer::Session);
    let home = Home::adopted(&portal);
    home.fpl(&["profiles", "add", "work"]).success();
    let work = |args: &[&str], stdin: &str| {
        home.fpl_with(&[&["--profile", "work"][..], args].concat(), stdin, &[])
    };
    work(
        &["auth", "login", "--password-stdin", "--non-interactive"],
        "dummy-two\n",
    )
    .code(2);
    work(
        &[
            "auth",
            "login",
            "--username",
            "you@example.com",
            "--password-stdin",
            "--non-interactive",
        ],
        "dummy-two\n",
    )
    .success();
    assert_eq!(
        portal.last(),
        Some(("you@example.com".into(), "dummy-two".into()))
    );
    assert_eq!(home.item("you@example.com"), None, "in the vault");
    work(&["config", "set", "username", "other@example.com"], "").success();
    let out = work(&["--json", "api", "GET", "/data"], "").code(3);
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["error"]["reason"], "account_mismatch");
    assert_eq!(portal.sent(), 1);
    work(&["auth", "logout"], "").success();
    assert_eq!(home.read().0, 0);
    home.fpl(&["profiles", "remove", "home", "--force"])
        .success();
    assert_eq!(home.item("me@example.com"), None);
    assert!(home.config()["username"].is_null());
}

/// `auth logout` sends nothing: FPL keeps no session to end.
#[test]
fn a_logout_sends_nothing() {
    let portal = Portal::start(Answer::Session);
    let home = Home::adopted(&portal);
    home.fpl(&["--profile", "home", "auth", "logout"]).success();
    assert_eq!(home.item("me@example.com"), None);
    assert_eq!(portal.sent(), 0);
    home.fpl(&["profiles", "list"]).success();
}

/// `auth reset` takes the passwords from before profiles with the vault, so a refused
/// password does not outlive its record.
#[test]
fn a_reset_takes_the_adopted_password_with_its_record() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::adopted(&portal);
    assert_eq!(home.read().1, "password_refused");
    home.fpl(&["auth", "reset", "--force"]).success();
    assert_eq!(home.item("me@example.com"), None);
    home.read();
    assert_eq!(portal.sent(), 1);
}

/// `fpl mcp` takes the extension's variables only while no profile exists, and says whose
/// login it acts for.
#[test]
fn the_extension_login_is_used_only_while_there_is_no_profile() {
    let portal = Portal::start(Answer::Session);
    let home = Home::before_profiles(&portal);
    std::fs::remove_file(home.path("fpl-cli/config.json")).unwrap();
    let env = [
        ("FPL_USERNAME", "ext@example.com"),
        ("FPL_PASSWORD", "dummy-ext"),
    ];
    let info: Value = serde_json::from_slice(
        &home
            .fpl_with(&["info"], "", &env)
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(info["mcp_environment_login"], "ext@example.com");
    home.fpl_with(&["mcp", "--list-tools"], "", &env).success();
    home.write("fpl-cli/config.json", r#"{"profiles":{"home":{}}}"#);
    let said = text(&home.fpl_with(&["mcp", "--list-tools"], "", &env).code(2));
    assert!(said.contains("home"), "{said}");
    let info: Value = serde_json::from_slice(
        &home
            .fpl_with(&["info"], "", &env)
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(info["mcp_environment_login"].is_null());
    home.fpl_with(&["mcp", "--list-tools", "--profile", "home"], "", &env)
        .success();
}

/// The vault file of the extension's record: entries are named by a hash of their name.
fn environment_entry(home: &Home) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new()
        .chain_update(b"pk-cli-vault/1\0")
        .chain_update(b"environment-login")
        .finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    home.path("fpl/vault").join(format!("{hex}.pkv"))
}

/// One `fpl mcp` server in the extension's mode, as Claude Desktop starts one at each
/// launch: it calls `fpl_balance` once and ends. The tool's text.
fn extension_call(home: &Home) -> String {
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "fpl_balance", "arguments": {}}}),
    ];
    let stdin: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let env = [
        ("FPL_USERNAME", "ext@example.com"),
        ("FPL_PASSWORD", "dummy-ext"),
    ];
    let out = home.fpl_with(&["mcp"], &stdin, &env);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let call = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| m["id"] == 2)
        .unwrap_or_else(|| panic!("no answer to the call: {stdout}"));
    call["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Claude Desktop starts a new server at each launch: a refusal of the extension's
/// password is kept in the vault, so no new server sends it again. `auth status` shows
/// it and `auth retry` lets the next server send it once more.
#[test]
fn the_extension_password_is_not_sent_again_after_a_restart() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::before_profiles(&portal);
    std::fs::remove_file(home.path("fpl-cli/config.json")).unwrap();
    for _ in 0..3 {
        extension_call(&home);
    }
    assert_eq!(portal.sent(), 1);
    assert_eq!(
        portal.last(),
        Some(("ext@example.com".into(), "dummy-ext".into()))
    );
    let said = extension_call(&home);
    assert!(said.contains("not sent again"), "{said}");
    assert!(said.contains("profiles adopt"), "{said}");

    let status = home.fpl(&["--json", "auth", "status"]).success();
    let v: Value = serde_json::from_slice(&status.get_output().stdout).unwrap();
    assert_eq!(v["schema"], "auth-status/v1", "{v}");
    assert_eq!(v["username"], "ext@example.com");
    assert_eq!(v["method"], "environment");
    assert_eq!(v["authenticated"], false);
    assert_eq!(v["password_block"]["reason"], "password_refused");
    let vault = std::fs::read_dir(home.path("fpl/vault")).unwrap();
    for entry in vault.flatten() {
        let text = std::fs::read(entry.path()).unwrap();
        assert!(!String::from_utf8_lossy(&text).contains("dummy-ext"));
    }

    let retry = home.fpl(&["--json", "auth", "retry", "--force"]).success();
    let v: Value = serde_json::from_slice(&retry.get_output().stdout).unwrap();
    assert_eq!(
        (&v["cleared"], &v["sent"]),
        (&json!(true), &json!(false)),
        "{v}"
    );
    assert_eq!(portal.sent(), 1, "the retry sends nothing itself");
    portal.answers(Answer::Session);
    extension_call(&home);
    assert_eq!(portal.sent(), 2);
    let status = home.fpl(&["--json", "auth", "status"]).success();
    let v: Value = serde_json::from_slice(&status.get_output().stdout).unwrap();
    assert_eq!(v["authenticated"], true, "{v}");
    assert!(v.get("password_block").is_none(), "{v}");

    // The first profile makes the record unused, and takes it: it holds no refusal now.
    home.fpl(&["profiles", "add", "home"]).success();
    assert!(!environment_entry(&home).exists());
}

/// A profile made and removed again leaves the extension's refusal in place: the
/// refused password is not sent by the next server either.
#[test]
fn a_profile_made_and_removed_leaves_the_extensions_refusal() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::before_profiles(&portal);
    std::fs::remove_file(home.path("fpl-cli/config.json")).unwrap();
    extension_call(&home);
    assert_eq!(portal.sent(), 1);
    home.fpl(&["profiles", "add", "home"]).success();
    assert!(environment_entry(&home).exists(), "the refusal stays");
    home.fpl(&["profiles", "remove", "home", "--force"])
        .success();
    let said = extension_call(&home);
    assert!(said.contains("not sent again"), "{said}");
    assert_eq!(portal.sent(), 1);
}

/// A record that does not read stops the extension's tool calls, as a profile's does,
/// until `auth retry` removes it after asking.
#[test]
fn a_damaged_extension_record_stops_the_tool_calls() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::before_profiles(&portal);
    std::fs::remove_file(home.path("fpl-cli/config.json")).unwrap();
    extension_call(&home);
    assert_eq!(portal.sent(), 1);
    let entry = environment_entry(&home);
    assert!(entry.exists());
    std::fs::write(&entry, "damaged").unwrap();
    portal.answers(Answer::Session);
    let said = extension_call(&home);
    assert_eq!(
        portal.sent(),
        1,
        "a damaged record sent the password: {said}"
    );
    assert!(said.contains("auth retry"), "{said}");
    home.fpl(&["auth", "status"]).failure();
    let retry = home.fpl(&["--json", "auth", "retry", "--force"]).success();
    let v: Value = serde_json::from_slice(&retry.get_output().stdout).unwrap();
    assert_eq!(v["cleared"], true, "{v}");
    extension_call(&home);
    assert_eq!(portal.sent(), 2);
}

/// A server that started in the extension's mode sends nothing once a profile exists: the
/// record of its refused password went with the first profile.
#[test]
fn a_running_extension_server_stops_once_a_profile_exists() {
    let portal = Portal::start(Answer::Wrong);
    let home = Home::before_profiles(&portal);
    std::fs::remove_file(home.path("fpl-cli/config.json")).unwrap();
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "fpl_balance", "arguments": {}}}),
    ];
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_fpl"))
        .arg("mcp")
        .env("HOME", home.dir.path())
        .env("XDG_CONFIG_HOME", home.dir.path())
        .env("FPL_TEST_KEYS", "1")
        .env("FPL_TEST_PORTAL", &home.portal)
        .env("FPL_USERNAME", "ext@example.com")
        .env("FPL_PASSWORD", "dummy-ext")
        .env_remove("FPL_ACCOUNT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = server.stdin.take().unwrap();
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(server.stdout.take().unwrap()));
    let mut answer = |id: u64| loop {
        let line = lines.next().unwrap().unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["id"] == id {
            return v;
        }
    };
    for r in &requests {
        writeln!(stdin, "{r}").unwrap();
    }
    answer(2);
    assert_eq!(portal.sent(), 1);
    home.fpl(&["profiles", "add", "home"]).success();
    let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "fpl_balance", "arguments": {}}});
    writeln!(stdin, "{call}").unwrap();
    let v = answer(3);
    let text = v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("home"), "{v}");
    assert_eq!(portal.sent(), 1, "the refused password went out again");
    drop(stdin);
    let _ = server.kill();
    let _ = server.wait();
}
