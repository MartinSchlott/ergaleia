//! One Chrome process with one page, controlled over the DevTools protocol through a pipe.
//!
//! Through a pipe and not a port, because nobody else can then control the browser, and because
//! Chrome ends by itself when the pipe closes, even if this process crashes.

use super::proxy::{Network, Proxy};
use super::site;
use crate::job::spawn;
use crate::{Canceller, Error, Result, Tool};
use base64::prelude::{Engine, BASE64_STANDARD};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const MAX_WARNINGS: usize = 20;

/// When to give up.
#[derive(Clone)]
pub(super) struct Limits {
    pub canceller: Canceller,
    /// Set by the job itself, for example when another part of it has failed.
    pub stop: Canceller,
    pub deadline: Option<(Instant, Duration)>,
}

impl Limits {
    pub fn check(&self) -> Result<()> {
        if self.canceller.is_cancelled() || self.stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        match self.deadline {
            Some((at, limit)) if Instant::now() >= at => Err(Error::TimedOut(limit)),
            _ => Ok(()),
        }
    }
}

pub(super) struct Chrome {
    child: Child,
    /// `None` once closed.
    pipe: Option<ChildStdin>,
    messages: Receiver<Value>,
    limits: Limits,
    next_id: u64,
    session: Option<String>,
    /// The directory whose files the page may use, for local pages.
    site: Option<PathBuf>,
    pub proxy: Proxy,
    loaded: bool,
    quiet: bool,
    /// HTTP status of the page itself.
    pub status: Option<u16>,
    /// What the author of a page should know: scripts that failed, things that were blocked.
    pub warnings: Vec<String>,
    _profile: TempDir,
}

impl Chrome {
    /// `site` makes a local browser: it sees that directory and nothing else.
    pub fn start(
        program: &Path,
        site: Option<PathBuf>,
        network: Network,
        limits: Limits,
    ) -> Result<Self> {
        let profile = tempfile::Builder::new()
            .prefix("ergaleia-chrome-")
            .tempdir()
            .map_err(Error::io(
                "create a temporary directory in",
                std::env::temp_dir(),
            ))?;
        let proxy = Proxy::start(network).map_err(Error::io("start the proxy for", program))?;
        // Chrome expects its two pipes as file descriptors 3 and 4.
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                r#"exec "$@" 3<&0 4>&1 </dev/null >/dev/null"#,
                "chrome",
            ])
            .arg(program)
            .arg("--remote-debugging-pipe")
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg(format!("--proxy-server=socks5://{}", proxy.address))
            // Without it, Chrome reaches this machine directly.
            .arg("--proxy-bypass-list=<-loopback>")
            // Names are resolved by the proxy, never by Chrome.
            .arg("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1")
            // WebRTC would send packets past the proxy.
            .arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp")
            .arg("--webrtc-ip-handling-policy=disable_non_proxied_udp")
            // Never ask for the user's keychain.
            .args(["--use-mock-keychain", "--password-store=basic"])
            .args(["--no-first-run", "--disable-background-networking"])
            .args(["--disable-component-update", "--disable-sync"])
            .args(["--mute-audio", "--hide-scrollbars"])
            // Colours must not depend on the screen of this machine.
            .arg("--force-color-profile=srgb")
            .arg("about:blank")
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .env("HOME", profile.path())
            .env("TMPDIR", profile.path());
        let mut child = spawn(&mut command).map_err(Error::io("start", program))?;
        let pipe = child.stdin.take();
        let mut output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let (sender, messages) = channel();
        std::thread::spawn(move || {
            let mut message = Vec::new();
            while let Ok(1..) = output.read_until(0, &mut message) {
                message.pop();
                if let Ok(value) = serde_json::from_slice(&message) {
                    if sender.send(value).is_err() {
                        return;
                    }
                }
                message.clear();
            }
        });
        let mut chrome = Chrome {
            child,
            pipe,
            messages,
            limits,
            next_id: 0,
            session: None,
            site,
            proxy,
            loaded: false,
            quiet: false,
            status: None,
            warnings: Vec::new(),
            _profile: profile,
        };
        chrome.prepare()?;
        Ok(chrome)
    }

    fn prepare(&mut self) -> Result<()> {
        self.call("Browser.setDownloadBehavior", json!({"behavior": "deny"}))?;
        let target = self.call("Target.createTarget", json!({"url": "about:blank"}))?;
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )?;
        self.session = attached["sessionId"].as_str().map(str::to_owned);
        self.call("Page.enable", json!({}))?;
        self.call("Page.setLifecycleEventsEnabled", json!({"enabled": true}))?;
        self.call("Runtime.enable", json!({}))?;
        // A local page gets every file from us. Another one only must not see local files.
        let pattern = if self.site.is_some() {
            "*"
        } else {
            self.call("Network.enable", json!({}))?;
            "file:*"
        };
        let patterns = json!({"patterns": [{"urlPattern": pattern}]});
        self.call("Fetch.enable", patterns)?;
        Ok(())
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        loop {
            let Some(mut message) = self.next(Duration::from_millis(50))? else {
                continue;
            };
            if message["id"] == id {
                if let Some(error) = message["error"]["message"].as_str() {
                    return Err(unexpected(format!("{method}: {error}")));
                }
                return Ok(message["result"].take());
            }
        }
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let mut message = json!({"id": self.next_id, "method": method, "params": params});
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        let mut line = message.to_string().into_bytes();
        line.push(0);
        let pipe = self.pipe.as_mut().expect("open until dropped");
        pipe.write_all(&line)
            .map_err(|_| unexpected("the browser ended".into()))?;
        Ok(self.next_id)
    }

    /// Handles events until an answer arrives or the time is over.
    fn next(&mut self, wait: Duration) -> Result<Option<Value>> {
        self.limits.check()?;
        let message = match self.messages.recv_timeout(wait) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(unexpected("the browser ended".into()))
            }
        };
        if message["id"].is_u64() {
            return Ok(Some(message));
        }
        let params = &message["params"];
        match message["method"].as_str().unwrap_or_default() {
            "Fetch.requestPaused" => self.answer_request(params)?,
            "Page.loadEventFired" => self.loaded = true,
            "Page.lifecycleEvent" if params["name"] == "networkAlmostIdle" => {
                self.quiet = self.loaded;
            }
            "Page.javascriptDialogOpening" => {
                // It would stop the page forever.
                self.send("Page.handleJavaScriptDialog", json!({"accept": false}))?;
            }
            "Network.responseReceived" if params["type"] == "Document" => {
                if self.status.is_none() {
                    self.status = params["response"]["status"]
                        .as_u64()
                        .and_then(|s| s.try_into().ok());
                }
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let text = details["exception"]["description"]
                    .as_str()
                    .or(details["text"].as_str())
                    .unwrap_or("unknown");
                let first = text.lines().next().unwrap_or_default();
                let line = details["lineNumber"].as_u64().unwrap_or(0) + 1;
                self.warn(format!("script error in line {line}: {first}"));
            }
            "Inspector.targetCrashed" => return Err(page_failed("the page crashed", None)),
            _ => {}
        }
        Ok(None)
    }

    pub fn warn(&mut self, text: String) {
        if self.warnings.len() < MAX_WARNINGS && !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn answer_request(&mut self, params: &Value) -> Result<()> {
        let id = &params["requestId"];
        let url = params["request"]["url"].as_str().unwrap_or_default();
        let served = match &self.site {
            Some(dir) => site::serve(dir, url, &params["request"]["headers"]),
            None => Err("pages cannot use local files".into()),
        };
        match served {
            Ok(file) => {
                let headers: Vec<Value> = file
                    .headers
                    .into_iter()
                    .map(|(name, value)| json!({"name": name, "value": value}))
                    .collect();
                self.send(
                    "Fetch.fulfillRequest",
                    json!({
                        "requestId": id,
                        "responseCode": file.status,
                        "responseHeaders": headers,
                        "body": BASE64_STANDARD.encode(file.body),
                    }),
                )?;
            }
            Err(why) => {
                let shown: String = url.chars().take(200).collect();
                self.warn(format!(
                    "blocked {}: {why}",
                    shown.strip_prefix(site::ORIGIN).unwrap_or(&shown)
                ));
                let answer = json!({"requestId": id, "errorReason": "AccessDenied"});
                self.send("Fetch.failRequest", answer)?;
            }
        }
        Ok(())
    }

    /// Opens a page and waits until it has settled.
    pub fn open(&mut self, url: &str) -> Result<()> {
        self.load(url)?;
        // Many pages fetch their content after loading, and some never stop fetching.
        let latest = Instant::now() + Duration::from_secs(5);
        while !self.quiet && Instant::now() < latest {
            self.next(Duration::from_millis(50))?;
        }
        self.evaluate("document.fonts.ready.then(() => 1)")?;
        Ok(())
    }

    /// Opens a page and waits until it is loaded, with its pictures.
    pub fn load(&mut self, url: &str) -> Result<()> {
        self.loaded = false;
        self.quiet = false;
        let answer = self.call("Page.navigate", json!({"url": url}))?;
        if let Some(error) = answer["errorText"].as_str().filter(|e| !e.is_empty()) {
            let refused = self.proxy.refused();
            let hint = (!refused.is_empty()).then(|| {
                format!(
                    "{} is on this machine or in the local network; that must be allowed explicitly",
                    refused.join(", ")
                )
            });
            return Err(page_failed(
                &format!("the page did not open: {error}"),
                hint,
            ));
        }
        while !self.loaded {
            self.next(Duration::from_millis(50))?;
        }
        self.evaluate("document.fonts.ready.then(() => 1)")?;
        Ok(())
    }

    pub fn pause(&mut self, time: Duration) -> Result<()> {
        let end = Instant::now() + time;
        while let Some(rest) = end.checked_duration_since(Instant::now()) {
            self.next(rest.min(Duration::from_millis(50)))?;
        }
        Ok(())
    }

    /// Runs a script in the page and returns its value. Promises are awaited.
    pub fn evaluate(&mut self, script: &str) -> Result<Value> {
        let mut answer = self.call(
            "Runtime.evaluate",
            json!({"expression": script, "awaitPromise": true, "returnByValue": true}),
        )?;
        if let Some(error) = answer["exceptionDetails"]["exception"]["description"].as_str() {
            return Err(unexpected(error.lines().next().unwrap_or_default().into()));
        }
        Ok(answer["result"]["value"].take())
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        // The profile is thrown away, so there is nothing to save. Chrome has not been waited for,
        // so the process group cannot be anybody else's.
        unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
        self.pipe = None;
        let _ = self.child.wait();
        // Its helpers may still hold files of the profile for a moment. They hold the pipe too.
        while self.messages.recv_timeout(Duration::from_secs(5)).is_ok() {}
    }
}

pub(super) fn unexpected(detail: String) -> Error {
    Error::UnexpectedAnswer {
        tool: Tool::Browser,
        detail,
    }
}

pub(super) fn page_failed(message: &str, hint: Option<String>) -> Error {
    Error::PageFailed {
        message: message.into(),
        hint,
    }
}
