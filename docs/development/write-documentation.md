---
title: Write documentation
summary: When to change the docs, which file to use, and how to write in Simplified Technical English.
keywords: STE, ASD-STE100, simplified technical english, style, language, template, front matter, agents
---

The docs tell people and agents how Straightline operates now, and why. They are in the same repository as the code. A change to the code and the change to its docs go together.

## Which docs to change

| If you… | Then… |
| --- | --- |
| Change what the app does | Update the page in `docs/features/` and add a changelog entry |
| Change the steps of a task | Update the page in `docs/guides/` |
| Add a feature | Add a page in `docs/features/` and a changelog entry |
| Make an important choice | Add a decision record |
| Change a rule for the code | Update [Change the code](change-the-code.md) |
| Use a new term | Add it to the terms in `docs/README.md` |
| Change code without an effect on people | Add nothing, but make sure that the docs are still correct |

A feature page describes what the app does now. Do not write plans in it. Do not write what the app did before. The changelog has that history.

## The top of a file

Each file starts with a block between two lines of `---`. The app and the tests read this block.

| Field | Where | Contents |
| --- | --- | --- |
| `title` | All pages | A short name in sentence case |
| `summary` | All pages | One sentence, which the app shows in lists |
| `keywords` | Optional | Other words that people search for, with commas between them |
| `status` | Decisions | `proposed`, `accepted` or `superseded` |
| `date` | Decisions | The day of the decision, as `YYYY-MM-DD` |
| `supersedes` | Decisions, optional | The number of the decision that this one replaces |

The title is not a heading in the text. Start the text with a paragraph or with a heading that has two `#` characters. Use relative links to other files, because these links operate on GitHub and in the app.

## Changelog entries

Give the file the date and a short name, such as `docs/changelog/2026-12-27-docs-in-the-app.md`. Use these headings:

```markdown
## What changed

## Why
```

Describe the change as a person sees it. If you do not know the reason, ask. Do not make up a reason.

## Decision records

Write a record when at least one of these is true:

- It is difficult to change the choice later.
- The choice adds a dependency.
- The choice changes how money is counted.
- A person will probably ask for the reason in a year.

Give the file the next number and a short name, such as `docs/decisions/0011-short-name.md`. Use these headings:

```markdown
## Context

## Decision

## Alternatives

## Consequences
```

The status tells you who made the choice:

- `proposed`: The code uses the choice, but the owner of the project did not confirm it.
- `accepted`: The owner of the project made or confirmed the choice.
- `superseded`: A later record replaced it.

Do not change the meaning of an accepted record. To change a decision, write a new record with the `supersedes` field. Then set the status of the old record to `superseded`.

## The language

The docs use the writing rules of Simplified Technical English (ASD-STE100, issue 9). This is a controlled form of English. It makes text easy to read for all people, and easy to translate. You can get the standard at [asd-ste100.org](https://asd-ste100.org).

These are the rules in short form:

- **Short sentences.** Use a maximum of 20 words in an instruction, and a maximum of 25 words in other text.
- **Short paragraphs.** Use a maximum of 6 sentences, and one topic.
- **One instruction in each sentence.** Start with the verb: “Open the page.”
- **The condition first.** “If the test does not arrive, examine the address.”
- **Active voice.** Say who or what does the action.
- **Simple tenses.** Use the present, past or future. Do not write “has changed”. Write “changed”.
- **No verbs that end in “-ing”.** An “-ing” word can be part of a technical name, such as “recurring payment”.
- **One word for one meaning.** Use the [terms](../README.md#terms) and do not use other words for them.
- **No clusters of more than three nouns.** Use “of” or “for” to divide them.
- **Complete sentences.** Keep words such as “the” and “that”.
- **No contractions and no semicolons.** Write “do not”.
- **Lists for steps.** Use a numbered list when the sequence is important.
- **Warnings first.** Put a warning before the step. Start it with a command.

The standard also has a dictionary of approved words. We use simple words, but we do not check each word against the dictionary. Thus, do not write that the docs comply with the standard.

### Technical names and verbs

The standard lets a project add its own technical words. These are ours:

- The [terms](../README.md#terms)
- The names of products, files and commands
- The words on a button or a page, in bold and as the app shows them
- Verbs for software: back up, build, click, connect, disconnect, download, encrypt, import, install, paste, run, search, sign in, sign out, sync, type, update

### Words to replace

| Do not use | Use |
| --- | --- |
| utilize | use |
| in order to | to |
| ensure | make sure |
| via | through |
| please | (no word) |
| should | must, or no verb |
| e.g. | such as |
| i.e. | that is |
| etc. | (a complete list) |

## Test the docs

The tests in `tests/docs.rs` examine all pages. They find links that do not operate, missing fields and headings, long sentences, and words from the table above. They cannot find all errors in the language. Read your text again before you complete the change.

```bash
cargo test --test docs
```

To see the pages, start the app and open **Docs**.
