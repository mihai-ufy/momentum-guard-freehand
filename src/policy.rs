//! Guard configuration: environment variables win over an optional JSON config
//! file, which in turn wins over the built-in defaults.

use std::path::{Path, PathBuf};

use crate::fingerprint::{DEFAULT_BUDGET_MS, DEFAULT_MAX_FILES};
use crate::payload::parse;

#[derive(Debug, Clone)]
pub struct Policy {
    /// Block the N+1-th consecutive read-only command.
    pub threshold: u32,
    /// Block after this many read-only commands in total, even if neutral
    /// commands were interleaved.
    pub hard_cap: u32,
    /// Seconds after which a stale state file is treated as a fresh session.
    pub stale_after_secs: u64,
    pub disable: bool,
    pub block_exit_code: i32,
    pub stdout_output: bool,
    pub reset_on_turn: bool,
    pub max_files: usize,
    pub budget_ms: u64,
    pub skip_dirs: Vec<String>,
    pub verbose: bool,
    /// Path of the config file that was loaded, for `momentum-guard doctor`.
    pub config_path: Option<PathBuf>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            threshold: 5,
            hard_cap: 15,
            stale_after_secs: 21_600,
            disable: false,
            block_exit_code: 1,
            stdout_output: false,
            reset_on_turn: false,
            max_files: DEFAULT_MAX_FILES,
            budget_ms: DEFAULT_BUDGET_MS,
            skip_dirs: crate::fingerprint::DEFAULT_SKIP_DIRS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            verbose: false,
            config_path: None,
        }
    }
}

impl Policy {
    /// Load configuration from disk, then apply environment overrides.
    pub fn load() -> Policy {
        let config_path = config_path();
        let mut policy = Policy::default();
        if let Some(path) = config_path.as_ref() {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(json) = parse(&text) {
                    apply_config(&mut policy, &json);
                    policy.config_path = Some(path.clone());
                }
            }
        }
        apply_env(&mut policy);
        policy
    }
}

fn apply_config(policy: &mut Policy, json: &crate::payload::Json) {
    if let Some(v) = json.find_text(&["threshold", "streak_threshold"]) {
        if let Ok(n) = v.trim().parse::<u32>() {
            policy.threshold = n.max(1);
        }
    }
    if let Some(v) = json.find_text(&["hard_cap", "max_inspections"]) {
        if let Ok(n) = v.trim().parse::<u32>() {
            policy.hard_cap = n.max(1);
        }
    }
    if let Some(v) = json.find_text(&["stale_after_secs", "stale_after"]) {
        if let Ok(n) = v.trim().parse::<u64>() {
            policy.stale_after_secs = n;
        }
    }
    if let Some(v) = json.find_text(&["disable", "enabled"]) {
        policy.disable = is_true(&v);
    }
    if let Some(v) = json.find_text(&["block_exit_code", "exit_code"]) {
        if let Ok(n) = v.trim().parse::<i32>() {
            policy.block_exit_code = n;
        }
    }
    if let Some(v) = json.find_text(&["output", "output_stream"]) {
        policy.stdout_output = v.trim() == "stdout";
    }
    if let Some(v) = json.find_text(&["reset_on_turn", "reset_on_post_turn"]) {
        policy.reset_on_turn = is_true(&v);
    }
    if let Some(v) = json.find_text(&["max_files"]) {
        if let Ok(n) = v.trim().parse::<usize>() {
            policy.max_files = n.max(1);
        }
    }
    if let Some(v) = json.find_text(&["budget_ms", "timeout_ms"]) {
        if let Ok(n) = v.trim().parse::<u64>() {
            policy.budget_ms = n.max(1);
        }
    }
    if let Some(v) = json.find_text(&["verbose", "debug"]) {
        policy.verbose = is_true(&v);
    }
    if let Some(v) = json.get("skip_dirs").and_then(|v| v.as_str()) {
        policy.skip_dirs = v
            .split([',', ' '])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

fn apply_env(policy: &mut Policy) {
    if let Ok(v) = std::env::var("MOMENTUM_THRESHOLD") {
        if let Ok(n) = v.trim().parse::<u32>() {
            policy.threshold = n.max(1);
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_THRESHOLD") {
        if let Ok(n) = v.trim().parse::<u32>() {
            policy.threshold = n.max(1);
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_HARD_CAP") {
        if let Ok(n) = v.trim().parse::<u32>() {
            policy.hard_cap = n.max(1);
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_STALE_SECS") {
        if let Ok(n) = v.trim().parse::<u64>() {
            policy.stale_after_secs = n;
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_MAX_FILES") {
        if let Ok(n) = v.trim().parse::<usize>() {
            policy.max_files = n.max(1);
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_BUDGET_MS") {
        if let Ok(n) = v.trim().parse::<u64>() {
            policy.budget_ms = n.max(1);
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_BLOCK_EXIT_CODE") {
        if let Ok(n) = v.trim().parse::<i32>() {
            policy.block_exit_code = n;
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_SKIP_DIRS") {
        let extra: Vec<String> = v
            .split([',', ':', ' '])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for dir in extra {
            if !policy.skip_dirs.contains(&dir) {
                policy.skip_dirs.push(dir);
            }
        }
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_OUTPUT") {
        policy.stdout_output = v.trim() == "stdout";
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_RESET_ON_TURN") {
        policy.reset_on_turn = is_true(&v);
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_DEBUG") {
        policy.verbose = is_true(&v);
    }
    if let Ok(v) = std::env::var("MOMENTUM_GUARD_DISABLE") {
        policy.disable = is_true(&v);
    }
    if let Ok(v) = std::env::var("FREEHAND_MOMENTUM_GUARD_DISABLE") {
        policy.disable = policy.disable || is_true(&v);
    }
}

fn is_true(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn config_path() -> Option<PathBuf> {
    if let Ok(base) = std::env::var("MOMENTUM_GUARD_CONFIG") {
        if !base.trim().is_empty() {
            return Some(PathBuf::from(base));
        }
    }
    if let Ok(base) = std::env::var("XDG_CONFIG_HOME") {
        if !base.trim().is_empty() {
            let path = Path::new(&base).join("momentum-guard/config.json");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return Some(Path::new(&home).join(".config/momentum-guard/config.json"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_behaviour() {
        let policy = Policy::default();
        assert_eq!(policy.threshold, 5);
        assert_eq!(policy.hard_cap, 15);
        assert_eq!(policy.block_exit_code, 1);
        assert!(!policy.disable);
    }

    /// One test on purpose: environment variables are process-global, so these
    /// assertions must not run in parallel with each other.
    #[test]
    fn env_overrides_apply_and_stay_consistent() {
        std::env::set_var("MOMENTUM_THRESHOLD", "2");
        let policy = Policy::load();
        assert_eq!(policy.threshold, 2);

        std::env::set_var("MOMENTUM_HARD_CAP", "3");
        let policy = Policy::load();
        std::env::remove_var("MOMENTUM_THRESHOLD");
        std::env::remove_var("MOMENTUM_HARD_CAP");
        assert_eq!(policy.threshold, 2);
        assert_eq!(policy.hard_cap, 3);

        // An explicit hard cap is honoured even below the streak threshold:
        // that is exactly how you make the guard stricter for a chatty model.
        std::env::set_var("MOMENTUM_THRESHOLD", "9");
        std::env::set_var("MOMENTUM_HARD_CAP", "3");
        let policy = Policy::load();
        std::env::remove_var("MOMENTUM_THRESHOLD");
        std::env::remove_var("MOMENTUM_HARD_CAP");
        assert_eq!(policy.threshold, 9);
        assert_eq!(policy.hard_cap, 3);

        std::env::set_var("MOMENTUM_GUARD_DISABLE", "yes");
        assert!(Policy::load().disable);
        std::env::remove_var("MOMENTUM_GUARD_DISABLE");
        assert!(!Policy::load().disable);
    }
}
