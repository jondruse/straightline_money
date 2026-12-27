---
title: Install and update
summary: How to install Straightline with Docker, add HTTPS, and install an update.
keywords: docker, compose, setup, https, caddy, nginx, tailscale, proxy, phone, app, environment variables, time zone, tz
---

## Before you start

You need a server with Docker and Compose. The processor must be amd64 or arm64.

There is no published image yet, so Docker builds Straightline from the source. The first build takes some minutes.

## Install Straightline

1. Get the source:

   ```bash
   git clone https://github.com/jondruse/straightline_money.git straightline
   ```

2. Go to the new folder:

   ```bash
   cd straightline
   ```

3. Set your time zone. Straightline uses it to find the current day and the time for alerts.

   ```bash
   echo 'TZ=America/Chicago' >> .env
   ```

4. Start Straightline:

   ```bash
   docker compose up -d --build
   ```

5. Read the setup code in the log:

   ```bash
   docker compose logs straightline
   ```

6. Open `http://YOUR-SERVER:8080` in a browser.
7. Enter the setup code and make the first login.
8. Save a copy of the key when Straightline shows it.
9. Select your name in the menu, then **People in your household**, to invite other people.

## Try it with made-up data

You can add a demo household before you add your own accounts:

```bash
docker compose exec straightline straightline demo
```

You cannot remove the demo household from the database. To start again, you must delete everything.

**Warning: This command deletes all data and the key. You cannot undo it.**

```bash
docker compose down -v
```

## Add HTTPS

Straightline uses HTTP without encryption. Other people on the same network can thus read the data. Put a proxy with HTTPS in front of Straightline. Always do this if the server is available from the internet. A phone also needs HTTPS to install Straightline as an app.

The proxy must send the `Host` header and set the `X-Forwarded-Proto` header.

1. Set up your proxy. Refer to the examples below.
2. Tell Straightline its address. Straightline uses the address in invites and alerts.

   ```bash
   echo 'STRAIGHTLINE_URL=https://money.example.com' >> .env
   ```

3. Start Straightline again:

   ```bash
   docker compose up -d
   ```

If the proxy is on the same machine, change `8080:8080` to `127.0.0.1:8080:8080` in `compose.yaml`. Other machines then cannot go around the proxy.

### Caddy

Caddy sets the headers automatically:

```
money.example.com {
    reverse_proxy 192.168.1.20:8080
}
```

### nginx

You must set the two headers, and a size limit that is sufficient for files:

```
location / {
    proxy_pass http://192.168.1.20:8080;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    client_max_body_size 11m;
}
```

### Tailscale

Tailscale gives your devices a private address with HTTPS. The server is not available from the internet. Run this command on the server, and set `STRAIGHTLINE_URL` to the address that it shows:

```bash
tailscale serve --bg 8080
```

## Install the app on a phone

The phone must have a connection to your server. The address must use HTTPS.

- **iPhone:** Open Straightline in Safari. Select **Share**, then **Add to Home Screen**.
- **Android:** Open Straightline in Chrome. In the menu, select **Install app** or **Add to Home screen**.

## Settings

| Variable | Default in Docker | Purpose |
| --- | --- | --- |
| `STRAIGHTLINE_DATA_DIR` | `/data` | The folder for the database and its backups |
| `STRAIGHTLINE_KEY_FILE` | `/keys/straightline.key` | The key, which Straightline makes at the first start |
| `STRAIGHTLINE_BIND` | `0.0.0.0` | The network address that the server uses |
| `STRAIGHTLINE_PORT` | `8080` | The port that the server uses |
| `STRAIGHTLINE_URL` | none | The address in invites and alerts |
| `TZ` | `UTC` | The time zone for dates and alerts |

In Docker, put `TZ` and `STRAIGHTLINE_URL` in a file with the name `.env`, adjacent to `compose.yaml`. The other variables are for operation without Docker.

## Install an update

1. Get the new source:

   ```bash
   git pull
   ```

2. Build and start the new version:

   ```bash
   docker compose up -d --build
   ```

If an update changes the database, Straightline copies the database first. Refer to [Backups](../features/backups.md).
