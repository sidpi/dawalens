//! Case-insensitive header detection for the Indian medicine CSVs.
//!
//! The Kaggle exports disagree with each other (`price(₹)` vs `price_inr`,
//! `short_composition1` vs `composition`, `name` vs `brand_name`), so the
//! builder maps whatever it is given onto one canonical layout and never
//! hardcodes column positions.

/// Trim, drop the BOM and keep only ascii alphanumerics: `price(₹)` -> `price`.
pub fn norm_header(raw: &str) -> String {
    raw.trim_start_matches('\u{feff}')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// First header matching one of the aliases (already normalized).
pub fn index_of(headers: &[String], aliases: &[&str]) -> Option<usize> {
    headers.iter().position(|h| aliases.contains(&h.as_str()))
}

/// Column roles for one CSV file.
#[derive(Debug, Clone)]
pub struct Layout {
    pub brand: usize,
    pub price: Option<usize>,
    pub manufacturer: Option<usize>,
    pub pack: Option<usize>,
    pub comp1: Option<usize>,
    pub comp2: Option<usize>,
    pub drug_category: Option<usize>,
    pub uses: Vec<usize>,
    pub therapeutic_class: Option<usize>,
    pub discontinued: Option<usize>,
    pub dosage_form: Option<usize>,
    pub release: Option<usize>,
    pub plain_category: Option<usize>,
    pub common_use: Option<usize>,
}

impl Layout {
    pub fn detect(header: &[String]) -> Result<Self, String> {
        let headers: Vec<String> = header.iter().map(|h| norm_header(h)).collect();
        let brand = index_of(
            &headers,
            &[
                "name",
                "brandname",
                "medicinename",
                "brand",
                "productname",
                "drugname",
                "title",
            ],
        )
        .ok_or_else(|| format!("no brand/name column in header: {:?}", header))?;

        let comp1 = index_of(
            &headers,
            &[
                "shortcomposition1",
                "composition1",
                "composition",
                "rawcomposition",
                "salt",
                "salts",
                "activeingredient1",
                "activesalt",
                "compositionname",
            ],
        );
        let comp2 = index_of(
            &headers,
            &["shortcomposition2", "composition2", "activeingredient2"],
        );

        // use0, use1, ... columns in file order.
        let mut uses: Vec<usize> = headers
            .iter()
            .enumerate()
            .filter(|(_, h)| h.len() > 3 && h.starts_with("use") && h[3..].chars().all(|c| c.is_ascii_digit()))
            .map(|(index, _)| index)
            .collect();
        if let Some(index) = index_of(
            &headers,
            &["uses", "indications", "therapeuticuses", "medicaluse"],
        ) {
            uses.push(index);
        }

        Ok(Self {
            brand,
            price: index_of(
                &headers,
                &["price", "priceinr", "mrp", "mrpinr", "retailprice"],
            ),
            manufacturer: index_of(
                &headers,
                &["manufacturername", "manufacturer", "company", "marketer"],
            ),
            pack: index_of(
                &headers,
                &[
                    "packsizelabel",
                    "packsize",
                    "packaging",
                    "packagingdetails",
                    "pack",
                    "packlabel",
                ],
            ),
            comp1,
            comp2,
            drug_category: index_of(
                &headers,
                &["type", "drugcategory", "systemofmedicine", "medicinetype"],
            ),
            uses,
            therapeutic_class: index_of(&headers, &["therapeuticclass"]),
            discontinued: index_of(&headers, &["isdiscontinued", "discontinued", "availability"]),
            dosage_form: index_of(&headers, &["dosageform", "medicineform", "form"]),
            release: index_of(&headers, &["releasetype", "release"]),
            plain_category: index_of(&headers, &["plaincategory", "badge"]),
            common_use: index_of(&headers, &["commonuseen", "commonuse", "purpose"]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn detects_the_az_kaggle_layout() {
        let layout = Layout::detect(&header(&[
            "id",
            "name",
            "price(₹)",
            "Is_discontinued",
            "manufacturer_name",
            "type",
            "pack_size_label",
            "short_composition1",
            "short_composition2",
        ]))
        .unwrap();
        assert_eq!(layout.brand, 1);
        assert_eq!(layout.price, Some(2));
        assert_eq!(layout.discontinued, Some(3));
        assert_eq!(layout.manufacturer, Some(4));
        assert_eq!(layout.drug_category, Some(5));
        assert_eq!(layout.pack, Some(6));
        assert_eq!(layout.comp1, Some(7));
        assert_eq!(layout.comp2, Some(8));
    }

    #[test]
    fn detects_the_usage_dataset_and_its_use_columns() {
        let layout = Layout::detect(&header(&[
            "id",
            "name",
            "use0",
            "use1",
            "use2",
            "Chemical Class",
            "Therapeutic Class",
        ]))
        .unwrap();
        assert_eq!(layout.uses, vec![2, 3, 4]);
        assert_eq!(layout.therapeutic_class, Some(6));
        assert_eq!(layout.comp1, None);
    }

    #[test]
    fn detects_the_hand_written_sample_layout() {
        let layout = Layout::detect(&header(&[
            "brand_name",
            "manufacturer",
            "price_inr",
            "pack_size",
            "raw_composition",
            "release_type",
            "dosage_form",
            "therapeutic_class",
            "plain_category",
            "common_use_en",
        ]))
        .unwrap();
        assert_eq!(layout.brand, 0);
        assert_eq!(layout.comp1, Some(4));
        assert_eq!(layout.release, Some(5));
        assert_eq!(layout.plain_category, Some(8));
        assert_eq!(layout.common_use, Some(9));
    }

    #[test]
    fn bom_and_punctuation_do_not_matter() {
        assert_eq!(norm_header("\u{feff}Price (₹)"), "price");
        assert_eq!(norm_header(" MRP "), "mrp");
    }

    #[test]
    fn missing_name_column_is_an_error() {
        assert!(Layout::detect(&header(&["id", "use0"])).is_err());
    }
}
