//! Canonical salt/release normalizer. Pure Rust, deterministic, no network.

/// Pharmacopoeia and formulation filler that must not affect a salt join.
const NOISE: &[&str] = &["ip", "bp", "usp", "eq", "to", "equivalent", "anhydrous"];
/// Kept strictly separate from the salt in the join key. Extended for the
/// Kaggle dataset, whose brand and pack labels carry PR/MR/XL/OD markers.
/// Order matters: the first marker found wins.
const RELEASE_TOKENS: &[&str] = &[
    "sr", "er", "xr", "cr", "xl", "pr", "mr", "dt", "md", "od", "tr", "la", "ir",
];

fn clean_text(input: &str) -> String {
    let mut out = String::new();
    for ch in input.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '+' {
            out.push(ch);
        } else {
            out.push(' ');
        }
    }
    out
}

/// "500 mg" -> "500mg", "0.5 g" -> "500mg". Written by hand to avoid a regex dep.
fn normalize_strengths(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() || chars[i] == '.' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let num: String = chars[start..i].iter().collect();
            let mut j = i;
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            let unit_start = j;
            while j < chars.len() && chars[j].is_ascii_alphabetic() {
                j += 1;
            }
            let unit: String = chars[unit_start..j].iter().collect();
            let unit = unit.to_lowercase();
            let norm_unit = match unit.as_str() {
                "g" | "gm" | "mg" => "mg",
                "mcg" | "ug" => "mcg",
                "iu" | "units" => "iu",
                "ml" => "ml",
                _ => "",
            };
            if norm_unit.is_empty() {
                out.push_str(&num);
                i = j.max(start + num.chars().count());
            } else {
                let value: f64 = num.parse().unwrap_or(0.0);
                let scaled = if unit == "g" || unit == "gm" {
                    value * 1000.0
                } else {
                    value
                };
                if scaled.fract() == 0.0 {
                    out.push_str(&format!("{}", scaled as i64));
                } else {
                    out.push_str(&format!("{}", scaled));
                }
                out.push_str(norm_unit);
                i = j;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Salt-only key: sorted multi-salt tuples, no release, no pharmacopoeia noise.
pub fn canonical_salt(input: &str) -> String {
    let normalized = normalize_strengths(&clean_text(input));
    let mut parts = Vec::new();
    for part in normalized.split('+') {
        let words: Vec<&str> = part
            .split_whitespace()
            .filter(|w| !NOISE.contains(w) && !RELEASE_TOKENS.contains(w))
            .collect();
        if words.is_empty() {
            continue;
        }
        let mut part = words.join(" ");
        for (from, to) in [
            ("acetaminophen", "paracetamol"),
            ("metformin hydrochloride", "metformin"),
            ("metformin hcl", "metformin"),
        ] {
            part = part.replace(from, to);
        }
        parts.push(part.replace(' ', ""));
    }
    parts.sort();
    parts.join("+")
}

/// The release marker the strip actually states, if any. Lets the resolver
/// treat "Pan-D" (no marker printed) differently from "Glycomet 500 SR".
pub fn release_marker(input: &str) -> Option<String> {
    for word in clean_text(input).split_whitespace() {
        if let Some(token) = RELEASE_TOKENS.iter().find(|token| **token == word) {
            return Some(token.to_uppercase());
        }
    }
    None
}

/// The release type never enters the salt key; it is a separate join column.
pub fn release_type(input: &str) -> String {
    release_marker(input).unwrap_or_else(|| "IR".to_string())
}

pub fn join_key(salt_key: &str, release: &str) -> String {
    format!("{}|{}", salt_key, release.to_uppercase())
}

/// Brand text for FTS and scoring: lowercase, punctuation to spaces.
pub fn normalize_brand(input: &str) -> String {
    clean_text(input).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compact brand text so a cut fragment like "comet gp 2" is a substring of
/// "glycomet gp 2".
pub fn compact_brand(input: &str) -> String {
    normalize_brand(input).replace(' ', "")
}

/// Retail core alias: dosage-form and pack words removed, LASA suffixes kept.
pub fn brand_core_alias(input: &str) -> String {
    const FORM_NOISE: &[&str] = &[
        "tablet", "tablets", "tab", "capsule", "capsules", "cap", "strip", "strips",
        "syrup", "gel", "ointment", "cream", "injection", "drops", "ip", "bp", "usp",
    ];
    let normalized = normalize_brand(input);
    let mut words: Vec<&str> = Vec::new();
    for token in normalized.split_whitespace() {
        if FORM_NOISE.contains(&token) || token.ends_with("mg") || token.ends_with("ml") {
            continue;
        }
        words.push(token);
    }
    words.join(" ")
}
