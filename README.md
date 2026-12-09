# Plant Watering Tracker

Tap an NFC sticker on a plant pot to log a watering, and see which plants are overdue.

A small self-hosted web app: one Rust binary with an SQLite database. Each pot has an NFC sticker that holds a URL like `https://<host>/w/monstera`. Tapping it with a phone opens that URL and records the watering. A dashboard lists every plant, most overdue first.

It's a personal project, and also a way to learn Rust web development. The full design is in [the MVP spec](<Plant Watering Tracker — MVP Spec.md>).

## Status

Work in progress. Not deployed yet.

- [x] Plants table in SQLite, with JSON endpoints to add and read plants
- [x] Tap to water, with a 10-minute guard against repeat taps
- [x] HTML dashboard, most overdue first
- [x] Auth: device pairing with a signed cookie, enforced by middleware on every route except `/pair`
- [x] Tap page with a "Mark watered" button (`GET` shows it, `POST` waters)
- [ ] Daily push reminder through ntfy
- [ ] Deployment (systemd + Caddy)

## Stack

| Part | Crate |
| --- | --- |
| Web server | [axum](https://docs.rs/axum) 0.8 on tokio |
| HTML | [maud](https://maud.lambda.xyz) (templates checked at compile time) |
| Database | [rusqlite](https://docs.rs/rusqlite) with bundled SQLite |
| Signed cookie | [axum-extra](https://docs.rs/axum-extra) `SignedCookieJar` (HMAC-SHA256) |
| Constant-time compare | [subtle](https://docs.rs/subtle) |
| Time | jiff, time |
| Logging | tracing, tower-http `TraceLayer` |

## Running locally

You need a Rust toolchain (edition 2024). [just](https://github.com/casey/just) is optional, for the shortcuts below.

**1. Create a `.env` file** in the project root. It's gitignored. Never commit it.

```sh
echo "PAIRING_CODE=$(openssl rand -hex 16)" >> .env
echo "COOKIE_SECRET=$(openssl rand -hex 64)" >> .env
```

| Variable | Rule | Purpose |
| --- | --- | --- |
| `PAIRING_CODE` | At least 32 characters | One-time code a device uses to pair |
| `COOKIE_SECRET` | At least 64 bytes | Key that signs the auth cookie. Changing it logs out every device |

The server refuses to start if either variable is missing or too short.

**2. Start the server.**

```sh
just run
```

`just` loads `.env` for you (`set dotenv-load`). The binary doesn't read `.env` itself, so with plain `cargo run`, load it into your shell first: `set -a; source .env; set +a`.

It listens on `127.0.0.1:8080` and creates `Plant-Watering.db` on the first start. To load some sample plants:

```sh
just seed
```

**3. Pair your browser.** Open this URL once:

```
http://127.0.0.1:8080/pair?code=<your PAIRING_CODE>
```

The browser now holds the signed cookie, and `http://127.0.0.1:8080/` shows the dashboard.

## Endpoints

Every route except `/pair` needs the pairing cookie. Without it, the server answers `401` with a short "not paired" page.

| Endpoint | Does |
| --- | --- |
| `GET /` | Dashboard: all plants, most overdue first |
| `GET /w/{slug}` | Tap page (the URL on the NFC sticker): plant name, last watering, and a "Mark watered" button. Changes nothing |
| `POST /w/{slug}` | Marks the plant watered, then redirects to `/`. A repeat within 10 minutes is ignored |
| `GET /pair?code=…` | Checks the pairing code and sets the auth cookie |
| `GET /api/plants` | All plants as JSON |
| `GET /api/plants/{slug}` | One plant as JSON, or 404 |
| `POST /api/plants` | Adds a plant from JSON: 201, 409 if the slug exists, 422 if the body is invalid |

Example body for `POST /api/plants`:

```json
{ "slug": "monstera", "name": "Monstera (living room)", "interval_days": 7 }
```

## How auth works

There are no user accounts. One device is "paired" by visiting `/pair` with the secret code:

1. `/pair` compares the code in constant time, so response timing doesn't reveal how much of a guess was right.
2. On a match, the server sets a cookie whose value is signed with `COOKIE_SECRET`. A client can read the cookie but can't forge or change it.
3. The cookie is `HttpOnly`, `Secure`, `SameSite=Lax`, and lasts one year.
4. A middleware layer checks the signature before any protected handler runs.

To log every device out, change `COOKIE_SECRET` and restart.

## Development

```sh
just            # list all recipes
just check      # clippy + tests
just plants     # show the database contents
just reset      # delete the local database
```

The HTTP recipes call the running server with curl. Run `just pair` once first: it pairs curl using `PAIRING_CODE` from `.env`, and saves the cookie to `/tmp/plant-water-cookies.txt` (outside the repo, because it's a valid credential). After that, `just add`, `post`, `list`, `get` and `water` send the cookie automatically. Set `COOKIE_JAR` to use a different path.

## License

[MIT](LICENSE)
