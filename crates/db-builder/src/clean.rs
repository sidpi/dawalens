//! Field cleaning for scraped pharmacy rows: prices, dosage forms and the
//! elderly-friendly one-line purpose text.

/// `₹1,234.50`, `Rs. 45`, `34.27` -> `Some`. `NA`, ``, `0` -> `None`.
pub fn parse_price(raw: &str) -> Option<f64> {
    let mut text = raw.trim().to_lowercase();
    for token in ["m.r.p", "rs.", "rs", "inr", "₹", ","] {
        text = text.replace(token, "");
    }
    let text: String = text.split_whitespace().collect();
    if text.is_empty() {
        return None;
    }
    let value: f64 = text.parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

fn title_case(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Explicit column first, then the pack label, then the brand name.
pub fn dosage_form(pack: &str, brand: &str, explicit: &str) -> String {
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        return title_case(&explicit.to_lowercase());
    }
    let text = format!("{} {}", pack.to_lowercase(), brand.to_lowercase());
    const FORMS: &[(&str, &str)] = &[
        ("tablet", "Tablet"),
        ("capsule", "Capsule"),
        ("syrup", "Syrup"),
        ("suspension", "Syrup"),
        ("solution", "Syrup"),
        ("emulsion", "Syrup"),
        ("injection", "Injection"),
        ("infusion", "Injection"),
        ("vial", "Injection"),
        ("ampoule", "Injection"),
        ("cream", "Topical"),
        ("gel", "Topical"),
        ("ointment", "Topical"),
        ("lotion", "Topical"),
        ("drops", "Drops"),
        ("inhaler", "Inhaler"),
        ("rotacap", "Inhaler"),
        ("respules", "Inhaler"),
        ("sachet", "Powder"),
        ("powder", "Powder"),
        ("granules", "Powder"),
        ("patch", "Patch"),
        ("suppository", "Suppository"),
        ("spray", "Spray"),
    ];
    for (needle, form) in FORMS {
        if text.contains(needle) {
            return (*form).to_string();
        }
    }
    "Other".to_string()
}

/// Scraped "use" cells are verbose ("Treatment of Bacterial infections").
/// Keep at most two distinct, scrubbed uses inside one 160-char line.
pub fn condense_uses(uses: &[&str]) -> Option<String> {
    const LIMIT: usize = 160;
    const PREFIXES: &[&str] = &[
        "treatment of ",
        "used for ",
        "used to treat ",
        "management of ",
        "prevention of ",
    ];
    let mut picked: Vec<String> = Vec::new();
    for raw in uses {
        let mut text = raw.trim().trim_matches('.').trim().to_string();
        if text.is_empty() {
            continue;
        }
        let lower = text.to_lowercase();
        for prefix in PREFIXES {
            if lower.starts_with(prefix) {
                text = text[prefix.len()..].trim().to_string();
                break;
            }
        }
        // Only the first clause carries the plain-language purpose.
        if let Some(index) = text.find(" in ") {
            text.truncate(index);
        }
        text = text.trim_matches(|c: char| c == '.' || c == ',' || c == ' ').to_string();
        if text.is_empty() {
            continue;
        }
        let text = title_case(&text);
        if picked
            .iter()
            .any(|existing| existing.to_lowercase() == text.to_lowercase())
        {
            continue;
        }
        picked.push(text);
    }
    let mut out = String::new();
    for text in picked {
        let candidate = if out.is_empty() {
            text.clone()
        } else {
            format!("{}, {}", out, text)
        };
        if candidate.chars().count() > LIMIT {
            if out.is_empty() {
                out = text.chars().take(LIMIT - 1).collect::<String>() + "…";
            }
            break;
        }
        out = candidate;
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_survive_currency_and_commas() {
        assert_eq!(parse_price("₹1,234.50"), Some(1234.5));
        assert_eq!(parse_price(" Rs. 45 "), Some(45.0));
        assert_eq!(parse_price("34.27"), Some(34.27));
        assert_eq!(parse_price("INR 12"), Some(12.0));
    }

    #[test]
    fn junk_prices_become_null() {
        assert_eq!(parse_price(""), None);
        assert_eq!(parse_price("NA"), None);
        assert_eq!(parse_price("0"), None);
        assert_eq!(parse_price("-"), None);
        assert_eq!(parse_price("1,2,3 abc"), None);
    }

    #[test]
    fn dosage_form_comes_from_the_pack_label() {
        assert_eq!(dosage_form("strip of 20 tablet sr", "Glycomet 500 SR Tablet", ""), "Tablet");
        assert_eq!(dosage_form("bottle of 100 ml Syrup", "Ascoril LS Syrup", ""), "Syrup");
        assert_eq!(dosage_form("", "Some Injection", ""), "Injection");
        assert_eq!(dosage_form("strip of 15 capsule pr", "Pan-D Capsule PR", ""), "Capsule");
    }

    #[test]
    fn uses_are_shortened_and_deduplicated() {
        let text = condense_uses(&[
            "Treatment of Bacterial infections",
            "Treatment of bacterial infections",
        ])
        .unwrap();
        assert_eq!(text, "Bacterial infections");

        let two = condense_uses(&["Treatment of Pain", "Treatment of Fever"]).unwrap();
        assert_eq!(two, "Pain, Fever");

        let long = condense_uses(&["Treatment of something very long that keeps going"]).unwrap();
        assert!(long.chars().count() <= 160);
    }
}
