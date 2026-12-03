use nucleo_matcher::{
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
    Matcher, Utf32Str,
};
use pinyin::ToPinyin;
use unicode_normalization::UnicodeNormalization;

#[derive(Default)]
pub(super) struct Fields {
    names: Vec<String>,
    phonetics: Vec<String>,
}

impl Fields {
    pub fn new(values: impl Iterator<Item = impl AsRef<str>>) -> Self {
        let mut fields = Self::default();
        for value in values {
            let name = normalize(value.as_ref());
            let mut full = String::new();
            let mut initials = String::new();
            for ch in name.chars() {
                if let Some(pinyin) = ch.to_pinyin() {
                    let plain = pinyin.plain();
                    full.push_str(plain);
                    initials.extend(plain.chars().take(1));
                } else if ch.is_alphanumeric() {
                    full.push(ch);
                    initials.push(ch);
                }
            }
            if full != name.replace(' ', "") {
                fields.phonetics.extend([full, initials]);
            }
            if !name.is_empty() {
                fields.names.push(name);
            }
        }
        fields
    }

    pub fn primary(&self) -> &str {
        self.names.first().map(String::as_str).unwrap_or_default()
    }

    pub fn rank(
        &self,
        query: &str,
        matcher: &mut Matcher,
        atom: &Atom,
        buffer: &mut Vec<char>,
    ) -> Option<(u8, u32)> {
        let compact = query.replace(' ', "");
        let phonetic = self
            .phonetics
            .iter()
            .any(|field| field.starts_with(&compact));
        let name = self
            .names
            .iter()
            .filter_map(|name| {
                let tier = if name == query {
                    5
                } else if name.starts_with(query) {
                    4
                } else if name.split(' ').any(|word| word.starts_with(query)) {
                    3
                } else {
                    1
                };
                Some((
                    tier,
                    u32::from(atom.score(Utf32Str::new(name, buffer), matcher)?),
                ))
            })
            .max();
        name.into_iter().chain(phonetic.then_some((2, 20))).max()
    }
}

pub(super) fn normalize(value: &str) -> String {
    let folded: String = value
        .nfkc()
        .flat_map(char::to_lowercase)
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn query_atom(value: &str) -> Atom {
    Atom::new(
        value,
        CaseMatching::Ignore,
        Normalization::Never,
        AtomKind::Fuzzy,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names_fuzzy_text_and_pinyin_in_distinct_tiers() {
        let fields = Fields::new(["系统设置", "System Settings"].into_iter());
        let mut matcher = Matcher::default();
        let mut buffer = Vec::new();
        for (query, tier) in [
            ("系统设置", 5),
            ("system", 4),
            ("settings", 3),
            ("xtsz", 2),
            ("xitong", 2),
            ("sts", 1),
        ] {
            let query = normalize(query);
            let rank = fields
                .rank(&query, &mut matcher, &query_atom(&query), &mut buffer)
                .unwrap();
            assert_eq!(rank.0, tier, "{query}");
        }
        assert_eq!(normalize(" Ｆｏｏ—BAR "), "foo bar");
    }
}
