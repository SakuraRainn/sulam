//! Checks that a section 8 manual names the words a command line accepts
//! (docs/man; each program's tests call [`missing`] with its own table).

/// The words of `words` that `page` (roff source) never names. A word counts
/// only as a whole: `--site` inside `--site-target` does not name `--site`.
pub fn missing(page: &str, words: &[&str]) -> Vec<String> {
    let text = page.replace("\\-", "-");
    words
        .iter()
        .filter(|w| !names(&text, w))
        .map(|w| w.to_string())
        .collect()
}

fn names(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_counts_only_as_a_whole() {
        let page = ".B \\-\\-site\\-target HOST:PORT\nnode add [\\-\\-name LABEL]\n";
        assert_eq!(
            missing(page, &["--site-target", "node add", "--name"]),
            Vec::<String>::new()
        );
        assert_eq!(
            missing(page, &["--site", "--nam", "node"]),
            vec!["--site", "--nam"]
        );
        assert_eq!(
            missing("运行 sulam\\-control send，查看", &["send"]),
            Vec::<String>::new()
        );
    }
}
