//! Localisation tables: `key = value` text files per language, a fallback language, `{name}`
//! arguments and plural forms (Russian has three rules, most others two).
//!
//! Lookup walks a **fallback chain**: the current language, its base language (so
//! `en-US` resolves through an `en` table), the configured fallback, then the
//! fallback's base. Region codes therefore work with base-language tables only.

use std::collections::HashMap;

/// Translations for any number of languages.
#[derive(Clone, Debug)]
pub struct Localization {
    tables: HashMap<String, HashMap<String, String>>,
    current: String,
    fallback: String,
}

impl Localization {
    /// Starts with `fallback` as the current language (used for keys missing elsewhere).
    pub fn new(fallback: &str) -> Self {
        Self {
            tables: HashMap::new(),
            current: fallback.into(),
            fallback: fallback.into(),
        }
    }

    /// Adds the lines of `text` (`key = value`, `#` comments, `\n` for a line break) to a
    /// language and returns how many entries were read. A malformed line is an error that names it
    /// and leaves the existing tables unchanged.
    pub fn add_language(&mut self, language: &str, text: &str) -> Result<usize, String> {
        let mut count = 0;
        let mut pending = HashMap::new();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("line {}: expected `key = value`", number + 1));
            };
            let key = key.trim();
            if key.is_empty() {
                return Err(format!("line {}: empty key", number + 1));
            }
            pending.insert(key.to_owned(), value.trim().replace("\\n", "\n"));
            count += 1;
        }
        self.tables
            .entry(language.into())
            .or_default()
            .extend(pending);
        Ok(count)
    }

    /// Switches language; `false` (and no change) when neither the language nor its base
    /// language (`en-US` -&gt; `en`) has a table.
    pub fn set_language(&mut self, language: &str) -> bool {
        if self.tables.contains_key(language) || self.tables.contains_key(base_language(language)) {
            self.current = language.into();
            true
        } else {
            false
        }
    }

    /// The current language.
    pub fn language(&self) -> &str {
        &self.current
    }

    /// Available languages, sorted.
    pub fn languages(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.tables.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// The fallback chain for lookups: current, its base language, the fallback, its base.
    fn chain(&self) -> Vec<&str> {
        let mut out: Vec<&str> = vec![self.current.as_str()];
        let base = base_language(&self.current);
        if base != self.current {
            out.push(base);
        }
        if !out.contains(&self.fallback.as_str()) {
            out.push(self.fallback.as_str());
        }
        let fallback_base = base_language(&self.fallback);
        if !out.contains(&fallback_base) {
            out.push(fallback_base);
        }
        out
    }

    /// The translation, walking the [fallback chain](Self::chain).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.chain()
            .into_iter()
            .find_map(|lang| self.tables.get(lang)?.get(key))
            .map(String::as_str)
    }

    /// The translation with `{name}` replaced by the matching argument. A missing key gives the
    /// key itself, so untranslated text is visible instead of blank.
    pub fn format(&self, key: &str, args: &[(&str, &str)]) -> String {
        substitute(self.get(key).unwrap_or(key), args)
    }

    /// Picks a plural form using the rules of the language supplying the translation.
    /// Each language tries its count-specific form and then `key.other` before falling back.
    pub fn plural(&self, key: &str, n: i64, args: &[(&str, &str)]) -> String {
        let other_key = format!("{key}.other");
        let text = self
            .chain()
            .into_iter()
            .find_map(|lang| {
                let table = self.tables.get(lang)?;
                let category = plural_category(lang, n);
                let specific = (category != "other").then(|| format!("{key}.{category}"));
                specific
                    .as_ref()
                    .and_then(|candidate| table.get(candidate))
                    .or_else(|| table.get(&other_key))
                    .map(String::as_str)
            })
            .or_else(|| self.get(key))
            .unwrap_or(key);
        let n_text = n.to_string();
        let mut all = vec![("n", n_text.as_str())];
        all.extend_from_slice(args);
        substitute(text, &all)
    }
}

fn substitute(text: &str, args: &[(&str, &str)]) -> String {
    let mut text = text.to_owned();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// Language code without a region suffix: `en-US` -&gt; `en`, `ru` -&gt; `ru`.
fn base_language(code: &str) -> &str {
    match code.find('-') {
        Some(at) => &code[..at],
        None => code,
    }
}

fn plural_category(language: &str, n: i64) -> &'static str {
    let n = n.unsigned_abs();
    match base_language(language) {
        "ru" | "uk" | "be" => match (n % 10, n % 100) {
            (1, r) if r != 11 => "one",
            (2..=4, r) if !(12..=14).contains(&r) => "few",
            _ => "many",
        },
        _ if n == 1 => "one",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc() -> Localization {
        let mut loc = Localization::new("en");
        loc.add_language(
            "en",
            "# menu\nmenu.play = Play\nhud.coins = Coins: {n}\nitems.one = {n} item\nitems.other = {n} items\nonly.en = Only English\n",
        )
        .unwrap();
        loc.add_language(
            "ru",
            "menu.play = Играть\nhud.coins = Монеты: {n}\nitems.one = {n} предмет\nitems.few = {n} предмета\nitems.many = {n} предметов\n",
        )
        .unwrap();
        loc
    }

    #[test]
    fn translates_and_falls_back() {
        let mut loc = loc();
        assert_eq!(loc.format("menu.play", &[]), "Play");
        assert!(loc.set_language("ru"));
        assert_eq!(loc.format("menu.play", &[]), "Играть");
        assert_eq!(
            loc.format("only.en", &[]),
            "Only English",
            "falls back to English"
        );
        assert_eq!(loc.format("nope", &[]), "nope", "unknown keys stay visible");
        assert!(!loc.set_language("de"), "no table, no switch");
        assert_eq!(loc.language(), "ru");
        assert_eq!(loc.languages(), vec!["en", "ru"]);
    }

    #[test]
    fn arguments_are_substituted() {
        let mut loc = loc();
        loc.set_language("ru");
        assert_eq!(loc.format("hud.coins", &[("n", "12")]), "Монеты: 12");
    }

    #[test]
    fn russian_plurals_follow_the_three_rules() {
        let mut loc = loc();
        loc.set_language("ru");
        let say = |n| loc.plural("items", n, &[]);
        assert_eq!(say(1), "1 предмет");
        assert_eq!(say(2), "2 предмета");
        assert_eq!(say(5), "5 предметов");
        assert_eq!(say(11), "11 предметов");
        assert_eq!(say(21), "21 предмет");
        assert_eq!(say(22), "22 предмета");
        assert_eq!(say(112), "112 предметов");
    }

    #[test]
    fn english_plurals_have_two_forms() {
        let loc = loc();
        assert_eq!(loc.plural("items", 1, &[]), "1 item");
        assert_eq!(loc.plural("items", 0, &[]), "0 items");
        assert_eq!(loc.plural("items", 7, &[]), "7 items");
    }

    #[test]
    fn region_codes_resolve_through_the_base_language_chain() {
        let mut loc = loc();
        assert!(loc.set_language("en-US"), "base table en exists");
        assert_eq!(loc.language(), "en-US");
        assert_eq!(loc.format("menu.play", &[]), "Play");

        assert!(loc.set_language("ru-RU"), "base table ru exists");
        assert_eq!(loc.format("menu.play", &[]), "Играть");
        assert_eq!(
            loc.format("only.en", &[]),
            "Only English",
            "ru-RU -> ru -> en(fallback)"
        );
        assert_eq!(
            loc.plural("items", 2, &[]),
            "2 предмета",
            "plural rules follow the base language"
        );

        assert!(
            !loc.set_language("de-DE"),
            "no de table and no de base table"
        );
        assert_eq!(loc.language(), "ru-RU", "unchanged on failure");
    }

    #[test]
    fn malformed_lines_are_reported_with_their_number() {
        let mut loc = Localization::new("en");
        let err = loc.add_language("en", "a = b\nbroken line\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        assert!(loc.add_language("en", " = x").is_err());
        assert_eq!(loc.add_language("en", "multi = one\\ntwo").unwrap(), 1);
        assert_eq!(loc.get("multi"), Some("one\ntwo"));
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn plural_category_follows_the_translation_language() {
        let mut loc = Localization::new("en");
        loc.add_language("en", "coin.one = {n} coin\ncoin.other = {n} coins")
            .unwrap();
        loc.add_language("ru", "unrelated = значение").unwrap();
        assert!(loc.set_language("ru-RU"));
        assert_eq!(loc.plural("coin", 21, &[]), "21 coins");
        assert_eq!(loc.plural("coin", 1, &[]), "1 coin");

        loc.add_language("ru", "coin.other = {n} монет").unwrap();
        assert_eq!(loc.plural("coin", 21, &[]), "21 монет");
    }

    #[test]
    fn malformed_reload_does_not_change_any_dictionary() {
        let mut loc = Localization::new("en");
        loc.add_language("en", "play = Play").unwrap();
        assert!(loc.add_language("en", "play = Wrong\nmalformed").is_err());
        assert_eq!(loc.get("play"), Some("Play"));
        assert!(loc.add_language("ru", "play = Играть\nmalformed").is_err());
        assert!(!loc.set_language("ru"));
    }

    #[test]
    fn plural_handles_the_full_signed_input_domain() {
        let mut loc = Localization::new("en");
        loc.add_language("en", "coin.other = {n} coins").unwrap();
        assert_eq!(
            loc.plural("coin", i64::MIN, &[]),
            "-9223372036854775808 coins"
        );
    }
}
