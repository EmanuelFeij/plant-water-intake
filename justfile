# Run `just` with no arguments to list the recipes.

# Load PAIRING_CODE and COOKIE_SECRET from .env into every recipe
set dotenv-load

db := "Plant-Watering.db"

# Server address for the HTTP recipes; override with `HOST=... just add ...`
host := env_var_or_default("HOST", "http://127.0.0.1:8080")

# Where `just pair` saves the auth cookie. Outside the repo on purpose: it's a
# valid credential, and the repo is public.
jar := env_var_or_default("COOKIE_JAR", "/tmp/plant-water-cookies.txt")

# List the available recipes
default:
    @just --list

# Start the server (creates the database and table if they are missing)
run:
    cargo run

# Insert the sample plants from seed.sql (safe to run more than once)
seed:
    @test -f {{db}} || (echo "{{db}} not found: run 'just run' once first to create it" && exit 1)
    sqlite3 {{db}} < seed.sql

# Delete the local database; the next `just run` recreates an empty one
reset:
    rm -f {{db}}

# Show every plant in the local database
plants:
    sqlite3 -header -column {{db}} "SELECT slug, name, interval_days, datetime(last_watered_at, 'unixepoch') AS last_watered FROM plants"

# --- HTTP: talk to the running server (start it with `just run`) -----------
# Run `just pair` once first; the other recipes send the saved cookie.

# Pair curl with the server: saves the signed auth cookie to the cookie jar
pair:
    curl -s -o /dev/null -w 'HTTP %{http_code}\n' -c {{jar}} "{{host}}/pair?code=$PAIRING_CODE"

# POST a never-watered plant, e.g. `just add pothos "Pothos (kitchen)" 5`
add slug name interval_days:
    curl -s -w '\nHTTP %{http_code}\n' -b {{jar}} -X POST {{host}}/api/plants \
        -H 'content-type: application/json' \
        -d '{"slug": "{{slug}}", "name": "{{name}}", "interval_days": {{interval_days}}, "last_watered_at": null}'

# POST a plant from a JSON file, e.g. `just post requests/monstera.json`
post file:
    curl -s -w '\nHTTP %{http_code}\n' -b {{jar}} -X POST {{host}}/api/plants \
        -H 'content-type: application/json' \
        -d @{{file}}

# GET one plant by slug (200 if it exists, 404 if not)
get slug:
    curl -s -w '\nHTTP %{http_code}\n' -b {{jar}} {{host}}/api/plants/{{slug}}

# GET the plant list
list:
    curl -s -w '\nHTTP %{http_code}\n' -b {{jar}} {{host}}/api/plants

# Simulate pressing "Mark watered" on a plant's tap page (POST; expect 303 to /)
water slug:
    curl -s -o /dev/null -w 'HTTP %{http_code}\n' -b {{jar}} -X POST {{host}}/w/{{slug}}

# Run clippy and the tests
check:
    cargo clippy --all-targets
    cargo test
