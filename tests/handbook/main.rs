//! Keeps the book in `docs/book` true.
//!
//! Every table in it comes from here, worked out by the real engine. If the program changes so
//! that a table is no longer right, this test fails. To write the tables and the data behind the
//! pictures again:
//!
//! ```bash
//! WRITE_BOOK=1 cargo test --test handbook
//! ```

mod app;
mod bonds;
mod currencies;
mod futures;
mod options;
mod repos;
mod stocks;
mod story;
mod swaps;
mod together;

use std::{collections::BTreeSet, fs, path::Path};

const FOLDER: &str = "docs/book";

/// A chapter with tables between `<!-- name -->` and `<!-- /name -->`.
struct Chapter {
    file: String,
    old: String,
    text: String,
    names: BTreeSet<String>,
}

impl Chapter {
    fn open(name: &str) -> Chapter {
        let file = format!("{FOLDER}/{name}.md");
        let old = fs::read_to_string(&file).unwrap_or_else(|error| panic!("{file}: {error}"));
        Chapter { file, text: old.clone(), old, names: BTreeSet::new() }
    }

    /// Puts a table or some other result in its place.
    #[track_caller]
    fn show(&mut self, name: &str, body: &str) {
        let (start, end) = (format!("<!-- {name} -->\n"), format!("<!-- /{name} -->"));
        let from = self.text.find(&start).unwrap_or_else(|| panic!("no {start} in {}", self.file));
        let from = from + start.len();
        let to = from + self.text[from..].find(&end).unwrap_or_else(|| panic!("no {end}"));
        self.text.replace_range(from..to, &format!("\n{}\n\n", body.trim()));
        assert!(self.names.insert(name.to_owned()), "{name} is there twice");
    }

    /// Checks a sentence with numbers in it. Line breaks do not matter.
    #[track_caller]
    fn says(&self, sentence: &str) {
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words(&self.text).contains(&words(sentence)), "{} lacks: {sentence}", self.file);
    }

    fn close(self) {
        let used = self.text.matches("<!-- /").count();
        assert_eq!(used, self.names.len(), "{} has a table that nothing fills", self.file);
        write_or_compare(&self.file, &self.old, &self.text);
    }
}

#[track_caller]
fn write_or_compare(file: &str, old: &str, new: &str) {
    if std::env::var_os("WRITE_BOOK").is_some() {
        fs::write(file, new).unwrap();
    } else if old != new {
        let line = old.lines().zip(new.lines()).find(|(old, new)| old != new);
        panic!("{file} is out of date: {line:?}. Run WRITE_BOOK=1 cargo test --test handbook");
    }
}

/// The data behind a picture. `docs/book/pictures/draw.py` turns it into a PNG file.
fn picture(name: &str, data: serde_json::Value) {
    let file = format!("{FOLDER}/pictures/{name}.json");
    let old = fs::read_to_string(&file).unwrap_or_default();
    write_or_compare(&file, &old, &(serde_json::to_string(&data).unwrap() + "\n"));
    let drawn = format!("{FOLDER}/pictures/{name}.png");
    let is_drawn = std::env::var_os("WRITE_BOOK").is_some() || Path::new(&drawn).exists();
    assert!(is_drawn, "run python3 docs/book/pictures/draw.py");
}

fn chapters() -> impl Iterator<Item = (String, String)> {
    let files = fs::read_dir(FOLDER).unwrap().map(|file| file.unwrap().path());
    files
        .filter(|path| path.extension().is_some_and(|end| end == "md"))
        .map(|path| (path.display().to_string(), fs::read_to_string(path).unwrap()))
}

/// Code in the book starts with the name of its file, and is really in there. A line with only
/// `// ...` stands for something left out.
#[test]
fn code_is_copied_from_the_source() {
    let mut count = 0;
    for (chapter, text) in chapters() {
        for block in text.split("```rust\n").skip(1) {
            let block = block.split("```").next().unwrap();
            let (first, code) = block.split_once('\n').unwrap();
            let Some(file) = first.strip_prefix("// ").filter(|file| file.ends_with(".rs")) else {
                // Small examples of the language itself start with something else.
                assert!(first.starts_with("// Example"), "{chapter}: where is this from? {first}");
                continue;
            };
            let source = fs::read_to_string(file).unwrap_or_else(|_| panic!("{chapter}: {file}"));
            let clean = |text: &str| {
                let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
                lines.collect::<Vec<_>>().join("\n")
            };
            let mut rest = &clean(&source)[..];
            for part in clean(code).split("// ...").map(str::trim) {
                let at = rest.find(part);
                let at = at.unwrap_or_else(|| panic!("{chapter}: not in {file}:\n{part}"));
                rest = &rest[at + part.len()..];
            }
            count += 1;
        }
    }
    assert!(count > 0);
}

/// Links to other files lead somewhere.
#[test]
fn links_lead_somewhere() {
    for (chapter, text) in chapters() {
        for link in text.split("](").skip(1) {
            let link = link.split(')').next().unwrap();
            let file = link.split('#').next().unwrap();
            if !file.is_empty() && !link.starts_with("http") {
                assert!(Path::new(FOLDER).join(file).exists(), "{chapter}: {link}");
            }
        }
    }
}
