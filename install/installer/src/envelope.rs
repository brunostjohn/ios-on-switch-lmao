// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;
use std::time::Instant;

use serde::Serialize;
use serde_json::{Map, Value};

pub const VERSION: &str = match option_env!("SWITCH_INSTALLER_VERSION") {
    Some(v) => v,
    None => "0.1.0",
};
pub const SCHEMA_VERSION: u32 = 1;

pub const EXIT_OK: u8 = 0;
pub const EXIT_GENERAL: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_NOT_FOUND: u8 = 3;
pub const EXIT_PERMISSION: u8 = 4;
pub const EXIT_CONFLICT: u8 = 5;
pub const EXIT_TRANSIENT: u8 = 6;
pub const EXIT_CANCELLED: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    Human,
    Json,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResponseMeta {
    pub version: &'static str,
    pub schema_version: u32,
    pub command: String,
    pub duration_ms: u64,
    pub dry_run: bool,
    pub mock: bool,
    pub session_id: Option<String>,
    pub revision: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub hint: String,
    pub retryable: bool,
    pub context: Value,
    pub next_commands: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResponseEnvelope {
    pub ok: bool,
    pub data: Value,
    pub error: Option<ErrorBody>,
    pub meta: ResponseMeta,
}

#[derive(Clone, Debug)]
pub struct CliError {
    pub exit_code: u8,
    pub code: String,
    pub message: String,
    pub hint: String,
    pub retryable: bool,
    pub context: Value,
    pub next_commands: Vec<String>,
    pub session_id: Option<String>,
    pub revision: Option<u64>,
}

impl CliError {
    pub fn new(exit_code: u8, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit_code,
            code: code.into(),
            message: message.into(),
            hint: String::new(),
            retryable: exit_code == EXIT_TRANSIENT,
            context: Value::Object(Map::new()),
            next_commands: Vec::new(),
            session_id: None,
            revision: None,
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(EXIT_USAGE, "usage_error", message)
    }

    pub fn invalid_path(message: impl Into<String>) -> Self {
        Self::new(EXIT_USAGE, "invalid_path", message).with_hint("Use a direct path without '..' segments.")
    }

    pub fn not_found(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_NOT_FOUND, code, message)
    }

    pub fn permission(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_PERMISSION, code, message)
    }

    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_CONFLICT, code, message)
    }

    pub fn transient(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_TRANSIENT, code, message).with_retryable(true)
    }

    pub fn general(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_GENERAL, code, message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(EXIT_CANCELLED, "cancelled", message)
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_context(mut self, context: Value) -> Self {
        self.context = context;
        self
    }

    pub fn with_next_commands(mut self, next_commands: Vec<String>) -> Self {
        self.next_commands = next_commands;
        self
    }

    pub fn with_session(mut self, session_id: Option<String>, revision: Option<u64>) -> Self {
        self.session_id = session_id;
        self.revision = revision;
        self
    }
}

pub struct SuccessPayload {
    pub data: Value,
    pub human: String,
    pub quiet: Option<String>,
    pub session_id: Option<String>,
    pub revision: Option<u64>,
    pub exit_code: u8,
}

impl SuccessPayload {
    pub fn new(data: Value, human: impl Into<String>) -> Self {
        Self {
            data,
            human: human.into(),
            quiet: None,
            session_id: None,
            revision: None,
            exit_code: EXIT_OK,
        }
    }

    pub fn with_quiet(mut self, quiet: impl Into<String>) -> Self {
        self.quiet = Some(quiet.into());
        self
    }

    pub fn with_session(mut self, session_id: Option<String>, revision: Option<u64>) -> Self {
        self.session_id = session_id;
        self.revision = revision;
        self
    }

    pub fn with_exit_code(mut self, exit_code: u8) -> Self {
        self.exit_code = exit_code;
        self
    }
}

pub fn make_meta(
    command: &str,
    started: Instant,
    dry_run: bool,
    mock: bool,
    session_id: Option<String>,
    revision: Option<u64>,
) -> ResponseMeta {
    ResponseMeta {
        version: VERSION,
        schema_version: SCHEMA_VERSION,
        command: command.to_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
        dry_run,
        mock,
        session_id,
        revision,
    }
}

pub fn emit_success(
    out: &mut dyn Write,
    mode: OutputMode,
    quiet: bool,
    fields: &[String],
    payload: SuccessPayload,
    meta: ResponseMeta,
) -> u8 {
    match mode {
        OutputMode::Json => {
            let projected = if fields.is_empty() {
                payload.data
            } else {
                project_fields(payload.data, fields)
            };
            let env = ResponseEnvelope {
                ok: payload.exit_code == EXIT_OK,
                data: projected,
                error: None,
                meta,
            };
            let _ = serde_json::to_writer(&mut *out, &env);
            let _ = writeln!(out);
            let _ = out.flush();
        }
        OutputMode::Human => {
            if quiet {
                if let Some(q) = payload.quiet {
                    let _ = write!(out, "{q}");
                    if !q.is_empty() && !q.ends_with('\n') {
                        let _ = writeln!(out);
                    }
                    let _ = out.flush();
                }
            } else if !payload.human.is_empty() {
                let _ = write!(out, "{}", payload.human);
                if !payload.human.ends_with('\n') {
                    let _ = writeln!(out);
                }
                let _ = out.flush();
            }
        }
    }
    payload.exit_code
}

pub fn emit_error(
    out: &mut dyn Write,
    err_out: &mut dyn Write,
    mode: OutputMode,
    err: CliError,
    meta: ResponseMeta,
) -> u8 {
    let code = err.exit_code;
    match mode {
        OutputMode::Json => {
            let env = ResponseEnvelope {
                ok: false,
                data: Value::Null,
                error: Some(ErrorBody {
                    code: err.code,
                    message: err.message,
                    hint: err.hint,
                    retryable: err.retryable,
                    context: err.context,
                    next_commands: err.next_commands,
                }),
                meta,
            };
            let _ = serde_json::to_writer(&mut *out, &env);
            let _ = writeln!(out);
            let _ = out.flush();
        }
        OutputMode::Human => {
            let _ = writeln!(err_out, "error [{}]: {}", err.code, err.message);
            if !err.hint.is_empty() {
                let _ = writeln!(err_out, "hint: {}", err.hint);
            }
            if !err.next_commands.is_empty() {
                let _ = writeln!(err_out, "next:");
                for cmd in &err.next_commands {
                    let _ = writeln!(err_out, "  {cmd}");
                }
            }
            let _ = err_out.flush();
        }
    }
    code
}

pub fn project_fields(value: Value, fields: &[String]) -> Value {
    if fields.is_empty() {
        return value;
    }
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(|v| project_object(v, fields)).collect()),
        Value::Object(mut map) => {
            let has_direct_match = fields
                .iter()
                .any(|f| map.contains_key(f.split('.').next().unwrap_or(f)));
            if !has_direct_match {
                for list_key in ["cards", "builds", "sessions", "checks"] {
                    if let Some(Value::Array(items)) = map.remove(list_key) {
                        let projected: Vec<Value> = items.into_iter().map(|v| project_object(v, fields)).collect();
                        map.insert(list_key.to_owned(), Value::Array(projected));
                        return Value::Object(map);
                    }
                }
            }
            project_object(Value::Object(map), fields)
        }
        other => other,
    }
}

fn project_object(value: Value, fields: &[String]) -> Value {
    let Value::Object(map) = value else {
        return value;
    };
    let mut out = Map::new();
    for field in fields {
        let mut segments = field.split('.');
        let Some(first) = segments.next() else {
            continue;
        };
        let rest: Vec<&str> = segments.collect();
        if rest.is_empty() {
            if let Some(val) = map.get(first) {
                out.insert(first.to_owned(), val.clone());
            }
        } else if let Some(val) = lookup_path(map.get(first), &rest) {
            out.insert(field.clone(), val.clone());
        }
    }
    Value::Object(out)
}

fn lookup_path<'a>(mut cur: Option<&'a Value>, segments: &[&str]) -> Option<&'a Value> {
    for &seg in segments {
        cur = match cur? {
            Value::Object(map) => map.get(seg),
            _ => return None,
        };
    }
    cur
}

pub fn color_enabled(no_color_flag: bool, is_stdout_tty: bool, mode: OutputMode) -> bool {
    if no_color_flag || mode == OutputMode::Json || !is_stdout_tty {
        return false;
    }
    if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if std::env::var("TERM").is_ok_and(|t| t == "dumb") {
        return false;
    }
    true
}
