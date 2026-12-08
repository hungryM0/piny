use patina_activity::exporter::ExporterSettings;
use serde::Deserialize;
use std::{fs, io, net::SocketAddr, path::Path};

pub(super) struct Config {
    pub listen: SocketAddr,
    pub settings: ExporterSettings,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    listen: SocketAddr,
    idle_timeout_secs: u64,
    anonymous_apps: Vec<String>,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 9464)),
            idle_timeout_secs: 900,
            anonymous_apps: Vec::new(),
        }
    }
}

impl Config {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let path = profile.join("exporter.json");
        let file: ConfigFile = match fs::read(&path) {
            Ok(bytes) => {
                if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{} 必须是 JSON 对象", path.display()),
                    ));
                }
                serde_json::from_slice(&bytes).map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("无法解析 {}。{error}", path.display()),
                    )
                })?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => ConfigFile::default(),
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("无法读取 {}。{error}", path.display()),
                ));
            }
        };
        if file.listen.port() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "exporter.json 的 listen 端口必须大于 0",
            ));
        }
        if !(1..=3600).contains(&file.idle_timeout_secs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "exporter.json 的 idle_timeout_secs 必须为 1 至 3600 秒",
            ));
        }
        Ok(Self {
            listen: file.listen,
            settings: ExporterSettings {
                idle_timeout_secs: file.idle_timeout_secs,
                anonymous_apps: file.anonymous_apps,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_uses_defaults_without_writing_a_file() -> io::Result<()> {
        let profile = tempfile::tempdir()?;
        let config = Config::load(profile.path())?;
        assert_eq!(config.listen, SocketAddr::from(([127, 0, 0, 1], 9464)));
        assert_eq!(config.settings.idle_timeout_secs, 900);
        assert!(config.settings.anonymous_apps.is_empty());
        assert!(profile.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn config_overrides_only_provided_fields() -> io::Result<()> {
        let profile = tempfile::tempdir()?;
        fs::write(
            profile.path().join("exporter.json"),
            r#"{"listen":"[::1]:9112","anonymous_apps":["示例.exe"]}"#,
        )?;
        let config = Config::load(profile.path())?;
        assert_eq!(
            config.listen,
            SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 9112))
        );
        assert_eq!(config.settings.idle_timeout_secs, 900);
        assert_eq!(config.settings.anonymous_apps, ["示例.exe"]);
        Ok(())
    }

    #[test]
    fn invalid_config_is_rejected() -> io::Result<()> {
        let profile = tempfile::tempdir()?;
        for contents in [
            "{",
            "[]",
            r#"{"idle_tmeout_secs":60}"#,
            r#"{"listen":"localhost:9464"}"#,
            r#"{"listen":"127.0.0.1:0"}"#,
            r#"{"idle_timeout_secs":0}"#,
            r#"{"idle_timeout_secs":3601}"#,
        ] {
            fs::write(profile.path().join("exporter.json"), contents)?;
            assert!(
                matches!(
                    Config::load(profile.path()),
                    Err(error) if error.kind() == io::ErrorKind::InvalidData
                ),
                "{contents}"
            );
        }
        Ok(())
    }
}
