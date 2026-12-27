# Back up and restore

Two things matter: the database, which holds everything, and the key, which opens the bank connections and alert destinations in it. Keep copies of both on another machine, and not in the same place, because together they give access.

## Back up

This copies the database while Straightline runs, and prints where the copy is:

```bash
docker compose exec straightline straightline backup
```

“Back up now” under Settings, Server and backups does the same.

Then take the copies out of Docker, to a folder named `backups`:

```bash
docker compose cp straightline:/data/backups .
```

To do both every night at 3, add this line with `crontab -e`, with your own folder:

```
0 3 * * * cd /home/you/straightline && docker compose exec -T straightline straightline backup && docker compose cp straightline:/data/backups .
```

Copies stay in `/data/backups` until you delete them. Don't copy `straightline.db` itself while Straightline runs, because the newest changes are in another file next to it.

The key never changes, so one copy is enough:

```bash
docker compose cp straightline:/keys/straightline.key .
```

Straightline also copies the database by itself before an update changes it. If that copy fails, the update stops and nothing is changed.

## Go back to a copy

Stop Straightline and see which copies there are. The number after `v` is the version of the database:

```bash
docker compose down
```

```bash
docker run --rm -v straightline_data:/data alpine:3.22 ls /data/backups
```

Put the one you want in place, with its name instead of `BACKUP.db`. The database it replaces is kept as `before-restore.db`:

```bash
docker run --rm -v straightline_data:/data alpine:3.22 sh -c 'cd /data && cp -p backups/BACKUP.db restored.db && for f in "" -wal -shm; do [ ! -e straightline.db$f ] || mv straightline.db$f before-restore.db$f; done && mv restored.db straightline.db'
```

```bash
docker compose up -d
```

A newer Straightline updates an older database when it starts. An older Straightline refuses a newer database, so to undo an update, start the version that made the copy.

## Move to a new machine

Install Straightline there and start it once, which makes its folders. Then stop it:

```bash
docker compose down
```

Put the copy and the key in the current folder, named `BACKUP.db` and `straightline.key`. This replaces the new, empty database and its key, and changes nothing if either file is missing:

```bash
docker run --rm -v straightline_data:/data -v straightline_keys:/keys -v "$PWD":/from:ro alpine:3.22 sh -c 'cp /from/BACKUP.db /data/moved.db && cp /from/straightline.key /keys/moved.key && chown 65532:65532 /data/moved.db /keys/moved.key && chmod 600 /data/moved.db /keys/moved.key && rm -f /data/straightline.db* && mv /data/moved.db /data/straightline.db && mv /keys/moved.key /keys/straightline.key'
```

```bash
docker compose up -d
```

Your logins are the same as before.

## If the key is lost

Everything except bank connections and alert destinations still works. Connect the bank again at Accounts with a new setup token, and add the alert destinations again.
