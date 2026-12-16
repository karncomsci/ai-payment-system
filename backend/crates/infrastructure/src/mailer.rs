//! Receipt email delivery adapter in mock mode (T058, FR-011, E24–E26).
//!
//! Security & privacy invariants:
//! - Never persists recipient email addresses to the database.
//! - Does not auto-retry on failure; callers return an error and fall back to PDF download.

use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MailerError {
    #[error("mock SMTP delivery failed")]
    DeliveryFailed,
}

pub trait ReceiptMailer {
    fn send_receipt_email(
        &self,
        to_email: &str,
        subject: &str,
        body_text: &str,
        pdf_filename: &str,
        pdf_bytes: &[u8],
    ) -> impl Future<Output = Result<(), MailerError>> + Send;
}

#[derive(Clone, Debug)]
pub struct SentMockEmail {
    pub subject: String,
    pub pdf_filename: String,
    pub pdf_size: usize,
}

/// In-memory mock SMTP/transactional email service (zero DB persistence of email addresses).
#[derive(Clone, Default)]
pub struct MockReceiptMailer {
    sent_count: Arc<AtomicUsize>,
    fail_next: Arc<AtomicBool>,
    sent_log: Arc<Mutex<Vec<SentMockEmail>>>,
}

impl MockReceiptMailer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_fail_next(&self, fail: bool) {
        self.fail_next.store(fail, Ordering::SeqCst);
    }

    pub fn sent_count(&self) -> usize {
        self.sent_count.load(Ordering::SeqCst)
    }

    pub fn sent_log(&self) -> Vec<SentMockEmail> {
        self.sent_log
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl ReceiptMailer for MockReceiptMailer {
    async fn send_receipt_email(
        &self,
        _to_email: &str,
        subject: &str,
        _body_text: &str,
        pdf_filename: &str,
        pdf_bytes: &[u8],
    ) -> Result<(), MailerError> {
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(MailerError::DeliveryFailed);
        }
        self.sent_count.fetch_add(1, Ordering::SeqCst);
        self.sent_log
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(SentMockEmail {
                subject: subject.to_owned(),
                pdf_filename: pdf_filename.to_owned(),
                pdf_size: pdf_bytes.len(),
            });
        Ok(())
    }
}
