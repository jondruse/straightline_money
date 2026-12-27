//! The documentation in `docs`, built into the binary: its pages as HTML, and a search.
//!
//! The files are the only source. Nothing here is saved, and a page can't do more than text can:
//! HTML in a file is shown as text, not used.

use std::{fmt::Write, ops::Range, sync::LazyLock};

use jiff::civil::Date;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd, html};

/// Every file in `docs`, by its path without `.md`.
static FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/docs.rs"));

static DOCS: LazyLock<Vec<Doc>> = LazyLock::new(|| {
    let mut docs: Vec<Doc> = FILES.iter().map(|(p, text)| Doc::read(p, text)).collect();
    let replaced: Vec<(String, String)> = docs
        .iter()
        .filter_map(|d| Some((d.supersedes.clone()?, d.path.clone())))
        .collect();
    for (old, new) in replaced {
        let mut all = docs.iter_mut();
        if let Some(doc) = all.find(|d| d.kind == Kind::Decision && d.number() == Some(&old)) {
            doc.superseded_by = Some(new);
        }
    }
    docs
});

/// Where the source is, for links to files that aren't documentation.
const SOURCE: &str = "https://github.com/jondruse/straightline_money/blob/main/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Overview,
    Feature,
    Guide,
    Development,
    Change,
    Decision,
}

impl Kind {
    /// The ones with a list of their own, in the order that people see them.
    pub const LISTED: [Self; 5] = [
        Self::Feature,
        Self::Guide,
        Self::Change,
        Self::Development,
        Self::Decision,
    ];

    /// The name of its folder.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Overview => "",
            Self::Feature => "features",
            Self::Guide => "guides",
            Self::Development => "development",
            Self::Change => "changelog",
            Self::Decision => "decisions",
        }
    }

    pub fn from_folder(name: &str) -> Option<Self> {
        Self::LISTED.into_iter().find(|k| k.folder() == name)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Feature => "How it works",
            Self::Guide => "Guides",
            Self::Development => "Development",
            Self::Change => "Changelog",
            Self::Decision => "Decisions",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Overview => "",
            Self::Feature => "What each part of Straightline does now.",
            Self::Guide => "Steps for common tasks.",
            Self::Development => "For people and agents who change Straightline.",
            Self::Change => "What changed, and why. The newest is first.",
            Self::Decision => "Important choices, and the reasons for them.",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Overview | Self::Feature => "book",
            Self::Guide => "check",
            Self::Development => "code",
            Self::Change => "history",
            Self::Decision => "file",
        }
    }
}

/// A part of a page, from one heading to the next.
#[derive(Debug, Default)]
struct Section {
    /// Empty for what comes before the first heading.
    id: String,
    heading: String,
    text: String,
}

#[derive(Debug)]
pub struct Doc {
    /// Such as `features/two-piles`. It's also the page's address, after `/docs/`.
    pub path: String,
    pub kind: Kind,
    pub title: String,
    pub summary: String,
    /// Other words that people look for.
    keywords: String,
    /// For a decision: `proposed`, `accepted` or `superseded`.
    pub status: Option<String>,
    /// For a decision or a change.
    pub date: Option<Date>,
    /// The number of the decision that this one replaces.
    pub supersedes: Option<String>,
    /// The path of the decision that replaced this one.
    pub superseded_by: Option<String>,
    pub html: String,
    sections: Vec<Section>,
}

/// The lines between the two `---` at the top of a file, and the rest of it.
pub fn split(text: &str) -> (Vec<(&str, &str)>, &str) {
    let parts = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"));
    let Some((head, body)) = parts else {
        return (Vec::new(), text);
    };
    let fields = head.lines().filter_map(|line| line.split_once(':'));
    (fields.map(|(k, v)| (k.trim(), v.trim())).collect(), body)
}

impl Doc {
    fn read(path: &str, text: &str) -> Self {
        let (fields, body) = split(text);
        let field = |name: &str| {
            let mut all = fields.iter();
            let found = all.find(|(k, v)| *k == name && !v.is_empty());
            found.map(|(_, v)| (*v).to_owned())
        };
        let folder = path.split_once('/').map_or("", |(folder, _)| folder);
        let kind = Kind::from_folder(folder).unwrap_or(Kind::Overview);
        let name = path.rsplit('/').next().unwrap_or(path);
        // A change has its date in its name.
        let date = field("date").or_else(|| {
            let day = name.get(..10)?;
            (kind == Kind::Change).then(|| day.to_owned())
        });
        let (html, sections) = render(folder, body);
        Self {
            path: address(path),
            kind,
            title: field("title").unwrap_or_else(|| name.to_owned()),
            summary: field("summary").unwrap_or_default(),
            keywords: field("keywords").unwrap_or_default(),
            status: field("status"),
            date: date.and_then(|d| d.parse().ok()),
            supersedes: field("supersedes"),
            superseded_by: None,
            html,
            sections,
        }
    }

    /// The number of a decision, such as `0007`.
    pub fn number(&self) -> Option<&str> {
        let name = self.path.strip_prefix("decisions/")?;
        name.split_once('-').map(|(number, _)| number)
    }

    /// The headings on the page: the ID and the words of each.
    pub fn headings(&self) -> impl Iterator<Item = (&str, &str)> {
        let named = self.sections.iter().filter(|s| !s.id.is_empty());
        named.map(|s| (s.id.as_str(), s.heading.as_str()))
    }
}

pub fn all() -> &'static [Doc] {
    &DOCS
}

pub fn find(path: &str) -> Option<&'static Doc> {
    all().iter().find(|d| d.path == path)
}

/// Every page of a kind: the newest first if they have dates, and by title if not.
pub fn list(kind: Kind) -> Vec<&'static Doc> {
    let mut docs: Vec<&Doc> = all().iter().filter(|d| d.kind == kind).collect();
    match kind {
        Kind::Change => docs.sort_by(|a, b| b.path.cmp(&a.path)),
        Kind::Decision => docs.sort_by(|a, b| a.path.cmp(&b.path)),
        _ => docs.sort_by_key(|d| d.title.to_lowercase()),
    }
    docs
}

/// The address of a file, after `/docs/`.
fn address(path: &str) -> String {
    if path == "README" { "overview" } else { path }.to_owned()
}

fn is_elsewhere(to: &str) -> bool {
    to.starts_with("https://") || to.starts_with("http://")
}

/// Where a link in a file leads in the app. Links between files work on GitHub as they are.
fn link(folder: &str, to: &str) -> String {
    if to.starts_with('#') || is_elsewhere(to) {
        return to.to_owned();
    }
    let (path, anchor) = match to.split_once('#') {
        Some((path, anchor)) => (path, format!("#{anchor}")),
        None => (to, String::new()),
    };
    let mut parts: Vec<&str> = vec!["docs"];
    parts.extend((!folder.is_empty()).then_some(folder));
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    let full = parts.join("/");
    match full.strip_prefix("docs") {
        Some(rest) => {
            let page = rest.trim_start_matches('/');
            let page = page.strip_suffix(".md").unwrap_or(page);
            let page = address(page);
            let slash = if page.is_empty() { "" } else { "/" };
            format!("/docs{slash}{page}{anchor}")
        }
        None => format!("{SOURCE}{full}{anchor}"),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The ID that GitHub gives a heading, so that the same link works in both places.
fn slug(heading: &str) -> String {
    let kept = heading
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect::<String>();
    kept.replace(' ', "-")
}

fn render(folder: &str, body: &str) -> (String, Vec<Section>) {
    let mut events: Vec<Event> = Vec::new();
    let mut sections = vec![Section::default()];
    // The place of the heading that is open, and its words so far.
    let mut heading: Option<(usize, String)> = None;
    for event in Parser::new_ext(body, Options::ENABLE_TABLES) {
        if let Event::Text(words) | Event::Code(words) = &event {
            match &mut heading {
                Some((_, text)) => text.push_str(words),
                None => sections.last_mut().unwrap().text.push_str(words),
            }
        }
        let event = match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some((events.len(), String::new()));
                Event::Start(Tag::Heading {
                    // The title is the only heading of the first level.
                    level: level.max(HeadingLevel::H2),
                    id: None,
                    classes: Vec::new(),
                    attrs: Vec::new(),
                })
            }
            Event::End(TagEnd::Heading(level)) => {
                if let Some((place, words)) = heading.take() {
                    let id = slug(&words);
                    if let Event::Start(Tag::Heading { id: empty, .. }) = &mut events[place] {
                        *empty = Some(id.clone().into());
                    }
                    sections.push(Section {
                        id,
                        heading: words,
                        text: String::new(),
                    });
                }
                Event::End(TagEnd::Heading(level.max(HeadingLevel::H2)))
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let to = link(folder, &dest_url);
                let mut open = format!("<a href=\"{}\"", escape(&to));
                if is_elsewhere(&to) {
                    open += " target=\"_blank\" rel=\"noopener noreferrer\"";
                }
                Event::Html((open + ">").into())
            }
            Event::End(TagEnd::Link) => Event::Html("</a>".into()),
            // Without the alignment, which needs inline styles, and the policy blocks those.
            Event::Start(Tag::Table(columns)) => {
                events.push(Event::Html("<div class=\"scroll\">".into()));
                Event::Start(Tag::Table(vec![
                    pulldown_cmark::Alignment::None;
                    columns.len()
                ]))
            }
            Event::End(TagEnd::Table) => {
                events.push(Event::End(TagEnd::Table));
                Event::Html("</div>".into())
            }
            Event::Start(Tag::CodeBlock(_)) => {
                Event::Start(Tag::CodeBlock(CodeBlockKind::Indented))
            }
            Event::Html(text) | Event::InlineHtml(text) => Event::Text(text),
            other => other,
        };
        let is_break = match &event {
            Event::End(end) => !matches!(end, TagEnd::Emphasis | TagEnd::Strong),
            Event::SoftBreak | Event::HardBreak => true,
            _ => false,
        };
        if is_break {
            match &mut heading {
                Some((_, text)) => text.push(' '),
                None => sections.last_mut().unwrap().text.push(' '),
            }
        }
        events.push(event);
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    for section in &mut sections {
        let words: Vec<&str> = section.text.split_whitespace().collect();
        section.text = words.join(" ");
    }
    (out, sections)
}

/// A page that matches a search.
pub struct Hit {
    pub doc: &'static Doc,
    /// The part of the page that matches best: its ID and its heading.
    pub section: Option<(&'static str, &'static str)>,
    /// What it says there, in pieces. The ones with `true` are what was looked for.
    pub words: Vec<(bool, String)>,
    score: usize,
}

impl Hit {
    pub fn address(&self) -> String {
        let mut to = format!("/docs/{}", self.doc.path);
        if let Some((id, _)) = self.section {
            let _ = write!(to, "#{id}");
        }
        to
    }
}

/// Words that say nothing about what someone looks for.
const SMALL: [&str; 34] = [
    "a", "an", "and", "are", "can", "do", "does", "for", "from", "get", "how", "i", "if", "in",
    "is", "it", "my", "of", "on", "or", "our", "the", "there", "this", "to", "was", "we", "what",
    "when", "where", "why", "with", "you", "your",
];
const MOST_WORDS: usize = 12;

/// The words of a text, with their places in it.
fn words(text: &str) -> impl Iterator<Item = (Range<usize>, String)> {
    let mut rest = 0;
    std::iter::from_fn(move || {
        let start = rest + text[rest..].find(char::is_alphanumeric)?;
        let long = text[start..].find(|c: char| !c.is_alphanumeric());
        rest = long.map_or(text.len(), |long| start + long);
        Some((start..rest, text[start..rest].to_lowercase()))
    })
}

/// The part of a word that stays the same in "restore", "restored" and "restoring".
fn stem(word: &str) -> &str {
    let endings = ["ing", "ies", "ed", "es", "s", "e", "y"];
    let mut found = endings.iter().filter_map(|e| word.strip_suffix(e));
    found
        .find(|s| s.chars().count() >= 4 && !s.ends_with('s'))
        .unwrap_or(word)
}

struct Wanted {
    word: String,
    stem: String,
}

impl Wanted {
    /// 2 for the word itself, 1 for one that starts the same way, and 0 for anything else.
    fn matches(&self, word: &str) -> usize {
        if word == self.word {
            2
        } else {
            usize::from(self.stem.chars().count() > 1 && word.starts_with(&self.stem))
        }
    }

    /// How well a text matches. A word that comes back often counts a few times at most.
    fn score(&self, text: &str) -> usize {
        words(text)
            .map(|(_, w)| self.matches(&w))
            .sum::<usize>()
            .min(6)
    }
}

/// The pages that have the most of these words, the best first.
pub fn search(query: &str) -> Vec<Hit> {
    let asked = || words(query).map(|(_, w)| w);
    let mut wanted: Vec<String> = asked().filter(|w| !SMALL.contains(&w.as_str())).collect();
    if wanted.is_empty() {
        wanted = asked().collect();
    }
    wanted.truncate(MOST_WORDS);
    let wanted: Vec<Wanted> = wanted
        .into_iter()
        .map(|word| Wanted {
            stem: stem(&word).to_owned(),
            word,
        })
        .collect();

    let mut most = 1;
    let mut hits: Vec<(usize, Hit)> = Vec::new();
    for doc in all() {
        let mut score = 0;
        let mut found = 0;
        for one in &wanted {
            let title = one.score(&doc.title) * 12;
            let about = (one.score(&doc.keywords) + one.score(&doc.summary)) * 5;
            let inside = doc.sections.iter();
            let inside = inside
                .map(|s| one.score(&s.heading) * 4 + one.score(&s.text))
                .max();
            let sum = title + about + inside.unwrap_or(0);
            found += usize::from(sum > 0);
            score += sum;
        }
        if found < most {
            continue;
        }
        most = found;
        // Old news is rarely what someone looks for.
        if matches!(doc.kind, Kind::Change | Kind::Decision) {
            score /= 3;
        }
        hits.push((found, best_part(doc, &wanted, score)));
    }
    let mut hits: Vec<Hit> = hits
        .into_iter()
        .filter(|(found, _)| *found == most)
        .map(|(_, hit)| hit)
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.doc.title.cmp(&b.doc.title)));
    hits
}

fn best_part(doc: &'static Doc, wanted: &[Wanted], score: usize) -> Hit {
    let rate = |s: &Section| {
        let each = wanted.iter().map(|w| {
            let sum = w.score(&s.heading) * 4 + w.score(&s.text);
            // Another word counts more than the same one again.
            if sum > 0 { 20 + sum } else { 0 }
        });
        each.sum::<usize>()
    };
    // The first of the best ones.
    let best = doc.sections.iter().rev().max_by_key(|s| rate(s));
    let best = best.filter(|s| rate(s) > 0);
    let text = best.map_or("", |s| s.text.as_str());
    let marks: Vec<Range<usize>> = words(text)
        .filter(|(_, word)| wanted.iter().any(|w| w.matches(word) > 0))
        .map(|(place, _)| place)
        .collect();
    let excerpt = if marks.is_empty() {
        vec![(false, doc.summary.clone())]
    } else {
        excerpt(text, &marks)
    };
    Hit {
        doc,
        section: best
            .filter(|s| !s.id.is_empty())
            .map(|s| (s.id.as_str(), s.heading.as_str())),
        words: excerpt,
        score,
    }
}

/// The text around the first match, cut between words.
fn excerpt(text: &str, marks: &[Range<usize>]) -> Vec<(bool, String)> {
    const BEFORE: usize = 60;
    const LONG: usize = 200;
    let first = marks[0].start;
    let from = if first <= BEFORE {
        0
    } else {
        let near = text[..first].char_indices().rev();
        let mut spaces = near.filter(|(at, c)| *c == ' ' && first - at >= BEFORE);
        spaces.next().map_or(0, |(at, _)| at + 1)
    };
    let mut spaces = text[from..].char_indices().filter(|(_, c)| *c == ' ');
    let to = spaces
        .find(|(at, _)| *at >= LONG)
        .map_or(text.len(), |(at, _)| from + at);
    let mut pieces = Vec::new();
    if from > 0 {
        pieces.push((false, "… ".to_owned()));
    }
    let mut done = from;
    for mark in marks.iter().filter(|m| m.end <= to) {
        pieces.push((false, text[done..mark.start].to_owned()));
        pieces.push((true, text[mark.clone()].to_owned()));
        done = mark.end;
    }
    pieces.push((false, text[done..to].to_owned()));
    if to < text.len() {
        pieces.push((false, " …".to_owned()));
    }
    pieces.retain(|(_, piece)| !piece.is_empty());
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lead_to_pages_in_the_app_or_to_the_source() {
        for (folder, from, to) in [
            ("features", "alerts.md", "/docs/features/alerts"),
            ("features", "../guides/a.md#b", "/docs/guides/a#b"),
            ("features", "../README.md#terms", "/docs/overview#terms"),
            ("", "decisions/", "/docs/decisions"),
            ("features", "#here", "#here"),
            ("features", "https://a.example/b", "https://a.example/b"),
        ] {
            assert_eq!(link(folder, from), to);
        }
        let source = link("development", "../../src/docs.rs");
        assert_eq!(source, format!("{SOURCE}src/docs.rs"));
    }

    #[test]
    fn a_page_has_no_html_of_its_own_and_no_inline_styles() {
        let body = "<script>x()</script>\n\nA <b>word</b>.\n\n| A |\n| ---: |\n| 1 |\n";
        let (html, _) = render("", body);
        assert!(!html.contains("<script") && !html.contains("<b>"), "{html}");
        assert!(!html.contains("style="), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn a_script_address_can_only_be_a_link_to_a_file() {
        for to in ["javascript:x()", "javascript://x"] {
            assert!(link("", to).starts_with("/docs/"));
        }
    }

    #[test]
    fn words_match_in_other_forms() {
        for (asked, there) in [
            ("restoring", "restore"),
            ("backups", "backup"),
            ("category", "categories"),
            ("categories", "category"),
            ("subscr", "subscriptions"),
        ] {
            let one = Wanted {
                word: asked.into(),
                stem: stem(asked).into(),
            };
            assert!(one.matches(there) > 0, "{asked} {there}");
        }
    }

    #[test]
    fn an_excerpt_is_cut_between_words() {
        let text = "é ".repeat(100) + "here it is " + &"ü ".repeat(200);
        let at = text.find("here").unwrap();
        let pieces = excerpt(&text, std::slice::from_ref(&(at..at + 4)));
        assert_eq!(pieces[0].1, "… ");
        assert!(pieces.contains(&(true, "here".into())));
        assert_eq!(pieces.last().unwrap().1, " …");
    }
}
