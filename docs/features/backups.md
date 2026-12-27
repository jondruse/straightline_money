---
title: Backups
summary: When Straightline copies its database, and what a copy contains.
keywords: copy, database, nightly, restore, key, encryption
---

Straightline copies its database at these times:

| When | How long the copy stays |
| --- | --- |
| Each night at 3 AM | Until there are 14 newer nightly copies |
| Before an update changes the database | Until you delete it |
| When you select **Back up now** | Until you delete it |

If the server is off at 3 AM, Straightline makes the nightly copy when it starts. If the copy before an update does not work, the update stops and the database does not change.

To see the copies, open **Settings**, then **Server and backups**. The page shows a warning if there is no nightly copy from the last two days.

## What a copy contains

A copy contains all your data. It does not contain the key. The key opens your bank connection and your alert destinations.

Backups are on the same disk as the database. Also keep a copy of the backups and of the key on a different machine. Refer to [Back up and restore](../guides/back-up-and-restore.md).
