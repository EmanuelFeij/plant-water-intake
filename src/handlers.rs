use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex},
};

use subtle::ConstantTimeEq;

use time::Duration;

use axum::{
    Json, Router,
    extract::{FromRef, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect},
    routing::{get, post},
};
use axum_extra::extract::{
    SignedCookieJar,
    cookie::{Cookie, Key, SameSite},
};

use maud::{Markup, html};
use serde::Deserialize;

use model::MarkedWateredOutcome::*;
use model::time_since;
use tower_http::trace::{DefaultOnResponse, TraceLayer};

use crate::{
    db::{get_plant, get_plants, insert_plant, mark_watered},
    model::{self, InsertOutcome, Plant},
};

use axum::{
    extract::Request,
    middleware::{self, Next},
    response::Response,
};

#[derive(Clone)]
struct PairingCode(Arc<String>);
// ------------------------- App State -----------------------
#[derive(Clone)]
pub struct AppState {
    db_connection: Arc<Mutex<rusqlite::Connection>>,
    key: Key,
    pairing_code: PairingCode,
}

impl AppState {
    fn new(conn: rusqlite::Connection, key: Key, pairing_code: String) -> Self {
        AppState {
            db_connection: Arc::new(Mutex::new(conn)),
            key,
            pairing_code: PairingCode(Arc::new(pairing_code)),
        }
    }
}

impl FromRef<AppState> for Key {
    fn from_ref(input: &AppState) -> Self {
        input.key.clone()
    }
}

// What do you meant by using from ref ??
impl FromRef<AppState> for PairingCode {
    fn from_ref(input: &AppState) -> Self {
        input.pairing_code.clone()
    }
}

// --------------------------- Main router --------------------------------------
pub fn new_router(conn: rusqlite::Connection, key: Key, pairing_code: String) -> Router<()> {
    let internal_api_router = Router::new()
        .route("/", get(handle_get_plants))
        .route("/", post(handle_post_plant))
        .route("/{slug}", get(handle_get_plant));

    let app_state = AppState::new(conn, key, pairing_code);

    let request_span = |req: &Request| {
        tracing::info_span!(
        "request", 
        uri = req.uri().path(), 
        method = %req.method())
    };

    Router::new()
        .nest("/api/plants", internal_api_router)
        .route("/w/{slug}", get(handle_get_tap).post(handle_post_tap))
        .route("/", get(handle_get_dashboard))
        .route_layer(middleware::from_fn_with_state(app_state.clone(), auth))
        .route("/pair", get(pair))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(request_span)
                .on_response(DefaultOnResponse::new().level(tracing::Level::INFO)),
        )
        .with_state(app_state)
}

// -------------------------- Internal Endpoints --------------------------
pub async fn handle_get_plant(
    Path(slug): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Plant>, StatusCode> {
    let conn = state.db_connection.lock().unwrap(); // TODO: improve this

    match get_plant(&conn, &slug) {
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Ok(Some(p)) => Ok(Json(p)),
        Err(e) => {
            tracing::error!(%e, "get plant failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub async fn handle_get_plants(
    State(state): State<AppState>,
) -> Result<Json<Vec<Plant>>, StatusCode> {
    let conn = state.db_connection.lock().unwrap(); // TODO: improve this

    match get_plants(&conn) {
        Ok(plants) => Ok(Json(plants)),
        Err(e) => {
            tracing::error!(%e, "get plants failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
#[derive(Debug, PartialEq, Deserialize)]
pub struct PostPlantRequest {
    pub slug: String,
    pub name: String,
    pub interval_days: NonZeroU32,
}

impl From<PostPlantRequest> for Plant {
    fn from(value: PostPlantRequest) -> Self {
        Plant {
            slug: value.slug,
            name: value.name,
            interval_days: i64::from(value.interval_days.get()),
            last_watered_at: None,
        }
    }
}

pub async fn handle_post_plant(
    State(state): State<AppState>,
    Json(post_plant_request): Json<PostPlantRequest>,
) -> StatusCode {
    let conn = state.db_connection.lock().unwrap(); // TODO: improve this

    let plant: Plant = post_plant_request.into();

    match insert_plant(&conn, &plant) {
        Err(e) => {
            tracing::error!(%e, "post plant failed");
            StatusCode::INTERNAL_SERVER_ERROR
        }
        Ok(InsertOutcome::Created) => StatusCode::CREATED,
        Ok(InsertOutcome::PlantAlreadyExists) => StatusCode::CONFLICT,
    }
}

// --------------- External Endpoints ---------------------------
#[derive(Deserialize)]
pub struct PairQuery {
    code: String,
}
async fn pair(
    State(PairingCode(pairing_code)): State<PairingCode>,
    jar: SignedCookieJar,
    Query(query): Query<PairQuery>,
) -> Result<(SignedCookieJar, Redirect), (StatusCode, Markup)> {
    if !bool::from(query.code.as_bytes().ct_eq(pairing_code.as_bytes())) {
        return Err((StatusCode::UNAUTHORIZED, not_allowed_page()));
    }

    let cookie = Cookie::build(("auth", "paired"))
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(Duration::days(365))
        .path("/");

    Ok((jar.add(cookie), Redirect::to("/")))
}

// TODO: CREATE two pages
//      1 - with a button that send a POST
//      2 - a general UNAUTH one, for middleware
pub async fn handle_get_tap(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> (StatusCode, Markup) {
    let conn = state.db_connection.lock().unwrap();

    match get_plant(&conn, &slug) {
        Ok(Some(plant)) => (StatusCode::OK, watered_post_form_page(&plant)),
        Ok(None) => {
            tracing::info!(%slug, "tap page: plant not found");
            error_response(StatusCode::NOT_FOUND, "Plant not found")
        }
        Err(e) => {
            tracing::error!(%e, %slug, "tap page: loading the plant failed");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong")
        }
    }
}

pub async fn handle_post_tap(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Redirect, (StatusCode, Markup)> {
    let conn = state.db_connection.lock().unwrap();

    let unix_now_in_seconds = jiff::Timestamp::now().as_second();
    match mark_watered(&conn, &slug, unix_now_in_seconds) {
        Err(e) => {
            tracing::error!(%e, "watering plant failed");
            Err(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Watering was not saved",
            ))
        }
        Ok(NotFound) => {
            tracing::info!(%slug, "plant not found");
            Err(error_response(StatusCode::NOT_FOUND, "Plant not found"))
        }
        Ok(_) => Ok(Redirect::to("/")),
    }
}

const CSS: &str = include_str!("../assets/dashboard.css");

pub async fn handle_get_dashboard(State(state): State<AppState>) -> (StatusCode, Markup) {
    let conn = state.db_connection.lock().unwrap();

    let unix_now_in_seconds = jiff::Timestamp::now().as_second();

    match get_plants(&conn) {
        Ok(plants) => {
            let html: Markup = html! {
                                (maud::DOCTYPE)
                                html {
                head {
                    meta charset="utf-8";
                    meta name="viewport" content="width=device-width, initial-scale=1";
                    title { "Plants" }
                    style { (maud::PreEscaped(CSS)) }
                }
                body {
                    h1 {"Plants"}
                    @for plant in &plants {
                        @let overdue = plant.is_overdue(unix_now_in_seconds);
                        div.plant.overdue[overdue] {
                            div.plant-head {
                                span.plant-name { (plant.name) }
                                @if overdue {
                                    span.badge.overdue { "overdue" }
                                } @else {
                                    span.badge.ok { "ok" }
                                }
                            }
                            div.details  {
                                div {
                                    span.watered-status{"Watered Status: "}
                                    @match plant.last_watered_at {
                                        Some(t) => {   "watered "(time_since(t, unix_now_in_seconds)) " ago"  },
                                        None => { "never watered" }
                                    }
                                }
                                div {
                                    span.watered-status{"Watering Interval: "}
                                    @match plant.interval_days {
                                        ..=0 => {}
                                        1 => {   "daily"  },
                                        1.. => { "regular intervals of " (&plant.interval_days) " days"}
                                    }
                                }
                            }
                        }
                    }
                    }
                }
            };
            (StatusCode::OK, html)
        }
        Err(e) => {
            tracing::error!(%e, "list plants failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                html! {
                    h1 {"Some error occured"}
                },
            )
        }
    }
}

async fn auth(jar: SignedCookieJar, request: Request, next: Next) -> Response {
    match jar.get("auth") {
        Some(_) => next.run(request).await,
        None => (StatusCode::UNAUTHORIZED, not_allowed_page()).into_response(),
    }
}

fn not_allowed_page() -> Markup {
    html! {
        (maud::DOCTYPE)
        html {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Not Paired" }
                style { (maud::PreEscaped(CSS)) }
            }
            body.message {
                h1 { "This device is not paired" }
            }
        }
    }
}

fn watered_post_form_page(plant: &Plant) -> Markup {
    let unix_now_in_seconds = jiff::Timestamp::now().as_second();
    html! {
        (maud::DOCTYPE)
        html {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Watering" }
                style { (maud::PreEscaped(CSS)) }
            }
            body.message {
                h1 { "Watering " (&plant.name) "!"}
                h3 {
                    @match plant.last_watered_at {
                        Some(t) => { "Last watered " (time_since(t, unix_now_in_seconds)) " ago." }
                        None => { "Never watered yet." }
                    }
                }
                form method="post"{
                   input type="submit" value="water plant" ;
                }
            }
        }
    }
}

/// An error page together with its status code, so the two can't disagree.
/// Takes `&str` because it only reads the message.
fn error_response(status: StatusCode, message: &str) -> (StatusCode, Markup) {
    let page = html! {
        (maud::DOCTYPE)
        html {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (message) }
                style { (maud::PreEscaped(CSS)) }
            }
            body.message {
                h1 { (message) }
                p { (status) }
            }
        }
    };
    (status, page)
}
