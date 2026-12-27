//! The documentation, and the search in it.

use askama::Template;
use axum::{
    Extension,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use serde::Deserialize;

use super::{
    AppState, Csrf, Result, Token,
    pages::{self, Shell},
    render,
};
use crate::docs::{self, Doc, Hit, Kind};

/// How many changes the first page lists.
const LATEST: usize = 5;
/// How many results a search shows.
const MOST: usize = 20;
/// Longer than anything worth looking for.
const LONGEST: usize = 100;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    q: String,
}

#[derive(Template)]
#[template(path = "docs.html")]
struct Page {
    shell: Shell,
    q: String,
    hits: Vec<Hit>,
    overview: Option<&'static Doc>,
    features: Vec<&'static Doc>,
    guides: Vec<&'static Doc>,
    changes: Vec<&'static Doc>,
    development: Vec<&'static Doc>,
    decisions: usize,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let q: String = asked.q.trim().chars().take(LONGEST).collect();
    let mut hits = docs::search(&q);
    hits.truncate(MOST);
    let mut changes = docs::list(Kind::Change);
    changes.truncate(LATEST);
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        q,
        hits,
        overview: docs::find("overview"),
        features: docs::list(Kind::Feature),
        guides: docs::list(Kind::Guide),
        changes,
        development: docs::list(Kind::Development),
        decisions: docs::list(Kind::Decision).len(),
    })
}

#[derive(Template)]
#[template(path = "docs_list.html")]
struct ListPage {
    shell: Shell,
    kind: Kind,
    docs: Vec<&'static Doc>,
}

#[derive(Template)]
#[template(path = "doc.html")]
struct DocPage {
    shell: Shell,
    doc: &'static Doc,
    headings: Vec<(&'static str, &'static str)>,
    /// The decision that this one replaced, and the one that replaced this.
    older: Option<&'static Doc>,
    newer: Option<&'static Doc>,
}

/// One page, or everything in one folder.
pub async fn one(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(path): Path<String>,
) -> Result {
    let path = path.trim_end_matches('/');
    if let Some(kind) = Kind::from_folder(path) {
        return render(ListPage {
            shell: Shell::load(&app, &headers, csrf).await?,
            kind,
            docs: docs::list(kind),
        });
    }
    let Some(doc) = docs::find(path) else {
        return Ok(pages::not_found().await);
    };
    let older = doc.supersedes.as_deref().and_then(|number| {
        let mut all = docs::list(Kind::Decision).into_iter();
        all.find(|d| d.number() == Some(number))
    });
    render(DocPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        doc,
        headings: doc.headings().collect(),
        older,
        newer: doc.superseded_by.as_deref().and_then(docs::find),
    })
}
