//! The named light and dark pairs that ship with Plainbase, embedded at build time.

/// A shipped pair's name and its complete definition for each mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShippedPair {
    pub name: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
}

/// Every shipped pair, in ascending name order.
pub const SHIPPED_PAIRS: &[ShippedPair] = &[
    ShippedPair {
        name: "catppuccin",
        light: include_str!("shipped/catppuccin-light.css"),
        dark: include_str!("shipped/catppuccin-dark.css"),
    },
    ShippedPair {
        name: "da-one",
        light: include_str!("shipped/da-one-light.css"),
        dark: include_str!("shipped/da-one-dark.css"),
    },
    ShippedPair {
        name: "github",
        light: include_str!("shipped/github-light.css"),
        dark: include_str!("shipped/github-dark.css"),
    },
    ShippedPair {
        name: "sepia",
        light: include_str!("shipped/sepia-light.css"),
        dark: include_str!("shipped/sepia-dark.css"),
    },
    ShippedPair {
        name: "slate",
        light: include_str!("shipped/slate-light.css"),
        dark: include_str!("shipped/slate-dark.css"),
    },
];

/// The shipped pair whose sheets are the bundled definitions, which this crate does not embed.
pub const BUNDLED_PAIR: &str = "plainbase";

/// Every shipped pair's name, in menu order.
pub fn shipped_names() -> impl Iterator<Item = &'static str> {
    std::iter::once(BUNDLED_PAIR).chain(SHIPPED_PAIRS.iter().map(|pair| pair.name))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::theming::ThemeName;

    #[test]
    fn every_shipped_name_is_a_theme_name() {
        for pair in SHIPPED_PAIRS {
            assert!(ThemeName::of(pair.name).is_some(), "{}", pair.name);
        }
    }

    #[test]
    fn the_bundled_pair_is_a_theme_name_and_no_row_of_the_table() {
        assert!(ThemeName::of(BUNDLED_PAIR).is_some());
        assert!(SHIPPED_PAIRS.iter().all(|pair| pair.name != BUNDLED_PAIR));
    }

    #[test]
    fn shipped_names_are_strictly_ascending() {
        let names: Vec<_> = SHIPPED_PAIRS.iter().map(|pair| pair.name).collect();
        assert!(names.is_sorted_by(|a, b| a < b), "{names:?}");
    }

    // The frontend contrast test checks every sheet in this directory, so the table must embed exactly those.
    #[test]
    fn the_shipped_directory_holds_exactly_the_tables_sheets() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/theming/shipped");
        let actual: BTreeMap<String, String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(&path).unwrap())
            })
            .collect();
        let expected: BTreeMap<String, String> = SHIPPED_PAIRS
            .iter()
            .flat_map(|pair| {
                [
                    (format!("{}-light.css", pair.name), pair.light.to_owned()),
                    (format!("{}-dark.css", pair.name), pair.dark.to_owned()),
                ]
            })
            .collect();
        assert_eq!(
            actual.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        assert_eq!(actual, expected);
    }
}
