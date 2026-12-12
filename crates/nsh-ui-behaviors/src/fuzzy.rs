//! Zero-dependency deterministic fuzzy scoring and filtering for command palettes,
//! comboboxes, and searchable listboxes.

/// Folds common Latin diacritics to ASCII base characters for case- and
/// accent-insensitive matching without external Unicode tables.
fn fold_latin_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

fn normalize_chars(s: &str) -> Vec<char> {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(fold_latin_char)
        .collect()
}

fn is_word_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '/' | '.' | ':')
}

fn is_word_boundary(chars: &[char], idx: usize) -> bool {
    idx == 0 || is_word_separator(chars[idx - 1])
}

/// Scores how well `text` matches `query` in `[0.0, 1.0]`.
///
/// Ranking order:
/// - Empty trimmed query: `1.0`
/// - Exact match: `1.0`
/// - Prefix match: `[0.90, 0.99]`
/// - Word-boundary substring match: `(0.78, 0.88]`
/// - Interior substring match: `(0.60, 0.75]`
/// - Ordered subsequence match: `(0.05, 0.60)`
/// - Non-match: `0.0`
pub fn fuzzy_score(text: &str, query: &str) -> f64 {
    let q_trim = query.trim();
    if q_trim.is_empty() {
        return 1.0;
    }
    let t = normalize_chars(text.trim());
    let q = normalize_chars(q_trim);
    if q.is_empty() {
        return 1.0;
    }
    if t.is_empty() || q.len() > t.len() {
        return 0.0;
    }
    if t == q {
        return 1.0;
    }

    let ratio = q.len() as f64 / t.len() as f64;

    if t.starts_with(&q) {
        return 0.90 + 0.09 * ratio;
    }

    // Check contiguous substring match, preferring a word-boundary hit.
    let mut first_sub: Option<usize> = None;
    let mut boundary_sub: Option<usize> = None;
    for start in 0..=(t.len() - q.len()) {
        if t[start..start + q.len()] == q[..] {
            if first_sub.is_none() {
                first_sub = Some(start);
            }
            if is_word_boundary(&t, start) {
                boundary_sub = Some(start);
                break;
            }
        }
    }
    if let Some(pos) = boundary_sub {
        let pos_penalty = 0.02 * (pos as f64 / t.len() as f64);
        return (0.80 + 0.08 * ratio - pos_penalty).clamp(0.78, 0.88);
    }
    if let Some(pos) = first_sub {
        let pos_penalty = 0.05 * (pos as f64 / t.len() as f64);
        return (0.65 + 0.10 * ratio - pos_penalty).clamp(0.60, 0.75);
    }

    // Ordered subsequence match with word-boundary & consecutive-run preference.
    let mut qi = 0usize;
    let mut first_match = 0usize;
    let mut last_match = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut consecutive = 0usize;
    let mut boundary_hits = 0usize;

    for (ti, &tc) in t.iter().enumerate() {
        if tc == q[qi] {
            if qi == 0 {
                first_match = ti;
            }
            if let Some(prev) = prev_match
                && ti == prev + 1
            {
                consecutive += 1;
            }
            if is_word_boundary(&t, ti) {
                boundary_hits += 1;
            }
            prev_match = Some(ti);
            last_match = ti;
            qi += 1;
            if qi == q.len() {
                break;
            }
        }
    }

    if qi < q.len() {
        return 0.0;
    }

    let span = (last_match - first_match + 1) as f64;
    let compactness = (q.len() as f64 / span).clamp(0.0, 1.0);
    let boundary_ratio = boundary_hits as f64 / q.len() as f64;
    let consec_ratio = if q.len() > 1 {
        consecutive as f64 / (q.len() - 1) as f64
    } else {
        0.0
    };
    let score = 0.10 + 0.20 * compactness + 0.15 * boundary_ratio + 0.10 * consec_ratio;
    score.clamp(0.05, 0.59)
}

/// Scored item returned by [`fuzzy_filter`].
#[derive(Debug, Clone, PartialEq)]
pub struct FuzzyMatch<'a, T> {
    pub item: &'a T,
    pub index: usize,
    pub score: f64,
}

/// Filters and deterministically ranks `items` against `query` using [`fuzzy_score`].
///
/// An empty or whitespace-only query returns all items in their original order
/// with score `1.0`. Ties preserve original order.
pub fn fuzzy_filter<'a, T, F>(items: &'a [T], query: &str, get_text: F) -> Vec<FuzzyMatch<'a, T>>
where
    F: Fn(&T) -> &str,
{
    if query.trim().is_empty() {
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| FuzzyMatch {
                item,
                index,
                score: 1.0,
            })
            .collect();
    }
    let mut scored: Vec<FuzzyMatch<'a, T>> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let score = fuzzy_score(get_text(item), query);
            (score > 0.0).then_some(FuzzyMatch { item, index, score })
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.index.cmp(&b.index))
    });
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_exact_above_prefix_above_boundary_above_subsequence() {
        let exact = fuzzy_score("Settings", "settings");
        let prefix = fuzzy_score("Settings Panel", "set");
        let boundary = fuzzy_score("Open Settings", "set");
        let subseq = fuzzy_score("Git Push", "gp");
        let miss = fuzzy_score("Git Push", "set");

        assert_eq!(exact, 1.0);
        assert!(prefix > boundary && boundary > subseq && subseq > 0.0);
        assert_eq!(miss, 0.0);
    }

    #[test]
    fn folds_diacritics_and_filters_deterministically() {
        assert_eq!(fuzzy_score("Café", "cafe"), 1.0);
        let cmds = ["Open settings", "Settings", "Git push"];
        let res = fuzzy_filter(&cmds, "set", |s| s);
        let labels: Vec<&str> = res.iter().map(|m| *m.item).collect();
        assert_eq!(labels, vec!["Settings", "Open settings"]);

        let gp = fuzzy_filter(&cmds, "gp", |s| s);
        assert_eq!(gp.len(), 1);
        assert_eq!(*gp[0].item, "Git push");
        assert!(gp[0].score > 0.0);
    }
}
