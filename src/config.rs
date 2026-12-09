//! The CLI's own settings, kept in `$XDG_CONFIG_HOME/ceyomur-sync/config.toml`.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::network;

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Config {
    /// The camera's Bluetooth MAC address, as `setup` found it.
    pub bluetooth_mac: Option<String>,
}

impl Config {
    /// The saved settings, or the defaults if none have been saved.
    pub fn load() -> Result<Self> {
        Self::load_from(&path()?)
    }

    /// Save the settings and return the file they were saved to.
    pub fn save(&self) -> Result<PathBuf> {
        let path = path()?;
        self.save_to(&path)?;
        Ok(path)
    }

    fn load_from(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        };
        let mut config: Self =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        config.bluetooth_mac = config
            .bluetooth_mac
            .map(|mac| network::parse_mac(&mac).map_err(anyhow::Error::msg))
            .transpose()
            .with_context(|| format!("invalid bluetooth_mac in {}", path.display()))?;
        Ok(config)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)
                .with_context(|| format!("creating {}", directory.display()))?;
        }
        fs::write(path, toml::to_string(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }
}

fn path() -> Result<PathBuf> {
    path_from(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
        .context("cannot locate the config directory: neither XDG_CONFIG_HOME nor HOME is set")
}

/// The XDG base directory spec says to ignore a relative `XDG_CONFIG_HOME`.
fn path_from(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let directory = xdg_config_home
        .map(PathBuf::from)
        .filter(|directory| directory.is_absolute())
        .or_else(|| home.map(|home| PathBuf::from(home).join(".config")))?;
    Some(directory.join("ceyomur-sync").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_prefers_an_absolute_xdg_config_home() {
        assert_eq!(
            path_from(Some("/xdg".into()), Some("/home/me".into())),
            Some(PathBuf::from("/xdg/ceyomur-sync/config.toml"))
        );
        for xdg in [None, Some("relative".into()), Some("".into())] {
            assert_eq!(
                path_from(xdg, Some("/home/me".into())),
                Some(PathBuf::from("/home/me/.config/ceyomur-sync/config.toml"))
            );
        }
        assert_eq!(path_from(None, None), None);
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::load_from(&directory.path().join("config.toml")).unwrap();
        assert_eq!(config.bluetooth_mac, None);
    }

    #[test]
    fn saved_settings_load_back_normalized() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/config.toml");
        Config {
            bluetooth_mac: Some("d23500112233".into()),
        }
        .save_to(&path)
        .unwrap();
        let config = Config::load_from(&path).unwrap();
        assert_eq!(config.bluetooth_mac.as_deref(), Some("D2:35:00:11:22:33"));
    }

    #[test]
    fn an_invalid_mac_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(&path, "bluetooth_mac = \"not a mac\"\n").unwrap();
        let error = Config::load_from(&path).unwrap_err();
        assert!(format!("{error:#}").contains("invalid bluetooth_mac"));
    }
}
