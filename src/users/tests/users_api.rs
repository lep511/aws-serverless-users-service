//! Handler tests with the DynamoDB client mocked through `aws-smithy-mocks`; no test calls AWS.

use std::collections::HashMap;

use aws_lambda_events::apigw::{ApiGatewayProxyRequest, ApiGatewayProxyResponse};
use aws_lambda_events::encodings::Body;
use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::config::Region;
use aws_sdk_dynamodb::operation::delete_item::DeleteItemOutput;
use aws_sdk_dynamodb::operation::get_item::{GetItemError, GetItemOutput};
use aws_sdk_dynamodb::operation::put_item::{PutItemError, PutItemOutput};
use aws_sdk_dynamodb::operation::query::QueryOutput;
use aws_sdk_dynamodb::operation::scan::{ScanError, ScanOutput};
use aws_sdk_dynamodb::types::AttributeValue;
use aws_sdk_dynamodb::types::error::{ConditionalCheckFailedException, InternalServerError};
use aws_smithy_mocks::{Rule, RuleMode, mock, mock_client};
use serde_json::{Value, json};
use users::{EMAIL_INDEX_NAME, UsersTable};

const TABLE: &str = "workshop-users-test";
const USERID: &str = "6f1f4c1e-2b7a-4c55-9a51-3f5c1f0d9e21";
const OTHER_USERID: &str = "0b8e3a43-7d51-4b4f-8a8f-5d8e0f6b9c11";

/// Region for the mocked client: `AWS_REGION` when set, otherwise a placeholder (test code only).
fn test_region() -> Region {
    Region::new(std::env::var("AWS_REGION").unwrap_or_else(|_| "us-east-1".to_owned()))
}

fn table_with(rules: &[&Rule]) -> UsersTable {
    let client: Client = mock_client!(aws_sdk_dynamodb, RuleMode::MatchAny, rules, |builder| {
        builder.region(test_region())
    });
    UsersTable::new(client, TABLE)
}

fn request(
    method: &str,
    resource: &str,
    userid: Option<&str>,
    body: Option<Value>,
) -> ApiGatewayProxyRequest {
    let path = match userid {
        Some(id) => format!("/users/{id}"),
        None => "/users".to_owned(),
    };
    let path_parameters = userid
        .map(|id| json!({ "userid": id }))
        .unwrap_or(Value::Null);
    serde_json::from_value(json!({
        "resource": resource,
        "path": path,
        "httpMethod": method,
        "headers": { "Content-Type": "application/json" },
        "pathParameters": path_parameters,
        "requestContext": { "requestId": "test-request", "httpMethod": method },
        "body": body.map(|b| b.to_string()),
        "isBase64Encoded": false
    }))
    .expect("valid API Gateway proxy event")
}

fn stored_user(userid: &str, name: &str, email: &str) -> HashMap<String, AttributeValue> {
    HashMap::from([
        ("userid".to_owned(), AttributeValue::S(userid.to_owned())),
        ("name".to_owned(), AttributeValue::S(name.to_owned())),
        ("email".to_owned(), AttributeValue::S(email.to_owned())),
        (
            "createdAt".to_owned(),
            AttributeValue::S("2026-01-01T00:00:00Z".to_owned()),
        ),
        (
            "updatedAt".to_owned(),
            AttributeValue::S("2026-01-01T00:00:00Z".to_owned()),
        ),
    ])
}

fn body_json(response: &ApiGatewayProxyResponse) -> Value {
    match &response.body {
        Some(Body::Text(text)) => serde_json::from_str(text).expect("JSON body"),
        other => panic!("expected a text body, got {other:?}"),
    }
}

fn assert_cors(response: &ApiGatewayProxyResponse) {
    assert_eq!(
        response
            .headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert!(
        response
            .headers
            .get("access-control-allow-credentials")
            .is_none()
    );
}

fn s<'a>(item: &'a HashMap<String, AttributeValue>, key: &str) -> &'a str {
    item.get(key)
        .and_then(|v| v.as_s().ok())
        .map(String::as_str)
        .unwrap_or_default()
}

fn email_query_returns(userids: &[&str]) -> Rule {
    let items: Vec<HashMap<String, AttributeValue>> = userids
        .iter()
        .map(|id| HashMap::from([("userid".to_owned(), AttributeValue::S((*id).to_owned()))]))
        .collect();
    mock!(Client::query)
        .match_requests(|req| {
            req.index_name() == Some(EMAIL_INDEX_NAME) && req.table_name() == Some(TABLE)
        })
        .then_output(move || {
            QueryOutput::builder()
                .set_items(Some(items.clone()))
                .build()
        })
}

#[tokio::test]
async fn create_user_stores_normalized_record() {
    let query = email_query_returns(&[]);
    let put = mock!(Client::put_item)
        .match_requests(|req| {
            let item = req.item().expect("item");
            req.table_name() == Some(TABLE)
                && req.condition_expression() == Some("attribute_not_exists(userid)")
                && s(item, "name") == "Ada Lovelace"
                && s(item, "email") == "ada@example.com"
                && uuid::Uuid::parse_str(s(item, "userid"))
                    .is_ok_and(|id| id.get_version_num() == 4)
                && s(item, "createdAt") == s(item, "updatedAt")
        })
        .then_output(|| PutItemOutput::builder().build());
    let table = table_with(&[&query, &put]);

    let response = users::handle(
        &table,
        &request(
            "POST",
            "/users",
            None,
            Some(json!({ "name": " Ada Lovelace ", "email": "Ada@Example.com" })),
        ),
    )
    .await;

    assert_eq!(response.status_code, 201);
    assert_cors(&response);
    let body = body_json(&response);
    assert_eq!(body["name"], "Ada Lovelace");
    assert_eq!(body["email"], "ada@example.com");
    assert_eq!(body["createdAt"], body["updatedAt"]);
    assert!(body["createdAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(query.num_calls(), 1);
    assert_eq!(put.num_calls(), 1);
}

#[tokio::test]
async fn create_user_rejects_duplicate_email() {
    let query = email_query_returns(&[OTHER_USERID]);
    let put = mock!(Client::put_item).then_output(|| PutItemOutput::builder().build());
    let table = table_with(&[&query, &put]);

    let response = users::handle(
        &table,
        &request(
            "POST",
            "/users",
            None,
            Some(json!({ "name": "Ada", "email": "ada@example.com" })),
        ),
    )
    .await;

    assert_eq!(response.status_code, 409);
    assert_cors(&response);
    assert_eq!(put.num_calls(), 0);
}

#[tokio::test]
async fn create_user_validates_input_before_calling_dynamodb() {
    let table = table_with(&[]);
    for body in [
        None,
        Some(json!({ "name": "Ada" })),
        Some(json!({ "name": "", "email": "ada@example.com" })),
        Some(json!({ "name": "Ada", "email": "not-an-email" })),
        Some(json!({ "name": 42, "email": "ada@example.com" })),
    ] {
        let response = users::handle(&table, &request("POST", "/users", None, body.clone())).await;
        assert_eq!(response.status_code, 400, "body {body:?}");
        assert_cors(&response);
        assert!(body_json(&response)["message"].is_string());
    }
}

#[tokio::test]
async fn create_user_rejects_malformed_json() {
    let table = table_with(&[]);
    let mut event = request("POST", "/users", None, None);
    event.body = Some("{not json".to_owned());
    let response = users::handle(&table, &event).await;
    assert_eq!(response.status_code, 400);
}

#[tokio::test]
async fn get_user_returns_record() {
    let get = mock!(Client::get_item)
        .match_requests(|req| {
            req.key()
                .and_then(|k| k.get("userid"))
                .and_then(|v| v.as_s().ok())
                .is_some_and(|id| id == USERID)
        })
        .then_output(|| {
            GetItemOutput::builder()
                .set_item(Some(stored_user(USERID, "Ada", "ada@example.com")))
                .build()
        });
    let table = table_with(&[&get]);

    let response = users::handle(
        &table,
        &request("GET", "/users/{userid}", Some(USERID), None),
    )
    .await;

    assert_eq!(response.status_code, 200);
    assert_cors(&response);
    assert_eq!(
        body_json(&response),
        json!({
            "userid": USERID,
            "name": "Ada",
            "email": "ada@example.com",
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        })
    );
}

#[tokio::test]
async fn get_user_missing_is_404() {
    let get = mock!(Client::get_item).then_output(|| GetItemOutput::builder().build());
    let table = table_with(&[&get]);
    let response = users::handle(
        &table,
        &request("GET", "/users/{userid}", Some(USERID), None),
    )
    .await;
    assert_eq!(response.status_code, 404);
    assert_cors(&response);
}

#[tokio::test]
async fn get_user_rejects_non_uuid_id() {
    let table = table_with(&[]);
    let response = users::handle(
        &table,
        &request("GET", "/users/{userid}", Some("not-a-uuid"), None),
    )
    .await;
    assert_eq!(response.status_code, 400);
}

#[tokio::test]
async fn list_users_follows_pagination_and_sorts() {
    let mut later = stored_user(USERID, "Grace", "grace@example.com");
    later.insert(
        "createdAt".to_owned(),
        AttributeValue::S("2026-06-01T00:00:00Z".to_owned()),
    );
    let earlier = stored_user(OTHER_USERID, "Ada", "ada@example.com");
    let page_key = HashMap::from([("userid".to_owned(), AttributeValue::S(USERID.to_owned()))]);

    let first_page_key = page_key.clone();
    let scan = mock!(Client::scan)
        .sequence()
        .output(move || {
            ScanOutput::builder()
                .items(later.clone())
                .set_last_evaluated_key(Some(first_page_key.clone()))
                .build()
        })
        .output(move || ScanOutput::builder().items(earlier.clone()).build())
        .build();
    let table = table_with(&[&scan]);

    let response = users::handle(&table, &request("GET", "/users", None, None)).await;

    assert_eq!(response.status_code, 200);
    assert_cors(&response);
    let body = body_json(&response);
    let names: Vec<&str> = body
        .as_array()
        .expect("array")
        .iter()
        .map(|u| u["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Ada", "Grace"]);
    assert_eq!(scan.num_calls(), 2);
}

#[tokio::test]
async fn update_user_merges_and_keeps_created_at() {
    let get = mock!(Client::get_item).then_output(|| {
        GetItemOutput::builder()
            .set_item(Some(stored_user(USERID, "Ada", "ada@example.com")))
            .build()
    });
    let query = email_query_returns(&[]);
    let put = mock!(Client::put_item)
        .match_requests(|req| {
            let item = req.item().expect("item");
            req.condition_expression() == Some("attribute_exists(userid)")
                && s(item, "userid") == USERID
                && s(item, "name") == "Ada"
                && s(item, "email") == "countess@example.com"
                && s(item, "createdAt") == "2026-01-01T00:00:00Z"
                && s(item, "updatedAt") != "2026-01-01T00:00:00Z"
        })
        .then_output(|| PutItemOutput::builder().build());
    let table = table_with(&[&get, &query, &put]);

    let response = users::handle(
        &table,
        &request(
            "PUT",
            "/users/{userid}",
            Some(USERID),
            Some(json!({ "email": "Countess@Example.com", "userid": "ignored" })),
        ),
    )
    .await;

    assert_eq!(response.status_code, 200);
    assert_cors(&response);
    let body = body_json(&response);
    assert_eq!(body["userid"], USERID);
    assert_eq!(body["email"], "countess@example.com");
    assert_eq!(body["createdAt"], "2026-01-01T00:00:00Z");
    assert_eq!(put.num_calls(), 1);
}

#[tokio::test]
async fn update_user_with_same_email_skips_uniqueness_query() {
    let get = mock!(Client::get_item).then_output(|| {
        GetItemOutput::builder()
            .set_item(Some(stored_user(USERID, "Ada", "ada@example.com")))
            .build()
    });
    let query = email_query_returns(&[OTHER_USERID]);
    let put = mock!(Client::put_item).then_output(|| PutItemOutput::builder().build());
    let table = table_with(&[&get, &query, &put]);

    let response = users::handle(
        &table,
        &request(
            "PUT",
            "/users/{userid}",
            Some(USERID),
            Some(json!({ "name": "Ada King", "email": "ADA@example.com" })),
        ),
    )
    .await;

    assert_eq!(response.status_code, 200);
    assert_eq!(body_json(&response)["name"], "Ada King");
    assert_eq!(query.num_calls(), 0);
}

#[tokio::test]
async fn update_user_rejects_email_owned_by_someone_else() {
    let get = mock!(Client::get_item).then_output(|| {
        GetItemOutput::builder()
            .set_item(Some(stored_user(USERID, "Ada", "ada@example.com")))
            .build()
    });
    let query = email_query_returns(&[OTHER_USERID]);
    let put = mock!(Client::put_item).then_output(|| PutItemOutput::builder().build());
    let table = table_with(&[&get, &query, &put]);

    let response = users::handle(
        &table,
        &request(
            "PUT",
            "/users/{userid}",
            Some(USERID),
            Some(json!({ "email": "grace@example.com" })),
        ),
    )
    .await;

    assert_eq!(response.status_code, 409);
    assert_eq!(put.num_calls(), 0);
}

#[tokio::test]
async fn update_user_missing_is_404() {
    let get = mock!(Client::get_item).then_output(|| GetItemOutput::builder().build());
    let table = table_with(&[&get]);
    let response = users::handle(
        &table,
        &request(
            "PUT",
            "/users/{userid}",
            Some(USERID),
            Some(json!({ "name": "Ada" })),
        ),
    )
    .await;
    assert_eq!(response.status_code, 404);
}

#[tokio::test]
async fn update_user_deleted_concurrently_is_404() {
    let get = mock!(Client::get_item).then_output(|| {
        GetItemOutput::builder()
            .set_item(Some(stored_user(USERID, "Ada", "ada@example.com")))
            .build()
    });
    let put = mock!(Client::put_item).then_error(|| {
        PutItemError::ConditionalCheckFailedException(
            ConditionalCheckFailedException::builder().build(),
        )
    });
    let table = table_with(&[&get, &put]);
    let response = users::handle(
        &table,
        &request(
            "PUT",
            "/users/{userid}",
            Some(USERID),
            Some(json!({ "name": "Ada" })),
        ),
    )
    .await;
    assert_eq!(response.status_code, 404);
}

#[tokio::test]
async fn update_user_requires_a_field() {
    let table = table_with(&[]);
    let response = users::handle(
        &table,
        &request("PUT", "/users/{userid}", Some(USERID), Some(json!({}))),
    )
    .await;
    assert_eq!(response.status_code, 400);
}

#[tokio::test]
async fn delete_user_returns_204() {
    let delete = mock!(Client::delete_item).then_output(|| {
        DeleteItemOutput::builder()
            .set_attributes(Some(stored_user(USERID, "Ada", "ada@example.com")))
            .build()
    });
    let table = table_with(&[&delete]);
    let response = users::handle(
        &table,
        &request("DELETE", "/users/{userid}", Some(USERID), None),
    )
    .await;
    assert_eq!(response.status_code, 204);
    assert!(response.body.is_none());
    assert_cors(&response);
}

#[tokio::test]
async fn delete_user_missing_is_404() {
    let delete = mock!(Client::delete_item).then_output(|| DeleteItemOutput::builder().build());
    let table = table_with(&[&delete]);
    let response = users::handle(
        &table,
        &request("DELETE", "/users/{userid}", Some(USERID), None),
    )
    .await;
    assert_eq!(response.status_code, 404);
}

#[tokio::test]
async fn dynamodb_failure_returns_generic_500() {
    let get = mock!(Client::get_item).then_error(|| {
        GetItemError::InternalServerError(
            InternalServerError::builder()
                .message("secret detail")
                .build(),
        )
    });
    let scan = mock!(Client::scan).then_error(|| {
        ScanError::InternalServerError(
            InternalServerError::builder()
                .message("secret detail")
                .build(),
        )
    });
    let table = table_with(&[&get, &scan]);

    for event in [
        request("GET", "/users/{userid}", Some(USERID), None),
        request("GET", "/users", None, None),
    ] {
        let response = users::handle(&table, &event).await;
        assert_eq!(response.status_code, 500);
        assert_cors(&response);
        assert_eq!(
            body_json(&response),
            json!({ "message": "internal server error" })
        );
    }
}

#[tokio::test]
async fn unsupported_method_is_405() {
    let table = table_with(&[]);
    let response = users::handle(&table, &request("PATCH", "/users", None, None)).await;
    assert_eq!(response.status_code, 405);
    assert_cors(&response);
}
