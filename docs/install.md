# Install and update

## Install

You need Docker with Compose, on amd64 or arm64. There is no ready-made image yet, so Docker builds it from the source, which takes a few minutes the first time.

```bash
git clone https://github.com/jondruse/straightline_money.git straightline
```

```bash
cd straightline
```

Set your time zone, which decides what day it is and when alerts go out:

```bash
echo 'TZ=America/Chicago' >> .env
```

```bash
docker compose up -d --build
```

The log has a setup code, which proves that the server is yours:

```bash
docker compose logs straightline
```

Open `http://YOUR-SERVER:8080`, enter the code and create the first login. Then invite the others at Household.

To look around with made-up data first, add it before any accounts of your own:

```bash
docker compose exec straightline straightline demo
```

It can't be taken out again, so start over with `docker compose down -v` before you add your own. That deletes everything, including the key.

## HTTPS

Straightline speaks plain HTTP, so anyone on the same network could read what goes by. Put HTTPS in front of it, and always do so if it can be reached from outside your home. Phones also need it to install Straightline as an app.

Use the proxy you already have. It has to pass on the `Host` header and set `X-Forwarded-Proto`. Also tell Straightline its address, which goes in invites and alerts:

```bash
echo 'STRAIGHTLINE_URL=https://money.example.com' >> .env
```

```bash
docker compose up -d
```

**Caddy** does the rest by itself:

```
money.example.com {
    reverse_proxy 192.168.1.20:8080
}
```

**nginx** needs both headers, and room for files that you import:

```
location / {
    proxy_pass http://192.168.1.20:8080;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    client_max_body_size 11m;
}
```

**Tailscale** gives a private address with HTTPS to devices on your tailnet, without opening anything to the internet. Run this on the server, and set `STRAIGHTLINE_URL` to the address it prints:

```bash
tailscale serve --bg 8080
```

If the proxy runs on the same machine, change `8080:8080` to `127.0.0.1:8080:8080` in `compose.yaml`, so that nobody can go around it.

## On your phone

With HTTPS, you can install Straightline as an app. On an iPhone, open it in Safari and choose Share, then Add to Home Screen. On Android, open it in Chrome and choose Install app or Add to Home screen from the menu. It needs a connection to your server to work.

## Settings

| Variable | Default in Docker | What it is |
| --- | --- | --- |
| `STRAIGHTLINE_DATA_DIR` | `/data` | The database and its backups |
| `STRAIGHTLINE_KEY_FILE` | `/keys/straightline.key` | The encryption key, created on first start |
| `STRAIGHTLINE_BIND` | `0.0.0.0` | Address to listen on |
| `STRAIGHTLINE_PORT` | `8080` | Port to listen on |
| `STRAIGHTLINE_URL` | none | Address for invite links and links in alerts |
| `TZ` | `UTC` | Time zone for dates and alerts |

In Docker, set `TZ` and `STRAIGHTLINE_URL` in a file named `.env` next to `compose.yaml`. The others are for running without Docker.

## Update

```bash
git pull
```

```bash
docker compose up -d --build
```

If an update changes the database, Straightline copies it first. See [Back up and restore](backup.md).

## Reset a password

If you know your password, change it under Settings. If not, there is no reset email. This asks for a new password and signs that person out everywhere:

```bash
docker compose exec straightline straightline reset-password jon
```
