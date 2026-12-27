---
title: Back up and restore
summary: How to copy your data to a safe place, restore it, and move to a new machine.
keywords: backup, copy, recover, key, lost, migrate, new server
---

You must keep two items: the database and the key. The database holds all your data. The key opens the bank connections and alert destinations in the database.

Keep copies of the two items on a different machine. Do not keep them in the same place. A person who has the two items can read everything.

## Make a backup

Straightline makes a copy each night. Refer to [Backups](../features/backups.md) for the schedule.

To make a copy immediately, open **Settings**, then **Server and backups**, and select **Back up now**. You can also run this command, which shows the location of the copy:

```bash
docker compose exec straightline straightline backup
```

**Caution: Do not copy `straightline.db` while Straightline operates. The newest changes are in a different file, and your copy will not contain them.**

## Copy the backups out of Docker

This command copies the backups to a folder with the name `backups`:

```bash
docker compose cp straightline:/data/backups .
```

To do this each night at 4 AM, run `crontab -e` and add this line. Use the path of your folder.

```
0 4 * * * cd /home/you/straightline && docker compose cp straightline:/data/backups .
```

## Copy the key

The key does not change, so you need to copy it only one time:

```bash
docker compose cp straightline:/keys/straightline.key .
```

## Restore a backup

1. Stop Straightline:

   ```bash
   docker compose down
   ```

2. Show the backups. The number after `v` is the version of the database.

   ```bash
   docker run --rm -v straightline_data:/data alpine:3.22 ls /data/backups
   ```

3. Replace `BACKUP.db` in this command with the name of your backup, then run it. The command keeps the current database as `before-restore.db`.

   ```bash
   docker run --rm -v straightline_data:/data alpine:3.22 sh -c 'cd /data && cp -p backups/BACKUP.db restored.db && for f in "" -wal -shm; do [ ! -e straightline.db$f ] || mv straightline.db$f before-restore.db$f; done && mv restored.db straightline.db'
   ```

4. Start Straightline:

   ```bash
   docker compose up -d
   ```

A new version of Straightline can use an old database. An old version cannot use a new database. To go back to an old version, use a backup from before the update.

## Move to a new machine

1. Install Straightline on the new machine and start it one time. This makes the folders.
2. Stop Straightline:

   ```bash
   docker compose down
   ```

3. Put the backup and the key in the current folder. Give them the names `BACKUP.db` and `straightline.key`.
4. Run the command below.

   **Caution: This command replaces the database and the key on the new machine.** If one of the two files is missing, it changes nothing.

   ```bash
   docker run --rm -v straightline_data:/data -v straightline_keys:/keys -v "$PWD":/from:ro alpine:3.22 sh -c 'cp /from/BACKUP.db /data/moved.db && cp /from/straightline.key /keys/moved.key && chown 65532:65532 /data/moved.db /keys/moved.key && chmod 600 /data/moved.db /keys/moved.key && rm -f /data/straightline.db* && mv /data/moved.db /data/straightline.db && mv /keys/moved.key /keys/straightline.key'
   ```

5. Start Straightline:

   ```bash
   docker compose up -d
   ```

6. Sign in with the same username and password as before.

## If you lose the key

Your accounts, transactions and logins continue to operate. Only the bank connections and the alert destinations do not.

1. Make a new setup token at SimpleFIN. Refer to [Connect a bank](connect-a-bank.md).
2. Open **Accounts** and connect again with the new token.
3. Add your alert destinations again. Refer to [Send alerts](send-alerts.md).
