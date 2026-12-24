use axum::extract::State;
use serde::Deserialize;
use utoipa::IntoParams;

use super::{Private, Query, Shared};
use crate::auth::Viewer;
use crate::error::Result;
use crate::statistics::{self, Statistics};

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct StatisticsQuery {
    /// Your calendar day, `YYYY-MM-DD`, for the current streak.
    today: Option<String>,
}

/// Your own listening and finished books
#[utoipa::path(get, path = "/statistics", tag = "statistics", params(StatisticsQuery),
    responses((status = 200, body = Statistics)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<StatisticsQuery>,
) -> Result<Private<Statistics>> {
    statistics::of(&app.db, &viewer, query.today.as_deref()).await.map(Private)
}
