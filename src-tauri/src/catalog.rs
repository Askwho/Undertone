//! What Undertone knows about series before it reads a file: the order of the books,
//! the threads a long series falls into (Discworld's Witches, Death, the Watch), and
//! when each came out. Folders and tags rarely say any of this.
//!
//! The knowledge is a JSON file built into the app (`catalog.json` beside Cargo.toml). A
//! file of the same shape named `catalog.json` in Undertone's data folder is laid over
//! it, so a series can be added or corrected without a new build: a series there with the
//! same name as a built-in one replaces it.

use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Catalog {
    #[serde(default)]
    pub series: Vec<Series>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    pub name: String,
    /// Whose series it is. A book found outside the series' shelf joins it only when
    /// its author is this one.
    #[serde(default)]
    pub author: String,
    /// Other names the shelf goes by (a folder's name, a series tag).
    #[serde(default)]
    pub aliases: Vec<String>,
    /// The thread for books on the shelf that aren't listed.
    #[serde(default)]
    pub others: Option<String>,
    /// "author": the shelf's threads are its authors.
    #[serde(default)]
    pub threads_by: Option<String>,
    #[serde(default)]
    pub books: Vec<Entry>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Entry {
    pub title: String,
    /// Other titles it goes by.
    #[serde(default)]
    pub aka: Vec<String>,
    /// Its place in the series.
    #[serde(default)]
    pub n: Option<f64>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub thread: Option<String>,
}

const BUILT_IN: &str = include_str!("../catalog.json");

impl Catalog {
    pub fn built_in() -> Catalog {
        serde_json::from_str(BUILT_IN).expect("the built-in catalogue is valid JSON")
    }

    /// The built-in catalogue with the one in `user_file` laid over it, if there is one.
    /// A file that can't be read is reported and otherwise ignored.
    pub fn load(user_file: &Path) -> (Catalog, Option<String>) {
        let mut cat = Catalog::built_in();
        let Ok(text) = std::fs::read_to_string(user_file) else { return (cat, None) };
        match serde_json::from_str::<Catalog>(&text) {
            Ok(mine) => {
                for s in mine.series {
                    cat.series.retain(|b| !b.name.eq_ignore_ascii_case(&s.name));
                    cat.series.push(s);
                }
                (cat, None)
            }
            Err(e) => (cat, Some(format!("{} couldn't be read: {e}", user_file.display()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_catalogue_reads_and_is_in_order() {
        let cat = Catalog::built_in();
        let dw = cat.series.iter().find(|s| s.name == "Discworld").unwrap();
        assert_eq!(dw.books.len(), 41);
        for (i, b) in dw.books.iter().enumerate() {
            assert_eq!(b.n, Some(i as f64 + 1.0), "{}", b.title);
            assert!(b.thread.is_some(), "{}", b.title);
        }
    }

    #[test]
    fn a_users_file_replaces_a_series_by_name() {
        let dir = std::env::temp_dir().join(format!("undertone-cat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("catalog.json");
        std::fs::write(&f, r#"{"series":[{"name":"discworld","books":[{"title":"Mort","n":1}]},{"name":"New","books":[]}]}"#).unwrap();
        let (cat, err) = Catalog::load(&f);
        assert!(err.is_none());
        assert_eq!(cat.series.iter().filter(|s| s.name.eq_ignore_ascii_case("discworld")).count(), 1);
        assert_eq!(cat.series.iter().find(|s| s.name == "discworld").unwrap().books.len(), 1);
        assert!(cat.series.iter().any(|s| s.name == "New"));
        std::fs::write(&f, "not json").unwrap();
        let (cat, err) = Catalog::load(&f);
        assert!(err.is_some());
        assert!(cat.series.iter().any(|s| s.name == "Discworld"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
