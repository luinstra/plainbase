//! Calibrated renderer timing on prebuilt inputs in the dev profile.

use std::hint::black_box;
use std::time::{Duration, Instant};

use plainbase_domain::content::TreePath;
use plainbase_domain::page::{EntryKind, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_markdown::PulldownRenderer;

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/renderer-contracts/",
            $name
        ))
    };
}

fn unescape(value: &str) -> String {
    let mut chars = value.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        out.push(if ch == '\\' {
            match chars.next().expect("fixture escape has a second character") {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '\\' => '\\',
                other => panic!("unknown fixture escape: {other}"),
            }
        } else {
            ch
        });
    }
    out
}

fn rows(data: &str, columns: usize) -> Vec<Vec<String>> {
    data.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split('\t').map(unescape).collect();
            assert_eq!(fields.len(), columns, "fixture row: {line:?}");
            fields
        })
        .collect()
}

struct Index(Vec<Vec<String>>);

impl Index {
    fn new() -> Self {
        let entries = rows(fixture!("index.tsv"), 3);
        assert_eq!(entries.len(), 4);
        Self(entries)
    }
}

impl PageIndexView for Index {
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
        self.0
            .iter()
            .find(|row| row[0] == path.value())
            .map(|row| match row[1].as_str() {
                "page" => EntryKind::Page,
                "asset" => EntryKind::Asset,
                other => panic!("unknown fixture entry kind: {other}"),
            })
    }

    fn page_url(&self, path: &TreePath) -> Option<String> {
        let path = path.value();
        self.0
            .iter()
            .find(|row| row[0] == path && row[1] == "page")
            .map(|row| row[2].clone())
    }

    fn asset_url(&self, path: &TreePath) -> String {
        let path = path.value();
        self.0
            .iter()
            .find(|row| row[0] == path && row[1] == "asset")
            .expect("renderer asks for a known asset")[2]
            .clone()
    }

    fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
        self.0
            .iter()
            .filter(|row| row[0].eq_ignore_ascii_case(&path.value()))
            .map(|row| TreePath::require(&row[0]).unwrap())
            .collect()
    }
}

fn source_path() -> TreePath {
    TreePath::require("source.md").unwrap()
}

fn linearity_input(row: &[String], n: usize) -> Vec<u8> {
    match row[1].as_str() {
        "repeat" => format!("{}{}", row[2].repeat(n), row[3]).into_bytes(),
        "table" => format!(
            "|{}\n|{}\n|{}\n",
            " a |".repeat(n),
            " --- |".repeat(n),
            " b |".repeat(n)
        )
        .into_bytes(),
        "url" => format!("https://x.io/{}", row[2].repeat(n)).into_bytes(),
        mode => panic!("unknown linearity generator {mode}"),
    }
}

fn render_time(renderer: &dyn MarkdownRenderer, path: &TreePath, source: &[u8]) -> Duration {
    (0..3)
        .map(|_| {
            let start = Instant::now();
            let page = renderer.render(black_box(path), black_box(source));
            let elapsed = start.elapsed();
            black_box(page);
            elapsed
        })
        .min()
        .unwrap()
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "dev-profile calibrated timing; release timing not qualified"
)]
fn renderer_scales_linearly_on_calibrated_dev_profile_inputs() {
    assert!(
        black_box(cfg!(debug_assertions)),
        "linearity acceptance runs in the dev profile"
    );
    let cases = rows(fixture!("linearity.tsv"), 4);
    assert_eq!(cases.len(), 15);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    let path = source_path();
    for row in cases {
        let size = |n| linearity_input(&row, n).len();
        let mut upper = 1;
        while size(upper) < 64 * 1024 {
            upper *= 2;
        }
        let mut lower = 1;
        while lower < upper {
            let middle = lower + (upper - lower) / 2;
            if size(middle) < 64 * 1024 {
                lower = middle + 1;
            } else {
                upper = middle;
            }
        }
        let mut n = lower;
        loop {
            let source = linearity_input(&row, n);
            assert!(source.len() >= 64 * 1024 && source.len() <= 4 * 1024 * 1024);
            let base = render_time(&renderer, &path, &source);
            if base >= Duration::from_millis(20) {
                let large_source = linearity_input(&row, 4 * n);
                let large = render_time(&renderer, &path, &large_source);
                eprintln!(
                    "linearity {}: n={n}, bytes={}, t(n)={base:?}, t(4n)={large:?}",
                    row[0],
                    source.len()
                );
                assert!(
                    large < base * 10,
                    "{}: t(4n)={large:?} >= 10*t(n)={:?}",
                    row[0],
                    base * 10
                );
                break;
            }
            let mut next = n * 2;
            if size(next) > 4 * 1024 * 1024 {
                let mut high = next;
                let mut low = n;
                while low + 1 < high {
                    let middle = low + (high - low) / 2;
                    if size(middle) > 4 * 1024 * 1024 {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
                next = low;
            }
            assert!(
                next > n,
                "{}: calibration never reached 20ms by 4MiB (t={base:?})",
                row[0]
            );
            n = next;
        }
    }
}
