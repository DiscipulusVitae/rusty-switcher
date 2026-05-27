use crate::types::{CopyMethod, TypedRetypeMethod};
use anyhow::Context;
use std::sync::OnceLock;

#[derive(serde::Deserialize, Default, Clone)]
pub(crate) struct LocalConfig {
    #[serde(default)]
    pub(crate) daemon: DaemonConfig,
    #[serde(default)]
    pub(crate) security: SecurityConfig,
}

#[derive(serde::Deserialize, Default, Clone)]
pub(crate) struct DaemonConfig {
    pub(crate) enable_lctrl_toggle: Option<bool>,
    pub(crate) copy_method: Option<String>,
    pub(crate) typed_retype: Option<String>,
    pub(crate) typed_buffer: Option<bool>,
    pub(crate) actions: Option<bool>,
    pub(crate) copy_probe: Option<bool>,
    pub(crate) previous_word: Option<bool>,
    pub(crate) notebook_break: Option<bool>,
    pub(crate) typed_text: Option<bool>,
}

#[derive(serde::Deserialize, Default, Clone)]
pub(crate) struct SecurityConfig {
    pub(crate) allowlist: Option<Vec<String>>,
    pub(crate) targets: Option<Vec<String>>,
    pub(crate) denylist: Option<Vec<String>>,
}

static CONFIG: OnceLock<LocalConfig> = OnceLock::new();

pub(crate) fn init_config(config_path: Option<&str>) -> anyhow::Result<()> {
    let mut config = LocalConfig::default();

    let path_to_load = if let Some(path) = config_path {
        Some(std::path::PathBuf::from(path))
    } else {
        let default_path = std::path::PathBuf::from("config/rusty-win-local.local.toml");
        if default_path.exists() {
            Some(default_path)
        } else {
            None
        }
    };

    if let Some(path) = path_to_load {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config file at {:?}", path))?;
        config = toml::from_str(&content)
            .with_context(|| format!("failed to parse TOML config at {:?}", path))?;
        println!("Loaded config from {:?}", path);
    } else {
        println!("No config file loaded, using environment variables and defaults.");
    }

    CONFIG
        .set(config)
        .map_err(|_| anyhow::anyhow!("config already initialized"))?;
    Ok(())
}

fn get_config() -> &'static LocalConfig {
    CONFIG.get().unwrap_or_else(|| {
        static DEFAULT: OnceLock<LocalConfig> = OnceLock::new();
        DEFAULT.get_or_init(LocalConfig::default)
    })
}

pub(crate) fn copy_methods() -> Vec<CopyMethod> {
    match copy_method_display().as_str() {
        "ctrl-insert" => vec![CopyMethod::CtrlInsert],
        "both" => vec![CopyMethod::CtrlC, CopyMethod::CtrlInsert],
        _ => vec![CopyMethod::CtrlC],
    }
}

pub(crate) fn active_copy_method() -> CopyMethod {
    match copy_method_display().as_str() {
        "ctrl-insert" | "both" => CopyMethod::CtrlInsert,
        _ => CopyMethod::CtrlC,
    }
}

pub(crate) fn copy_method_display() -> String {
    if let Ok(raw) = std::env::var("RUSTY_WIN_LOCAL_COPY_METHOD") {
        return clean_copy_method(&raw);
    }
    if let Some(ref raw) = get_config().daemon.copy_method {
        return clean_copy_method(raw);
    }
    "ctrl-c".to_string()
}

fn clean_copy_method(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ctrl-insert" => "ctrl-insert".to_string(),
        "both" => "both".to_string(),
        _ => "ctrl-c".to_string(),
    }
}

pub(crate) fn copy_probe_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_COPY") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.copy_probe {
        return flag;
    }
    false
}

pub(crate) fn active_actions_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_ACTIONS") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.actions {
        return flag;
    }
    false
}

pub(crate) fn previous_word_probe_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_PREVIOUS_WORD") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.previous_word {
        return flag;
    }
    false
}

pub(crate) fn notebook_previous_word_action_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_NOTEBOOK_BREAK") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.notebook_break {
        return flag;
    }
    false
}

pub(crate) fn typed_buffer_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_TYPED_BUFFER") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.typed_buffer {
        return flag;
    }
    false
}

pub(crate) fn typed_text_logging_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_TYPED_TEXT") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.typed_text {
        return flag;
    }
    false
}

pub(crate) fn typed_retype_method() -> TypedRetypeMethod {
    match typed_retype_method_display().as_str() {
        "physical" => TypedRetypeMethod::Physical,
        _ => TypedRetypeMethod::Unicode,
    }
}

pub(crate) fn typed_retype_method_display() -> String {
    if let Ok(raw) = std::env::var("RUSTY_WIN_LOCAL_TYPED_RETYPE") {
        return clean_typed_retype(&raw);
    }
    if let Some(ref raw) = get_config().daemon.typed_retype {
        return clean_typed_retype(raw);
    }
    "unicode".to_string()
}

fn clean_typed_retype(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "physical" => "physical".to_string(),
        _ => "unicode".to_string(),
    }
}

pub(crate) fn lctrl_toggle_enabled() -> bool {
    if let Some(flag) = env_flag_opt("RUSTY_WIN_LOCAL_LCTRL_TOGGLE") {
        return flag;
    }
    if let Some(flag) = get_config().daemon.enable_lctrl_toggle {
        return flag;
    }
    false
}

fn env_flag_opt(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|value| {
        let value = value.trim().to_ascii_lowercase();
        matches!(value.as_str(), "1" | "true" | "yes" | "on")
    })
}

fn target_list() -> Vec<String> {
    if let Ok(raw) = std::env::var("RUSTY_WIN_LOCAL_TARGETS") {
        return raw
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(|item| item.to_ascii_lowercase())
            .collect();
    }
    let config = get_config();
    if let Some(ref list) = config.security.allowlist {
        return list
            .iter()
            .map(|item| item.trim().to_ascii_lowercase())
            .collect();
    }
    if let Some(ref list) = config.security.targets {
        return list
            .iter()
            .map(|item| item.trim().to_ascii_lowercase())
            .collect();
    }
    vec!["code.exe".to_string()]
}

fn target_denylist() -> Vec<String> {
    if let Ok(raw) = std::env::var("RUSTY_WIN_LOCAL_TARGET_DENYLIST") {
        return raw
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(|item| item.to_ascii_lowercase())
            .collect();
    }
    let config = get_config();
    if let Some(ref list) = config.security.denylist {
        return list
            .iter()
            .map(|item| item.trim().to_ascii_lowercase())
            .collect();
    }
    vec!["mstsc.exe".to_string()]
}

pub(crate) fn target_list_display() -> String {
    target_list().join(",")
}

pub(crate) fn target_denylist_display() -> String {
    target_denylist().join(",")
}

pub(crate) fn process_is_target(process: &str) -> bool {
    let process = process.to_ascii_lowercase();
    if target_denylist().iter().any(|target| target == &process) {
        return false;
    }

    target_list()
        .iter()
        .any(|target| matches!(target.as_str(), "*" | "all") || target == &process)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn with_env_lock(test: impl FnOnce()) {
        let lock = ENV_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = lock.lock().expect("env test lock poisoned");
        unsafe {
            std::env::remove_var("RUSTY_WIN_LOCAL_TARGETS");
            std::env::remove_var("RUSTY_WIN_LOCAL_TARGET_DENYLIST");
        }
        test();
        unsafe {
            std::env::remove_var("RUSTY_WIN_LOCAL_TARGETS");
            std::env::remove_var("RUSTY_WIN_LOCAL_TARGET_DENYLIST");
        }
    }

    #[test]
    fn wildcard_targets_everything_except_default_denylist() {
        with_env_lock(|| {
            unsafe {
                std::env::set_var("RUSTY_WIN_LOCAL_TARGETS", "*");
            }
            assert!(process_is_target("Code.exe"));
            assert!(process_is_target("notepad.exe"));
            assert!(!process_is_target("mstsc.exe"));
        });
    }

    #[test]
    fn exact_default_still_targets_code_only() {
        with_env_lock(|| {
            assert!(process_is_target("Code.exe"));
            assert!(!process_is_target("notepad.exe"));
            assert!(!process_is_target("mstsc.exe"));
        });
    }
}
