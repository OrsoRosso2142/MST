//! User glossary (term replacement) and the ignore-list.

/// Apply glossary replacements to `text` (case-insensitive literal match).
pub fn apply(text: &str, pairs: &[[String; 2]]) -> String {
    let mut out = text.to_string();
    for pair in pairs {
        let from = pair[0].trim();
        if from.is_empty() {
            continue;
        }
        out = replace_ci(&out, from, &pair[1]);
    }
    out
}

/// True if `text` equals one of the ignore-list entries (case-insensitive).
pub fn is_ignored(text: &str, ignore: &[String]) -> bool {
    let t = text.trim();
    ignore
        .iter()
        .any(|i| !i.trim().is_empty() && i.trim().eq_ignore_ascii_case(t))
}

fn replace_ci(hay: &str, needle: &str, repl: &str) -> String {
    let hay_lower = hay.to_lowercase();
    let needle_lower = needle.to_lowercase();
    // Only use index-preserving search when lowercasing kept byte lengths.
    if hay_lower.len() != hay.len() || needle_lower.len() != needle.len() {
        return hay.replace(needle, repl);
    }

    let mut out = String::with_capacity(hay.len());
    let mut idx = 0usize;
    while let Some(rel) = hay_lower[idx..].find(&needle_lower) {
        let start = idx + rel;
        out.push_str(&hay[idx..start]);
        out.push_str(repl);
        idx = start + needle.len();
    }
    out.push_str(&hay[idx..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs() -> Vec<[String; 2]> {
        vec![["API".to_string(), "интерфейс".to_string()]]
    }

    #[test]
    fn replaces_case_insensitively() {
        assert_eq!(apply("use the api now", &pairs()), "use the интерфейс now");
        assert_eq!(apply("API and API", &pairs()), "интерфейс and интерфейс");
    }

    #[test]
    fn ignore_list_matches_exactly_case_insensitively() {
        let ignore = vec!["Loading...".to_string()];
        assert!(is_ignored("loading...", &ignore));
        assert!(!is_ignored("loading text", &ignore));
        assert!(!is_ignored("hello", &ignore));
    }
}
