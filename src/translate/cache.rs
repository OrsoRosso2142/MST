//! LRU cache for translations plus the helpers that build cache keys.
//!
//! A key is `engine | source lang | target lang | glossary hash | text`, so
//! editing the glossary (or switching the engine / language pair) never
//! returns a stale cached translation.
//!
//! Glossary order (documented as well in `README.md`): the glossary is applied
//! **before** the translation (source-side term replacement, so the engine sees
//! the canonical wording) and **after** it (target-side replacement, so terms
//! the engine rendered differently are normalised). Both directions shape the
//! result, therefore [`glossary_hash`] is folded into the cache key.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

/// Lower-case hex SHA-256 of `input`.
///
/// Used for cache keys and configuration fingerprints so the raw API keys and
/// proxy passwords never end up inside a key string.
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest.as_slice() {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Short, stable hash of the active glossary (order and spelling matter, since
/// [`super::glossary::apply`] is order-sensitive).
pub fn glossary_hash(pairs: &[[String; 2]]) -> String {
    let mut joined = String::new();
    for [from, to] in pairs {
        joined.push_str(from.trim());
        joined.push('\u{1f}');
        joined.push_str(to.trim());
        joined.push('\u{1e}');
    }
    sha256_hex(&joined).chars().take(16).collect()
}

/// Build the cache key for one piece of text.
pub fn key(engine: &str, source: &str, target: &str, glossary: &str, text: &str) -> String {
    format!("{engine}|{source}|{target}|{glossary}|{text}")
}

/// Capacity-bounded least-recently-used cache.
pub struct LruCache {
    cap: usize,
    tick: u64,
    map: HashMap<String, (String, u64)>,
}

impl LruCache {
    /// Create a cache holding at most `cap` entries.
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            tick: 0,
            map: HashMap::new(),
        }
    }

    /// Look up a value, marking it as most-recently-used.
    pub fn get(&mut self, key: &str) -> Option<String> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.map.get_mut(key)?;
        entry.1 = tick;
        Some(entry.0.clone())
    }

    /// Insert/replace a value, evicting the least-recently-used entry if full.
    pub fn put(&mut self, key: String, value: String) {
        self.tick += 1;
        let tick = self.tick;
        self.map.insert(key, (value, tick));
        if self.map.len() > self.cap
            && let Some((oldest, _)) = self
                .map
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, (_, t))| (k.clone(), *t))
        {
            self.map.remove(&oldest);
        }
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_retrieves() {
        let mut c = LruCache::new(4);
        c.put("a".into(), "1".into());
        c.put("b".into(), "2".into());
        assert_eq!(c.get("a").as_deref(), Some("1"));
        assert_eq!(c.get("b").as_deref(), Some("2"));
        assert_eq!(c.get("missing"), None);
    }

    #[test]
    fn evicts_least_recently_used() {
        let mut c = LruCache::new(2);
        c.put("a".into(), "1".into());
        c.put("b".into(), "2".into());
        // touch "a" so "b" becomes the LRU entry
        assert_eq!(c.get("a").as_deref(), Some("1"));
        c.put("c".into(), "3".into());
        assert_eq!(c.len(), 2);
        assert_eq!(c.get("b"), None, "b should have been evicted");
        assert_eq!(c.get("a").as_deref(), Some("1"));
        assert_eq!(c.get("c").as_deref(), Some("3"));
    }

    #[test]
    fn replacing_does_not_grow() {
        let mut c = LruCache::new(2);
        c.put("a".into(), "1".into());
        c.put("a".into(), "2".into());
        assert_eq!(c.len(), 1);
        assert_eq!(c.get("a").as_deref(), Some("2"));
    }

    fn pairs(from: &str, to: &str) -> Vec<[String; 2]> {
        vec![[from.to_string(), to.to_string()]]
    }

    /// Хеш глоссария детерминирован и меняется вместе с глоссарием.
    #[test]
    fn glossary_hash_is_stable_and_sensitive() {
        let a = glossary_hash(&pairs("API", "интерфейс"));
        let b = glossary_hash(&pairs("API", "интерфейс"));
        let c = glossary_hash(&pairs("API", "шлюз"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    /// Пустой глоссарий тоже даёт стабильный (но не пустой) хеш.
    #[test]
    fn empty_glossary_still_hashes() {
        let empty = glossary_hash(&[]);
        assert_eq!(empty.len(), 16);
        assert_ne!(empty, glossary_hash(&pairs("a", "b")));
    }

    /// Редактирование глоссария меняет ключ кэша — устаревший перевод не
    /// отдаётся (ТЗ, задача 14).
    #[test]
    fn key_changes_when_glossary_changes() {
        let before = key(
            "google_free",
            "en",
            "ru",
            &glossary_hash(&pairs("API", "интерфейс")),
            "use the API",
        );
        let after = key(
            "google_free",
            "en",
            "ru",
            &glossary_hash(&pairs("API", "шлюз")),
            "use the API",
        );
        assert_ne!(before, after);
        assert!(before.starts_with("google_free|en|ru|"));
    }

    #[test]
    fn key_separates_engines_and_languages() {
        let glossary = glossary_hash(&[]);
        let base = key("google_free", "en", "ru", &glossary, "hello");
        assert_ne!(base, key("yandex", "en", "ru", &glossary, "hello"));
        assert_ne!(base, key("google_free", "de", "ru", &glossary, "hello"));
        assert_ne!(base, key("google_free", "en", "de", &glossary, "hello"));
        assert_ne!(base, key("google_free", "en", "ru", &glossary, "bye"));
    }
}
