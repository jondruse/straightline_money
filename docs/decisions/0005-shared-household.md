---
title: Show everything to each person in the household
summary: Each person has a login, but there are no private accounts and no roles.
status: accepted
date: 2026-12-26
keywords: permissions, roles, private, login, sharing, multi-user
---

## Context

A household shares its money, but people must not share a password.

## Decision

Each person has a login. All people see all the accounts and can change everything. There is no administrator.

## Alternatives

We wrote this record after the decision. These are the usual other options:

- **One shared login.** You cannot remove one person without a new password for all.
- **Roles and private accounts.** They are useful for some households, but each page and each total becomes more complex.

## Consequences

- Totals are the same for all people.
- Do not invite a person who must not see all the accounts.
- To add private accounts later, a new decision is necessary.
