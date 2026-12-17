//! What the app keeps in `/data`: the PCs it knows (`hosts.json`), and the
//! settings beside them (`crate::settings`). The protocol keeps its own
//! things there too (`moonlight/`: the client's certificate and key).

use crate::backend::Host;
use std::path::Path;

const HOSTS: &str = "hosts.json";

pub fn load_hosts(dir: &Path) -> Vec<Host> {
    match std::fs::read(dir.join(HOSTS)) {
        Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
            log::warn!("stream: {HOSTS}: {e}: starting with no PC");
            Vec::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!("stream: {HOSTS}: {e}");
            Vec::new()
        }
    }
}

pub fn save_hosts(dir: &Path, hosts: &[Host]) -> std::io::Result<()> {
    write_json(dir, HOSTS, &hosts)
}

/// Written whole, then renamed over the old one: never half a file.
pub fn write_json(dir: &Path, name: &str, value: &impl serde::Serialize) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.new"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(tmp, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Status;

    #[test]
    fn hosts_are_kept_without_their_status() {
        let dir = std::env::temp_dir().join(format!("matte-stream-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load_hosts(&dir).is_empty());
        let host = Host {
            id: "PC1".into(),
            name: "GAMING-PC".into(),
            address: "192.168.1.20".into(),
            server_cert: Some("-----BEGIN CERTIFICATE-----".into()),
            mac: None,
            https_port: Some(47984),
            status: Status::Online { paired: true, current_game: 3 },
        };
        save_hosts(&dir, std::slice::from_ref(&host)).unwrap();
        let back = load_hosts(&dir);
        assert_eq!(back, vec![Host { status: Status::Unknown, ..host }]);
        std::fs::write(dir.join(HOSTS), "{ broken").unwrap();
        assert!(load_hosts(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
