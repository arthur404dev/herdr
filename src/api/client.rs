//! Public facade over the typed Automation Axis Link client.

use std::time::Duration;

use crate::protocol::axis_link_v1::automation_client::AutomationClient;
pub use crate::protocol::axis_link_v1::automation_client::{
    AutomationClientError as ApiClientError, SubscriptionUpdate,
};
use crate::protocol::axis_link_v1::generated::{
    Domain, OperationArguments, OperationCode, OperationResult, Snapshot,
};

pub const DEFAULT_API_IO_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const HANDOFF_API_IO_TIMEOUT: Duration = Duration::from_secs(240);

pub struct ApiClient {
    inner: AutomationClient,
}

impl ApiClient {
    pub fn connect() -> Result<Self, ApiClientError> {
        AutomationClient::connect().map(|inner| Self { inner })
    }

    pub fn request(
        &mut self,
        operation: OperationCode,
        arguments: OperationArguments,
        timeout: Duration,
    ) -> Result<OperationResult, ApiClientError> {
        self.inner.request(operation, arguments, timeout)
    }

    pub fn subscribe(
        &mut self,
        domain: Domain,
        after_revision: u64,
        timeout: Duration,
    ) -> Result<Snapshot, ApiClientError> {
        self.inner.subscribe(domain, after_revision, timeout)
    }

    pub fn resync(
        &mut self,
        domain: Domain,
        timeout: Duration,
    ) -> Result<Snapshot, ApiClientError> {
        self.inner.resync(domain, timeout)
    }

    pub fn next_update(&mut self, timeout: Duration) -> Result<SubscriptionUpdate, ApiClientError> {
        self.inner.next_update(timeout)
    }
}
