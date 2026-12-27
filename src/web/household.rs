use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Me, Result, Token,
    address::{Address, Reach},
    is_https,
    pages::{self, Shell},
    render, render_with_problems, set_session,
};
use crate::{
    auth::{self, User},
    household::{self as people, Invite, Joined, NewUser},
};

/// The people list and invite forms, shown both in setup and later on the household page.
struct View {
    csrf: String,
    /// The path of the page this is on, which its forms return to.
    base: &'static str,
    in_setup: bool,
    me: User,
    people: Vec<User>,
    invites: Vec<Invite>,
    selected: Option<Selected>,
    show_form: bool,
    name: String,
    name_problem: Option<&'static str>,
}

struct Selected {
    invite: Invite,
    link: String,
    host: String,
    reach: Reach,
}

const PAGE: &str = "/household";
const SETUP_PAGE: &str = "/setup/household";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Shown {
    invite: Option<i64>,
    new: Option<String>,
}

async fn view(
    app: &App,
    headers: &HeaderMap,
    me: User,
    csrf: String,
    in_setup: bool,
    shown: Shown,
) -> Result<View> {
    let people = people::users(&app.db).await?;
    let invites = people::invites(&app.db).await?;
    let asked_for_form = shown.new.is_some();
    let selected = invites
        .iter()
        .find(|i| Some(i.id) == shown.invite)
        .or(invites.last())
        .filter(|_| !asked_for_form)
        .map(|invite| {
            let address = Address::of(&app.config, headers);
            Selected {
                link: format!("{}/join/{}", address.url, invite.code),
                host: address.host,
                reach: address.reach,
                invite: invite.clone(),
            }
        });
    Ok(View {
        csrf,
        base: if in_setup { SETUP_PAGE } else { PAGE },
        in_setup,
        me,
        show_form: asked_for_form || (invites.is_empty() && people.len() == 1),
        people,
        invites,
        selected,
        name: String::new(),
        name_problem: None,
    })
}

#[derive(Template)]
#[template(path = "household.html")]
struct HouseholdPage {
    shell: Shell,
    view: View,
}

#[derive(Template)]
#[template(path = "setup_household.html")]
struct SetupHouseholdPage {
    me: User,
    step: u8,
    view: View,
}

pub async fn page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    render(HouseholdPage {
        shell: Shell::load(&app, &headers, csrf.clone()).await?,
        view: view(&app, &headers, me, csrf, false, shown).await?,
    })
}

pub async fn setup_page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    render(SetupHouseholdPage {
        me: me.clone(),
        step: 3,
        view: view(&app, &headers, me, csrf, true, shown).await?,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct InviteForm {
    name: String,
    in_setup: Option<String>,
}

impl InviteForm {
    fn base(&self) -> &'static str {
        if self.in_setup.is_some() {
            SETUP_PAGE
        } else {
            PAGE
        }
    }
}

pub async fn invite(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<InviteForm>,
) -> Result {
    let name = form.name.trim();
    if let Some(problem) = people::name_problem(name) {
        let shown = Shown {
            invite: None,
            new: Some(String::new()),
        };
        let in_setup = form.in_setup.is_some();
        let mut view = view(&app, &headers, me.clone(), csrf.clone(), in_setup, shown).await?;
        view.name = name.to_owned();
        view.name_problem = Some(problem);
        return if in_setup {
            render_with_problems(SetupHouseholdPage { me, step: 3, view })
        } else {
            let shell = Shell::load(&app, &headers, csrf).await?;
            render_with_problems(HouseholdPage { shell, view })
        };
    }
    let id = people::invite(&app.db, me.id, name).await?;
    Ok(Redirect::to(&format!("{}?invite={id}", form.base())).into_response())
}

pub async fn renew(
    State(app): AppState,
    Path(id): Path<i64>,
    Form(form): Form<InviteForm>,
) -> Result {
    people::renew_invite(&app.db, id).await?;
    Ok(Redirect::to(&format!("{}?invite={id}", form.base())).into_response())
}

pub async fn cancel(
    State(app): AppState,
    Path(id): Path<i64>,
    Form(form): Form<InviteForm>,
) -> Result {
    people::cancel_invite(&app.db, id).await?;
    Ok(Redirect::to(form.base()).into_response())
}

#[derive(Template)]
#[template(path = "household_remove.html")]
struct RemovePage {
    shell: Shell,
    person: User,
    invites: usize,
}

pub async fn remove_page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    let mut people = people::users(&app.db).await?.into_iter();
    let Some(person) = people.find(|p| p.id == id && p.id != me.id) else {
        return Ok(pages::not_found().await);
    };
    render(RemovePage {
        shell: Shell::load(&app, &headers, csrf).await?,
        person,
        invites: people::invites(&app.db).await?.len(),
    })
}

pub async fn remove(State(app): AppState, Extension(me): Me, Path(id): Path<i64>) -> Result {
    if !people::remove(&app.db, id, me.id).await? {
        return Ok(pages::not_found().await);
    }
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Template)]
#[template(path = "join.html")]
struct JoinPage {
    csrf: String,
    invite: Invite,
    /// How many people have joined already.
    joined: usize,
    host: String,
    username: String,
    username_problem: Option<&'static str>,
    password_problem: Option<String>,
}

pub async fn join_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(code): Path<String>,
) -> Result {
    let Some(invite) = people::open_invite(&app.db, &auth::tidy_code(&code)).await? else {
        return Ok(pages::dead_link());
    };
    render(JoinPage {
        csrf,
        joined: people::users(&app.db).await?.len(),
        username: people::suggest_username(&invite.name),
        invite,
        host: Address::of(&app.config, &headers).host,
        username_problem: None,
        password_problem: None,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct JoinForm {
    username: String,
    password: String,
}

pub async fn join(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(code): Path<String>,
    Form(form): Form<JoinForm>,
) -> Result {
    let Some(invite) = people::open_invite(&app.db, &auth::tidy_code(&code)).await? else {
        return Ok(pages::dead_link());
    };
    let username = form.username.trim().to_owned();
    let mut problems = JoinPage {
        csrf,
        joined: people::users(&app.db).await?.len(),
        host: Address::of(&app.config, &headers).host,
        username_problem: people::username_problem(&username),
        password_problem: auth::password_problem(&form.password),
        username: username.clone(),
        invite: invite.clone(),
    };
    if problems.username_problem.is_some() || problems.password_problem.is_some() {
        return render_with_problems(problems);
    }
    let new = NewUser {
        name: invite.name,
        username,
        password_hash: app.passwords.hash(form.password).await?,
    };
    match people::join(&app.db, &invite.code, &new).await? {
        Joined::Yes(token) => {
            let mut response = Redirect::to("/").into_response();
            set_session(&mut response, &token, is_https(&headers));
            Ok(response)
        }
        Joined::UsernameTaken => {
            problems.username_problem = Some("Someone here already has that username.");
            render_with_problems(problems)
        }
        Joined::LinkUsed => Ok(pages::dead_link()),
    }
}
