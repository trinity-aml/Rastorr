use super::u160::U160;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::io::{BufReader, Write};
use std::path::Path;
use std::{fs, io};

fn filename(is_ipv6: bool) -> &'static str {
    if is_ipv6 { ".mtorrent_dht6" } else { ".mtorrent_dht" }
}

const DEFAULT_NODES: &[&str] = &[
    "dht.transmissionbt.com:6881",
    "router.bittorrent.com:6881",
    "dht.libtorrent.org:25401",
    "router.utorrent.com:6881",
];

#[derive(Serialize, Deserialize)]
pub struct Config {
    #[serde(
        serialize_with = "serialize_node_id",
        deserialize_with = "deserialize_node_id"
    )]
    pub(super) local_id: U160,
    pub(super) nodes: Vec<String>,
}

impl Config {
    pub fn load(config_dir: impl AsRef<Path>, is_ipv6: bool) -> io::Result<Self> {
        let filepath = config_dir.as_ref().join(filename(is_ipv6));
        let file = fs::File::open(filepath)?;
        let reader = BufReader::new(file);
        Ok(serde_json::from_reader(reader)?)
    }

    pub fn save(&self, config_dir: impl AsRef<Path>, is_ipv6: bool) -> io::Result<()> {
        let name = filename(is_ipv6);
        let new = config_dir.as_ref().join(format!("{name}.tmp"));
        let write = || {
            let mut file = fs::File::create(&new)?;
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            file.sync_all()?;
            fs::rename(&new, config_dir.as_ref().join(name))
        };
        // the old file stays if there is no room for the new one
        write().inspect_err(|_| _ = fs::remove_file(&new))
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            local_id: U160::from(rand::random::<[u8; 20]>()),
            nodes: DEFAULT_NODES.iter().map(ToString::to_string).collect(),
        }
    }
}

fn serialize_node_id<S>(id: &U160, s: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    id.to_string().serialize(s)
}

fn deserialize_node_id<'de, D>(deserializer: D) -> Result<U160, D::Error>
where
    D: Deserializer<'de>,
{
    let hex_str = String::deserialize(deserializer)?;
    hex_str.parse().map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_serialize_config() {
        let cfg = Config {
            local_id: [0x0f; 20].into(),
            nodes: [
                "dht.transmissionbt.com:6881".to_string(),
                "router.bittorrent.com:6881".to_string(),
            ]
            .into(),
        };

        let serialized = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            serialized,
            r#"{"local_id":"0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f","nodes":["dht.transmissionbt.com:6881","router.bittorrent.com:6881"]}"#
        );
    }

    #[test]
    fn test_deserialize_config() {
        let cfg = r#"{
            "local_id": "afafafafafafafafafafafafafafafafafafafaf",
            "nodes": [
                "dht.transmissionbt.com:6881",
                "router.bittorrent.com:6881"
            ]
        }"#;
        let deserialized: Config = serde_json::from_str(cfg).unwrap();
        assert_eq!(deserialized.local_id, [0xaf; 20].into());
        assert_eq!(
            deserialized.nodes,
            vec![
                "dht.transmissionbt.com:6881".to_string(),
                "router.bittorrent.com:6881".to_string(),
            ]
        );
    }

    #[test]
    fn test_old_file_stays_if_the_new_one_cannot_be_written() {
        let dir = "dht_test_old_file_stays";
        fs::create_dir_all(Path::new(dir).join(".mtorrent_dht.tmp")).unwrap();
        fs::write(Path::new(dir).join(".mtorrent_dht"), "old").unwrap();
        let result = Config::default().save(dir, false);
        let content = fs::read(Path::new(dir).join(".mtorrent_dht")).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(result.is_err());
        assert_eq!(content, b"old");
    }

    #[test]
    fn test_write_config_file() {
        let dir = "dht_test_write_config_file";
        fs::create_dir_all(dir).unwrap();

        let cfg = Config {
            local_id: U160::from([0xaf; 20]),
            ..Default::default()
        };
        cfg.save(dir, false).unwrap();

        let content = fs::read(Path::new(dir).join(filename(false))).unwrap();
        let content = String::from_utf8(content).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(
            content,
            r#"{
  "local_id": "afafafafafafafafafafafafafafafafafafafaf",
  "nodes": [
    "dht.transmissionbt.com:6881",
    "router.bittorrent.com:6881",
    "dht.libtorrent.org:25401",
    "router.utorrent.com:6881"
  ]
}"#,
        );
    }

    #[test]
    fn test_read_config_file() {
        let dir = "dht_test_read_config_file";
        fs::create_dir_all(dir).unwrap();

        let content = r#"{"local_id":"dededededededededededededededededededede",
        "nodes":["dht.transmissionbt.com:6666","router.bittorrent.com:6666"]}"#;
        fs::write(Path::new(dir).join(filename(false)), content).unwrap();

        let cfg = Config::load(dir, false).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(cfg.local_id, [0xde; 20].into());
        assert_eq!(
            cfg.nodes,
            vec![
                "dht.transmissionbt.com:6666".to_string(),
                "router.bittorrent.com:6666".to_string(),
            ]
        );
    }

    #[test]
    fn test_write_and_read_config_file() {
        let dir = "dht_test_write_and_read_config_file";
        fs::create_dir_all(dir).unwrap();

        let cfg1 = Config::default();
        cfg1.save(dir, false).unwrap();
        let cfg2 = Config::load(dir, false).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(cfg2.local_id, cfg1.local_id);
        assert_eq!(cfg2.nodes, cfg1.nodes);
    }
}
