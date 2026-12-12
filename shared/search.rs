//! Search in two passes. A spelling correction is useful only when the
//! complete set of words didn't already match a song in this filter.
use std::borrow::Cow;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase).nfd() {
        match c {
            'ß' => folded.push_str("ss"),
            'æ' => folded.push_str("ae"),
            'œ' => folded.push_str("oe"),
            'ø' => folded.push('o'),
            'ł' => folded.push('l'),
            'đ' | 'ð' => folded.push('d'),
            'þ' => folded.push_str("th"),
            'ı' => folded.push('i'),
            _ if is_combining_mark(c) => (),
            _ => folded.push(c),
        }
    }
    folded
}

pub fn canonical(word: &str) -> Cow<'_, str> {
    let normal = match word {
        "grey" => "gray",
        "greys" => "grays",
        "centre" => "center",
        "centres" => "centers",
        "theatre" => "theater",
        "metre" => "meter",
        "litre" => "liter",
        "fibre" => "fiber",
        "sombre" => "somber",
        "spectre" => "specter",
        "lustre" => "luster",
        _ => {
            let base = word.strip_suffix('s').unwrap_or(word);
            if let Some(stem) = base.strip_suffix("our")
                && stem.chars().count() >= 3
                && stem.chars().all(char::is_alphabetic)
            {
                return Cow::Owned(format!("{stem}or{}", &word[base.len()..]));
            }
            word
        }
    };
    Cow::Borrowed(normal)
}

pub fn words(folded: &str) -> impl Iterator<Item = &str> {
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

#[derive(Default)]
pub struct Query {
    phrase: String,
    pub terms: Vec<String>,
}

impl Query {
    pub fn new(raw: &str) -> Self {
        let phrase = fold(raw).split_whitespace().collect::<Vec<_>>().join(" ");
        let mut terms = Vec::new();
        for word in words(&phrase).map(canonical) {
            if !terms.iter().any(|term| word == *term) {
                terms.push(word.into_owned());
            }
        }
        Self { phrase, terms }
    }
}

// Only adjacent transpositions count as a single change. Each row depends
// on just its two predecessors, regardless of the length of the lyric.
pub fn close(term: &str, word: &str) -> bool {
    let n = term.chars().count();
    let limit = match n {
        0..=3 => return false,
        4..=7 => 1,
        _ => 2,
    };
    if n.abs_diff(word.chars().count()) > limit {
        return false;
    }
    let b = word.chars().collect::<Vec<_>>();
    let mut prev = (0..=b.len()).collect::<Vec<_>>();
    let mut older = vec![0; b.len() + 1];
    let mut row = older.clone();
    let mut last = None;
    for (i, c) in term.chars().enumerate() {
        row[0] = i + 1;
        for j in 1..=b.len() {
            let cost = usize::from(c != b[j - 1]);
            row[j] = (prev[j] + 1).min(row[j - 1] + 1).min(prev[j - 1] + cost);
            if j > 1 && c == b[j - 2] && last == Some(b[j - 1]) {
                row[j] = row[j].min(older[j - 2] + 1);
            }
        }
        if row.iter().all(|&d| d > limit) {
            return false;
        }
        last = Some(c);
        std::mem::swap(&mut older, &mut prev);
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()] <= limit
}

pub struct Field {
    folded: String,
    // Sorted unique words support both membership and prefix lookup.
    words: Vec<Box<str>>,
}
impl Field {
    pub fn new(text: &str) -> Self {
        let folded = fold(text);
        let mut words = words(&folded)
            .map(|w| canonical(w).into_owned().into_boxed_str())
            .collect::<Vec<_>>();
        words.sort_unstable();
        words.dedup();
        Self { folded, words }
    }
    pub fn weight(&self, term: &str, fuzzy: bool) -> u32 {
        let pos = self.words.partition_point(|s| s.as_ref() < term);
        if let Some(word) = self.words.get(pos) {
            if word.as_ref() == term {
                return 100;
            }
            if word.starts_with(term) {
                return 80;
            }
        }
        let n = term.chars().count();
        if n >= 3 && self.folded.contains(term) {
            return 60;
        }
        if !fuzzy || n < 4 {
            return 0;
        }
        if self.words.iter().any(|s| close(term, s)) {
            return 45;
        }
        if n >= 5
            && self.words.iter().any(|s| {
                s.char_indices()
                    .nth(n)
                    .is_some_and(|(end, _)| close(term, &s[..end]))
            })
        {
            return 30;
        }
        0
    }
}

pub struct SearchEntry([Field; 6]);

#[derive(Clone, Copy, Default)]
pub struct Match {
    pub score: u32,
    pub fields: u8,
}

impl SearchEntry {
    /// Title, artist, collection, source, summary, and full search text.
    pub fn new(fields: [&str; 6]) -> Self {
        Self(fields.map(Field::new))
    }
    pub fn score(&self, query: &Query, fuzzy: bool) -> Option<Match> {
        let mut hit = Match::default();
        for term in &query.terms {
            let mut best = 0;
            let mut column = 0;
            for (i, (field, weight)) in self.0.iter().zip([10, 6, 6, 2, 3, 2]).enumerate() {
                if weight * 100 <= best {
                    continue;
                }
                let value =
                    field.weight(term, fuzzy && (i != 5 || term.chars().count() >= 6)) * weight;
                if value > best {
                    best = value;
                    column = i;
                }
            }
            if best == 0 {
                return None;
            }
            hit.score += best;
            hit.fields |= 1 << column;
        }
        if !query.phrase.is_empty() {
            let title = &self.0[0].folded;
            if title.starts_with(&query.phrase) {
                hit.score += 2000;
            } else if title.contains(&query.phrase) {
                hit.score += 1200;
            }
        }
        Some(hit)
    }
}
