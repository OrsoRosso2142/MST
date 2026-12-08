//! Secret storage: Secret Service (KDE Wallet / keyring) via `keyring`, with a
//! `~/.config/mst/secrets.json` fallback created with mode 0600.
//!
//! All keyring access happens on the calling thread at `load()`/`set()` time;
//! `get()` is purely in-memory so it is safe to call from inside the tokio
//! runtime (keyring would otherwise panic with "cannot start a runtime from
//! within a runtime").

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};

/// Новый идентификатор службы ключей (версия 0.82).
const SERVICE: &str = crate::config::APP_DIR;
/// Прежний идентификатор — только для чтения старых ключей при миграции.
const LEGACY_SERVICE: &str = crate::config::LEGACY_APP_DIR;
const KEYS: [&str; 4] = [
    "proxy_password",
    "google_cloud_key",
    "yandex_key",
    "openrouter_key",
];

/// Keyring-or-file secret store.
pub struct Secrets {
    file: PathBuf,
    cache: Mutex<HashMap<String, String>>,
    in_keyring: Mutex<HashSet<String>>,
}

impl Secrets {
    /// Preload secrets: file fallback first, then the keyring (one-time).
    pub fn load() -> Self {
        let mut cache = match fs::read_to_string(secrets_path()) {
            Ok(text) => match serde_json::from_str::<HashMap<String, String>>(&text) {
                Ok(map) => map,
                Err(e) => {
                    tracing::warn!(
                        "не удалось разобрать secrets.json ({e}); файл резервных секретов пропущен"
                    );
                    HashMap::new()
                }
            },
            Err(_) => HashMap::new(),
        };
        let mut in_keyring = HashSet::new();
        for key in KEYS {
            let mut value = None;
            let mut stored_in_new = false;
            if let Ok(entry) = keyring::Entry::new(SERVICE, key)
                && let Ok(found) = entry.get_password()
                && !found.is_empty()
            {
                value = Some(found);
                stored_in_new = true;
            }
            // Миграция 0.81 → 0.82: ключ ещё лежит в старой службе
            // screen-translator — читаем и перезаписываем в mst.
            if value.is_none()
                && let Ok(entry) = keyring::Entry::new(LEGACY_SERVICE, key)
                && let Ok(found) = entry.get_password()
                && !found.is_empty()
            {
                if let Ok(new_entry) = keyring::Entry::new(SERVICE, key)
                    && new_entry.set_password(&found).is_ok()
                {
                    stored_in_new = true;
                }
                tracing::info!(key, "секрет перенесён из screen-translator в mst");
                value = Some(found);
            }
            if let Some(found) = value {
                cache.insert(key.to_string(), found);
                if stored_in_new {
                    in_keyring.insert(key.to_string());
                }
            }
        }
        Self {
            file: secrets_path(),
            cache: Mutex::new(cache),
            in_keyring: Mutex::new(in_keyring),
        }
    }

    /// Empty store backed by an explicit path (used by tests).
    #[cfg(test)]
    fn with_file(file: PathBuf) -> Self {
        Self {
            file,
            cache: Mutex::new(HashMap::new()),
            in_keyring: Mutex::new(HashSet::new()),
        }
    }

    /// Empty in-memory store that never touches the keyring (used by tests).
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            file: std::env::temp_dir().join("mst-secrets-test.json"),
            cache: Mutex::new(HashMap::new()),
            in_keyring: Mutex::new(HashSet::new()),
        }
    }

    /// Read a secret from the in-memory cache (no D-Bus round-trip).
    pub fn get(&self, key: &str) -> Option<String> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    /// Store a secret (prefers the keyring; falls back to the 0600 file).
    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut stored_in_keyring = false;
        if let Ok(entry) = keyring::Entry::new(SERVICE, key) {
            match entry.set_password(value) {
                Ok(()) => stored_in_keyring = true,
                Err(e) => tracing::debug!("keyring set for {key} failed: {e}"),
            }
        }
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.to_string(), value.to_string());
        {
            let mut kr = self
                .in_keyring
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if stored_in_keyring {
                kr.insert(key.to_string());
            } else {
                kr.remove(key);
            }
        }
        if !stored_in_keyring {
            tracing::warn!("keyring недоступен — секрет {key} сохранён в secrets.json (0600)");
        }
        self.write_file()
    }

    /// Delete a secret.
    #[allow(dead_code)]
    pub fn delete(&self, key: &str) -> Result<()> {
        if let Ok(entry) = keyring::Entry::new(SERVICE, key) {
            let _ = entry.delete_credential();
        }
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
        self.in_keyring
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
        self.write_file()
    }

    /// Write the fallback file: only secrets that are *not* in the keyring.
    ///
    /// The temporary file is created with mode `0600` immediately, so it never
    /// exists even for a moment with wider permissions; the data is flushed and
    /// the file is then renamed onto `secrets.json` atomically.
    fn write_file(&self) -> Result<()> {
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let kr = self
            .in_keyring
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fallback: HashMap<&String, &String> = cache
            .iter()
            .filter(|(k, _)| !kr.contains(*k))
            .collect();
        let data = serde_json::to_string_pretty(&fallback)?;
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
        }
        let tmp = self.file.with_extension("json.tmp");
        // Остаток прошлой записи мог быть создан с другими правами — убираем,
        // чтобы `mode(0o600)` применился именно к новому файлу.
        let _ = fs::remove_file(&tmp);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        {
            let mut file = opts.open(&tmp).with_context(|| format!("create {tmp:?}"))?;
            file.write_all(data.as_bytes())?;
            file.sync_all().context("sync secrets file")?;
        }
        fs::rename(&tmp, &self.file).with_context(|| format!("rename into {:?}", self.file))?;
        Ok(())
    }
}

/// `~/.config/mst/secrets.json`.
fn secrets_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(crate::config::APP_DIR)
        .join("secrets.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл секретов должен создаваться сразу с правами `0600` (не выставление
    /// прав постфактум) — и сохранять их при повторной записи.
    #[cfg(unix)]
    #[test]
    fn secrets_file_is_created_with_mode_0600() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("mst-secrets-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("secrets.json");
        let secrets = Secrets::with_file(file.clone());
        secrets
            .cache
            .lock()
            .expect("secrets")
            .insert("proxy_password".to_string(), "hunter2".to_string());

        secrets.write_file().expect("write secrets");
        let mode = fs::metadata(&file)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "mode = {mode:o}");
        assert!(
            !file.with_extension("json.tmp").exists(),
            "временный файл остался"
        );
        assert!(fs::read_to_string(&file).expect("read").contains("hunter2"));

        // Перезапись существующего файла не расширяет права.
        secrets.write_file().expect("rewrite secrets");
        let mode = fs::metadata(&file)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "mode = {mode:o}");

        let _ = fs::remove_dir_all(&dir);
    }
}
