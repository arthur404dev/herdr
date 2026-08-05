//! Public facade over the typed Automation Axis Link client.

use std::cell::RefCell;
use std::time::Duration;

use crate::connection::RuntimeApiClient;
use crate::protocol::axis_link_v1::automation_client::AutomationClient;
pub use crate::protocol::axis_link_v1::automation_client::{
    AutomationClientError as ApiClientError, SubscriptionUpdate,
};
use crate::protocol::axis_link_v1::generated::{
    Domain, OperationArguments, OperationCode, OperationResult, Snapshot,
};

pub const DEFAULT_API_IO_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const HANDOFF_API_IO_TIMEOUT: Duration = Duration::from_secs(240);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiRoute {
    pub connection: String,
    pub session: Option<String>,
}

thread_local! {
    static ROUTE: RefCell<Option<ApiRoute>> = const { RefCell::new(None) };
}

pub(crate) struct ApiRouteGuard(Option<ApiRoute>);

pub(crate) fn install_route(route: Option<ApiRoute>) -> ApiRouteGuard {
    ApiRouteGuard(ROUTE.with(|current| current.replace(route)))
}

#[cfg(test)]
fn current_route() -> Option<ApiRoute> {
    ROUTE.with(|route| route.borrow().clone())
}

impl Drop for ApiRouteGuard {
    fn drop(&mut self) {
        ROUTE.with(|current| *current.borrow_mut() = self.0.take());
    }
}

enum ApiClientInner {
    Canonical(AutomationClient),
    Routed(RuntimeApiClient),
}

pub struct ApiClient {
    inner: ApiClientInner,
}

impl ApiClient {
    pub fn connect() -> Result<Self, ApiClientError> {
        let route = ROUTE.with(|route| route.borrow().clone());
        let inner = match route {
            None => ApiClientInner::Canonical(AutomationClient::connect()?),
            Some(route) => {
                let loaded = crate::config::Config::load();
                if loaded
                    .invalid_sections
                    .iter()
                    .any(|section| section == "connections")
                {
                    return Err(ApiClientError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        loaded.diagnostics.join("; "),
                    )));
                }
                let service = crate::connection::ConnectionService::from_config(&loaded.config)
                    .map_err(route_error)?;
                let session = match route.session {
                    Some(session) => session,
                    None => service
                        .default_session(&route.connection)
                        .map_err(route_error)?,
                };
                ApiClientInner::Routed(
                    service
                        .runtime_api(&route.connection, &session)
                        .map_err(route_error)?,
                )
            }
        };
        Ok(Self { inner })
    }

    pub fn server_hello(&self) -> &crate::protocol::axis_link_v1::generated::ServerHello {
        match &self.inner {
            ApiClientInner::Canonical(client) => client.server_hello(),
            ApiClientInner::Routed(client) => client.server_hello(),
        }
    }

    pub fn request(
        &mut self,
        operation: OperationCode,
        arguments: OperationArguments,
        timeout: Duration,
    ) -> Result<OperationResult, ApiClientError> {
        match &mut self.inner {
            ApiClientInner::Canonical(client) => client.request(operation, arguments, timeout),
            ApiClientInner::Routed(client) => client.request(operation, arguments, timeout),
        }
    }

    pub fn subscribe(
        &mut self,
        domain: Domain,
        after_revision: u64,
        timeout: Duration,
    ) -> Result<Snapshot, ApiClientError> {
        match &mut self.inner {
            ApiClientInner::Canonical(client) => client.subscribe(domain, after_revision, timeout),
            ApiClientInner::Routed(client) => client.subscribe(domain, after_revision, timeout),
        }
    }

    pub fn resync(
        &mut self,
        domain: Domain,
        timeout: Duration,
    ) -> Result<Snapshot, ApiClientError> {
        match &mut self.inner {
            ApiClientInner::Canonical(client) => client.resync(domain, timeout),
            ApiClientInner::Routed(client) => client.resync(domain, timeout),
        }
    }

    pub fn next_update(&mut self, timeout: Duration) -> Result<SubscriptionUpdate, ApiClientError> {
        match &mut self.inner {
            ApiClientInner::Canonical(client) => client.next_update(timeout),
            ApiClientInner::Routed(client) => client.next_update(timeout),
        }
    }
}

fn route_error(error: crate::connection::ConnectionError) -> ApiClientError {
    ApiClientError::Io(std::io::Error::other(format!(
        "{}: {}",
        error.code, error.message
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_guard_restores_the_previous_route_without_leaking() {
        assert_eq!(current_route(), None);
        let outer = ApiRoute {
            connection: "mesh".into(),
            session: Some("work".into()),
        };
        {
            let _outer = install_route(Some(outer.clone()));
            assert_eq!(current_route(), Some(outer.clone()));
            {
                let _inner = install_route(Some(ApiRoute {
                    connection: "local".into(),
                    session: None,
                }));
                assert_eq!(
                    current_route(),
                    Some(ApiRoute {
                        connection: "local".into(),
                        session: None,
                    })
                );
            }
            assert_eq!(current_route(), Some(outer));
        }
        assert_eq!(current_route(), None);
    }
}
