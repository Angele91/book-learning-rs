//! One structured call: system prompt + user prompt + JSON schema in, the
//! parsed JSON out.
//!
//! The API path (raw HTTP; Rust has no official SDK): `POST /v1/messages`,
//! `anthropic-version: 2026-10-21`, `output_config.format` = the schema, and
//! the server-side refusal fallback (`fallbacks: "default"`), so a policy
//! decline is retried on another model inside the same call. Thinking is left
//! adaptive and the effort is the caller's.
//!
//! The subscription path: `claude -p --output-format json --json-schema …`
//! with the same system prompt, no tools and no settings, so it costs what
//! the API call would (v1 measured 3-5x without a system prompt of its own).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::AiError;

const API: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// A request for JSON.
#[derive(Debug, Clone)]
pub struct Structured {
    pub system: String,
    pub prompt: String,
    pub schema: Value,
    /// `low` | `medium` | `high` …
    pub effort: String,
    pub max_tokens: u32,
}

/// How to reach Claude.
pub struct Claude {
    /// Model id for the API (`claude-sonnet-5-5`).
    pub model: String,
    key: Option<String>,
    http: reqwest::blocking::Client,
    /// Whether `claude -p` may be used when the API cannot answer.
    pub subscription_fallback: bool,
}

impl Claude {
    pub fn new(model: String, key: Option<String>) -> Self {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(240))
            .build()
            .expect("http client");
        Claude {
            model,
            key,
            http,
            subscription_fallback: true,
        }
    }

    /// The key from the Keychain and v1's model setting (or Sonnet 5.5).
    pub fn from_keychain(model: Option<String>) -> Self {
        Self::new(
            model.unwrap_or_else(|| "claude-sonnet-5-5".into()),
            crate::keychain::anthropic_key(),
        )
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// The JSON answer: from the API with the key, else from the subscription.
    /// When both fail, the API's error is the one reported (it concerns the
    /// provider the reader chose).
    pub fn structured(&self, req: &Structured) -> Result<Value, AiError> {
        let api = match &self.key {
            Some(key) => match self.via_api(key, req) {
                Ok(v) => return Ok(v),
                // A refusal is an answer, not an outage: no second voice.
                Err(e @ AiError::Refused(_)) => return Err(e),
                Err(e) => Some(e),
            },
            None => None,
        };
        if self.subscription_fallback {
            match self.via_cli(req) {
                Ok(v) => return Ok(v),
                Err(e) => return Err(api.unwrap_or(e)),
            }
        }
        Err(api.unwrap_or(AiError::Unavailable))
    }

    /// The request body (public for tests).
    pub fn body(&self, req: &Structured) -> Value {
        json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": [{ "role": "user", "content": req.prompt }],
            "output_config": {
                "effort": req.effort,
                "format": { "type": "json_schema", "schema": req.schema },
            },
            "fallbacks": "default",
        })
    }

    fn via_api(&self, key: &str, req: &Structured) -> Result<Value, AiError> {
        let res = self
            .http
            .post(API)
            .header("x-api-key", key)
            .header("anthropic-version", VERSION)
            .header("anthropic-beta", FALLBACK_BETA)
            .json(&self.body(req))
            .send()
            .map_err(|e| AiError::Api(format!("did not answer: {e}")))?;
        let status = res.status();
        let body: Value = res
            .json()
            .map_err(|e| AiError::Api(format!("{status}: unreadable answer ({e})")))?;
        if !status.is_success() {
            let message = body["error"]["message"].as_str().unwrap_or("").to_string();
            return Err(AiError::Api(format!("{status}: {message}")));
        }
        parse_message(&body)
    }

    fn via_cli(&self, req: &Structured) -> Result<Value, AiError> {
        let alias = cli_alias(&self.model);
        // An app opened from Finder has a bare PATH, without the folder
        // `claude` installs itself in.
        let mut dirs: Vec<PathBuf> =
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
        dirs.extend(std::env::home_dir().map(|h| h.join(".local").join("bin")));
        let program = claude_program(std::env::consts::OS, &dirs);
        let path = std::env::join_paths(&dirs).map_err(|e| AiError::Cli(format!("PATH: {e}")))?;
        let mut child = Command::new(program)
            .env("PATH", path)
            .args([
                "-p",
                "--output-format",
                "json",
                "--json-schema",
                &req.schema.to_string(),
                "--model",
                alias,
                "--effort",
                &req.effort,
                "--system-prompt",
                &req.system,
                "--tools",
                "",
                "--no-session-persistence",
                "--setting-sources",
                "",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| AiError::Cli(format!("cannot start: {e}")))?;
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(req.prompt.as_bytes())
            .map_err(|e| AiError::Cli(e.to_string()))?;
        let out = child.wait_with_output().map_err(|e| AiError::Cli(e.to_string()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(AiError::Cli(format!("exit {}: {}", out.status, err.chars().take(300).collect::<String>())));
        }
        parse_cli(&String::from_utf8_lossy(&out.stdout))
    }
}

/// What to run as `claude`. Windows finds only `.exe` by name, and npm puts a
/// `claude.cmd` on the PATH, which cannot take the multi-line system prompt:
/// the `.exe` that shim runs sits under the same folder.
fn claude_program(os: &str, dirs: &[PathBuf]) -> PathBuf {
    if os == "windows" {
        for dir in dirs {
            let npm = dir.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
            for exe in [dir.join("claude.exe"), npm] {
                if exe.is_file() {
                    return exe;
                }
            }
        }
    }
    "claude".into()
}

/// `claude-sonnet-5-5` → `sonnet`, and so on; anything else passes as is.
pub fn cli_alias(model: &str) -> &str {
    for family in ["haiku", "sonnet", "opus", "fable"] {
        if model.contains(family) {
            return family;
        }
    }
    model
}

/// The JSON a Messages API response carries, after checking why it stopped.
pub fn parse_message(body: &Value) -> Result<Value, AiError> {
    match body["stop_reason"].as_str() {
        Some("refusal") => {
            let category = body["stop_details"]["category"].as_str().unwrap_or("unspecified");
            return Err(AiError::Refused(category.to_string()));
        }
        Some("max_tokens") => return Err(AiError::Truncated),
        _ => {}
    }
    let text: String = body["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect()
        })
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| AiError::BadJson(format!("{e}: {}", text.chars().take(120).collect::<String>())))
}

/// The JSON `claude -p --output-format json` printed: the structured output
/// if the CLI reports one, else its result text parsed as JSON.
pub fn parse_cli(stdout: &str) -> Result<Value, AiError> {
    let v: Value = serde_json::from_str(stdout.trim()).map_err(|e| AiError::Cli(format!("unreadable output: {e}")))?;
    if v["is_error"] == true {
        return Err(AiError::Cli(v["result"].as_str().unwrap_or("error").to_string()));
    }
    for key in ["structured_output", "structuredOutput"] {
        if v[key].is_object() || v[key].is_array() {
            return Ok(v[key].clone());
        }
    }
    let text = v["result"].as_str().unwrap_or("");
    serde_json::from_str(text).map_err(|e| AiError::BadJson(format!("{e}: {}", text.chars().take(120).collect::<String>())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> Structured {
        Structured {
            system: "sys".into(),
            prompt: "hi".into(),
            schema: json!({"type": "object", "properties": {"a": {"type": "integer"}}, "required": ["a"], "additionalProperties": false}),
            effort: "low".into(),
            max_tokens: 1000,
        }
    }

    #[test]
    fn the_body_asks_for_json_with_the_fallback() {
        let c = Claude::new("claude-sonnet-5-5".into(), None);
        let b = c.body(&req());
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["fallbacks"], "default");
        assert!(b.get("temperature").is_none(), "2026-10-21 rejects sampling parameters");
        assert!(b.get("thinking").is_none(), "Sonnet 5.5: adaptive by default; disabled is a 400");
    }

    #[test]
    fn refusals_truncation_and_text_are_told_apart() {
        let ok = json!({"stop_reason": "end_turn", "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{\"a\": 3}"}]});
        assert_eq!(parse_message(&ok).unwrap(), json!({"a": 3}));
        let refused = json!({"stop_reason": "refusal", "stop_details": {"category": "cyber"}, "content": []});
        assert!(matches!(parse_message(&refused), Err(AiError::Refused(c)) if c == "cyber"));
        let cut = json!({"stop_reason": "max_tokens", "content": [{"type": "text", "text": "{\"a\""}]});
        assert!(matches!(parse_message(&cut), Err(AiError::Truncated)));
        let prose = json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "Sure!"}]});
        assert!(matches!(parse_message(&prose), Err(AiError::BadJson(_))));
    }

    #[test]
    fn the_cli_answer_is_read_either_way() {
        assert_eq!(parse_cli(r#"{"type":"result","is_error":false,"result":"","structured_output":{"a":1}}"#).unwrap(), json!({"a": 1}));
        assert_eq!(parse_cli(r#"{"type":"result","is_error":false,"result":"{\"a\":2}"}"#).unwrap(), json!({"a": 2}));
        assert!(parse_cli(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#).is_err());
    }

    #[test]
    fn windows_finds_the_exe_behind_the_npm_shim() {
        let dir = std::env::temp_dir().join(format!("bl-claude-{}", std::process::id()));
        let npm = dir.join("node_modules/@anthropic-ai/claude-code/bin");
        std::fs::create_dir_all(&npm).unwrap();
        std::fs::write(npm.join("claude.exe"), b"").unwrap();
        let dirs = [dir.clone()];
        assert_eq!(claude_program("windows", &dirs), npm.join("claude.exe"));
        assert_eq!(claude_program("linux", &dirs), PathBuf::from("claude"));
        std::fs::write(dir.join("claude.exe"), b"").unwrap();
        assert_eq!(claude_program("windows", &dirs), dir.join("claude.exe"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_aliases() {
        assert_eq!(cli_alias("claude-sonnet-5-5"), "sonnet");
        assert_eq!(cli_alias("claude-haiku-5-5"), "haiku");
        assert_eq!(cli_alias("custom"), "custom");
    }
}
