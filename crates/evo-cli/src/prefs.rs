//! What `evo` itself remembers, in `evo-cli.json` beside the app's data.

use std::path::Path;

use serde_json::{Map, Value};

const FILE: &str = "evo-cli.json";

fn read(agent_dir: &Path) -> Result<Map<String, Value>, String> {
    let path = agent_dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| format!("could not read {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

pub fn get(agent_dir: &Path, key: &str) -> Result<Value, String> {
    Ok(read(agent_dir)?.remove(key).unwrap_or_default())
}

/// Save one setting; the others stay.
pub fn set(agent_dir: &Path, key: &str, value: Value) -> Result<(), String> {
    let mut all = read(agent_dir)?;
    all.insert(key.into(), value);
    std::fs::write(agent_dir.join(FILE), Value::Object(all).to_string())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_setting_is_saved_beside_the_others() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(get(dir.path(), "theme"), Ok(Value::Null));
        set(dir.path(), "theme", json!("light")).unwrap();
        set(dir.path(), "fallback", json!(["a/b"])).unwrap();
        assert_eq!(get(dir.path(), "theme"), Ok(json!("light")));
        assert_eq!(get(dir.path(), "fallback"), Ok(json!(["a/b"])));
    }

    #[test]
    fn a_broken_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{oops").unwrap();
        assert!(set(dir.path(), "theme", json!("dark")).is_err());
        let left = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(left, "{oops");
    }
}
