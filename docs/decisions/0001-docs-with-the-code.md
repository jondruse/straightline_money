---
title: Keep the docs with the code
summary: The repository is the one source for how Straightline operates, and why.
status: accepted
date: 2026-12-27
---

## Context

People and coding agents change Straightline. An agent knows only what is in the repository. Before this decision, the reasons for many choices were only in conversations and in a separate specification.

## Decision

The repository holds all the documentation, in the folder `docs`. It has feature pages, guides, development pages, a changelog and decision records.

- A change is complete only when its docs are correct.
- `AGENTS.md` tells all coding agents to read the docs and to keep them correct.
- The text uses the writing rules of Simplified Technical English.
- Tests examine the structure, the links and part of the language.

## Alternatives

- **A wiki or a separate site.** It is easy to edit, but it does not change together with the code. It becomes incorrect with time.
- **Only a README.** It is sufficient for a small tool. Straightline has too many functions and too many choices for one file.
- **A larger process.** Large teams also record owners and areas for each file. One project owner does not need this.

## Consequences

- Each change takes more work, but the work occurs when the reasons are known.
- Reviews include the docs.
- Contributors must learn a small set of writing rules.
