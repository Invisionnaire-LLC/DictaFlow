//! Whether AI cleanup is working, and if not, why: shown in Settings and, the first
//! time it breaks, in the pill.

use std::fmt;

use reqwest::StatusCode;
use serde::Serialize;

const MAX_SERVER_MESSAGE_CHARS: usize = 200;

/// Failures that need more than a generic message.
#[derive(Debug)]
pub enum CleanupError {
    /// The server answered with an HTTP error.
    Http {
        label: String,
        status: StatusCode,
        message: Option<String>,
    },
    /// The model answered, but the reply can't be used.
    Rejected(&'static str),
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CleanupError::Http {
                label,
                status,
                message,
            } => {
                write!(f, "{label} http status {status}")?;
                match message {
                    Some(m) => write!(f, ": {m}"),
                    None => Ok(()),
                }
            }
            CleanupError::Rejected(why) => write!(f, "the reply {why}"),
        }
    }
}

impl std::error::Error for CleanupError {}

/// The server's own explanation from an error body: `{"error":"..."}` or
/// `{"error":{"message":"..."}}`. Anything else in the body is ignored, because it
/// could repeat the dictated text and this ends up in the log.
pub fn server_error_message(body: &str) -> Option<String> {
    let body: serde_json::Value = serde_json::from_str(body).ok()?;
    let error = &body["error"];
    let message = error.as_str().or_else(|| error["message"].as_str())?;
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = one_line.chars().take(MAX_SERVER_MESSAGE_CHARS).collect();
    (!short.is_empty()).then_some(short)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Failure {
    /// The server or model doesn't work: every dictation will miss AI cleanup.
    Off,
    /// No reply in time, which can happen to a single long dictation.
    Slow,
    /// It works, but this one reply was not good enough to use.
    Rejected,
}

/// Classify a failed attempt and explain it in plain words. `server` is the name the
/// user knows it by.
pub fn explain(server: &str, err: &anyhow::Error) -> (Failure, String) {
    match err.downcast_ref::<CleanupError>() {
        Some(CleanupError::Rejected(why)) => {
            return (
                Failure::Rejected,
                format!("The reply {why}, so it was not used."),
            )
        }
        Some(CleanupError::Http {
            status, message, ..
        }) => {
            let reason = match message {
                Some(m) => format!("{server} reported an error: \"{m}\""),
                None => format!("{server} reported an error ({status})."),
            };
            return (Failure::Off, reason);
        }
        None => {}
    }
    let http = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<reqwest::Error>());
    match http {
        Some(e) if e.is_connect() => (
            Failure::Off,
            format!("Could not connect to {server}. Check that it is running."),
        ),
        Some(e) if e.is_timeout() => (Failure::Slow, format!("{server} took too long to reply.")),
        Some(_) => (
            Failure::Off,
            format!("{server} sent a reply DictaFlow could not read."),
        ),
        None => (Failure::Off, format!("{err}.")),
    }
}

/// What Settings shows about the last attempt.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CleanupStatus {
    /// None until the first attempt with the current engine and model.
    pub working: Option<bool>,
    /// Why it didn't work, in plain words.
    pub reason: String,
}

#[derive(Debug, Default, PartialEq)]
enum Notice {
    #[default]
    Ready,
    /// Cleanup just went off; the pill still has to say so.
    Due,
    /// Already shown. Stay quiet until cleanup works again.
    Shown,
}

/// Remembers the last attempt, and whether the user was told that cleanup is off.
#[derive(Default)]
pub struct Health {
    status: CleanupStatus,
    notice: Notice,
}

impl Health {
    pub fn status(&self) -> CleanupStatus {
        self.status.clone()
    }

    pub fn worked(&mut self) {
        self.status = CleanupStatus {
            working: Some(true),
            reason: String::new(),
        };
        self.notice = Notice::Ready;
    }

    /// `dictating` is false for the warmup, which only updates Settings: the server may
    /// still be starting, and nobody is looking at the pill.
    pub fn failed(&mut self, failure: Failure, reason: String, dictating: bool) {
        self.status = CleanupStatus {
            working: Some(false),
            reason,
        };
        match failure {
            Failure::Off if dictating && self.notice == Notice::Ready => self.notice = Notice::Due,
            Failure::Rejected => self.notice = Notice::Ready,
            _ => {}
        }
    }

    /// True once each time cleanup goes from working to off.
    pub fn take_off_notice(&mut self) -> bool {
        let due = self.notice == Notice::Due;
        if due {
            self.notice = Notice::Shown;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn finds_the_error_message_in_each_format() {
        for (body, expected) in [
            (
                r#"{"error":{"message":"No models loaded. Load one first.","code":null}}"#,
                "No models loaded. Load one first.",
            ),
            (r#"{"error":"Model\n  unloaded"}"#, "Model unloaded"),
            (r#"{"error":"model 'x' not found"}"#, "model 'x' not found"),
        ] {
            assert_eq!(server_error_message(body).as_deref(), Some(expected));
        }
    }

    #[test]
    fn ignores_everything_but_the_error_message() {
        for body in [
            "",
            "my dictated text",
            r#"{"prompt":"my dictated text"}"#,
            r#"{"error":{"prompt":"my dictated text"}}"#,
            r#"{"error":" "}"#,
        ] {
            assert_eq!(server_error_message(body), None, "{body}");
        }
    }

    #[test]
    fn trims_long_error_messages() {
        let body = format!(r#"{{"error":"{}"}}"#, "ñ".repeat(500));
        assert_eq!(server_error_message(&body).unwrap().chars().count(), 200);
    }

    fn health_after(failures: &[Failure]) -> Health {
        let mut health = Health::default();
        for f in failures {
            health.failed(*f, String::new(), true);
        }
        health
    }

    #[test]
    fn notifies_once_until_cleanup_works_again() {
        let mut health = health_after(&[Failure::Off]);
        assert!(health.take_off_notice());
        assert!(!health.take_off_notice());
        health.failed(Failure::Off, String::new(), true);
        health.failed(Failure::Slow, String::new(), true);
        health.failed(Failure::Off, String::new(), true);
        assert!(!health.take_off_notice());

        health.worked();
        assert_eq!(health.status().working, Some(true));
        assert!(!health.take_off_notice());
        health.failed(Failure::Off, String::new(), true);
        assert!(health.take_off_notice());
    }

    #[test]
    fn timeouts_and_rejected_replies_only_show_in_settings() {
        for failure in [Failure::Slow, Failure::Rejected] {
            let mut health = health_after(&[failure]);
            assert!(!health.take_off_notice(), "{failure:?}");
            assert_eq!(health.status().working, Some(false));
        }
    }

    #[test]
    fn a_failed_warmup_waits_for_the_first_dictation() {
        let mut health = Health::default();
        health.failed(Failure::Off, "why".into(), false);
        assert_eq!(health.status().reason, "why");
        assert!(!health.take_off_notice());
        health.failed(Failure::Off, "why".into(), true);
        assert!(health.take_off_notice());
    }

    /// Answer one request on a local port with `response` (None = never answer),
    /// and explain the error the client gets.
    fn explain_server(response: Option<&'static str>) -> (Failure, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            match response {
                Some(r) => stream.write_all(r.as_bytes()).unwrap(),
                None => std::thread::sleep(Duration::from_secs(2)),
            }
        });
        let client = crate::cleanup::http_client(Duration::from_millis(500), &url);
        let err =
            crate::cleanup::post_json::<_, serde_json::Value>(&client, &url, &"hi", None, "test")
                .unwrap_err();
        explain("Ollama", &err)
    }

    #[test]
    fn explains_real_http_failures() {
        let (failure, reason) = explain_server(Some(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 31\r\nConnection: close\r\n\r\n{\"error\":\"model 'x' not found\"}",
        ));
        assert_eq!(failure, Failure::Off);
        assert_eq!(reason, "Ollama reported an error: \"model 'x' not found\"");

        assert_eq!(explain_server(None).0, Failure::Slow);

        // Nothing listens on port 1.
        let url = "http://127.0.0.1:1/";
        let client = crate::cleanup::http_client(Duration::from_millis(500), url);
        let err = crate::cleanup::get_json::<serde_json::Value>(&client, url, "test").unwrap_err();
        let (failure, reason) = explain("Ollama", &err);
        assert_eq!(failure, Failure::Off);
        assert!(
            reason.starts_with("Could not connect to Ollama"),
            "{reason}"
        );
    }
}
