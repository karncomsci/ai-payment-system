//! Worker-only fixtures for the mock provider. This module is compiled only in tests.

use chrono::{DateTime, Duration, Utc};
use domain::payment::PaymentMethod;
use infrastructure::mock_payment::{
    CreateMockPayment, MockArtifact, MockPaymentError, MockPaymentProvider, MockPaymentStatus,
    test_support::Outcome,
};
use sqlx::PgPool;
use uuid::Uuid;

const CHECKOUT_ORIGIN: &str = "https://mock-shop.example.invalid";
const CHECKED_AT: i64 = 1_800_000_000;

fn request(merchant_ref: &str, method: PaymentMethod) -> CreateMockPayment<'_> {
    CreateMockPayment {
        merchant_ref,
        idempotency_key: Uuid::new_v4(),
        order_id: Uuid::new_v4(),
        amount_minor: 21_500,
        currency: "THB",
        method,
        expires_at: checked_at() + Duration::minutes(15),
    }
}

fn checked_at() -> DateTime<Utc> {
    DateTime::from_timestamp(CHECKED_AT, 0).unwrap()
}

async fn provider_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_creates_share_the_reference_and_original_checkout_link(pool: PgPool) {
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    let request = request("merchant-link", PaymentMethod::Link);
    let start = tokio::sync::Barrier::new(2);
    let (one, two) = tokio::join!(
        async {
            start.wait().await;
            provider.create(&request, checked_at()).await
        },
        async {
            start.wait().await;
            provider.create(&request, checked_at()).await
        },
    );
    let one = one.unwrap();
    assert_eq!(one, two.unwrap());
    assert_eq!(one.status, MockPaymentStatus::Pending);
    assert_eq!(one.amount_minor, request.amount_minor);
    assert_eq!(one.currency, "THB");
    assert_eq!(one.order_id, request.order_id);
    assert!(one.paid_at.is_none());
    let MockArtifact::Link { checkout_url } = one.artifact.as_ref().unwrap() else {
        panic!("expected a checkout link");
    };
    assert_eq!(
        checkout_url,
        &format!(
            "{CHECKOUT_ORIGIN}/mock/checkout?order_id={}&checkout_ref={}",
            request.order_id, one.provider_ref
        )
    );
    assert_eq!(provider_count(&pool).await, 1);

    let restarted = MockPaymentProvider::new(pool, "https://another-shop.example.invalid").unwrap();
    assert_eq!(restarted.create(&request, checked_at()).await.unwrap(), one);
}

#[sqlx::test(migrations = "../../migrations")]
async fn conflicting_or_invalid_creates_cannot_change_an_accepted_payment(pool: PgPool) {
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    let exact = request("merchant-qr", PaymentMethod::PromptpayQr);
    let created = provider.create(&exact, checked_at()).await.unwrap();
    assert_eq!(
        created.artifact,
        Some(MockArtifact::PromptpayQr {
            qr_ref: format!("TEST-PROMPTPAY-{}", created.provider_ref)
        })
    );

    for changed in [
        CreateMockPayment {
            amount_minor: 21_501,
            ..exact
        },
        CreateMockPayment {
            order_id: Uuid::new_v4(),
            ..exact
        },
        CreateMockPayment {
            expires_at: exact.expires_at + Duration::minutes(1),
            ..exact
        },
        CreateMockPayment {
            merchant_ref: "other-merchant-ref",
            ..exact
        },
        CreateMockPayment {
            method: PaymentMethod::Link,
            ..exact
        },
        CreateMockPayment {
            idempotency_key: Uuid::new_v4(),
            ..exact
        },
    ] {
        assert!(matches!(
            provider.create(&changed, checked_at()).await,
            Err(MockPaymentError::Conflict)
        ));
    }
    for invalid in [
        CreateMockPayment {
            amount_minor: -1,
            ..exact
        },
        CreateMockPayment {
            currency: "USD",
            ..exact
        },
        CreateMockPayment {
            merchant_ref: " ",
            ..exact
        },
    ] {
        assert!(matches!(
            provider.create(&invalid, checked_at()).await,
            Err(MockPaymentError::InvalidRequest)
        ));
    }

    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(
        provider
            .inquire(exact.merchant_ref, checked_at())
            .await
            .unwrap(),
        Some(created)
    );
    assert!(
        provider
            .inquire("unknown", checked_at())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn timeout_after_acceptance_is_recoverable_by_merchant_reference(pool: PgPool) {
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    let request = request("lost-response", PaymentMethod::Link);
    assert!(matches!(
        provider.accept_then_timeout(&request, checked_at()).await,
        Err(MockPaymentError::Timeout)
    ));
    drop(provider);

    let restarted = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    let pending = restarted
        .inquire(request.merchant_ref, checked_at())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.status, MockPaymentStatus::Pending);
    assert!(pending.paid_at.is_none());
    assert_eq!(
        restarted.create(&request, checked_at()).await.unwrap(),
        pending
    );
    assert_eq!(provider_count(&pool).await, 1);

    let paid_at = checked_at() + Duration::minutes(2);
    let result = restarted
        .record_outcome(request.merchant_ref, Outcome::Succeeded, paid_at)
        .await
        .unwrap();
    assert_eq!(result.status, MockPaymentStatus::Succeeded);
    assert_eq!(result.provider_ref, pending.provider_ref);
    assert_eq!(result.paid_at, Some(paid_at));
    assert!(result.artifact.is_none());
    assert_eq!(
        restarted
            .inquire(request.merchant_ref, paid_at)
            .await
            .unwrap(),
        Some(result)
    );

    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders), (SELECT count(*) FROM settlements),
                (SELECT count(*) FROM outbox_jobs)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn failure_cancellation_and_expiry_hide_the_artifact(pool: PgPool) {
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    for (reference, outcome, expected) in [
        ("failed", Outcome::Failed, MockPaymentStatus::Failed),
        (
            "cancelled",
            Outcome::Cancelled,
            MockPaymentStatus::Cancelled,
        ),
    ] {
        let request = request(reference, PaymentMethod::Link);
        let created = provider.create(&request, checked_at()).await.unwrap();
        let ended_at = checked_at() + Duration::minutes(1);
        let terminal = provider
            .record_outcome(reference, outcome, ended_at)
            .await
            .unwrap();
        assert_eq!(terminal.status, expected);
        assert!(terminal.artifact.is_none());
        assert!(terminal.paid_at.is_none());
        assert_eq!(terminal.provider_ref, created.provider_ref);
        assert_eq!(provider.create(&request, ended_at).await.unwrap(), terminal);
        assert!(matches!(
            provider
                .record_outcome(reference, Outcome::Succeeded, ended_at)
                .await,
            Err(MockPaymentError::OutcomeUnavailable)
        ));
    }

    let expiring = request("expiring", PaymentMethod::PromptpayQr);
    let created = provider.create(&expiring, checked_at()).await.unwrap();
    let expired = provider
        .inquire(expiring.merchant_ref, expiring.expires_at)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expired.status, MockPaymentStatus::Expired);
    assert!(expired.artifact.is_none());
    assert_eq!(expired.provider_ref, created.provider_ref);
    assert_eq!(
        provider
            .create(&expiring, expiring.expires_at)
            .await
            .unwrap(),
        expired
    );

    let new = request("already-expired", PaymentMethod::Link);
    assert!(matches!(
        provider.create(&new, new.expires_at).await,
        Err(MockPaymentError::InvalidRequest)
    ));
    assert_eq!(provider_count(&pool).await, 3);

    // Reconciliation must be able to distinguish late proof from a still-payable artifact.
    let late_at = expiring.expires_at + Duration::minutes(1);
    let late = provider
        .record_outcome(expiring.merchant_ref, Outcome::Succeeded, late_at)
        .await
        .unwrap();
    assert_eq!(late.status, MockPaymentStatus::Succeeded);
    assert_eq!(late.paid_at, Some(late_at));
    assert!(late.artifact.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_origin_must_be_https_without_credentials_or_redirect_fields(pool: PgPool) {
    for unsafe_origin in [
        "http://mock-shop.example.invalid",
        "https://staff@mock-shop.example.invalid",
        "https://mock-shop.example.invalid/redirect",
        "https://mock-shop.example.invalid/?next=elsewhere",
        "https://mock-shop.example.invalid/#fragment",
    ] {
        assert!(matches!(
            MockPaymentProvider::new(pool.clone(), unsafe_origin),
            Err(MockPaymentError::InvalidOrigin)
        ));
    }
}
