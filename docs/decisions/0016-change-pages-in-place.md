---
title: Change pages in place
summary: Each form and link gets a full page from the server, and one script changes only the parts of the screen that are different.
status: proposed
date: 2026-12-27
keywords: reload, refresh, htmx, javascript, morph, diff, forms, links, navigation, scroll, history
---

## Context

Many buttons and forms loaded the full page again. The page then moved, open sections closed, and text that was not saved went away. Some pages had their own solution for this. The owner asked for one change that makes each action update only the necessary parts.

## Decision

- The server continues to make full pages. It does not know which parts of the screen will change.
- htmx sends all forms and links that are in the menu layout, `templates/app.html`.
- One function in `assets/app.js` compares the new page with the page on the screen. It changes only the parts that are different.
- On the same page, the position, the open sections and the text that is not saved stay.
- A different page replaces the contents, but the menu stays.

These details are part of the code, but the owner did not confirm them yet:

- The login, the first setup and the sign-out button load a full page.
- After an update of Straightline, the next click loads a full page. The browser then gets the new styles and the new script.
- The browser does not store copies of the pages for the **Back** button. The pages contain financial data.
- If the server does not answer, a message tells the person that the change is possibly not saved.

## Alternatives

- **A special answer for each action.** Each form then needs its own template and its own code, and a person can forget one.
- **A JavaScript app in the browser.** [One program with SQLite](0002-one-program-with-sqlite.md) rejected this.
- **A library that compares pages.** The app already had a function for this on **Plan**, and it keeps text that is not saved.

## Consequences

- A new form or link gets this function automatically.
- Each page continues to operate without JavaScript.
- The server makes a full page for each small change. This is more work than a small answer, but a household has few users.
- Rows in a list need a name that does not change, so that the script can find them.
