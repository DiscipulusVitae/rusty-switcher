use std::collections::HashMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::time::Duration;

const DEFAULT_BIND: &str = "127.0.0.1:8765";
const TOKEN_ENV: &str = "UBUNTU_LAYOUT_HELPER_TOKEN";
const BIND_ENV: &str = "UBUNTU_LAYOUT_HELPER_BIND";

const DBUS_DEST: &str = "local.ubuntu26setup.InputSourceSwitch";
const DBUS_PATH: &str = "/local/ubuntu26setup/InputSourceSwitch";
const DBUS_IFACE: &str = "local.ubuntu26setup.InputSourceSwitch";

struct Config {
    bind: String,
    token: Option<String>,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("ubuntu-layout-helper: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    // Parse CLI arguments for --config
    let mut config_path = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            if let Some(val) = args.next() {
                config_path = Some(val);
            } else {
                return Err("Missing value for --config".to_string());
            }
        }
    }

    let mut bind = env::var(BIND_ENV).unwrap_or_else(|_| DEFAULT_BIND.to_string());
    let mut token = env::var(TOKEN_ENV).ok();

    if let Some(ref path) = config_path {
        let (c_bind, c_token) = parse_config_file(path)?;
        if let Some(c_bind_val) = c_bind {
            bind = c_bind_val;
        }
        if let Some(c_token_val) = c_token {
            token = Some(c_token_val);
        }
    }

    let config = Config { bind, token };

    let listener =
        TcpListener::bind(&config.bind).map_err(|err| format!("bind {}: {err}", config.bind))?;
    println!("ubuntu-layout-helper listening on {}", config.bind);
    println!("set {TOKEN_ENV}=...; use Authorization: Bearer <token>");

    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                if let Err(err) = stream.set_read_timeout(Some(Duration::from_secs(2))) {
                    eprintln!("set read timeout failed: {err}");
                }
                if let Err(err) = handle_connection(&mut stream, &config) {
                    eprintln!("request failed: {err}");
                }
            }
            Err(err) => eprintln!("accept failed: {err}"),
        }
    }

    Ok(())
}

fn parse_config_file(path: &str) -> Result<(Option<String>, Option<String>), String> {
    let content =
        fs::read_to_string(path).map_err(|err| format!("read config file {path}: {err}"))?;

    let mut current_section = None;
    let mut host = None;
    let mut port = None;
    let mut token = None;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = Some(line[1..line.len() - 1].trim());
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let key = key.trim();
            let val = val.trim();
            let val = if (val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\''))
            {
                &val[1..val.len() - 1]
            } else {
                val
            };

            if current_section == Some("server") {
                if key == "host" {
                    host = Some(val.to_string());
                } else if key == "port" {
                    port = Some(val.to_string());
                } else if key == "token" {
                    token = Some(val.to_string());
                }
            }
        }
    }

    // Ignore placeholder values if present
    let host = host.filter(|h| h != "<helper-host>");
    let token = token.filter(|t| t != "<dev-token>");

    let bind = match (host, port) {
        (Some(h), Some(p)) => Some(format!("{h}:{p}")),
        (Some(h), None) => Some(format!("{h}:8765")),
        (None, Some(p)) => Some(format!("127.0.0.1:{p}")),
        _ => None,
    };

    Ok((bind, token))
}

fn handle_connection(stream: &mut TcpStream, config: &Config) -> Result<(), String> {
    let mut buf = [0_u8; 8192];
    let n = stream
        .read(&mut buf)
        .map_err(|err| format!("read request: {err}"))?;
    if n == 0 {
        return Ok(());
    }

    let request = String::from_utf8_lossy(&buf[..n]);
    let parsed = parse_http_request(&request)?;
    let response = route(&parsed, config);
    stream
        .write_all(response.to_http().as_bytes())
        .map_err(|err| format!("write response: {err}"))?;
    Ok(())
}

#[derive(Debug)]
struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

#[derive(Debug)]
struct Response {
    status: u16,
    reason: &'static str,
    body: String,
}

impl Response {
    fn json(status: u16, reason: &'static str, body: String) -> Self {
        Self {
            status,
            reason,
            body,
        }
    }

    fn error(status: u16, reason: &'static str, message: impl AsRef<str>) -> Self {
        Self::json(
            status,
            reason,
            format!(
                "{{\"ok\":false,\"error\":\"{}\"}}\n",
                json_escape(message.as_ref())
            ),
        )
    }

    fn to_http(&self) -> String {
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.reason,
            self.body.len(),
            self.body
        )
    }
}

fn parse_http_request(raw: &str) -> Result<Request, String> {
    let mut lines = raw.split("\r\n");
    let first = lines.next().ok_or("empty request")?;
    let mut parts = first.split_whitespace();
    let method = parts.next().ok_or("missing method")?.to_string();
    let path = parts.next().ok_or("missing path")?.to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    Ok(Request {
        method,
        path,
        headers,
    })
}

fn route(request: &Request, config: &Config) -> Response {
    if request.method == "GET" && request.path == "/health" {
        return Response::json(
            200,
            "OK",
            "{\"ok\":true,\"service\":\"ubuntu-layout-helper\",\"version\":\"0.1.0\"}\n"
                .to_string(),
        );
    }

    if let Err(response) = require_auth(request, config) {
        return response;
    }

    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/layout") => match get_layout() {
            Ok(source) => Response::json(200, "OK", layout_response(&source)),
            Err(err) => Response::error(502, "Bad Gateway", err),
        },
        ("POST", "/layout/en") => activate_layout("en"),
        ("POST", "/layout/ru") => activate_layout("ru"),
        ("POST", "/layout/toggle") => match dbus_call("Toggle", &[]) {
            Ok(reply) => match parse_bool_string_reply(&reply) {
                Ok((true, message)) => match get_layout() {
                    Ok(source) => Response::json(200, "OK", action_response(&source, &message)),
                    Err(err) => Response::error(502, "Bad Gateway", err),
                },
                Ok((false, message)) => Response::error(409, "Conflict", message),
                Err(err) => Response::error(502, "Bad Gateway", err),
            },
            Err(err) => Response::error(502, "Bad Gateway", err),
        },
        _ => Response::error(404, "Not Found", "unknown endpoint"),
    }
}

fn require_auth(request: &Request, config: &Config) -> Result<(), Response> {
    let token = config.token.as_ref().ok_or_else(|| {
        Response::error(
            503,
            "Service Unavailable",
            format!("{TOKEN_ENV} is not set"),
        )
    })?;
    if token.is_empty() {
        return Err(Response::error(
            503,
            "Service Unavailable",
            format!("{TOKEN_ENV} is empty"),
        ));
    }

    let Some(auth) = request.headers.get("authorization") else {
        return Err(Response::error(
            401,
            "Unauthorized",
            "missing Authorization header",
        ));
    };
    let expected = format!("Bearer {token}");
    if auth != &expected {
        return Err(Response::error(403, "Forbidden", "invalid bearer token"));
    }

    Ok(())
}

fn activate_layout(layout: &str) -> Response {
    let sources = match list_sources() {
        Ok(sources) => sources,
        Err(err) => return Response::error(502, "Bad Gateway", err),
    };
    let source = match find_layout_source(&sources, layout) {
        Ok(source) => source,
        Err(err) => return Response::error(409, "Conflict", err),
    };

    match dbus_call("ActivateIndex", &[&source.index.to_string()]) {
        Ok(reply) => match parse_bool_string_reply(&reply) {
            Ok((true, message)) => match get_layout() {
                Ok(source) => Response::json(200, "OK", action_response(&source, &message)),
                Err(err) => Response::error(502, "Bad Gateway", err),
            },
            Ok((false, message)) => Response::error(409, "Conflict", message),
            Err(err) => Response::error(502, "Bad Gateway", err),
        },
        Err(err) => Response::error(502, "Bad Gateway", err),
    }
}

fn dbus_call(method: &str, args: &[&str]) -> Result<String, String> {
    // TODO: Replace the gdbus subprocess with direct Rust D-Bus (`zbus` or
    // equivalent) if this subprocess hop shows measurable latency in daily use.
    let mut command = Command::new("gdbus");
    command.args([
        "call",
        "--session",
        "--dest",
        DBUS_DEST,
        "--object-path",
        DBUS_PATH,
        "--method",
        &format!("{DBUS_IFACE}.{method}"),
    ]);
    command.args(args);

    let output = command
        .output()
        .map_err(|err| format!("run gdbus {method}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "gdbus {method} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Source {
    index: u32,
    id: String,
    short_name: String,
    display_name: String,
}

fn get_layout() -> Result<Source, String> {
    parse_source_tuple(&dbus_call("Get", &[])?)
}

fn list_sources() -> Result<Vec<Source>, String> {
    parse_source_list(&dbus_call("List", &[])?)
}

fn find_layout_source(sources: &[Source], layout: &str) -> Result<Source, String> {
    let matches: Vec<Source> = sources
        .iter()
        .filter(|source| source_matches_layout(source, layout))
        .cloned()
        .collect();

    match matches.as_slice() {
        [] => Err(format!("layout {layout} not found in GNOME input sources")),
        [source] => Ok(source.clone()),
        _ => Err(format!(
            "layout {layout} is ambiguous in GNOME input sources"
        )),
    }
}

fn source_matches_layout(source: &Source, layout: &str) -> bool {
    let id = source.id.to_ascii_lowercase();
    let short_name = source.short_name.to_ascii_lowercase();
    let display_name = source.display_name.to_ascii_lowercase();

    match layout {
        "en" => short_name == "en" || id == "us" || id == "en" || display_name.contains("english"),
        "ru" => short_name == "ru" || id == "ru" || display_name.contains("russian"),
        _ => false,
    }
}

fn parse_source_list(raw: &str) -> Result<Vec<Source>, String> {
    let mut sources = Vec::new();
    for tuple in tuple_bodies(raw) {
        if let Ok(source) = parse_source_tuple_body(&tuple) {
            sources.push(source);
        }
    }

    if sources.is_empty() {
        return Err(format!("could not parse List reply: {raw}"));
    }
    Ok(sources)
}

fn parse_source_tuple(raw: &str) -> Result<Source, String> {
    for tuple in tuple_bodies(raw) {
        if let Ok(source) = parse_source_tuple_body(&tuple) {
            return Ok(source);
        }
    }
    Err(format!("could not parse source tuple: {raw}"))
}

fn parse_source_tuple_body(body: &str) -> Result<Source, String> {
    let fields: Vec<&str> = body.split(',').map(str::trim).collect();
    let strings = single_quoted_strings(body);
    if strings.len() != 3 {
        return Err(format!(
            "source tuple needs 3 strings, got {}",
            strings.len()
        ));
    }

    let first_field_is_string = fields.first().is_some_and(|field| field.starts_with('\''));

    let (index, id, short_name, display_name) = if first_field_is_string {
        let index = fields
            .get(1)
            .ok_or("Get tuple has no index field")?
            .strip_prefix("uint32")
            .unwrap_or(fields[1])
            .trim()
            .parse::<u32>()
            .map_err(|err| format!("parse Get source index: {err}"))?;
        (
            index,
            strings[0].clone(),
            strings[1].clone(),
            strings[2].clone(),
        )
    } else {
        let index = fields
            .first()
            .ok_or("List tuple has no index field")?
            .strip_prefix("uint32")
            .unwrap_or(fields[0])
            .trim()
            .parse::<u32>()
            .map_err(|err| format!("parse List source index: {err}"))?;
        (
            index,
            strings[0].clone(),
            strings[1].clone(),
            strings[2].clone(),
        )
    };

    Ok(Source {
        index,
        id,
        short_name,
        display_name,
    })
}

fn parse_bool_string_reply(raw: &str) -> Result<(bool, String), String> {
    let success = if raw.contains("true") {
        true
    } else if raw.contains("false") {
        false
    } else {
        return Err(format!("could not parse boolean reply: {raw}"));
    };
    let strings = single_quoted_strings(raw);
    let message = strings.first().cloned().unwrap_or_default();
    Ok((success, message))
}

fn tuple_bodies(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut result = Vec::new();
    let mut in_string = false;
    let mut starts = Vec::new();

    for (i, ch) in chars.iter().enumerate() {
        match ch {
            '\'' => in_string = !in_string,
            '(' if !in_string => {
                starts.push(i + 1);
            }
            ')' if !in_string => {
                if let Some(start) = starts.pop() {
                    result.push(chars[start..i].iter().collect());
                }
            }
            _ => {}
        }
    }

    result
}

fn single_quoted_strings(raw: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut escaped = false;

    for ch in raw.chars() {
        if in_string {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                result.push(std::mem::take(&mut current));
                in_string = false;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' {
            in_string = true;
        }
    }

    result
}

fn layout_response(source: &Source) -> String {
    format!(
        "{{\"ok\":true,\"layout\":\"{}\",\"source\":{}}}\n",
        json_escape(&layout_name(source)),
        source_json(source)
    )
}

fn action_response(source: &Source, message: &str) -> String {
    format!(
        "{{\"ok\":true,\"layout\":\"{}\",\"message\":\"{}\",\"source\":{}}}\n",
        json_escape(&layout_name(source)),
        json_escape(message),
        source_json(source)
    )
}

fn layout_name(source: &Source) -> String {
    if source_matches_layout(source, "ru") {
        "ru".to_string()
    } else if source_matches_layout(source, "en") {
        "en".to_string()
    } else {
        source.short_name.clone()
    }
}

fn source_json(source: &Source) -> String {
    format!(
        "{{\"index\":{},\"id\":\"{}\",\"shortName\":\"{}\",\"displayName\":\"{}\"}}",
        source.index,
        json_escape(&source.id),
        json_escape(&source.short_name),
        json_escape(&source.display_name)
    )
}

fn json_escape(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_file_correctly() {
        let config_path = "test_config_temp.toml";
        std::fs::write(
            config_path,
            "[server]\nhost = \"127.0.0.1\"\nport = 9000\ntoken = \"my-secret-token\"\n",
        )
        .unwrap();

        let (bind, token) = parse_config_file(config_path).unwrap();
        assert_eq!(bind, Some("127.0.0.1:9000".to_string()));
        assert_eq!(token, Some("my-secret-token".to_string()));

        std::fs::remove_file(config_path).unwrap();
    }

    #[test]
    fn parses_gdbus_list_reply() {
        let raw = "([(uint32 0, 'us', 'en', 'English (US)'), (1, 'ru', 'ru', 'Russian')],)";
        let sources = parse_source_list(raw).unwrap();
        assert_eq!(
            sources,
            vec![
                Source {
                    index: 0,
                    id: "us".to_string(),
                    short_name: "en".to_string(),
                    display_name: "English (US)".to_string(),
                },
                Source {
                    index: 1,
                    id: "ru".to_string(),
                    short_name: "ru".to_string(),
                    display_name: "Russian".to_string(),
                },
            ]
        );
    }

    #[test]
    fn parses_gdbus_get_reply() {
        let source = parse_source_tuple("('ru', uint32 1, 'ru', 'Russian')").unwrap();
        assert_eq!(source.index, 1);
        assert_eq!(source.id, "ru");
        assert_eq!(source.short_name, "ru");
    }

    #[test]
    fn maps_en_and_ru_without_hardcoded_indexes() {
        let sources = parse_source_list(
            "([(uint32 0, 'us', 'en', 'English (US)'), (1, 'ru', 'ru', 'Russian')],)",
        )
        .unwrap();
        assert_eq!(find_layout_source(&sources, "en").unwrap().index, 0);
        assert_eq!(find_layout_source(&sources, "ru").unwrap().index, 1);
    }

    #[test]
    fn parses_auth_header_case_insensitively() {
        let request = parse_http_request(
            "GET /layout HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret\r\n\r\n",
        )
        .unwrap();
        assert_eq!(
            request.headers.get("authorization").unwrap(),
            "Bearer secret"
        );
    }

    #[test]
    fn config_parsing_ignores_placeholder_host_token() {
        let config_path = "test_config_placeholder.toml";
        std::fs::write(
            config_path,
            "[server]\nhost = \"<helper-host>\"\nport = 9000\ntoken = \"<dev-token>\"\n",
        )
        .unwrap();

        let (bind, token) = parse_config_file(config_path).unwrap();
        assert_eq!(bind, Some("127.0.0.1:9000".to_string()));
        assert_eq!(token, None);

        std::fs::remove_file(config_path).unwrap();
    }

    #[test]
    fn config_parsing_ignores_placeholder_host_token_fully() {
        let config_path = "test_config_placeholder2.toml";
        std::fs::write(
            config_path,
            "[server]\nhost = \"<helper-host>\"\ntoken = \"<dev-token>\"\n",
        )
        .unwrap();

        let (bind, token) = parse_config_file(config_path).unwrap();
        assert_eq!(bind, None);
        assert_eq!(token, None);

        std::fs::remove_file(config_path).unwrap();
    }

    #[test]
    fn config_parsing_builds_bind_from_host_and_port() {
        let config_path = "test_config_bind.toml";
        std::fs::write(
            config_path,
            "[server]\nhost = \"192.168.1.5\"\nport = 1234\n",
        )
        .unwrap();

        let (bind, token) = parse_config_file(config_path).unwrap();
        assert_eq!(bind, Some("192.168.1.5:1234".to_string()));
        assert_eq!(token, None);

        std::fs::remove_file(config_path).unwrap();
    }

    #[test]
    fn auth_works_with_explicit_runtime_token_without_env_mutation() {
        let config = Config {
            bind: "127.0.0.1:8765".to_string(),
            token: Some("explicit-test-token".to_string()),
        };

        let request = Request {
            method: "GET".to_string(),
            path: "/layout".to_string(),
            headers: {
                let mut h = HashMap::new();
                h.insert(
                    "authorization".to_string(),
                    "Bearer explicit-test-token".to_string(),
                );
                h
            },
        };

        assert!(require_auth(&request, &config).is_ok());

        let bad_request = Request {
            method: "GET".to_string(),
            path: "/layout".to_string(),
            headers: {
                let mut h = HashMap::new();
                h.insert(
                    "authorization".to_string(),
                    "Bearer wrong-token".to_string(),
                );
                h
            },
        };
        assert!(require_auth(&bad_request, &config).is_err());
    }
}
