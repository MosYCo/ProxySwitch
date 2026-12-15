use crate::model::{Config, SwitchRecord};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// Keep the quick-rollback list short enough to stay useful and cheap to persist.
pub const HISTORY_LIMIT: usize = 20;

#[derive(Debug, Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<SwitchRecord>,
}

// Switch history is local UI state, not part of the proxy configuration. It has
// its own atomic file so restoring a configuration backup never rewrites it.
pub struct SwitchHistory {
    file_path: PathBuf,
    records: Vec<SwitchRecord>,
}

impl SwitchHistory {
    pub fn load(path: impl Into<PathBuf>) -> (Self, Option<String>) {
        let file_path = path.into();
        let mut history = Self {
            file_path,
            records: Vec::new(),
        };
        let warning = match fs::read_to_string(&history.file_path) {
            Ok(data) => match serde_json::from_str::<HistoryFile>(&data) {
                Ok(mut file) => {
                    file.entries.truncate(HISTORY_LIMIT);
                    history.records = file.entries;
                    None
                }
                Err(error) => Some(format!("读取切换历史失败，将从空历史开始: {:#}", error)),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => Some(format!("读取切换历史失败，将从空历史开始: {:#}", error)),
        };
        (history, warning)
    }

    pub fn records(&self) -> &[SwitchRecord] {
        &self.records
    }

    pub fn snapshot(&self) -> Vec<SwitchRecord> {
        self.records.clone()
    }

    pub fn record(&mut self, record: SwitchRecord) -> Result<()> {
        self.records.insert(0, record);
        self.records.truncate(HISTORY_LIMIT);
        self.persist()
    }

    // The previous environment is only valid while the project still selects the
    // recorded target and still defines the recorded source environment.
    pub fn previous_for<'a>(&'a self, config: &Config, project: &str) -> Option<&'a SwitchRecord> {
        previous_for(&self.records, config, project)
    }

    // The tray offers one global rollback: the most recent switch whose target is
    // still the project's current environment.
    pub fn global_previous(&self, config: &Config) -> Option<&SwitchRecord> {
        global_previous(&self.records, config)
    }

    fn persist(&self) -> Result<()> {
        let dir = self.file_path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let file = HistoryFile {
            entries: self.records.clone(),
        };
        let tmp_path = dir.join(format!(".switch-state-{}.json.tmp", uuid::Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut handle = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            handle.write_all(serde_json::to_string_pretty(&file)?.as_bytes())?;
            handle.sync_all()?;
            drop(handle);
            fs::rename(&tmp_path, &self.file_path).context("replacing switch history file")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result
    }
}

pub fn previous_for<'a>(
    records: &'a [SwitchRecord],
    config: &Config,
    project: &str,
) -> Option<&'a SwitchRecord> {
    let project_config = config.projects.get(project)?;
    records.iter().find(|record| {
        record.project == project
            && !record.from.is_empty()
            && record.from != record.to
            && record.to == project_config.current
            && project_config.environments.contains_key(&record.from)
    })
}

pub fn global_previous<'a>(
    records: &'a [SwitchRecord],
    config: &Config,
) -> Option<&'a SwitchRecord> {
    records.iter().find(|record| {
        config.projects.get(&record.project).is_some_and(|project| {
            project.current == record.to
                && !record.from.is_empty()
                && record.from != record.to
                && project.environments.contains_key(&record.from)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Environment, Project, SwitchResult};
    use chrono::Utc;
    use std::collections::HashMap;

    fn record(project: &str, from: &str, to: &str, result: SwitchResult) -> SwitchRecord {
        SwitchRecord {
            project: project.into(),
            from: from.into(),
            to: to.into(),
            at: Utc::now(),
            result,
        }
    }

    fn config() -> Config {
        let environment = Environment {
            icon: None,
            proxy: Default::default(),
            health: Default::default(),
            addr: "http://127.0.0.1:3000".into(),
            desc: String::new(),
            insecure_skip_verify: false,
            protected: false,
        };
        let project = Project {
            icon: None,
            proxy: Default::default(),
            health: Default::default(),
            route_prefix: None,
            rewrite_prefix: None,
            name: "demo".into(),
            listen: ":8080".into(),
            enabled: true,
            pinned: false,
            path_prefix: false,
            strip_prefix: false,
            desc: String::new(),
            environments: HashMap::from([
                ("dev".into(), environment.clone()),
                (
                    "prod".into(),
                    Environment {
                        protected: true,
                        ..environment
                    },
                ),
            ]),
            current: "prod".into(),
        };
        Config {
            projects: HashMap::from([("demo".into(), project)]),
            ..Config::default()
        }
    }

    #[test]
    fn history_is_capped_persisted_and_skips_invalid_previous_targets() {
        let directory = crate::test_support::Directory::new();
        let path = directory.0.join("switch-state.json");
        let (mut history, warning) = SwitchHistory::load(&path);
        assert!(warning.is_none());
        for index in 0..(HISTORY_LIMIT + 3) {
            history
                .record(record(
                    "demo",
                    if index % 2 == 0 { "dev" } else { "prod" },
                    "prod",
                    SwitchResult::Applied,
                ))
                .unwrap();
        }
        assert_eq!(history.records().len(), HISTORY_LIMIT);
        let (reloaded, warning) = SwitchHistory::load(&path);
        assert!(warning.is_none());
        assert_eq!(reloaded.records(), history.records());

        let config = config();
        // The latest record still targets the selected environment and keeps a
        // defined source, so it is a valid rollback candidate.
        assert_eq!(reloaded.previous_for(&config, "demo").unwrap().from, "dev");
        assert_eq!(reloaded.global_previous(&config).unwrap().project, "demo");

        let mut changed = config.clone();
        changed.projects.get_mut("demo").unwrap().current = "dev".into();
        assert!(reloaded.previous_for(&changed, "demo").is_none());
        let mut removed = config.clone();
        removed
            .projects
            .get_mut("demo")
            .unwrap()
            .environments
            .remove("dev");
        assert!(reloaded.previous_for(&removed, "demo").is_none());
        assert!(reloaded.global_previous(&removed).is_none());
    }

    #[test]
    fn records_older_than_the_current_selection_are_not_used_for_rollback() {
        let directory = crate::test_support::Directory::new();
        let (mut history, _) = SwitchHistory::load(directory.0.join("switch-state.json"));
        history
            .record(record("demo", "prod", "dev", SwitchResult::Saved))
            .unwrap();
        history
            .record(record("demo", "dev", "prod", SwitchResult::Applied))
            .unwrap();
        let config = config();
        assert_eq!(history.previous_for(&config, "demo").unwrap().from, "dev");
        let mut stale = config.clone();
        stale.projects.get_mut("demo").unwrap().current = "staging".into();
        stale.projects.get_mut("demo").unwrap().environments.insert(
            "staging".into(),
            Environment {
                icon: None,
                proxy: Default::default(),
                health: Default::default(),
                addr: "http://127.0.0.1:4000".into(),
                desc: String::new(),
                insecure_skip_verify: false,
                protected: false,
            },
        );
        assert!(history.previous_for(&stale, "demo").is_none());
    }
}
