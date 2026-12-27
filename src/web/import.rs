use std::collections::HashMap;

use anyhow::Context;
use askama::Template;
use axum::{
    Extension, Form,
    extract::{Multipart, Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use jiff::civil::Date;
use sqlx::SqliteConnection;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell},
    render, render_with_problems,
};
use crate::{
    accounts::{self, Kind, Listed, NewAccount},
    files::{
        self, Contents, Reading, Upload,
        csv::{Choices, Table, Use},
    },
    import::{self, Incoming, Statement},
    money::Currency,
    ui,
};

const SAMPLE_ROWS: usize = 5;

#[derive(Template)]
#[template(path = "import.html")]
struct ChoosePage {
    shell: Shell,
    problem: Option<&'static str>,
}

pub async fn choose(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    render(ChoosePage {
        shell: Shell::load(&app, &headers, csrf).await?,
        problem: None,
    })
}

pub async fn upload(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result {
    let mut problem = "Choose a file first.";
    while let Some(field) = form.next_field().await? {
        if field.name() != Some("file") {
            continue;
        }
        let name = field.file_name().unwrap_or_default().to_owned();
        let content = field.bytes().await?;
        if name.is_empty() {
            continue;
        }
        // Some browsers send the whole path.
        let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
        let name: String = name.chars().take(100).collect();
        match files::open(&content) {
            Ok(_) => {
                let id = files::keep(&app.db, &name, &content).await?;
                return Ok(Redirect::to(&format!("/import/{id}")).into_response());
            }
            Err(text) => problem = text,
        }
    }
    render_with_problems(ChoosePage {
        shell: Shell::load(&app, &headers, csrf).await?,
        problem: Some(problem),
    })
}

/// Where the transactions of one account in the file go.
enum Target {
    Unset,
    Nowhere,
    New { name: String, kind: Kind },
    Existing(i64),
}

impl Target {
    /// The value of the choice in the form.
    fn value(&self) -> String {
        match self {
            Self::Unset => String::new(),
            Self::Nowhere => "nowhere".into(),
            Self::New { .. } => "new".into(),
            Self::Existing(id) => id.to_string(),
        }
    }
}

/// One account in the file. A CSV file always has one, and an OFX file can have several.
struct Part {
    title: String,
    detail: String,
    currency: Currency,
    institution: Option<String>,
    statement: Statement,
    target: Target,
    /// The accounts it could go to.
    choices: Vec<(i64, String)>,
    name_problem: Option<&'static str>,
}

impl Part {
    fn is_new(&self) -> bool {
        matches!(self.target, Target::New { .. })
    }

    fn name(&self) -> &str {
        match &self.target {
            Target::New { name, .. } => name,
            _ => "",
        }
    }

    fn is_kind(&self, other: &Kind) -> bool {
        matches!(&self.target, Target::New { kind, .. } if kind == other)
    }

    /// "Balance $6,480.22 on December 26"
    fn balance(&self) -> Option<String> {
        let (day, amount) = self.statement.balance?;
        Some(format!("Balance {amount} on {}", day.strftime("%B %-d")))
    }

    fn sample(&self) -> &[Incoming] {
        let all = &self.statement.transactions;
        &all[..all.len().min(SAMPLE_ROWS)]
    }
}

struct Columns {
    table: Table,
    choices: Choices,
    ambiguous_dates: bool,
}

impl Columns {
    fn sample(&self) -> &[files::csv::Row] {
        &self.table.rows[..self.table.rows.len().min(SAMPLE_ROWS)]
    }

    fn is(&self, column: &usize, other: Use) -> bool {
        self.choices.columns.get(*column) == Some(&other)
    }

    fn asks_sign(&self) -> bool {
        self.choices.columns.contains(&Use::Amount)
            && !self.choices.columns.contains(&Use::Direction)
    }
}

#[derive(Template)]
#[template(path = "import_review.html")]
struct ReviewPage {
    shell: Shell,
    file: Upload,
    columns: Option<Columns>,
    parts: Vec<Part>,
    unread: Vec<(u64, &'static str)>,
    added: usize,
    skipped: usize,
    problem: Option<&'static str>,
}

type Answers = HashMap<String, String>;

/// Reads the file with someone's answers, or with good guesses where there are none.
async fn prepare(app: &App, shell: Shell, file: Upload, answers: &Answers) -> Result<ReviewPage> {
    let contents = files::open(&file.content)
        .map_err(anyhow::Error::msg)
        .context("a kept file can't be read")?;
    let accounts = accounts::list(&app.db).await?;
    let mut page = ReviewPage {
        shell,
        file,
        columns: None,
        parts: Vec::new(),
        unread: Vec::new(),
        added: 0,
        skipped: 0,
        problem: None,
    };
    match contents {
        Contents::Csv(table) => {
            let choices = choices(&table, answers);
            page.problem = choices.problem();
            let reading = match page.problem {
                Some(_) => Reading::default(),
                None => table.read(&choices),
            };
            let detail = describe(&reading.transactions, table.rows.len(), "row");
            let balance = match page.problem {
                Some(_) => None,
                None => table.balance(&choices),
            };
            page.unread = reading.unread;
            let mut part = Part {
                title: page.file.file_name.clone(),
                detail,
                currency: Currency::USD,
                institution: None,
                statement: Statement {
                    source: files::CSV,
                    transactions: reading.transactions,
                    balance,
                    complete_since: None,
                },
                target: Target::Unset,
                choices: Vec::new(),
                name_problem: None,
            };
            aim(app, &mut part, 0, &accounts, answers, "", Kind::Checking).await?;
            page.parts.push(part);
            page.columns = Some(Columns {
                ambiguous_dates: table.dates_are_ambiguous(&choices),
                table,
                choices,
            });
        }
        Contents::Ofx(found) => {
            for (i, account) in found.into_iter().enumerate() {
                let transactions = account.reading.transactions;
                page.unread.extend(account.reading.unread);
                let mut title = account.institution.clone().unwrap_or_default();
                if title.is_empty() {
                    title = account.kind.label().into();
                }
                if let Some(ending) = &account.ending {
                    title += &format!(", ending in {ending}");
                }
                let mut part = Part {
                    detail: describe(&transactions, transactions.len(), "transaction"),
                    title,
                    currency: account.currency,
                    institution: account.institution,
                    statement: Statement {
                        source: files::OFX,
                        transactions,
                        balance: account.balance,
                        complete_since: None,
                    },
                    target: Target::Unset,
                    choices: Vec::new(),
                    name_problem: None,
                };
                let name = account.kind.label();
                aim(app, &mut part, i, &accounts, answers, name, account.kind).await?;
                page.parts.push(part);
            }
        }
    }
    // Trying it for real and undoing it gives counts that can't be wrong.
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    (page.added, page.skipped) = save(&mut tx, &page.parts).await?;
    tx.rollback().await?;
    Ok(page)
}

fn choices(table: &Table, answers: &Answers) -> Choices {
    let columns: Option<Vec<Use>> = (0..table.header.len())
        .map(|i| Use::from_name(answers.get(&format!("column{i}"))?))
        .collect();
    let mut choices = match columns {
        Some(columns) => table.settle(columns),
        None => table.guess(),
    };
    if let Some(order) = answers.get("dates") {
        choices.day_first = order == "day";
    }
    if let Some(sign) = answers.get("out") {
        choices.out_is_positive = sign == "positive";
    }
    choices
}

/// Settles which account a part of the file goes to.
async fn aim(
    app: &App,
    part: &mut Part,
    index: usize,
    accounts: &[Listed],
    answers: &Answers,
    name: &str,
    kind: Kind,
) -> Result<()> {
    let answer = |field: &str| answers.get(&format!("{field}{index}")).map(String::as_str);
    let same_currency = accounts.iter().filter(|a| a.currency == part.currency);
    part.choices = same_currency.map(|a| (a.id, a.name.clone())).collect();
    let known = |id: i64| part.choices.iter().any(|(k, _)| *k == id);
    let new = || Target::New {
        name: answer("name").unwrap_or(name).trim().to_owned(),
        kind: answer("kind").and_then(Kind::from_name).unwrap_or(kind),
    };
    part.target = match answer("account") {
        Some("new") => new(),
        Some("nowhere") => Target::Nowhere,
        Some(id) => match id.parse() {
            Ok(id) if known(id) => Target::Existing(id),
            _ => Target::Unset,
        },
        None => match files::likely_account(&app.db, &part.statement.transactions).await? {
            Some(id) if known(id) => Target::Existing(id),
            _ if part.choices.is_empty() => new(),
            // Adding to the wrong account is hard to undo, so this isn't guessed.
            _ => Target::Unset,
        },
    };
    Ok(())
}

/// "1,204 rows, January 3 to December 24"
fn describe(transactions: &[Incoming], count: usize, what: &str) -> String {
    let count = ui::counted(count, what);
    let days = transactions.iter().map(|t| t.day);
    let (Some(first), Some(last)) = (days.clone().min(), days.max()) else {
        return count;
    };
    let this_year = jiff::ZonedDateTime::now().year();
    let short = first.year() == this_year && last.year() == this_year;
    let show = |day: Date| {
        let format = if short { "%B %-d" } else { "%B %-d, %Y" };
        day.strftime(format).to_string()
    };
    if first == last {
        format!("{count}, {}", show(first))
    } else {
        format!("{count}, {} to {}", show(first), show(last))
    }
}

/// Returns how many transactions were added, and how many were here already.
async fn save(db: &mut SqliteConnection, parts: &[Part]) -> Result<(usize, usize)> {
    let (mut added, mut skipped) = (0, 0);
    for part in parts {
        let id = match &part.target {
            Target::Nowhere => continue,
            Target::Existing(id) => *id,
            // Unset only gets this far in a preview, where every transaction counts as new.
            Target::Unset | Target::New { .. } => {
                let (name, kind) = match &part.target {
                    Target::New { name, kind } => (name.as_str(), *kind),
                    _ => ("", Kind::Other),
                };
                let new = NewAccount {
                    name,
                    institution: part.institution.as_deref(),
                    kind,
                    currency: part.currency,
                    provider: None,
                };
                accounts::add(db, &new).await?
            }
        };
        let summary = import::import_in(db, id, &part.statement).await?;
        added += summary.added;
        skipped += summary.unchanged;
    }
    Ok((added, skipped))
}

pub async fn review(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    let Some(file) = files::find(&app.db, id).await? else {
        return Ok(pages::gone_file());
    };
    let shell = Shell::load(&app, &headers, csrf).await?;
    render(prepare(&app, shell, file, &Answers::new()).await?)
}

/// Imports the file, or shows it again if `go` is missing, which is how changed answers
/// are checked.
pub async fn submit(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(answers): Form<Answers>,
) -> Result {
    let Some(file) = files::find(&app.db, id).await? else {
        return Ok(pages::gone_file());
    };
    let shell = Shell::load(&app, &headers, csrf).await?;
    let mut page = prepare(&app, shell, file, &answers).await?;
    if !answers.contains_key("go") {
        return render(page);
    }
    for part in &mut page.parts {
        match &part.target {
            Target::Unset => {
                page.problem = page.problem.or(Some("Choose which account to add to."))
            }
            Target::New { name, .. } if name.is_empty() => {
                part.name_problem = Some("Give the account a name.");
            }
            Target::New { name, .. } if name.chars().count() > 60 => {
                part.name_problem = Some("Use 60 characters or fewer.");
            }
            _ => {}
        }
    }
    if page.problem.is_some() || page.parts.iter().any(|p| p.name_problem.is_some()) {
        return render_with_problems(page);
    }
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    if !files::discard(&mut tx, id).await? {
        return Ok(Redirect::to("/").into_response());
    }
    let (added, skipped) = save(&mut tx, &page.parts).await?;
    tx.commit().await?;
    Ok(Redirect::to(&format!("/overview?added={added}&skipped={skipped}")).into_response())
}

pub async fn cancel(State(app): AppState, Path(id): Path<i64>) -> Result {
    files::discard(&mut *app.db.acquire().await?, id).await?;
    Ok(Redirect::to("/import").into_response())
}
