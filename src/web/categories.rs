use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token, pages::Shell, render, render_with_problems,
    transactions::safe_back,
};
use crate::categories::{self, Category, Rule, Unsorted};

const PAGE: &str = "/categories";
/// More than this at once is a wall of text, and sorting some brings up the next ones.
const UNSORTED_SHOWN: usize = 12;

#[derive(Template)]
#[template(path = "categories.html")]
struct CategoriesPage {
    shell: Shell,
    categories: Vec<Category>,
    rules: Vec<Rule>,
    unsorted: Vec<Unsorted>,
    /// How many more payees there are than fit.
    more: usize,
    rule_text: String,
    rule_problem: Option<&'static str>,
    name: String,
    name_problem: Option<&'static str>,
}

async fn load(app: &App, headers: &HeaderMap, csrf: String) -> Result<CategoriesPage> {
    let mut unsorted = categories::unsorted(&app.db).await?;
    let more = unsorted.len().saturating_sub(UNSORTED_SHOWN);
    unsorted.truncate(UNSORTED_SHOWN);
    Ok(CategoriesPage {
        shell: Shell::load(app, headers, csrf).await?,
        categories: categories::all(&app.db).await?,
        rules: categories::rules(&app.db).await?,
        unsorted,
        more,
        rule_text: String::new(),
        rule_problem: None,
        name: String::new(),
        name_problem: None,
    })
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    render(load(&app, &headers, csrf).await?)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RuleForm {
    text: String,
    category: String,
    back: String,
}

pub async fn add_rule(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<RuleForm>,
) -> Result {
    let text = form.text.trim();
    let mut problem = categories::rule_problem(text);
    if problem.is_none() {
        let added = match form.category.parse() {
            Ok(id) => categories::add_rule(&app.db, text, id).await?,
            Err(_) => false,
        };
        if !added {
            problem = Some("Choose a category.");
        }
    }
    if problem.is_some() {
        let mut page = load(&app, &headers, csrf).await?;
        page.rule_text = text.to_owned();
        page.rule_problem = problem;
        return render_with_problems(page);
    }
    let back = if form.back.is_empty() {
        PAGE
    } else {
        &form.back
    };
    Ok(Redirect::to(safe_back(back)).into_response())
}

pub async fn delete_rule(State(app): AppState, Path(id): Path<i64>) -> Result {
    categories::delete_rule(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CategoryForm {
    name: String,
    kind: String,
}

const TAKEN: &str = "There is a category with that name already.";

pub async fn add(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<CategoryForm>,
) -> Result {
    let name = form.name.trim();
    let mut problem = categories::name_problem(name);
    if problem.is_none() && !categories::add(&app.db, name, form.kind == "income").await? {
        problem = Some(TAKEN);
    }
    finish(&app, &headers, csrf, name, problem).await
}

pub async fn rename(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(form): Form<CategoryForm>,
) -> Result {
    let name = form.name.trim();
    let mut problem = categories::name_problem(name);
    if problem.is_none() && !categories::rename(&app.db, id, name).await? {
        problem = Some(TAKEN);
    }
    finish(&app, &headers, csrf, name, problem).await
}

async fn finish(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    name: &str,
    problem: Option<&'static str>,
) -> Result {
    if problem.is_none() {
        return Ok(Redirect::to(PAGE).into_response());
    }
    let mut page = load(app, headers, csrf).await?;
    page.name = name.to_owned();
    page.name_problem = problem;
    render_with_problems(page)
}

pub async fn delete(State(app): AppState, Path(id): Path<i64>) -> Result {
    categories::delete(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}
