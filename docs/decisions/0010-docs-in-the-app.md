---
title: Build the docs into the app
summary: The program contains the docs and searches them in memory.
status: proposed
date: 2026-12-27
keywords: search, markdown, pulldown-cmark, dependency, index
---

## Context

People must be able to read and search the docs in the app. The server can be without an internet connection. The docs must agree with the version that operates.

## Decision

- The build puts each file from `docs` into the program.
- The `pulldown-cmark` package changes Markdown into HTML. The app shows HTML in a file as text.
- The search compares words in memory. It does not use the database.
- A person must sign in to read the docs in the app. All people can read them on GitHub.

## Alternatives

- **Link to GitHub.** It needs an internet connection, and it shows the newest version, not the installed one.
- **The full-text search of SQLite.** It is good for large quantities of text. The docs are small, and each update would change the database.
- **A search in the browser.** It would not operate without JavaScript.
- **Our own code for Markdown.** It would be more code to maintain than one dependency.

## Consequences

- A change to the docs needs a new build before the app shows it.
- The search knows different forms of a word, but it does not correct incorrect spelling.
- There is one more dependency to update.
