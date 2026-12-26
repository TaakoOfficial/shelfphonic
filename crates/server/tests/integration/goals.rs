use axum::http::Method;
use serde_json::json;

use crate::support::Server;

#[tokio::test]
async fn goals_are_private_and_bounded() {
    let server = Server::new().await;
    let reader = server.user("reader", &[], false).await;
    let none = json!({ "books_per_year": null, "minutes_per_day": null, "reading_minutes_per_day": null });
    let read = async |token: &str| server.send(Method::GET, "/goals", token, None).await;
    assert_eq!(read(&reader).await.ok(), none);

    let mine = json!({ "books_per_year": 24, "minutes_per_day": 30, "reading_minutes_per_day": 20 });
    let set = async |token: &str, body| server.send(Method::PUT, "/goals", token, Some(body)).await;
    assert_eq!(set(&reader, mine.clone()).await.ok(), mine);
    assert_eq!(read(&reader).await.ok(), mine);
    // Someone else, administrator or not, has their own.
    assert_eq!(read(&server.admin).await.ok(), none);

    for bad in [
        json!({ "books_per_year": 0 }),
        json!({ "books_per_year": 1001 }),
        json!({ "minutes_per_day": -5 }),
        json!({ "minutes_per_day": 1441 }),
        json!({ "reading_minutes_per_day": 0 }),
        json!({ "reading_minutes_per_day": 1441 }),
    ] {
        set(&reader, bad).await.fails(422, "invalid_goal");
    }
    assert_eq!(set(&reader, json!({ "user_id": "admin" })).await.status, 422);
    assert_eq!(read(&reader).await.ok(), mine, "a refused change changes nothing");

    assert_eq!(set(&reader, json!({ "books_per_year": 5 })).await.ok()["minutes_per_day"], json!(null));
    assert_eq!(read("").await.status, 401);
}
