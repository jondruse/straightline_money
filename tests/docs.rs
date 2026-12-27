//! The documentation: its structure, its links, its language, and the pages in the app.
//!
//! The rules are in `docs/development/write-documentation.md`. Change both together.

mod common;

use std::{collections::BTreeSet, fs, path::Path};

use axum::http::StatusCode;
use common::Server;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use straightline::docs::{self, Kind};

/// Files outside `docs` that follow the same rules for language and links.
const OTHERS: [&str; 3] = ["AGENTS.md", "CONTRIBUTING.md", "README.md"];

struct File {
    path: String,
    text: String,
}

fn files() -> Vec<File> {
    fn find(folder: &str, found: &mut Vec<File>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path().to_str().unwrap().to_owned();
            if Path::new(&path).is_dir() {
                find(&path, found);
            } else if path.ends_with(".md") {
                found.push(read(&path));
            }
        }
    }
    let mut found: Vec<File> = OTHERS.iter().map(|path| read(path)).collect();
    find("docs", &mut found);
    found
}

fn read(path: &str) -> File {
    File {
        path: path.to_owned(),
        text: fs::read_to_string(path).unwrap(),
    }
}

fn in_folder(folder: &str) -> Vec<File> {
    let start = format!("docs/{folder}/");
    let mut found = files();
    found.retain(|f| f.path.starts_with(&start));
    assert!(!found.is_empty());
    found
}

/// Fails with everything that is wrong, not only with the first thing.
fn check(problems: Vec<String>) {
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
}

#[test]
fn every_page_says_what_it_is() {
    let mut problems = Vec::new();
    for file in files() {
        if OTHERS.contains(&file.path.as_str()) {
            continue;
        }
        let is_decision = file.path.starts_with("docs/decisions/");
        let (fields, body) = docs::split(&file.text);
        let has = |name: &str| fields.iter().any(|(k, v)| *k == name && !v.is_empty());
        let mut needed = vec!["title", "summary"];
        let mut allowed = vec!["title", "summary", "keywords"];
        if is_decision {
            needed.extend(["status", "date"]);
            allowed.extend(["status", "date", "supersedes"]);
        }
        for name in needed {
            if !has(name) {
                problems.push(format!("{}: no {name}", file.path));
            }
        }
        for (name, _) in &fields {
            if !allowed.contains(name) {
                problems.push(format!("{}: unknown field {name}", file.path));
            }
        }
        if body.lines().any(|l| l.starts_with("# ")) && !body.contains("```") {
            problems.push(format!("{}: the title belongs at the top", file.path));
        }
    }
    check(problems);
}

fn headings(text: &str) -> Vec<&str> {
    let lines = text.lines();
    lines.filter_map(|l| l.strip_prefix("## ")).collect()
}

#[test]
fn decisions_are_numbered_and_complete() {
    let mut problems = Vec::new();
    let mut files = in_folder("decisions");
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut replaced = BTreeSet::new();
    let mut marked = BTreeSet::new();
    for (place, file) in files.iter().enumerate() {
        let number = format!("{:04}", place + 1);
        if !file.path.starts_with(&format!("docs/decisions/{number}-")) {
            problems.push(format!("{}: expected number {number}", file.path));
        }
        let parts = headings(&file.text);
        for part in ["Context", "Decision", "Alternatives", "Consequences"] {
            if !parts.contains(&part) {
                problems.push(format!("{}: no {part}", file.path));
            }
        }
        for (name, value) in docs::split(&file.text).0 {
            match (name, value) {
                ("status", "proposed" | "accepted") => {}
                ("status", "superseded") => drop(marked.insert(number.clone())),
                ("status", other) => problems.push(format!("{}: status {other}", file.path)),
                ("supersedes", old) => drop(replaced.insert(old.to_owned())),
                ("date", day) if day.parse::<jiff::civil::Date>().is_err() => {
                    problems.push(format!("{}: date {day}", file.path));
                }
                _ => {}
            }
        }
    }
    check(problems);
    assert_eq!(
        replaced, marked,
        "replaced decisions need the status superseded"
    );
}

#[test]
fn changes_have_a_day_and_a_reason() {
    let mut problems = Vec::new();
    for file in in_folder("changelog") {
        let name = file.path.rsplit('/').next().unwrap();
        let day = name.get(..10).map(str::parse::<jiff::civil::Date>);
        if !matches!(day, Some(Ok(_))) {
            problems.push(format!("{}: the name has no date", file.path));
        }
        let parts = headings(&file.text);
        if !parts.contains(&"What changed") || !parts.contains(&"Why") {
            problems.push(format!("{}: needs What changed and Why", file.path));
        }
    }
    check(problems);
}

#[test]
fn links_lead_somewhere() {
    let mut problems = Vec::new();
    for file in files() {
        let (_, body) = docs::split(&file.text);
        for event in Parser::new_ext(body, Options::ENABLE_TABLES) {
            let Event::Start(Tag::Link { dest_url, .. }) = event else {
                continue;
            };
            if dest_url.starts_with("https://") {
                continue;
            }
            let (path, anchor) = dest_url.split_once('#').unwrap_or((&dest_url, ""));
            let folder = Path::new(&file.path).parent().unwrap();
            let target = if path.is_empty() {
                Path::new(&file.path).to_owned()
            } else {
                folder.join(path)
            };
            let Ok(target) = target.canonicalize() else {
                problems.push(format!("{}: {dest_url} leads nowhere", file.path));
                continue;
            };
            let root = Path::new("docs").canonicalize().unwrap();
            let Ok(page) = target.strip_prefix(root) else {
                continue;
            };
            let page = page.with_extension("");
            let page = match page.to_str().unwrap() {
                "README" => "overview",
                page => page,
            };
            if target.is_dir() {
                if Kind::from_folder(page).is_none() {
                    problems.push(format!("{}: {dest_url} is no list", file.path));
                }
                continue;
            }
            let doc = docs::find(page).unwrap_or_else(|| panic!("{page} is not in the app"));
            if !anchor.is_empty() && !doc.headings().any(|(id, _)| id == anchor) {
                problems.push(format!("{}: {dest_url} has no such heading", file.path));
            }
        }
    }
    check(problems);
}

/// A piece of text that is read as one: a paragraph, a list item or a cell.
struct Block {
    text: String,
    is_step: bool,
}

fn blocks(body: &str) -> Vec<Block> {
    let mut found = Vec::new();
    let mut lists = Vec::new();
    let mut text = String::new();
    let mut in_code = false;
    for event in Parser::new_ext(body, Options::ENABLE_TABLES) {
        let is_step = lists.last() == Some(&true);
        let mut end = |text: &mut String| {
            if !text.trim().is_empty() {
                let text = std::mem::take(text);
                found.push(Block { text, is_step });
            }
        };
        match event {
            Event::Start(Tag::List(first)) => {
                end(&mut text);
                lists.push(first.is_some());
            }
            Event::End(TagEnd::List(_)) => drop(lists.pop()),
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::End(
                TagEnd::Paragraph | TagEnd::Item | TagEnd::TableCell | TagEnd::Heading(_),
            ) => end(&mut text),
            Event::Text(words) if !in_code => text += &words,
            // Whatever is in it, it counts as one word.
            Event::Code(_) => text += "Code",
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            _ => {}
        }
    }
    found
}

fn sentences(text: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    for word in text.split_whitespace() {
        let last = found.last_mut().unwrap();
        last.push_str(word);
        last.push(' ');
        if word
            .trim_end_matches(['”', ')', '"'])
            .ends_with(['.', '?', '!', ':'])
        {
            found.push(String::new());
        }
    }
    found.retain(|s| !s.is_empty());
    found
}

/// What the rules replace. The page with the rules has to name them.
const REPLACED: [&str; 11] = [
    "utilize",
    "in order to",
    "ensure",
    "via",
    "please",
    "should",
    "e.g.",
    "i.e.",
    "etc.",
    "simply",
    "leverage",
];
const RULES: &str = "docs/development/write-documentation.md";

#[test]
fn the_language_is_simple() {
    let mut problems = Vec::new();
    for file in files() {
        let (fields, body) = docs::split(&file.text);
        let mut all = blocks(body);
        let summary = fields.iter().find(|(name, _)| *name == "summary");
        all.extend(summary.map(|(_, text)| Block {
            text: (*text).to_owned(),
            is_step: false,
        }));
        for block in all {
            let sentences = sentences(&block.text);
            let mut problem = |what: &str, text: &str| {
                problems.push(format!("{}: {what}: {}", file.path, text.trim()));
            };
            if sentences.len() > 6 {
                problem("more than 6 sentences", &block.text);
            }
            for sentence in sentences {
                let most = if block.is_step { 20 } else { 25 };
                let words: Vec<String> = sentence
                    .split_whitespace()
                    .map(|w| w.replace('’', "'").to_lowercase())
                    .filter(|w| w.contains(char::is_alphanumeric))
                    .collect();
                if words.len() > most {
                    problem(&format!("{} words", words.len()), &sentence);
                }
                if file.path == RULES {
                    continue;
                }
                if sentence.contains(';') {
                    problem("a semicolon", &sentence);
                }
                let bare = |w: &str| {
                    let ends = |c: char| !c.is_alphanumeric();
                    w.trim_matches(ends).to_owned()
                };
                let is_short = |w: &String| {
                    let w = bare(w);
                    ["n't", "'re", "'ll", "'ve", "'m"]
                        .iter()
                        .any(|e| w.ends_with(e))
                        || ["it's", "that's", "there's", "let's", "what's"].contains(&w.as_str())
                };
                // The app's own words can have them.
                if words.iter().any(is_short) && !sentence.contains("Remind me before") {
                    problem("a contraction", &sentence);
                }
                for pair in words.windows(2) {
                    let next = bare(&pair[1]);
                    if ["has", "have", "had"].contains(&bare(&pair[0]).as_str())
                        && (next == "been" || next.ends_with("ed"))
                    {
                        problem("a perfect tense", &sentence);
                    }
                }
                let line = format!(" {} ", words.join(" ").replace([',', '(', ')'], " "));
                for old in REPLACED {
                    if line.contains(&format!(" {old} ")) {
                        problem(&format!("“{old}”"), &sentence);
                    }
                }
            }
        }
    }
    check(problems);
}

#[test]
fn a_search_finds_what_people_ask_for() {
    for (query, path) in [
        ("backup", "features/backups"),
        ("how do I restore a backup", "guides/back-up-and-restore"),
        ("subscriptions", "features/recurring-payments"),
        ("left to spend", "features/two-piles"),
        ("csv", "features/file-import"),
        ("forgot password", "guides/reset-a-password"),
        ("simplefin token", "guides/connect-a-bank"),
        ("nginx", "guides/install-and-update"),
        ("net worth", "features/accounts-and-net-worth"),
        ("webhook", "features/alerts"),
        ("inviting", "features/household-and-logins"),
    ] {
        let hits = docs::search(query);
        let top: Vec<&str> = hits.iter().take(3).map(|h| h.doc.path.as_str()).collect();
        assert!(top.contains(&path), "{query}: {top:?}");
    }
    let hits = docs::search("nginx");
    assert_eq!(hits[0].section.unwrap().0, "nginx");
    assert!(docs::search("").is_empty());
    assert!(docs::search("xyzzy").is_empty());
    assert!(docs::search("… ü 💸 <b>").len() < docs::all().len());
}

#[tokio::test]
async fn every_page_opens_in_the_app() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let page = jon.get("/docs").await;
    assert_eq!(page.status, StatusCode::OK);
    for kind in [Kind::Feature, Kind::Guide, Kind::Development] {
        for doc in docs::list(kind) {
            let link = format!("href=\"/docs/{}\"", doc.path);
            assert!(page.body.contains(&link), "{link}");
        }
    }
    for doc in docs::all() {
        let page = jon.get(&format!("/docs/{}", doc.path)).await;
        assert_eq!(page.status, StatusCode::OK, "{}", doc.path);
        assert!(!page.body.contains("style="), "{}", doc.path);
    }
    for kind in Kind::LISTED {
        let page = jon.get(&format!("/docs/{}", kind.folder())).await;
        assert_eq!(page.status, StatusCode::OK, "{kind:?}");
    }
    let page = jon.get("/docs/features/nothing").await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_search_marks_the_words_and_shows_no_html() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let page = jon.get("/docs?q=webhook").await;
    assert!(page.body.contains("<mark>webhook</mark>"));
    let page = jon.get("/docs?q=%3Cxyzzy%3E").await;
    assert!(page.body.contains("Nothing matches"));
    assert!(!page.body.contains("<xyzzy>"));
}
