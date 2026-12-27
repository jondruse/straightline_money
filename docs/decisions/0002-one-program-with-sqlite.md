---
title: Use one program and one SQLite file
summary: Straightline is one Rust program that makes its pages on the server.
status: accepted
date: 2026-12-26
keywords: rust, axum, askama, htmx, stack, architecture, database, javascript
---

## Context

Straightline is for people who run software on a small server at home. It must be easy to install, to update and to copy.

## Decision

- The server is one Rust program that uses Axum.
- The data is in one SQLite file. Migrations run when the server starts.
- The server makes the pages with Askama templates. htmx updates parts of a page.
- Styles, scripts, fonts and docs are part of the program. There are no Node tools.
- Bank sync and alerts run in the same process.
- A Docker image contains the program for amd64 and arm64.

## Alternatives

We wrote this record after the decision. These are the usual other options:

- **A separate database server.** It can hold more data, but a household does not need this. It adds one more service to install and to back up.
- **A JavaScript app in the browser.** It needs a second set of tools and an API.

## Consequences

- A person can install one container and copy one database file.
- Each page must operate without JavaScript.
- Only one server can use the database at a time.
