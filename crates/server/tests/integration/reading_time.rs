use axum::http::Method;
use serde_json::{Value, json};

use crate::support::{Server, epub};

const SESSION: &str = "01920000-0000-7000-8000-000000000001";

/// Today in UTC.
fn today() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let days = i64::try_from(now.as_secs() / 86_400).unwrap();
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{month:02}-{day:02}", yoe + era * 400 + i64::from(month <= 2))
}

async fn read_days(server: &Server, token: &str) -> Value {
    server.send(Method::GET, "/statistics", token, None).await.ok()["read_days"].clone()
}

#[tokio::test]
async fn reading_time_is_kept_as_far_as_it_can_be_true() {
    let server = Server::new().await;
    epub(&server.media("lib/Words/Words.epub"), "Words", "Ann");
    let library = server.library("Books", "lib").await;
    let edition = server.only_work().await["editions"][0]["id"].as_str().unwrap().to_owned();
    let reader = server.user("reader", &[&library], false).await;
    let other = server.user("other", &[&library], false).await;
    let outsider = server.user("outsider", &[], false).await;
    let day = today();

    let report = |edition: &str, day: &str, read_ms: i64, began_age_ms: i64| json!({ "edition_id": edition, "day": day, "read_ms": read_ms, "began_age_ms": began_age_ms });
    let send = async |token: &str, id: &str, body: Value| {
        server.send(Method::PUT, &format!("/reading-time/{id}"), token, Some(body)).await
    };
    assert_eq!(read_days(&server, &reader).await, json!([]));
    assert_eq!(send(&reader, SESSION, report(&edition, &day, 60_000, 90_000)).await.status, 204);
    let one = json!([{ "day": day, "read_ms": 60_000 }]);
    assert_eq!(read_days(&server, &reader).await, one);

    // Sent again, or late with less, nothing is counted twice or taken back.
    for read_ms in [60_000, 30_000] {
        send(&reader, SESSION, report(&edition, &day, read_ms, 90_000)).await;
        assert_eq!(read_days(&server, &reader).await, one);
    }
    // More of the same stretch replaces it, and another stretch adds to it.
    send(&reader, SESSION, report(&edition, &day, 120_000, 130_000)).await;
    let second = "01920000-0000-7000-8000-000000000002";
    send(&reader, second, report(&edition, &day, 5_000, 6_000)).await;
    assert_eq!(read_days(&server, &reader).await[0]["read_ms"], 125_000);

    // No more than the time since the stretch began.
    let third = "01920000-0000-7000-8000-000000000003";
    send(&reader, third, report(&edition, &day, 10_000_000, 1_000)).await;
    assert_eq!(read_days(&server, &reader).await[0]["read_ms"], 126_000);

    // Each person's own: another can neither see it nor write over it.
    assert_eq!(read_days(&server, &other).await, json!([]));
    send(&other, SESSION, report(&edition, &day, 500_000, 500_000)).await;
    assert_eq!(read_days(&server, &other).await, json!([]));
    assert_eq!(read_days(&server, &reader).await[0]["read_ms"], 126_000);

    send(&outsider, SESSION, report(&edition, &day, 1_000, 2_000)).await.fails(404, "edition_not_found");
    for (id, body) in [
        ("not-a-uuid", report(&edition, &day, 1, 1)),
        (SESSION, report(&edition, "2001-01-01", 1, 1)),
        (SESSION, report(&edition, "2099-01-01", 1, 1)),
        (SESSION, report(&edition, "today", 1, 1)),
        (SESSION, report(&edition, &day, -1, 1)),
        (SESSION, report(&edition, &day, 1, -1)),
    ] {
        send(&reader, id, body).await.fails(422, "invalid_reading_time");
    }
    assert_eq!(send("", SESSION, report(&edition, &day, 1, 1)).await.status, 401);
    assert_eq!(read_days(&server, &reader).await[0]["read_ms"], 126_000);

    // Listening is counted apart.
    let statistics = server.send(Method::GET, "/statistics", &reader, None).await.ok();
    assert_eq!(statistics["days"], json!([]));
}
